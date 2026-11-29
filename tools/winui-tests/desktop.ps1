param(
    [Parameter(Mandatory = $true)][string]$Executable,
    [Parameter(Mandatory = $true)][string]$Scenario,
    [ValidateScript({ $_ -gt 0 -and $_ -lt ([uint32]::MaxValue / 1000) })]
    [int]$TimeoutSeconds = 45
)

$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class PrivateDesktop {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct StartupInfo {
        public int Size;
        public string Reserved, Desktop, Title;
        public int X, Y, Width, Height, Columns, Rows, Fill, Flags;
        public short Show, ReservedLength;
        public IntPtr ReservedData, StdIn, StdOut, StdErr;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo {
        public IntPtr Process, Thread;
        public int ProcessId, ThreadId;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr mode, uint flags, uint access, IntPtr attributes);
    [DllImport("user32.dll", SetLastError = true)] static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool GetUserObjectInformation(IntPtr handle, int index, StringBuilder value, int size, out int needed);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcess(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit,
        uint flags, IntPtr env, string dir, ref StartupInfo startup, out ProcessInfo process);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll", SetLastError = true)] static extern uint WaitForSingleObject(IntPtr handle, uint ms);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool GetExitCodeProcess(IntPtr process, out int code);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool TerminateProcess(IntPtr process, uint code);

    public static string InputDesktop() {
        var desktop = OpenInputDesktop(0, false, 1);
        if (desktop == IntPtr.Zero) throw new Win32Exception();
        try {
            var name = new StringBuilder(256);
            int needed;
            if (!GetUserObjectInformation(desktop, 2, name, name.Capacity * 2, out needed))
                throw new Win32Exception();
            return name.ToString();
        } finally { CloseDesktop(desktop); }
    }

    public static int Run(string name, string exe, string args, uint timeoutMilliseconds) {
        var desktop = CreateDesktop(name, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero);
        if (desktop == IntPtr.Zero) throw new Win32Exception();
        try {
            var startup = new StartupInfo { Size = Marshal.SizeOf(typeof(StartupInfo)), Desktop = @"WinSta0\" + name };
            ProcessInfo process;
            var command = new StringBuilder("\"" + exe + "\" " + args);
            if (!CreateProcess(exe, command, IntPtr.Zero, IntPtr.Zero, false, 0x08000000,
                IntPtr.Zero, null, ref startup, out process)) throw new Win32Exception();
            try {
                var result = WaitForSingleObject(process.Process, timeoutMilliseconds);
                if (result == 258) {
                    TerminateProcess(process.Process, 1);
                    WaitForSingleObject(process.Process, 5000);
                    throw new TimeoutException("Private desktop runner exceeded " + (timeoutMilliseconds / 1000) + " seconds.");
                }
                int code;
                if (result != 0 || !GetExitCodeProcess(process.Process, out code)) throw new Win32Exception();
                return code;
            } finally {
                CloseHandle(process.Thread);
                CloseHandle(process.Process);
            }
        } finally { CloseDesktop(desktop); }
    }
}
'@

function Quote-Literal([string]$Value) { "'" + $Value.Replace("'", "''") + "'" }

$output = [IO.Path]::GetTempFileName()
$fixturePid = [IO.Path]::GetTempFileName()
$name = "GuineaTest-$([Guid]::NewGuid().ToString('N'))"
$runner = Quote-Literal (Resolve-Path -LiteralPath $Scenario).Path
$application = Quote-Literal (Resolve-Path -LiteralPath $Executable).Path
$quoteOutput = Quote-Literal $output
$quotePid = Quote-Literal $fixturePid
$command = @"
try {
    & $runner -Executable $application -PidFile $quotePid *> $quoteOutput
    exit 0
} catch {
    `$_ | Out-File -FilePath $quoteOutput -Append
    exit 1
}
"@
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
try {
    $before = [PrivateDesktop]::InputDesktop()
    $code = [PrivateDesktop]::Run($name, "$PSHOME\powershell.exe", "-NoProfile -Mta -EncodedCommand $encoded", [uint32]($TimeoutSeconds * 1000L))
    $after = [PrivateDesktop]::InputDesktop()
    Write-Output "Private desktop: $name; input desktop stayed $before -> $after"
    if ($before -ne $after) { throw 'The input desktop changed during the test' }
    if ($code -ne 0) { throw "Private desktop test exited with code $code" }
} finally {
    $childId = Get-Content -LiteralPath $fixturePid -TotalCount 1
    if ($childId -match '^\d+$') {
        $child = Get-Process -Id ([int]$childId) -ErrorAction SilentlyContinue
        if ($child -and $child.Path -eq (Resolve-Path -LiteralPath $Executable).Path) { $child.Kill() }
    }
    Get-Content -LiteralPath $output
    Remove-Item -LiteralPath $output, $fixturePid
}
