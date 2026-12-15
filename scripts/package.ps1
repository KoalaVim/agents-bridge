# Package a built agents-bridge.exe into a release zip (Windows).
# usage: scripts/package.ps1 [-Bin PATH] [-Out DIR] [-Target TRIPLE]
# Produces DIR\agents-bridge-<version>-<target>.zip holding agents-bridge.exe
# (the editor command is `agents-bridge.exe editor`).
param(
    [string]$Bin = "",
    [string]$Out = "dist",
    [string]$Target = ""
)
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
if (-not $Bin) { $Bin = Join-Path $root "target\release\agents-bridge.exe" }
if (-not (Test-Path -LiteralPath $Bin -PathType Leaf)) { throw "binary not found: $Bin" }

$m = Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"(.*)"' | Select-Object -First 1
if (-not $m) { throw "cannot read version from Cargo.toml" }
$version = $m.Matches[0].Groups[1].Value
if (-not $Target) {
    $line = rustc -vV | Where-Object { $_ -like "host:*" } | Select-Object -First 1
    $Target = ($line -replace "^host:\s*", "").Trim()
}
if (-not $Target) { throw "cannot determine target; pass -Target" }

New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Out = (Resolve-Path -LiteralPath $Out).Path
$name = "agents-bridge-$version-$Target"
$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("agents-bridge-pkg-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    Copy-Item -LiteralPath $Bin -Destination (Join-Path $stage "agents-bridge.exe")
    $zip = Join-Path $Out "$name.zip"
    if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
    Compress-Archive -Path (Join-Path $stage "agents-bridge.exe") -DestinationPath $zip
    Write-Output $zip
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
}
