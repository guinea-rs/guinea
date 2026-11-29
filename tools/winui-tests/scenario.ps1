param([Parameter(Mandatory = $true)][string]$Executable, [string]$PidFile)

. (Join-Path $PSScriptRoot 'uia.ps1')

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FixtureVisibility {
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr window, int command);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr window);
}
'@

Test-Fixture $Executable $PidFile {
    param($window)

    $nativeHandle = [string]$window.Current.NativeWindowHandle
    foreach ($id in @('layout-native-window', 'page-native-window')) {
        $label = Wait-Until $id { Find-ById $window $id }
        if ($label.Current.Name -ne $nativeHandle) { throw "$id does not match the native HWND" }
    }
    Write-Output 'PASS The layout and page installer received the HWND of their native window'

    $button = Wait-Until 'increment button' { Find-ById $window 'increment' }
    Invoke-Element $button
    $null = Wait-Until 'Count: 1' { (Find-ById $window 'count').Current.Name -eq 'Count: 1' }
    Write-Output 'PASS UIA Invoke ran the Reactor callback and updated the native label'

    if (Find-ById $window 'row-128') { throw 'Row 128 was present before scrolling' }
    $scroll = Wait-Until 'the scroll viewer' { Find-ById $window 'rows-scroll' }
    Scroll-Vertically $scroll 50

    $row = Wait-Until 'row 128 after scrolling' { Find-ById $window 'row-128' }
    Invoke-Element $row
    $null = Wait-Until 'Selected: 128' { (Find-ById $window 'selected').Current.Name -eq 'Selected: 128' }
    Write-Output 'PASS UIA Scroll realized row 128 and Invoke selected it'

    $null = Wait-Until 'pointer-only row after scrolling' { Find-ById $window 'pointer-row-label' }
    $border = Find-ById $window 'pointer-row'
    [object]$invoke = $null
    if ($border -and $border.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke)) {
        throw 'Pointer-only row unexpectedly exposes Invoke'
    }
    Write-Output "Pointer-only row exposes an automation element: $([bool]$border); Invoke unavailable"

    Invoke-Element (Wait-Until 'About navigation' { Find-ById $window 'go-about' })
    $null = Wait-Until 'About page' { Find-ById $window 'about' }
    if (Find-ById $window 'increment') { throw 'Main page was still visible on About' }
    Invoke-Element (Wait-Until 'Main navigation' { Find-ById $window 'go-main' })
    Invoke-Element (Wait-Until 'Stay on fixture page' { Find-ByName $window 'Stay on fixture page' })
    $null = Wait-Until 'guard dialog goes away' { -not (Find-ByName $window 'Stay on fixture page') }
    if (-not (Find-ById $window 'about')) { throw 'Cancelling the guard left About' }
    Invoke-Element (Find-ById $window 'go-main')
    Invoke-Element (Wait-Until 'Leave fixture page' { Find-ByName $window 'Leave fixture page' })
    $null = Wait-Until 'kept counter value' { (Find-ById $window 'count').Current.Name -eq 'Count: 1' }
    $null = Wait-Until 'kept selection' { (Find-ById $window 'selected').Current.Name -eq 'Selected: 128' }
    Write-Output 'PASS Native navigation honors the guard and preserves kept page state'

    $show = Find-ById $window 'show-auxiliary'
    Invoke-Element $show
    Invoke-Element $show
    $sameProcess = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $window.Current.ProcessId)
    $sameTitle = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, 'Guinea auxiliary')
    $auxiliaryWindow = [System.Windows.Automation.AndCondition]::new($sameProcess, $sameTitle)
    $desktop = [System.Windows.Automation.AutomationElement]::RootElement
    $children = [System.Windows.Automation.TreeScope]::Children
    $aux = Wait-Until 'the auxiliary window' { $desktop.FindFirst($children, $auxiliaryWindow) }
    Invoke-Element (Wait-Until 'the auxiliary button' { Find-ById $aux 'aux-increment' })
    $null = Wait-Until 'the auxiliary counter' { (Find-ById $aux 'aux-count').Current.Name -eq '1' }
    $handle = [IntPtr]$aux.Current.NativeWindowHandle
    if (-not [FixtureVisibility]::ShowWindowAsync($handle, 0)) { throw 'Could not hide the auxiliary window' }
    $null = Wait-Until 'the auxiliary window to be hidden' { -not [FixtureVisibility]::IsWindowVisible($handle) }
    Invoke-Element $show
    $null = Wait-Until 'the same auxiliary window to be visible again' { [FixtureVisibility]::IsWindowVisible($handle) }
    $open = $desktop.FindAll($children, $auxiliaryWindow)
    if ($open.Count -ne 1) { throw "Expected one named window, found $($open.Count)" }
    if ((Find-ById $open[0] 'aux-count').Current.Name -ne '1') { throw 'Showing a named window reset its state' }
    $open[0].GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close()
    $null = Wait-Until 'the auxiliary HWND to close' { -not [FixtureVisibility]::IsWindow($handle) }
    Write-Output 'PASS The named window was shown again with the same HWND and state'

    Invoke-Element $show
    $reopened = Wait-Until 'the named window to reopen' { $desktop.FindFirst($children, $auxiliaryWindow) }
    $null = Wait-Until 'the reopened counter to start at zero' { (Find-ById $reopened 'aux-count').Current.Name -eq '0' }
    $reopenedHandle = [IntPtr]$reopened.Current.NativeWindowHandle
    $reopened.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close()
    $null = Wait-Until 'the reopened HWND to close' { -not [FixtureVisibility]::IsWindow($reopenedHandle) }
    Write-Output 'PASS Closing and reopening the name created a fresh window'
}
