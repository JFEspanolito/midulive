#Requires -Version 5.1
<#
.SYNOPSIS
    Packages Midulive for Windows x86-64 (portable .zip + SHA-256 checksum).
#>
param(
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"

$cargoToml = Get-Content "Cargo.toml" -Raw
if ($cargoToml -match 'version\s*=\s*"([^"]+)"') {
    $version = $Matches[1]
} else {
    throw "Could not determine package version from Cargo.toml"
}

Write-Host "Building Midulive v$version (release)..."
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$exe = "target\release\midulive.exe"
if (-not (Test-Path $exe)) {
    throw "Expected release binary at $exe"
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$stage = Join-Path $OutDir "midulive-$version-windows-x86_64"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Copy-Item $exe (Join-Path $stage "midulive.exe")
foreach ($doc in @("LICENSE", "NOTICE.md", "THIRD_PARTY_LICENSES.md")) {
    if (Test-Path $doc) {
        Copy-Item $doc (Join-Path $stage $doc)
    }
}

$zipPath = Join-Path $OutDir "midulive-$version-windows-x86_64-portable.zip"
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
Compress-Archive -Path "$stage\*" -DestinationPath $zipPath

$hash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$shaPath = "$zipPath.sha256"
"$hash  $(Split-Path -Leaf $zipPath)" | Set-Content -Path $shaPath -Encoding Ascii

Write-Host "Created: $zipPath"
Write-Host "SHA-256: $hash"
