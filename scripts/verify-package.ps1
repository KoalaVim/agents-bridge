# Verify a release zip made by scripts/package.ps1.
# usage: scripts/verify-package.ps1 -Zip ZIP
# Unpacks the zip, checks that `agents-bridge status` reports "not running"
# (exit 1), and that `agents-bridge-gedit <file>` runs as the editor (exit 0
# with a no-op fallback editor), which proves the gedit name selects editor
# mode.
param([Parameter(Mandatory = $true)][string]$Zip)
$ErrorActionPreference = "Stop"

function Fail($msg) { Write-Error "verify-package: FAIL: $msg"; exit 1 }

if (-not (Test-Path -LiteralPath $Zip -PathType Leaf)) { Fail "zip not found: $Zip" }
$Zip = (Resolve-Path -LiteralPath $Zip).Path

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("agents-bridge-verify-" + [guid]::NewGuid().ToString("N"))
$unpack = Join-Path $tmp "unpack"
$state = Join-Path $tmp "state"
New-Item -ItemType Directory -Path $unpack, $state | Out-Null
try {
    Expand-Archive -LiteralPath $Zip -DestinationPath $unpack
    foreach ($f in "agents-bridge.exe", "agents-bridge-gedit.exe") {
        if (-not (Test-Path -LiteralPath (Join-Path $unpack $f))) { Fail "missing $f in zip" }
    }

    $env:AGENTS_BRIDGE_DIR = $state
    foreach ($v in "AGENTS_BRIDGE_AGENT", "HERDR_PANE_ID", "HC_TERMINAL_ID") {
        Remove-Item "Env:$v" -ErrorAction SilentlyContinue
    }

    $output = (& (Join-Path $unpack "agents-bridge.exe") status | Out-String)
    if ($LASTEXITCODE -ne 1) { Fail "status exit code $LASTEXITCODE, expected 1 (output: $output)" }
    if ($output -notmatch "not running") { Fail "status output lacks 'not running': $output" }

    $prompt = Join-Path $tmp "prompt.md"
    Set-Content -LiteralPath $prompt -Value "draft"
    # Runs as: cmd /d /s /c "rem "<file>"" which succeeds without doing anything.
    $env:AGENTS_BRIDGE_FALLBACK_EDITOR = "rem"
    & (Join-Path $unpack "agents-bridge-gedit.exe") $prompt
    if ($LASTEXITCODE -ne 0) { Fail "agents-bridge-gedit exit code $LASTEXITCODE, expected 0" }

    Write-Output "verify-package: OK ($Zip)"
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
