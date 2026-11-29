$ErrorActionPreference = 'Stop'
$target = Join-Path $PSScriptRoot 'windows-tools-test.ps1'

foreach ($mode in @('Absent', 'Partial', 'CleanupOnly')) {
    $state = @{ Directory = $null; Warning = $null }
    $previousPath = $env:PATH
    $caught = $null
    try {
        try {
            & {
                if ($mode -ne 'CleanupOnly') {
                    function New-Item {
                        param($ItemType, [string[]] $Path)
                        if ($mode -eq 'Partial') {
                            $state.Directory = [System.IO.Path]::GetDirectoryName($Path[0])
                            [System.IO.Directory]::CreateDirectory($state.Directory) | Out-Null
                        }
                        throw 'injected setup failure'
                    }
                }
                if ($mode -ne 'Absent') {
                    function Remove-Item {
                        param($LiteralPath, [switch] $Recurse, [switch] $Force)
                        $state.Directory = $LiteralPath
                        throw 'injected cleanup failure'
                    }
                }
                function Write-Warning {
                    param($Message, $WarningAction)
                    $state.Warning = $Message
                }
                & $target
            }
        } catch {
            $caught = $_
        }
        $expected = if ($mode -eq 'CleanupOnly') { 'injected cleanup failure' } else { 'injected setup failure' }
        if ($null -eq $caught -or $caught.Exception.Message -ne $expected) {
            throw "Unexpected primary error for ${mode}: $caught"
        }
        if ($env:PATH -ne $previousPath) { throw 'PATH was not restored' }
        if ($mode -eq 'Partial' -and $state.Warning -notlike '*injected cleanup failure*') {
            throw 'The secondary cleanup failure was not reported'
        }
    } finally {
        $env:PATH = $previousPath
        if ($state.Directory -and (Test-Path -LiteralPath $state.Directory)) {
            Microsoft.PowerShell.Management\Remove-Item -LiteralPath $state.Directory -Recurse -Force
        }
    }
}

Write-Output 'Python resolution failure diagnostics tests passed'
