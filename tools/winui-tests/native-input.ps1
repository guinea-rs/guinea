param([Parameter(Mandatory = $true)][string]$Executable)

$ErrorActionPreference = 'Stop'
$winapp = (Get-Command winapp.exe -ErrorAction Stop).Source
. (Join-Path $PSScriptRoot 'uia.ps1')

Test-Fixture $Executable '' {
    param($window)

    Scroll-Vertically (Wait-Until 'the scroll viewer' { Find-ById $window 'rows-scroll' }) 50
    $null = Wait-Until 'the pointer row is visible' {
        $label = Find-ById $window 'pointer-row-label'
        $label -and -not $label.Current.IsOffscreen
    }
    & $winapp ui click pointer-row-label -w $window.Current.NativeWindowHandle
    if ($LASTEXITCODE -ne 0) { throw 'Native pointer click failed' }
    $null = Wait-Until 'Selected: 129' { (Find-ById $window 'selected').Current.Name -eq 'Selected: 129' }
    Write-Output 'PASS Real pointer input selected the row through PointerPressed'
}
