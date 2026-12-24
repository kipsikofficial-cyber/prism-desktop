$ErrorActionPreference = "Stop"
Set-Location -Path (Split-Path $PSScriptRoot -Parent)
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA "PrismBlackRU\cargo-target"
$env:CARGO_INCREMENTAL = "1"
$cores = [Math]::Max(2, [Environment]::ProcessorCount)
$env:CARGO_BUILD_JOBS = [string][Math]::Min(4, [Math]::Max(2, [int]($cores / 2)))
New-Item -ItemType Directory -Force -Path ".\release" | Out-Null

$conf = Get-Content ".\src-tauri\tauri.conf.json" -Raw | ConvertFrom-Json
$ver = if ($conf.version) { $conf.version } else { "4.10.0" }
Write-Host "Prism Black — Building shareable Windows installer v$ver" -ForegroundColor Cyan

if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
    Write-Host "Node.js not found — installing OpenJS.NodeJS.LTS via winget..." -ForegroundColor Yellow
    winget install -e --id OpenJS.NodeJS.LTS --silent --accept-package-agreements --accept-source-agreements
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host "Rust not found — installing Rustlang.Rustup via winget..." -ForegroundColor Yellow
    winget install -e --id Rustlang.Rustup --silent --accept-package-agreements --accept-source-agreements
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}
if (-not (Get-Command cargo-tauri -ErrorAction SilentlyContinue)) {
    Write-Host "Installing tauri-cli v2..." -ForegroundColor Yellow
    cargo install tauri-cli --version "^2" --locked
}

Write-Host "Compiling release binary and NSIS installer (with automatic WebView2 bootstrapper)..." -ForegroundColor Cyan
cargo tauri build --bundles nsis

$nsisDir = Join-Path $env:CARGO_TARGET_DIR "release\bundle\nsis"
$setup = Get-ChildItem -Path $nsisDir -Filter "*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $setup) {
    throw "NSIS setup .exe was not found in $nsisDir"
}

$outName = "Prism-Black-v$ver-Windows-setup.exe"
$relPath = Join-Path (Resolve-Path ".\release") $outName
$deskPath = Join-Path ([Environment]::GetFolderPath("Desktop")) $outName
Copy-Item -Force $setup.FullName $relPath
Copy-Item -Force $setup.FullName $deskPath -ErrorAction SilentlyContinue

Write-Host ""
Write-Host "Ready to share!" -ForegroundColor Green
Write-Host "  Release: $relPath"
Write-Host "  Desktop: $deskPath"
Write-Host "Friends just run the .exe — WebView2 is downloaded automatically if missing, and the app checks Node.js / CLIs on first start."
Start-Process explorer.exe "/select,`"$relPath`""
