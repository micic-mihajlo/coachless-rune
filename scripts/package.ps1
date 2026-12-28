<#
.SYNOPSIS
Builds the release executable, the per-user installer and the portable zip.

.DESCRIPTION
Uses the Rune CLI at the revision Cargo.toml pins, and writes to target\bundle:
  coachless-rune-windows-x86_64-setup.exe  per-user installer (no admin rights)
  coachless-rune-windows-x86_64.zip        portable copy
  coachless-rune.bundle.json               sizes and hashes
Nothing is installed. Set WINDOWS_SIGN_SHA1 or WINDOWS_SIGN_PFX and pass -Sign to sign.
#>
[CmdletBinding()]
param([switch]$Sign)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$target = Join-Path $root 'target\package'
$tools = Join-Path $root 'target\tools'
$out = Join-Path $root 'target\bundle'
$manifest = Join-Path $root 'Cargo.toml'

function Invoke-Checked([string]$exe, [string[]]$arguments) {
    & $exe @arguments
    if ($LASTEXITCODE -ne 0) { throw "$exe exited with code $LASTEXITCODE" }
}

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $cargoHome 'bin\cargo.exe' }

$revs = @(Select-String -Path $manifest -Pattern 'anomalyco/rune".*rev = "([0-9a-f]{40})"' |
    ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -Unique)
if ($revs.Count -ne 1) { throw "Cargo.toml must pin exactly one Rune revision, found $($revs.Count)" }

# Reinstalls only when the pinned revision changed.
Invoke-Checked $cargo @('install', '--git', 'https://github.com/anomalyco/rune', '--rev', $revs[0],
    'rune-cli', '--locked', '--root', $tools, '--target-dir', (Join-Path $tools 'build'))

# Shipped binaries link the C runtime statically (a clean Windows has no VC++ redistributable) and
# carry no local paths. The flags differ from a plain build, hence the separate target directory.
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static',
    "--remap-path-prefix=$cargoHome=cargo",
    "--remap-path-prefix=$root=coachless-rune"
) -join [char]0x1f
try {
    Invoke-Checked $cargo @('build', '--release', '--locked', '--manifest-path', $manifest, '--target-dir', $target)
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
}

$bundle = @('bundle', '--manifest-path', $manifest, '--bin-path', (Join-Path $target 'release\coachless-rune.exe'),
    '--out-dir', $out)
if ($Sign) { $bundle += '--sign' }
Invoke-Checked (Join-Path $tools 'bin\rune.exe') $bundle

$receipt = Get-Content (Join-Path $out 'coachless-rune.bundle.json') -Raw | ConvertFrom-Json
foreach ($artifact in $receipt.artifacts) {
    $hash = (Get-FileHash $artifact.path -Algorithm SHA256).Hash
    if ($hash -ne $artifact.sha256) { throw "$($artifact.path) does not match its receipt" }
}
