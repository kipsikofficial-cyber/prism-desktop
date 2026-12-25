#!/bin/bash
set -e
cd "$(dirname "$0")"

echo "=================================================="
echo "  PrismLauncherRun — Установка фонового агента"
echo "  (macOS Menu Bar · ~12 MB RAM · 0% idle CPU)"
echo "=================================================="

killall PrismLauncherRun 2>/dev/null || true

APP="/Applications/PrismLauncherRun.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

echo "[1/3] Компиляция нативного ARM64 бинарника..."
swiftc -O -framework Cocoa -framework Foundation main.swift -o "$APP/Contents/MacOS/PrismLauncherRun"

echo "[2/3] Сборка PrismLauncherRun.app с иконкой Prism..."
cp Info.plist "$APP/Contents/Info.plist"
cp AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp tray.png "$APP/Contents/Resources/tray.png"

echo "[3/3] Подпись и запуск в строке меню..."
codesign --force --deep --sign - "$APP"
open -a "$APP"

echo ""
echo "Готово! Иконка PrismLauncherRun появилась в строке меню сверху."
echo "Если выйдешь через трей — он не будет сам перезапускаться."
