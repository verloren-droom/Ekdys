#requires -Version 7.0
param(
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$CandidateSha256,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$CertificateSha256,
    [Parameter(Mandatory)][string]$Output,
    [uri]$TimestampUrl = 'https://timestamp.digicert.com',
    [string]$SignTool = 'signtool.exe',
    [string]$InstallerCompiler = 'ISCC.exe'
)

$ErrorActionPreference = 'Stop'
if (!$IsWindows) {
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
$hashAlgorithm = [System.Security.Cryptography.HashAlgorithmName]::SHA256
$certificate = @(Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Where-Object {
    $_.HasPrivateKey -and $_.GetCertHashString($hashAlgorithm) -eq $CertificateSha256
})
if ($certificate.Count -ne 1) {
    throw 'The expected code-signing certificate and private key must be available to the current user.'
}
$signer = $certificate[0]

function Invoke-EkdysCodeSigning([string]$Program) {
    & $signToolPath sign /sha1 $signer.Thumbprint /fd SHA256 /tr $TimestampUrl.AbsoluteUri /td SHA256 $Program
    if ($LASTEXITCODE -ne 0) { throw "Signing failed for $(Split-Path -Leaf $Program)." }
    & $signToolPath verify /pa /all /tw $Program
    if ($LASTEXITCODE -ne 0) { throw "Verification failed for $(Split-Path -Leaf $Program)." }
    $signature = Get-AuthenticodeSignature -LiteralPath $Program
    if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate -or
        $signature.SignerCertificate.GetCertHashString($hashAlgorithm) -ne $CertificateSha256) {
        throw "Unexpected signer or missing timestamp for $(Split-Path -Leaf $Program)."
    }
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
    $metadata = Get-Content -LiteralPath $metadataPath -Raw | ConvertFrom-Json -AsHashtable
    $version = $metadata.client.version
    if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or
        $metadata.client.target -ne 'x86_64-pc-windows-msvc' -or
        $metadata.cli.target -ne $metadata.client.target -or $metadata.cli.version -ne $version -or
        $metadata.cli.flavor -ne 'reference' -or $metadata.cli.sha256.Count -ne 2) {
        throw 'Invalid Windows build metadata.'
    }
    foreach ($name in @('ekdys-cli', 'ekdys-worker')) {
        $binary = Join-Path $bundle "$name.exe"
        if ((Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash -ne $metadata.cli.sha256[$name]) {
            throw "Unexpected build digest for $name.exe."
        }
        Invoke-EkdysCodeSigning $binary
        $metadata.cli.sha256[$name] = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $metadata | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $metadataPath -Encoding utf8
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
