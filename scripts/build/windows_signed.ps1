#requires -Version 5.1
<#
.SYNOPSIS
Builds and signs the Ekdys Windows release installer.

.DESCRIPTION
Use the signing input ZIP from the release build and the SHA-256 of the
issuer-signed code-signing certificate in Cert:\CurrentUser\My.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$CandidateSha256,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$CertificateSha256,
    [Parameter(Mandatory)][string]$Output,
    [ValidatePattern('^(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2}$')][string]$ExpectedVersion,
    [uri]$TimestampUrl = 'https://timestamp.digicert.com',
    [string]$SignTool = 'signtool.exe',
    [string]$InstallerCompiler = 'ISCC.exe'
)

$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'Windows signing requires a Windows machine with the Windows SDK.'
}
if (!$TimestampUrl.IsAbsoluteUri -or $TimestampUrl.Scheme -ne 'https' -or $TimestampUrl.UserInfo) {
    throw 'Use an HTTPS RFC 3161 timestamp endpoint.'
}

$candidateFile = Get-Item -LiteralPath $Candidate
if ($candidateFile.PSIsContainer -or $candidateFile.Extension -ne '.zip') {
    throw 'Select the original Windows ZIP.'
}
$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
if (Test-Path -LiteralPath $destination) {
    throw 'Select a new output directory.'
}
$signToolPath = (Get-Command -Name $SignTool -CommandType Application).Source
$compilerPath = (Get-Command -Name $InstallerCompiler -CommandType Application).Source

function Get-EkdysCertificateSha256([System.Security.Cryptography.X509Certificates.X509Certificate2]$Certificate) {
    $sha256 = [System.Security.Cryptography.SHA256]::Create()
    try {
        return [BitConverter]::ToString($sha256.ComputeHash($Certificate.RawData)).Replace('-', '').ToLowerInvariant()
    } finally {
        $sha256.Dispose()
    }
}

$certificate = @(Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Where-Object {
    $_.HasPrivateKey -and (Get-EkdysCertificateSha256 $_) -eq $CertificateSha256
})
if ($certificate.Count -ne 1) {
    throw 'The expected code-signing certificate and private key must be available to the current user.'
}
$signer = $certificate[0]

function Assert-EkdysSigningCertificate([System.Security.Cryptography.X509Certificates.X509Certificate2]$Signer) {
    $chain = [System.Security.Cryptography.X509Certificates.X509Chain]::new()
    try {
        $codeSigning = [System.Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.3')
        [void]$chain.ChainPolicy.ApplicationPolicy.Add($codeSigning)
        if (!$chain.Build($Signer) -or $chain.ChainElements.Count -lt 2) {
            $status = $chain.ChainStatus.Status -join ', '
            if ($status) { throw "The code-signing certificate chain failed verification: $status." }
            throw 'The Windows release requires a CA-issued code-signing certificate.'
        }
    } finally {
        $chain.Dispose()
    }
}

Assert-EkdysSigningCertificate $signer

function Invoke-EkdysCodeSigning([string]$Program) {
    & $signToolPath sign /sha1 $signer.Thumbprint /fd SHA256 /tr $TimestampUrl.AbsoluteUri /td SHA256 $Program
    if ($LASTEXITCODE -ne 0) { throw "Signing failed for $(Split-Path -Leaf $Program)." }
    & $signToolPath verify /pa /all /tw $Program
    if ($LASTEXITCODE -ne 0) { throw "Verification failed for $(Split-Path -Leaf $Program)." }
    $signature = Get-AuthenticodeSignature -LiteralPath $Program
    if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate -or
        (Get-EkdysCertificateSha256 $signature.SignerCertificate) -ne $CertificateSha256) {
        throw "Unexpected signer or missing timestamp for $(Split-Path -Leaf $Program)."
    }
}

if ($PSVersionTable.PSEdition -eq 'Desktop') {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
}
$parent = Split-Path -Parent $destination
$work = Join-Path $parent ('.ekdys-sign-' + [guid]::NewGuid().ToString('N'))
[System.IO.Directory]::CreateDirectory($work) | Out-Null
try {
    $inputZip = Join-Path $work 'candidate.zip'
    Copy-Item -LiteralPath $candidateFile.FullName -Destination $inputZip
    if ((Get-FileHash -LiteralPath $inputZip -Algorithm SHA256).Hash -ne $CandidateSha256) {
        throw 'The Windows candidate differs from the expected SHA-256.'
    }

    $bundle = Join-Path $work 'bundle'
    [System.IO.Compression.ZipFile]::ExtractToDirectory($inputZip, $bundle)
    $program = Join-Path $bundle 'Ekdys.exe'
    if (!(Test-Path -LiteralPath $program -PathType Leaf) -or
        !(Test-Path -LiteralPath (Join-Path $bundle 'flutter_windows.dll') -PathType Leaf)) {
        throw 'The ZIP is missing the Ekdys Windows client or its Flutter engine.'
    }
    $result = Join-Path $work 'result'
    [System.IO.Directory]::CreateDirectory($result) | Out-Null
    $metadataPath = Join-Path $bundle 'data/flutter_assets/assets/build-info.json'
    $metadata = Get-Content -LiteralPath $metadataPath -Encoding utf8 -Raw | ConvertFrom-Json
    $runtimePrograms = @('ekdys-cli', 'ekdys-worker')
    $runtimeDigests = $metadata.cli.sha256.PSObject.Properties
    $version = $metadata.client.version
    if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or
        $metadata.client.target -ne 'x86_64-pc-windows-msvc' -or
        $metadata.cli.target -ne $metadata.client.target -or $metadata.cli.version -ne $version -or
        $metadata.cli.flavor -ne 'reference' -or
        $runtimeDigests.Name.Count -ne $runtimePrograms.Count) {
        throw 'Invalid Windows build metadata.'
    }
    if ($ExpectedVersion -and $version -cne $ExpectedVersion) {
        throw 'The Windows package version differs from the selected stable tag.'
    }
    foreach ($name in $runtimePrograms) {
        $binary = Join-Path $bundle "$name.exe"
        if ((Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash -ne $runtimeDigests[$name].Value) {
            throw "Unexpected build digest for $name.exe."
        }
    }
    foreach ($name in $runtimePrograms) {
        $binary = Join-Path $bundle "$name.exe"
        Invoke-EkdysCodeSigning $binary
        $runtimeDigests[$name].Value = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $metadataJson = $metadata | ConvertTo-Json -Depth 5
    [System.IO.File]::WriteAllText($metadataPath, $metadataJson)
    Invoke-EkdysCodeSigning $program
    $installerScript = Join-Path $PSScriptRoot '../../apps/ekdys-client/windows/installer.iss'
    $setupName = 'Ekdys-windows-x64-signed-setup'
    $setup = Join-Path $result ($setupName + '.exe')
    & $compilerPath /Qp "/DBundleDir=$bundle" "/DProductVersion=$version" "/O$result" "/F$setupName" $installerScript
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $setup -PathType Leaf)) {
        throw 'Could not compile the Windows installer.'
    }
    Invoke-EkdysCodeSigning $setup
    $publicCertificate = Join-Path $result 'Ekdys-Windows.cer'
    [System.IO.File]::WriteAllBytes($publicCertificate, $signer.RawData)
    Get-FileHash -LiteralPath $setup, $publicCertificate -Algorithm SHA256 | ForEach-Object {
        '{0}  {1}' -f $_.Hash.ToLowerInvariant(), (Split-Path -Leaf $_.Path)
    } | Set-Content -LiteralPath (Join-Path $result 'SHA256SUMS') -Encoding ascii
    [System.IO.Directory]::Move($result, $destination)
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
Write-Output "Signed Windows installer: $(Join-Path $destination ($setupName + '.exe'))"
