param([Parameter(Mandatory = $true)][string]$Executable, [string]$PidFile)

. (Join-Path $PSScriptRoot 'uia.ps1')

Test-Fixture $Executable $PidFile {
    param($window)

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
}
