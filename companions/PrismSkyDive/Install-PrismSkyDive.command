#!/bin/bash
set -e
cd "$(dirname "$0")"
APP="/Applications/PrismSkyDive.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
swiftc -O main.swift -o "$APP/Contents/MacOS/PrismSkyDive" \
  -framework AppKit -framework Speech -framework AVFoundation -framework QuartzCore

if [ -f "skydive-icon.png" ] && command -v iconutil >/dev/null 2>&1; then
  ICONSET="/tmp/skydive.iconset"
  rm -rf "$ICONSET" && mkdir -p "$ICONSET"
  for sz in 16 32 64 128 256 512; do
    sips -z $sz $sz skydive-icon.png --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z $sz2 $sz2 skydive-icon.png --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/icon.icns"
  rm -rf "$ICONSET"
elif [ -f "../../src-tauri/icons/icon.icns" ]; then
  cp "../../src-tauri/icons/icon.icns" "$APP/Contents/Resources/icon.icns"
fi

cat > "$APP/Contents/Info.plist" << 'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>PrismSkyDive</string>
  <key>CFBundleIdentifier</key><string>local.prismblack.skydive</string>
  <key>CFBundleName</key><string>Prism SkyDive</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSMicrophoneUsageDescription</key><string>Prism SkyDive использует микрофон для голосового управления компьютером.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>Prism SkyDive распознаёт твою речь локально на Mac.</string>
  <key>NSAppleEventsUsageDescription</key><string>Prism SkyDive управляет окнами и приложениями по твоей команде.</string>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$APP"
echo "PrismSkyDive.app (с новой иконкой-курсором) установлен!"
