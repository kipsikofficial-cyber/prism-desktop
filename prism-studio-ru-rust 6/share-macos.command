#!/bin/bash
set -euo pipefail
export PATH="$HOME/.prism-black/tools/node/bin:$HOME/.npm-global/bin:$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
if [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
cd "$(dirname "$0")"

DATA_DIR="$HOME/Library/Application Support/PrismBlackRU"
export CARGO_TARGET_DIR="$DATA_DIR/cargo-target"
mkdir -p "$DATA_DIR" ./release

VER="$(python3 -c "import json; print(json.load(open('src-tauri/tauri.conf.json'))['version'])" 2>/dev/null || echo '4.0.0')"
ARCH="$(uname -m)"
DMG_NAME="Prism-Black-v${VER}-macOS-${ARCH}.dmg"
STAGE_DIR="$(mktemp -d /tmp/prism_dmg_stage.XXXXXX)"
trap 'rm -rf "$STAGE_DIR"' EXIT

echo "Building shareable macOS installer: ${DMG_NAME}"
if ! command -v cargo >/dev/null 2>&1; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  [ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"
fi
if ! cargo tauri --version >/dev/null 2>&1; then
  cargo install tauri-cli --version "^2" --locked
fi

cargo tauri build --bundles app
BUILT_APP="$CARGO_TARGET_DIR/release/bundle/macos/Prism Black RU.app"
if [ ! -d "$BUILT_APP" ]; then
  echo "Error: $BUILT_APP was not produced."
  read -r -p "Press Enter to close..."
  exit 1
fi

echo "Applying ad-hoc signature..."
codesign --force --deep --sign - "$BUILT_APP" >/dev/null 2>&1 || true

echo "Staging DMG contents..."
ditto "$BUILT_APP" "$STAGE_DIR/Prism Black RU.app"
ln -s /Applications "$STAGE_DIR/Applications"

cat << 'HELPER' > "$STAGE_DIR/First-Run-Setup.command"
#!/bin/bash
set -euo pipefail
APP="/Applications/Prism Black RU.app"
if [ ! -d "$APP" ]; then
  echo "Please drag 'Prism Black RU.app' into the Applications folder first, then run this file again."
  read -r -p "Press Enter to close..."
  exit 1
fi
echo "Removing macOS download quarantine flag..."
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
if ! command -v node >/dev/null 2>&1 && [ ! -x "$HOME/.prism-black/tools/node/bin/node" ]; then
  echo "Installing official Node.js LTS into ~/.prism-black/tools/node (no password required)..."
  ARCH_TAG="$(uname -m)"
  [ "$ARCH_TAG" = "arm64" ] && NODE_ARCH="arm64" || NODE_ARCH="x64"
  NODE_VER="$(curl -fsSL https://nodejs.org/dist/index.tab | awk -F'	' 'NR>1 && $10!="-" && $10!="" {print $1; exit}' 2>/dev/null || true)"
  if [ -n "$NODE_VER" ]; then
    TMP_TGZ="/tmp/node-${NODE_VER}-darwin-${NODE_ARCH}.tar.gz"
    curl -fsSL "https://nodejs.org/dist/${NODE_VER}/node-${NODE_VER}-darwin-${NODE_ARCH}.tar.gz" -o "$TMP_TGZ"
    mkdir -p "$HOME/.prism-black/tools/node"
    tar -xzf "$TMP_TGZ" -C "$HOME/.prism-black/tools/node" --strip-components=1
    rm -f "$TMP_TGZ"
  fi
fi
echo "Ready! Launching Prism Black..."
open -n "$APP"
HELPER
chmod +x "$STAGE_DIR/First-Run-Setup.command"

OUT_DMG="./release/${DMG_NAME}"
rm -f "$OUT_DMG" "$HOME/Desktop/${DMG_NAME}"
hdiutil create -volname "Prism Black ${VER}" -srcfolder "$STAGE_DIR" -ov -format UDZO "$OUT_DMG"
cp -f "$OUT_DMG" "$HOME/Desktop/${DMG_NAME}" 2>/dev/null || true

echo ""
echo "Shareable DMG ready!"
echo "  Project copy: $(pwd)/release/${DMG_NAME}"
echo "  Desktop copy: $HOME/Desktop/${DMG_NAME}"
echo "Send the .dmg file to friends: drag the app into Applications, then double-click First-Run-Setup.command (checks Node.js and clears Gatekeeper quarantine)."
open -R "$OUT_DMG"
read -r -p "Press Enter to close..."
