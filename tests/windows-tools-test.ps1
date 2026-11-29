$ErrorActionPreference = 'Stop'
$resolvePython = Join-Path $PSScriptRoot 'resolve-python.ps1'
$temp = Join-Path ([System.IO.Path]::GetTempPath()) "xbn tool resolution $([guid]::NewGuid())"
$previousPath = $env:PATH
$primaryError = $null

try {
    $first = Join-Path $temp 'first candidate'
    $second = Join-Path $temp 'second candidate'
    New-Item -ItemType Directory -Path $first, $second | Out-Null
    $name = if ($IsWindows) { 'xbn-python-probe.exe' } else { 'xbn-python-probe' }
    $candidates = @((Join-Path $first $name), (Join-Path $second $name))
    foreach ($candidate in $candidates) {
        [System.IO.File]::WriteAllText($candidate, '')
        if (-not $IsWindows) {
            [System.IO.File]::SetUnixFileMode($candidate, 'UserRead,UserWrite,UserExecute')
        }
    }
    $env:PATH = $first + [System.IO.Path]::PathSeparator + $second + [System.IO.Path]::PathSeparator + $previousPath
    $found = @(Get-Command xbn-python-probe -CommandType Application)
    if ($found.Count -ne 2) { throw 'The test must expose two application candidates' }
    $actual = @(& $resolvePython -Command 'xbn-python-probe')
    if ($actual.Count -ne 1 -or $actual[0] -ne $candidates[0]) {
        throw "Expected only the first application, got: $actual"
    }
    $explicit = @(& $resolvePython -Command $candidates[1])
    if ($explicit.Count -ne 1 -or $explicit[0] -ne $candidates[1]) {
        throw "Expected the explicit application path, got: $explicit"
    }
    $missingFailed = $false
    try { & $resolvePython -Command (Join-Path $temp 'missing-python.exe') | Out-Null }
    catch { $missingFailed = $true }
    if (-not $missingFailed) { throw 'A missing application must fail' }
} catch {
    $primaryError = $_
    throw
} finally {
    $env:PATH = $previousPath
    try {
        if (Test-Path -LiteralPath $temp) {
            Remove-Item -LiteralPath $temp -Recurse -Force
        }
    } catch {
        if ($null -eq $primaryError) { throw }
        Write-Warning "Temporary directory cleanup failed: $($_.Exception.Message)" -WarningAction Continue
    }
}

Write-Output 'Python application resolution tests passed'
