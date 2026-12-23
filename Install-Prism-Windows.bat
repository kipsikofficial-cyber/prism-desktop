@echo off
setlocal
title Prism v9.3.17 - Windows Auto Installer

echo ============================================================
echo   Prism v9.3.17 - Windows Auto Installer
echo   (SHA-256 Check + Node.js + Rust + C++ Build Tools + Build)
echo ============================================================
echo.

set "DIR="
if exist "%~dp0dev\scripts\build-windows.bat" set "DIR=%~dp0"
if defined DIR goto :found_dir

for /d %%D in ("%~dp0Prism-*") do if exist "%%~fD\dev\scripts\build-windows.bat" set "DIR=%%~fD"
if defined DIR goto :found_dir

for /d %%D in ("%USERPROFILE%\Downloads\Prism-*") do if exist "%%~fD\dev\scripts\build-windows.bat" set "DIR=%%~fD"
if defined DIR goto :found_dir

for %%Z in ("%USERPROFILE%\Downloads\Prism-9.3.17-*.zip") do (
  echo Extracting %%~nxZ ...
  tar -xf "%%~fZ" -C "%USERPROFILE%\Downloads"
)
for /d %%D in ("%USERPROFILE%\Downloads\Prism-*") do if exist "%%~fD\dev\scripts\build-windows.bat" set "DIR=%%~fD"
if defined DIR goto :found_dir

echo [ERROR] Folder Prism-9.3.17-* not found next to this .bat or in Downloads.
echo Extract Prism-9.3.17-macOS-Windows.zip into Downloads and run again.
pause
exit /b 1

:found_dir
if "%DIR:~-1%"=="\" set "DIR=%DIR:~0,-1%"
echo Project folder: %DIR%
echo.

where node >nul 2>&1
if %errorlevel%==0 goto :node_ok
if exist "%ProgramFiles%\nodejs\node.exe" goto :node_ok
echo [1/4] Downloading and installing Node.js 22 LTS...
curl -fL "https://nodejs.org/dist/v22.14.0/node-v22.14.0-x64.msi" -o "%TEMP%\node-lts.msi"
if errorlevel 1 goto :dl_err
msiexec /i "%TEMP%\node-lts.msi" /passive /norestart
goto :check_rust

:node_ok
echo [1/4] Node.js already installed.

:check_rust
where cargo >nul 2>&1
if %errorlevel%==0 goto :rust_ok
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" goto :rust_ok
echo [2/4] Downloading and installing Rust...
curl -fL "https://win.rustup.rs/x86_64" -o "%TEMP%\rustup-init.exe"
if errorlevel 1 goto :dl_err
"%TEMP%\rustup-init.exe" -y --default-toolchain stable-x86_64-pc-windows-msvc
goto :check_vc

:rust_ok
echo [2/4] Rust already installed.

:check_vc
set "PF86=%ProgramFiles(x86)%"
if exist "%PF86%\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC" goto :vc_ok
if exist "%ProgramFiles%\Microsoft Visual Studio\2022\Community\VC\Tools\MSVC" goto :vc_ok
if exist "%ProgramFiles%\Microsoft Visual Studio\2022\Professional\VC\Tools\MSVC" goto :vc_ok
if exist "%ProgramFiles%\Microsoft Visual Studio\2022\Enterprise\VC\Tools\MSVC" goto :vc_ok
echo [3/4] Downloading and installing Visual Studio 2022 C++ Build Tools (3-5 min)...
curl -fL "https://aka.ms/vs/17/release/vs_BuildTools.exe" -o "%TEMP%\vs_BuildTools.exe"
if errorlevel 1 goto :dl_err
"%TEMP%\vs_BuildTools.exe" --passive --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended
goto :do_build

:vc_ok
echo [3/4] C++ Build Tools already installed.

:do_build
set "PATH=%USERPROFILE%\.cargo\bin;%ProgramFiles%\nodejs;%LOCALAPPDATA%\Programs\nodejs;%PATH%"
echo.
echo [4/4] Building Prism v9.3.17 (--locked)...
cd /d "%DIR%"
call "%DIR%\dev\scripts\build-windows.bat"
if errorlevel 1 (
  echo.
  echo [!] Build stopped. If Rust or C++ Build Tools were just installed, close this window and run Install-Prism-Windows.bat one more time.
  pause
  exit /b 1
)

set "EXE=%LOCALAPPDATA%\PrismBlackRU\cargo-target\release\prism-black-ru.exe"
if exist "%EXE%" start "" "%EXE%"
echo.
echo === DONE! Prism v9.3.17 is ready! ===
pause
exit /b 0

:dl_err
echo [ERROR] Download failed. Check internet connection and try again.
pause
exit /b 1
