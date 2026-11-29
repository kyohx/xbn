param(
    [Parameter(Mandatory)]
    [string] $Xbn,
    [string] $Python = 'python'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$compiler = (Resolve-Path -LiteralPath $Xbn).Path
& (Join-Path $PSScriptRoot 'windows-tools-test.ps1')
& (Join-Path $PSScriptRoot 'windows-tools-failure-test.ps1')
$pythonCommand = & (Join-Path $PSScriptRoot 'resolve-python.ps1') -Command $Python
& $pythonCommand (Join-Path $PSScriptRoot 'stdlib-runner-test.py')
if ($LASTEXITCODE -ne 0) { throw 'Smoke runner regression tests failed' }
& $pythonCommand (Join-Path $PSScriptRoot 'windows-smoke.py') --xbn $compiler --pwsh (Join-Path $PSHOME 'pwsh.exe')
if ($LASTEXITCODE -ne 0) { throw 'Windows smoke tests failed' }
