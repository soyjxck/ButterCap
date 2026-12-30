#requires -Version 5.1
# Sign a reviewed ButterCap ZIP using this account's non-exportable CNG key.
param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$pin = 'RUNTMSAAAACQ1th/KStelSSd7NMBz+k97fL5NZrgT44V36DtrjuO4qS73t9chUzC6Sgw+Yv8jZg5BMJqyAOIUYnscDkenv6Q'
$provider = [Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider
$file = Get-Item -LiteralPath $Package
if ($file -isnot [IO.FileInfo] -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    $file.Name -cnotmatch '^ButterCap-\d+\.\d+\.\d+-win-x64\.zip$' -or
    $file.Length -lt 22 -or $file.Length -gt 64MB) {
    throw 'Expected a ButterCap Windows release ZIP.'
}
$sidecar = $file.FullName + '.sig'
if (Test-Path -LiteralPath $sidecar) { throw 'Signature already exists.' }
$stream = [IO.File]::OpenRead($file.FullName)
try {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $hash = $sha.ComputeHash($stream) } finally { $sha.Dispose() }
    $hex = [BitConverter]::ToString($hash).Replace('-', '').ToLowerInvariant()
    if ($hex -cne $ExpectedSha256.ToLowerInvariant()) { throw 'ZIP digest does not match the reviewed digest.' }
    $key = [Security.Cryptography.CngKey]::Open('ButterCap.Release.v1', $provider)
    try {
        $format = [Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob
        if ([Convert]::ToBase64String($key.Export($format)) -cne $pin) {
            throw 'The signing key does not match the key embedded in ButterCap.'
        }
        $signer = [Security.Cryptography.ECDsaCng]::new($key)
        try {
            $signature = $signer.SignHash($hash)
            if ($signature.Length -ne 64 -or !$signer.VerifyHash($hash, $signature)) {
                throw 'Signature verification failed.'
            }
        } finally { $signer.Dispose() }
    } finally { $key.Dispose() }
    $out = [IO.File]::Open($sidecar, 'CreateNew', 'Write', 'None')
    try { $out.Write($signature, 0, $signature.Length); $out.Flush($true) } finally { $out.Dispose() }
    Write-Output "Signed $($file.Name), SHA-256 $hex"
} finally { $stream.Dispose() }
