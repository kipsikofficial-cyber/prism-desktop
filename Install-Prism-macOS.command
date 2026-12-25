#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"

WITH_LAUNCHER_RUN=0
for arg in "$@"; do
  if [ "$arg" = "--with-launcher-run" ]; then WITH_LAUNCHER_RUN=1; fi
done

echo "=================================================="
echo "  Prism v9.3.17 — Безопасная установка на macOS"
echo "=================================================="

export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.cargo/bin:$PATH"

if [ ! -f CHECKSUMS.sha256 ]; then
  echo "[ERROR] Отсутствует файл CHECKSUMS.sha256 — установка остановлена." >&2
  exit 1
fi

echo "[1/3] Строгая проверка целостности (SHA-256)..."
if command -v shasum >/dev/null 2>&1; then
  shasum -a 256 -c CHECKSUMS.sha256 >/dev/null
elif command -v sha256sum >/dev/null 2>&1; then
  sha256sum -c CHECKSUMS.sha256 >/dev/null
else
  echo "[ERROR] Не найдена утилита shasum/sha256sum для проверки целостности." >&2
  exit 1
fi
echo "      Целостность пакета подтверждена."

if ! command -v cargo >/dev/null 2>&1; then
  echo "[ERROR] Rust/Cargo не найден. Установите Rust (https://rustup.rs) и повторите установку." >&2
  exit 1
fi

echo "[2/3] Сборка нативного приложения Prism (--locked)..."
(cd src-tauri && cargo build --release --locked)

APP="/Applications/Prism.app"
STAGE="$(mktemp -d "/tmp/prism_stage.XXXXXX")"
BACKUP=""

rollback() {
  echo "[!] Ошибка установки — выполняю откат к предыдущей версии..." >&2
  rm -rf "$STAGE"
  if [ -n "$BACKUP" ] && [ -d "$BACKUP" ]; then
    rm -rf "$APP"
    mv "$BACKUP" "$APP"
    echo "[!] Предыдущая версия $APP восстановлена." >&2
  fi
}
trap rollback ERR

NEW_APP="$STAGE/Prism.app"
mkdir -p "$NEW_APP/Contents/MacOS" "$NEW_APP/Contents/Resources"
cp src-tauri/target/release/prism-black-ru "$NEW_APP/Contents/MacOS/prism-black-ru"
cp src-tauri/Info.plist "$NEW_APP/Contents/Info.plist"
cp src-tauri/icons/icon.icns "$NEW_APP/Contents/Resources/icon.icns"

/usr/libexec/PlistBuddy -c "Add :CFBundleExecutable string prism-black-ru" "$NEW_APP/Contents/Info.plist" 2>/dev/null || true
/usr/libexec/PlistBuddy -c "Add :CFBundleIdentifier string local.prismblack.studio" "$NEW_APP/Contents/Info.plist" 2>/dev/null || true
/usr/libexec/PlistBuddy -c "Add :CFBundleName string Prism" "$NEW_APP/Contents/Info.plist" 2>/dev/null || true
/usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string icon" "$NEW_APP/Contents/Info.plist" 2>/dev/null || true
/usr/libexec/PlistBuddy -c "Add :CFBundlePackageType string APPL" "$NEW_APP/Contents/Info.plist" 2>/dev/null || true

plutil -lint "$NEW_APP/Contents/Info.plist"
codesign --force --deep --sign - "$NEW_APP"
codesign --verify --deep --strict "$NEW_APP"

echo "[3/3] Безопасная замена приложения с резервной копией..."
killall prism-black-ru 2>/dev/null || true
if [ -d "$APP" ]; then
  BACKUP="$(mktemp -d "/tmp/Prism.app.rollback.XXXXXX")/Prism.app"
  mv "$APP" "$BACKUP"
fi
mv "$NEW_APP" "$APP"
rm -rf "$STAGE"
trap - ERR
[ -n "$BACKUP" ] && rm -rf "$(dirname "$BACKUP")"

if [ "$WITH_LAUNCHER_RUN" = "1" ] && [ -f "companions/PrismLauncherRun/Install-PrismLauncherRun.command" ]; then
  echo "Установка фонового агента PrismLauncherRun (явно запрошено --with-launcher-run)..."
  bash "companions/PrismLauncherRun/Install-PrismLauncherRun.command"
else
  echo "Фоновый PrismLauncherRun и сетевой мост отключены по умолчанию (политика безопасности)."
fi

if [ -f "companions/PrismSkyDive/Install-PrismSkyDive.command" ]; then
  echo "Установка PrismSkyDive.app..."
  bash "companions/PrismSkyDive/Install-PrismSkyDive.command"
fi

echo "Готово! Запускаю Prism..."
open -a "$APP"
