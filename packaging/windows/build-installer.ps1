param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Output = 'dist'
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$release = $Version -replace '^v', ''
$targetFolder = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }

$env:VERSION = $Version
cargo build --release --locked --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'cargo could not build gitkrab.exe' }

$compiler = (Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue).Source
if (-not $compiler) {
    $compiler = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA\Programs") |
        Where-Object { $_ } |
        ForEach-Object { Join-Path $_ 'Inno Setup 6\ISCC.exe' } |
        Where-Object { Test-Path $_ } |
        Select-Object -First 1
}
if (-not $compiler) { throw 'Inno Setup 6.3 or later is needed to build the installer' }

New-Item -ItemType Directory -Force -Path $Output | Out-Null
$outputFolder = (Resolve-Path $Output).Path
$binary = (Resolve-Path (Join-Path $targetFolder 'release\gitkrab.exe')).Path
& $compiler "/DAppVersion=$release" "/DBinary=$binary" "/O$outputFolder" (Join-Path $PSScriptRoot 'gitkrab.iss')
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup could not build the installer' }
Join-Path $outputFolder "GitKrab-$release-x64-setup.exe"
