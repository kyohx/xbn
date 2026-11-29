param(
    [Parameter(Mandatory)]
    [string] $Xbn,
    [string] $Python = 'python'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$compiler = (Resolve-Path -LiteralPath $Xbn).Path
& (Join-Path $PSScriptRoot 'windows-tools-test.ps1')
$pythonCommand = & (Join-Path $PSScriptRoot 'resolve-python.ps1') -Command $Python
$runner = Join-Path $PSScriptRoot 'stdlib-smoke.py'
$temp = Join-Path ([System.IO.Path]::GetTempPath()) "xbn TLS $([guid]::NewGuid())"
New-Item -ItemType Directory -Path $temp | Out-Null
$store = [System.Security.Cryptography.X509Certificates.X509Store]::new('Root', 'CurrentUser')
$rootKey = [System.Security.Cryptography.RSA]::Create(2048)
$leafKey = [System.Security.Cryptography.RSA]::Create(2048)
$root = $null
$leaf = $null
$trusted = $false
$previousCertFile = $env:SSL_CERT_FILE
$previousTimezone = $env:TZ

try {
    & $pythonCommand (Join-Path $PSScriptRoot 'stdlib-runner-test.py')
    if ($LASTEXITCODE -ne 0) { throw 'Smoke runner regression tests failed' }
    # Create ephemeral keys in memory; nothing is installed in CurrentUser\My.
    $hash = [System.Security.Cryptography.HashAlgorithmName]::SHA256
    $padding = [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
    $rootRequest = [System.Security.Cryptography.X509Certificates.CertificateRequest]::new(
        "CN=XBN smoke $([guid]::NewGuid())", $rootKey, $hash, $padding)
    $rootRequest.CertificateExtensions.Add(
        [System.Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($true, $false, 0, $true))
    $rootRequest.CertificateExtensions.Add(
        [System.Security.Cryptography.X509Certificates.X509KeyUsageExtension]::new(
            [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::KeyCertSign, $true))
    $start = [DateTimeOffset]::UtcNow.AddDays(-1)
    $end = [DateTimeOffset]::UtcNow.AddDays(1)
    $root = $rootRequest.CreateSelfSigned($start, $end)
    $leafRequest = [System.Security.Cryptography.X509Certificates.CertificateRequest]::new(
        'CN=localhost', $leafKey, $hash, $padding)
    $san = [System.Security.Cryptography.X509Certificates.SubjectAlternativeNameBuilder]::new()
    $san.AddDnsName('localhost')
    $leafRequest.CertificateExtensions.Add($san.Build())
    $leafRequest.CertificateExtensions.Add(
        [System.Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($false, $false, 0, $true))
    $usages = [System.Security.Cryptography.OidCollection]::new()
    $usages.Add([System.Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.1')) | Out-Null
    $leafRequest.CertificateExtensions.Add(
        [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($usages, $true))
    $serial = [System.Security.Cryptography.RandomNumberGenerator]::GetBytes(16)
    $leaf = $leafRequest.Create($root, $start.AddMinutes(1), $end.AddMinutes(-1), $serial)
    $cert = Join-Path $temp 'leaf.pem'
    $key = Join-Path $temp 'leaf.key'
    [System.IO.File]::WriteAllText($cert, $leaf.ExportCertificatePem(), [System.Text.UTF8Encoding]::new($false))
    [System.IO.File]::WriteAllText($key, $leafKey.ExportPkcs8PrivateKeyPem(), [System.Text.UTF8Encoding]::new($false))
    Remove-Item Env:SSL_CERT_FILE -ErrorAction SilentlyContinue
    # chrono uses the Windows OS timezone; do not let Python's CRT use a TZ override.
    Remove-Item Env:TZ -ErrorAction SilentlyContinue

    # Prove rejection before trusting this run's unique CA.
    & $pythonCommand $runner --xbn $compiler --tls-cert $cert --tls-key $key --untrusted-only
    if ($LASTEXITCODE -ne 0) { throw 'Untrusted TLS smoke tests failed' }
    $store.Open([System.Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
    $store.Add($root)
    $trusted = $true
    & $pythonCommand $runner --xbn $compiler --tls-cert $cert --tls-key $key --windows-native
    if ($LASTEXITCODE -ne 0) { throw 'Windows smoke tests failed' }
} finally {
    try {
        if ($trusted) { $store.Remove($root) }
    } finally {
        $store.Dispose()
        if ($leaf) { $leaf.Dispose() }
        if ($root) { $root.Dispose() }
        $leafKey.Dispose()
        $rootKey.Dispose()
        $env:SSL_CERT_FILE = $previousCertFile
        $env:TZ = $previousTimezone
        Remove-Item -LiteralPath $temp -Recurse -Force
    }
}
