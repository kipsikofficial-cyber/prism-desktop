@echo off
setlocal enabledelayedexpansion
chcp 65001 >nul
cd /d "%~dp0\.."

set "SKIP_CHECKSUM=0"
for %%A in (%*) do (
  if /I "%%A"=="--skip-checksum" set "SKIP_CHECKSUM=1"
)

set "DATA_DIR=%LOCALAPPDATA%\PrismBlackRU"
set "CARGO_TARGET_DIR=%DATA_DIR%\cargo-target"
if not exist "%DATA_DIR%" mkdir "%DATA_DIR%"

for /f "usebackq delims=" %%V in (`powershell -NoProfile -Command "$d=Get-Content 'src-tauri/tauri.conf.json' -Raw | ConvertFrom-Json; if($d.identifier -ne 'local.prismblack.studio'){exit 1}; Write-Output $d.version"`) do set "NEW_VER=%%V"
if not defined NEW_VER (
  echo Error: invalid src-tauri/tauri.conf.json or mismatched app identifier.
  pause
  exit /b 1
)

echo Prism Black — Install / Update v%NEW_VER% (Windows)
echo All chats, accounts, credentials, memory, projects, settings, and artifacts will be preserved.
echo.

if "%SKIP_CHECKSUM%"=="0" (
  if not exist "CHECKSUMS.sha256" (
    echo Error: CHECKSUMS.sha256 is missing. Pass --skip-checksum only if you intentionally edited files.
    pause
    exit /b 1
  )
  echo Verifying SHA-256 checksums...
  powershell -NoProfile -Command "$ErrorActionPreference='Stop'; $lines=Get-Content 'CHECKSUMS.sha256'; foreach($l in $lines){ if(-not $l.Trim()){continue}; if($l -match '^([0-9a-fA-F]{64})\s+\*?(.+)$'){ $exp=$Matches[1].ToLower(); $rel=$Matches[2].Trim(); if(-not (Test-Path $rel)){ Write-Error \"Missing: $rel\"; exit 1 }; $act=(Get-FileHash -Algorithm SHA256 -Path $rel).Hash.ToLower(); if($act -ne $exp){ Write-Error \"SHA-256 mismatch: $rel\"; exit 1 } } }; Write-Output 'Integrity OK (SHA-256 verified).'"
  if errorlevel 1 (
    echo Error: SHA-256 checksum verification FAILED. Aborting update.
    pause
    exit /b 1
  )
)

where cargo >nul 2>nul
if errorlevel 1 (
  echo Rust not found. Please install from https://rustup.rs and re-run this script.
  pause
  exit /b 1
)
cargo tauri --version >nul 2>nul
if errorlevel 1 (
  echo Installing tauri-cli v2...
  cargo install tauri-cli --version "^2" --locked
  if errorlevel 1 (
    echo Error: failed to install tauri-cli.
    pause
    exit /b 1
  )
)

echo Cleaning stale app crate and previous NSIS installers...
cargo clean --manifest-path "src-tauri\Cargo.toml" -p prism-black-ru >nul 2>nul
if exist "%CARGO_TARGET_DIR%\release\bundle\nsis" del /f /q "%CARGO_TARGET_DIR%\release\bundle\nsis\*.exe" >nul 2>nul

echo Building Prism Black v%NEW_VER% (--locked)...
cargo tauri build --bundles nsis -- --locked
if errorlevel 1 (
  echo Error: build failed. Existing installation was not modified.
  pause
  exit /b 1
)

set "INSTALLER="
for %%f in ("%CARGO_TARGET_DIR%\release\bundle\nsis\*%NEW_VER%*setup.exe") do set "INSTALLER=%%~ff"
if not defined INSTALLER (
  for %%f in ("%CARGO_TARGET_DIR%\release\bundle\nsis\*-setup.exe") do set "INSTALLER=%%~ff"
)
if not defined INSTALLER (
  echo Error: built NSIS installer not found in %CARGO_TARGET_DIR%\release\bundle\nsis.
  pause
  exit /b 1
)

echo Closing running Prism Black RU...
taskkill /IM "Prism Black RU.exe" /F >nul 2>nul
timeout /t 2 /nobreak >nul

echo Installing %INSTALLER%...
"%INSTALLER%" /S
if errorlevel 1 (
  echo Error: installer returned failure code %ERRORLEVEL%.
  pause
  exit /b 1
)

echo.
echo Done! Updated to v%NEW_VER%. Launching Prism Black...
if exist "%LOCALAPPDATA%\Prism Black RU\Prism Black RU.exe" (
  start "" "%LOCALAPPDATA%\Prism Black RU\Prism Black RU.exe"
)
endlocal
