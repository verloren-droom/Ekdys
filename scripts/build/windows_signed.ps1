#requires -Version 7.0
param(
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$CandidateSha256,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$CertificateSha256,
    [Parameter(Mandatory)][string]$Output,
    [uri]$TimestampUrl = 'https://timestamp.digicert.com',
    [string]$SignTool = 'signtool.exe',
    [string]$InstallerCompiler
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
    Invoke-EkdysCodeSigning $program

    $result = Join-Path $work 'result'
    [System.IO.Directory]::CreateDirectory($result) | Out-Null
    $zipName = $candidateFile.BaseName + '-signed.zip'
    $signedZip = Join-Path $result $zipName
    [System.IO.Compression.ZipFile]::CreateFromDirectory($bundle, $signedZip)
    $publicCertificate = Join-Path $result 'Ekdys-Windows.cer'
    [System.IO.File]::WriteAllBytes($publicCertificate, $signer.RawData)
    $artifacts = @($signedZip, $publicCertificate)
    if ($InstallerCompiler) {
        $compilerPath = (Get-Command -Name $InstallerCompiler -CommandType Application).Source
        $metadataPath = Join-Path $bundle 'data/flutter_assets/assets/build-info.json'
        $metadata = Get-Content -LiteralPath $metadataPath -Raw | ConvertFrom-Json
        $version = $metadata.client.version
        if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or
            $metadata.client.target -ne 'x86_64-pc-windows-msvc') {
            throw 'Invalid Windows build metadata.'
        }
        $installerScript = Join-Path $PSScriptRoot '../../apps/ekdys-client/windows/installer.iss'
        $setup = Join-Path $result ($candidateFile.BaseName + '-signed-setup.exe')
        $setupName = [System.IO.Path]::GetFileNameWithoutExtension($setup)
        & $compilerPath /Qp "/DBundleDir=$bundle" "/DProductVersion=$version" "/O$result" "/F$setupName" $installerScript
        if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $setup -PathType Leaf)) {
            throw 'Could not compile the Windows installer.'
        }
        Invoke-EkdysCodeSigning $setup
        $artifacts += $setup
    }
    Get-FileHash -LiteralPath $artifacts -Algorithm SHA256 | ForEach-Object {
        '{0}  {1}' -f $_.Hash.ToLowerInvariant(), (Split-Path -Leaf $_.Path)
    } | Set-Content -LiteralPath (Join-Path $result 'SHA256SUMS') -Encoding ascii
    [System.IO.Directory]::Move($result, $destination)
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
