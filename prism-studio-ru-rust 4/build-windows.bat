@echo off
setlocal EnableDelayedExpansion
chcp 65001 >nul
cd /d "%~dp0"
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\PrismBlackRU\cargo-target"
set "CARGO_INCREMENTAL=1"

:: Bound parallel rustc jobs so Windows desktop stays responsive during release/LTO build
set /a CORES=%NUMBER_OF_PROCESSORS%
if not defined CORES set CORES=4
set /a JOBS=CORES/2
if %JOBS% LSS 2 set JOBS=2
if %JOBS% GTR 4 set JOBS=4
set "CARGO_BUILD_JOBS=%JOBS%"

echo ============================================================
echo   Prism Black RU v4.10.0 — Windows Setup ^& Build
echo   Build jobs: %CARGO_BUILD_JOBS% (safe CPU/RAM cap)
echo ============================================================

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
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

:: Verify MSVC C++ Build Tools (required for Rust on Windows)
set "HAS_MSVC=0"
where cl >nul 2>nul && set "HAS_MSVC=1"
if "%HAS_MSVC%"=="0" if exist "%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" (
  for /f "usebackq delims=" %%i in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2^>nul`) do (
    if not "%%i"=="" set "HAS_MSVC=1"
  )
)
if "%HAS_MSVC%"=="0" (
  echo Installing Visual Studio 2022 C++ Build Tools via winget...
  winget install -e --id Microsoft.VisualStudio.2022.BuildTools --silent --accept-package-agreements --accept-source-agreements --override "--wait --quiet --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
)

cargo tauri --version >nul 2>nul
if errorlevel 1 (
  echo Installing tauri-cli v2...
  cargo install tauri-cli --version "^2" --locked
)

echo Building Prism Black RU v4.10.0 (Windows)...
cargo tauri build --bundles nsis
if errorlevel 1 (
  echo Build failed. Check Visual Studio C++ Build Tools and Rust toolchain.
  pause
  exit /b 1
)

for %%f in ("%CARGO_TARGET_DIR%\release\bundle\nsis\*.exe") do (
  echo Installing Prism Black RU...
  "%%f" /S
)
if exist "%LOCALAPPDATA%\Prism Black RU\Prism Black RU.exe" (
  start "" "%LOCALAPPDATA%\Prism Black RU\Prism Black RU.exe"
) else (
  explorer "%CARGO_TARGET_DIR%\release\bundle\nsis"
)
echo Done!
pause
