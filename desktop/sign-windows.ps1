param(
    [Parameter(Mandatory)][string]$Path,
    [switch]$FromEnvironment
)

$ErrorActionPreference = 'Stop'
$binary = (Get-Item -LiteralPath $Path).FullName

if ($FromEnvironment) {
    if (-not $env:WINDOWS_CERTIFICATE_BASE64) { throw 'Missing WINDOWS_CERTIFICATE_BASE64' }
    $pfx = [Convert]::FromBase64String($env:WINDOWS_CERTIFICATE_BASE64)
    $passphrase = $env:WINDOWS_CERTIFICATE_PASSWORD
    $env:WINDOWS_CERTIFICATE_BASE64 = $null
    $env:WINDOWS_CERTIFICATE_PASSWORD = $null
} else {
    # git writes UTF-8; the Windows console code page would mangle non-ASCII paths.
    $previousEncoding = [Console]::OutputEncoding
    try {
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        $certificatePath = git -C $PSScriptRoot config --local --get weclipsync.signingCertificate
        $passwordPath = git -C $PSScriptRoot config --local --get weclipsync.signingPasswordFile
    } finally {
        [Console]::OutputEncoding = $previousEncoding
    }
    if (-not $certificatePath -or -not $passwordPath) { throw 'Missing local Windows signing configuration' }
    $pfx = [IO.File]::ReadAllBytes($certificatePath)
    $passphrase = [IO.File]::ReadAllText($passwordPath).TrimEnd([char[]]"`r`n")
}

$signTool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
    Select-Object -First 1
if (-not $signTool) { throw 'Install the Windows SDK signing tools' }

# Work on a copy so a failed timestamp request leaves the build output intact.
$temp = "$binary.$([guid]::NewGuid().ToString('N')).exe"
$certificate = [Security.Cryptography.X509Certificates.X509Certificate2]::new($pfx, $passphrase)
try {
    if (-not $certificate.HasPrivateKey -or $certificate.NotAfter -lt (Get-Date) -or $certificate.NotBefore -gt (Get-Date)) {
        throw 'The signing certificate must be valid and have a private key'
    }
    Copy-Item -LiteralPath $binary -Destination $temp
    $signature = Set-AuthenticodeSignature -LiteralPath $temp -Certificate $certificate -HashAlgorithm SHA256
    if ($signature.SignerCertificate.Thumbprint -ne $certificate.Thumbprint) {
        throw "Signing failed: $($signature.StatusMessage)"
    }

    & $signTool.FullName timestamp /tr http://timestamp.digicert.com /td SHA256 $temp
    if ($LASTEXITCODE -ne 0) { throw 'DigiCert timestamp failed' }

    $signature = Get-AuthenticodeSignature -LiteralPath $temp
    # Accept only CERT_E_UNTRUSTEDROOT for the exact self-signed certificate we used.
    $untrustedRoot = [ComponentModel.Win32Exception]::new(0x800B0109).Message
    $selfSigned = $certificate.Subject -eq $certificate.Issuer -and $signature.StatusMessage -eq $untrustedRoot
    if (($signature.Status -ne 'Valid' -and -not $selfSigned) -or
        $signature.SignerCertificate.Thumbprint -ne $certificate.Thumbprint -or
        -not $signature.TimeStamperCertificate) {
        throw "Signature verification failed: $($signature.StatusMessage)"
    }
    Move-Item -LiteralPath $temp -Destination $binary -Force
    Write-Host "Signed $binary with $($certificate.Subject) ($($certificate.Thumbprint)), trust status: $($signature.Status)"
} finally {
    $certificate.Dispose()
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
}
