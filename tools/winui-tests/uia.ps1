Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

function Find-ById($Root, [string]$Id) {
    $byId = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::AutomationIdProperty, $Id)
    $Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byId)
}

function Find-ByName($Root, [string]$Name) {
    $byName = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    $Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byName)
}

function Wait-Until([string]$Description, [scriptblock]$Read) {
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        $value = & $Read
        if ($value) { return $value }
        if ($fixture.HasExited) { throw "Fixture exited while waiting for $Description" }
        Start-Sleep -Milliseconds 50
    } while ($deadline.Elapsed.TotalSeconds -lt 8)
    throw "Timed out waiting for $Description"
}

function Invoke-Element($Element) {
    $pattern = $Element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
    $pattern.Invoke()
}

function Scroll-Vertically($Element, [double]$Percent) {
    $pattern = $Element.GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
    if (-not $pattern.Current.VerticallyScrollable) { throw 'The control cannot scroll vertically' }
    $pattern.SetScrollPercent([System.Windows.Automation.ScrollPattern]::NoScroll, $Percent)
}

function Test-Fixture(
    [string]$Executable,
    [string]$PidFile,
    [scriptblock]$Scenario,
    [scriptblock]$Close = {
        param($window)
        $window.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close()
    }
) {
    $ErrorActionPreference = 'Stop'
    $log = [IO.Path]::GetTempFileName()
    $fixture = $null
    try {
        $fixture = Start-Process -FilePath (Resolve-Path -LiteralPath $Executable).Path `
            -NoNewWindow -PassThru -RedirectStandardError $log
        $null = $fixture.Handle
        if ($PidFile) { Set-Content -LiteralPath $PidFile -Value $fixture.Id }
        $window = Wait-Until 'the fixture window' {
            $fixture.Refresh()
            if ($fixture.MainWindowHandle -ne [IntPtr]::Zero) {
                [System.Windows.Automation.AutomationElement]::FromHandle($fixture.MainWindowHandle)
            }
        }
        & $Scenario $window

        & $Close $window
        if (-not $fixture.WaitForExit(5000)) { throw 'Fixture did not exit after closing its window' }
        if ($fixture.ExitCode -ne 0) { throw "Fixture exited with code $($fixture.ExitCode)" }
    } finally {
        try {
            if ($fixture -and -not $fixture.HasExited) {
                $fixture.Kill()
                if (-not $fixture.WaitForExit(5000)) { Write-Warning 'Fixture did not exit after termination' }
            }
        } catch {
            Write-Warning "Could not stop the fixture: $_"
        }
        Get-Content -LiteralPath $log -ErrorAction Continue
        Remove-Item -LiteralPath $log -ErrorAction Continue
    }
}
