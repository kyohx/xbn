param(
    [Parameter(Mandatory)]
    [string] $Xbn
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$compiler = (Resolve-Path -LiteralPath $Xbn).Path
$repo = Split-Path -Parent $PSScriptRoot
$temp = Join-Path ([System.IO.Path]::GetTempPath()) "xbn smoke $([guid]::NewGuid())"
New-Item -ItemType Directory -Path $temp | Out-Null

try {
    if ((& $compiler --version) -ne 'XBN v0.1.29') {
        throw 'Unexpected XBN version'
    }

    $hello = Join-Path $temp 'hello sample.xbn'
    Copy-Item (Join-Path $repo 'examples/hello.xbn') -Destination $hello
    & $compiler build --emit=obj $hello
    $coff = [System.IO.File]::ReadAllBytes((Join-Path $temp 'hello sample.obj'))
    if ([BitConverter]::ToUInt16($coff, 0) -ne 0x8664) {
        throw 'Expected an x86-64 COFF object'
    }

    $exe = Join-Path $temp 'hello sample.exe'
    & $compiler build $hello
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw 'Expected the default .exe output'
    }
    & $compiler build $hello -o $exe
    if ((& $exe) -ne '30') {
        throw 'Unexpected output from the generated executable'
    }

    $fixture = Join-Path $repo 'tests/fixtures/smoke/windows/native.xbn'
    $output = & $compiler run $fixture -- 'two words'
    if (($output -join "`n") -ne "9 80 99`ncaught`ntwo words") {
        throw "Unexpected function ABI or argument output: $output"
    }

    & {
        $PSNativeCommandUseErrorActionPreference = $false
        $exitFixture = Join-Path $repo 'tests/fixtures/smoke/m8/exit.xbn'
        $output = & $compiler run $exitFixture
        if ($LASTEXITCODE -ne 23 -or ($output -join "`n") -ne "inner`nouter") {
            throw "Unexpected exit code or finally order: $LASTEXITCODE, $output"
        }

        $withInput = Join-Path $temp 'with input.txt'
        Set-Content -LiteralPath $withInput -Value 'with test'
        $withFixture = Join-Path $repo 'tests/fixtures/smoke/m8/with.xbn'
        $output = & $compiler run $withFixture -- $withInput 2>&1
        if ($LASTEXITCODE -ne 23 -or ($output -join "`n") -ne 'closed on exit') {
            throw "Unexpected with cleanup or exit code: $LASTEXITCODE, $output"
        }
    }

    & {
        $PSNativeCommandUseErrorActionPreference = $false
        $streamInput = Join-Path $temp 'stream input.txt'
        [System.IO.File]::WriteAllText($streamInput, 'ABCDEFGHIJ')
        $streamFixture = Join-Path $repo 'tests/fixtures/smoke/m8/stream.xbn'
        $output = & $compiler run $streamFixture -- $streamInput 2>&1
        if ($LASTEXITCODE -ne 23 -or ($output -join "`n") -ne "lazy file error`ncleanup error`nclosed on exit") {
            throw "Unexpected stream output or exit code: $LASTEXITCODE, $output"
        }
    }

    $fixtures = Join-Path $repo 'tests/fixtures/smoke'
    $output = & $compiler test --quiet $fixtures
    if (($output -join "`n") -notmatch '^[1-9][0-9]* passed, 0 failed, 0 errors$') {
        throw "Unexpected test summary: $output"
    }

    Write-Output 'Windows x86-64 native smoke tests passed'
} finally {
    Remove-Item -LiteralPath $temp -Recurse -Force
}
