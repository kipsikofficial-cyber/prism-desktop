@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\PrismBlackRU\cargo-target"

where node >nul 2>nul
if errorlevel 1 (
  echo Installing Node.js LTS via winget...
  winget install -e --id OpenJS.NodeJS.LTS --silent --accept-package-agreements --accept-source-agreements
)
where cargo >nul 2>nul
if errorlevel 1 (
  echo Installing Rustup via winget...
  winget install -e --id Rustlang.Rustup --silent --accept-package-agreements --accept-source-agreements
  set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
)
cargo tauri --version >nul 2>nul
if errorlevel 1 (
  echo Installing tauri-cli v2...
  cargo install tauri-cli --version "^2" --locked
)

echo Updating Prism Black v4.0.0 (incremental build)...
cargo tauri build --bundles nsis
if errorlevel 1 (
  echo Build failed.
  pause
  exit /b 1
)
taskkill /IM "Prism Black RU.exe" /F >nul 2>nul
for %%f in ("%CARGO_TARGET_DIR%\release\bundle\nsis\*.exe") do (
  echo Running silent update...
  "%%f" /S
)
echo Done: %CARGO_TARGET_DIR%\release\bundle\nsis\
explorer "%CARGO_TARGET_DIR%\release\bundle\nsis"
pause
