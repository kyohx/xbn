param(
    [Parameter(Mandatory)]
    [ValidateSet('Prepare', 'Trust', 'Cleanup')]
    [string] $Action,
    [Parameter(Mandatory)]
    [string] $Directory
)

$ErrorActionPreference = 'Stop'
$caPath = Join-Path $Directory 'ca.cer'

if ($Action -eq 'Prepare') {
    New-Item -ItemType Directory -Force -Path $Directory | Out-Null
    $temp = $Directory
    $rootKey = [System.Security.Cryptography.RSA]::Create(2048)
    $leafKey = [System.Security.Cryptography.RSA]::Create(2048)
    $root = $null
    $leaf = $null
    try {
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
        [System.IO.File]::WriteAllBytes($caPath, $root.RawData)
    } finally {
        if ($leaf) { $leaf.Dispose() }
        if ($root) { $root.Dispose() }
        $leafKey.Dispose()
        $rootKey.Dispose()
    }
    Write-Output 'TLS certificates prepared'
    return
}

if (-not (Test-Path -LiteralPath $caPath)) {
    if ($Action -eq 'Cleanup') { return }
    throw 'The test CA has not been prepared'
}
if (-not $IsWindows) { throw 'Certificate trust requires Windows' }
$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
try {
    $principal = [System.Security.Principal.WindowsPrincipal]::new($identity)
    if (-not $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run Windows smoke tests in an elevated PowerShell session'
    }
} finally {
    $identity.Dispose()
}

# CurrentUser Root can display a native confirmation dialog. LocalMachine Root
# uses administrator authorization and does not need that interactive approval.
$certificate = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new(
    [System.IO.File]::ReadAllBytes($caPath))
$store = [System.Security.Cryptography.X509Certificates.X509Store]::new('Root', 'LocalMachine')
try {
    $store.Open([System.Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite -bor
                [System.Security.Cryptography.X509Certificates.OpenFlags]::OpenExistingOnly)
    if ($Action -eq 'Trust') {
        $store.Add($certificate)
        Write-Output 'Test CA trusted in LocalMachine\Root'
    } else {
        $store.Remove($certificate)
        $remaining = $store.Certificates.Find(
            [System.Security.Cryptography.X509Certificates.X509FindType]::FindByThumbprint,
            $certificate.Thumbprint, $false)
        if ($remaining.Count -ne 0) { throw 'The test CA remains in LocalMachine\Root' }
        Write-Output 'Test CA removed from LocalMachine\Root'
    }
} finally {
    $store.Dispose()
    $certificate.Dispose()
}
