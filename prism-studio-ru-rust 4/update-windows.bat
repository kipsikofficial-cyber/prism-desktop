@echo off
setlocal EnableDelayedExpansion
chcp 65001 >nul
cd /d "%~dp0"
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\PrismBlackRU\cargo-target"
set "CARGO_INCREMENTAL=1"

set /a CORES=%NUMBER_OF_PROCESSORS%
if not defined CORES set CORES=4
set /a JOBS=CORES/2
if %JOBS% LSS 2 set JOBS=2
if %JOBS% GTR 4 set JOBS=4
set "CARGO_BUILD_JOBS=%JOBS%"

echo ============================================================
echo   Prism Black RU v4.10.0 — Safe Windows Update
echo   Chats, settings and active accounts will be preserved.
echo   Build jobs: %CARGO_BUILD_JOBS% (safe CPU/RAM cap)
echo ============================================================

if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
if exist "%ProgramFiles%\nodejs" set "PATH=%ProgramFiles%\nodejs;%PATH%"

where node >nul 2>nul
if errorlevel 1 (
  echo Installing Node.js LTS via winget...
  winget install -e --id OpenJS.NodeJS.LTS --silent --accept-package-agreements --accept-source-agreements
  set "PATH=%ProgramFiles%\nodejs;%PATH%"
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

echo Building incremental update v4.10.0...
cargo tauri build --bundles nsis
if errorlevel 1 (
  echo Update build failed.
  pause
  exit /b 1
)

taskkill /IM "Prism Black RU.exe" /F >nul 2>nul
timeout /t 1 /nobreak >nul
for %%f in ("%CARGO_TARGET_DIR%\release\bundle\nsis\*.exe") do (
  echo Running silent update...
  "%%f" /S
)
if exist "%LOCALAPPDATA%\Prism Black RU\Prism Black RU.exe" (
  start "" "%LOCALAPPDATA%\Prism Black RU\Prism Black RU.exe"
)
echo Updated Prism Black RU v4.10.0!
pause
