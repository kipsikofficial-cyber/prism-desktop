#!/bin/bash
set -euo pipefail
export PATH="$HOME/.prism-black/tools/node/bin:$HOME/.npm-global/bin:$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
if [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
shopt -s nullglob
cd "$(dirname "$0")"

ALLOW_DOWNGRADE=0
SKIP_CHECKSUM=0
for arg in "$@"; do
  case "$arg" in
    --allow-downgrade) ALLOW_DOWNGRADE=1 ;;
    --skip-checksum) SKIP_CHECKSUM=1 ;;
  esac
done

TMP_WORK="$(mktemp -d "${TMPDIR:-/tmp}/prism-update.XXXXXX")"
trap 'rm -rf "$TMP_WORK"' EXIT

APP_DEST="/Applications/Prism Black RU.app"
DATA_DIR="$HOME/Library/Application Support/PrismBlackRU"
export CARGO_TARGET_DIR="$DATA_DIR/cargo-target"
mkdir -p "$DATA_DIR"

NEW_VER="$(python3 -c "import json; d=json.load(open('src-tauri/tauri.conf.json')); assert d.get('identifier')=='local.prismblack.studio'; print(d['version'])" 2>/dev/null || true)"
if [ -z "$NEW_VER" ]; then
  echo "Error: invalid src-tauri/tauri.conf.json or mismatched app identifier."
  read -r -p "Press Enter to close..."
  exit 1
fi

echo "Prism Black — Install / Update v${NEW_VER} (macOS $(uname -m))"
echo "All chats, settings, config, and active accounts will be preserved."
echo ""

# 1. Verify SHA-256 integrity manifest before building
if [ "$SKIP_CHECKSUM" -eq 0 ]; then
  if [ ! -f "CHECKSUMS.sha256" ]; then
    echo "Error: CHECKSUMS.sha256 manifest is missing. Re-download the archive or pass --skip-checksum if you intentionally edited files."
    read -r -p "Press Enter to close..."
    exit 1
  fi
  echo "Verifying SHA-256 integrity of source files..."
  if ! shasum -a 256 -c CHECKSUMS.sha256 >/dev/null; then
    echo "Error: SHA-256 checksum verification FAILED. Aborting update."
    shasum -a 256 -c CHECKSUMS.sha256 | grep -v ': OK$' || true
    read -r -p "Press Enter to close..."
    exit 1
  fi
  echo "Integrity OK (SHA-256 verified; note: local source archive is not cryptographically signed)."
else
  echo "Warning: skipping SHA-256 checksum verification (--skip-checksum)."
fi

# 2. Prevent accidental downgrade unless explicitly requested
if [ "$ALLOW_DOWNGRADE" -eq 0 ] && [ -f "$APP_DEST/Contents/Info.plist" ]; then
  INSTALLED_VER="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP_DEST/Contents/Info.plist" 2>/dev/null || true)"
  if [ -n "$INSTALLED_VER" ]; then
    IS_OLDER="$(python3 - "$INSTALLED_VER" "$NEW_VER" << 'PYEOF'
import sys, re
def parse(v):
    nums = [int(x) for x in re.findall(r'\d+', v)[:3]]
    while len(nums) < 3: nums.append(0)
    return tuple(nums)
print("1" if parse(sys.argv[2]) < parse(sys.argv[1]) else "0")
PYEOF
)"
    if [ "$IS_OLDER" = "1" ]; then
      echo "Error: installed version (${INSTALLED_VER}) is newer than archive version (${NEW_VER}). Pass --allow-downgrade to force rollback."
      read -r -p "Press Enter to close..."
      exit 1
    fi
  fi
fi

# 3. Reuse shared incremental Cargo target cache
if [ ! -d "$CARGO_TARGET_DIR/release" ]; then
  if [ -d "./src-tauri/target/release" ]; then
    mv "./src-tauri/target" "$CARGO_TARGET_DIR" 2>/dev/null || true
  else
    for cand in "$HOME"/Downloads/prism-studio-ru-rust*/src-tauri/target; do
      if [ -d "$cand/release" ]; then
        echo "Reusing previous build cache ($cand)..."
        mv "$cand" "$CARGO_TARGET_DIR" 2>/dev/null || true
        break
      fi
    done
  fi
fi

if ! xcode-select -p >/dev/null 2>&1; then
  echo "Installing Xcode Command Line Tools — confirm the macOS dialog, then run this script again."
  xcode-select --install || true
  exit 1
fi

if ! command -v node >/dev/null 2>&1; then
  echo "Node.js not found — downloading official Node.js LTS archive into ~/.prism-black/tools/node..."
  ARCH_TAG="$(uname -m)"
  [ "$ARCH_TAG" = "arm64" ] && NODE_ARCH="arm64" || NODE_ARCH="x64"
  NODE_VER="$(curl --proto '=https' --tlsv1.2 -fsSL https://nodejs.org/dist/index.tab | awk -F'	' 'NR>1 && $10!="-" && $10!="" {print $1; exit}' 2>/dev/null || true)"
  if [ -n "$NODE_VER" ]; then
    NODE_FILE="node-${NODE_VER}-darwin-${NODE_ARCH}.tar.gz"
    TMP_TGZ="${TMP_WORK}/${NODE_FILE}"
    TMP_SUMS="${TMP_WORK}/SHASUMS256.txt"
    if curl --proto '=https' --tlsv1.2 -fsSL "https://nodejs.org/dist/${NODE_VER}/${NODE_FILE}" -o "$TMP_TGZ" \
      && curl --proto '=https' --tlsv1.2 -fsSL "https://nodejs.org/dist/${NODE_VER}/SHASUMS256.txt" -o "$TMP_SUMS"; then
      EXPECTED_HASH="$(awk -v f="$NODE_FILE" '$2 == f {print $1; exit}' "$TMP_SUMS")"
      ACTUAL_HASH="$(shasum -a 256 "$TMP_TGZ" | awk '{print $1}')"
      if [ -n "$EXPECTED_HASH" ] && [ "$EXPECTED_HASH" = "$ACTUAL_HASH" ]; then
        rm -rf "$HOME/.prism-black/tools/node"
        mkdir -p "$HOME/.prism-black/tools/node"
        tar -xzf "$TMP_TGZ" -C "$HOME/.prism-black/tools/node" --strip-components=1
        export PATH="$HOME/.prism-black/tools/node/bin:$PATH"
        echo "Installed Node.js $NODE_VER (SHA-256 verified)."
      else
        echo "Error: Node.js SHA-256 mismatch — refusing to extract."
        exit 1
      fi
    fi
  fi
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "Rust not found — installing via official rustup..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  [ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"
fi
if ! cargo tauri --version >/dev/null 2>&1; then
  echo "Installing tauri-cli v2..."
  cargo install tauri-cli --version "^2" --locked
fi

echo "Building Prism Black v${NEW_VER}..."
cargo tauri build --bundles app

BUILT_APP="$CARGO_TARGET_DIR/release/bundle/macos/Prism Black RU.app"
if [ ! -f "$BUILT_APP/Contents/Info.plist" ]; then
  echo "Error: built .app bundle is missing or incomplete at $BUILT_APP"
  read -r -p "Press Enter to close..."
  exit 1
fi

ENT_FILE="$(pwd)/src-tauri/Entitlements.plist"
if [ -f "$ENT_FILE" ]; then
  codesign --force --deep --entitlements "$ENT_FILE" --sign - "$BUILT_APP" >/dev/null 2>&1 || true
else
  codesign --force --deep --sign - "$BUILT_APP" >/dev/null 2>&1 || true
fi

echo "Updating $APP_DEST in place (with rollback protection)..."
osascript -e 'tell application "Prism Black RU" to quit' >/dev/null 2>&1 || true
sleep 1
pkill -x "Prism Black RU" >/dev/null 2>&1 || true
sleep 0.5

install_with_rollback() {
  rm -rf "${APP_DEST}.prev"
  if [ -d "$APP_DEST" ]; then
    mv "$APP_DEST" "${APP_DEST}.prev"
  fi
  if ditto "$BUILT_APP" "$APP_DEST" && [ -f "$APP_DEST/Contents/Info.plist" ]; then
    xattr -dr com.apple.quarantine "$APP_DEST" >/dev/null 2>&1 || true
    rm -rf "${APP_DEST}.prev"
    return 0
  else
    rm -rf "$APP_DEST"
    if [ -d "${APP_DEST}.prev" ]; then
      mv "${APP_DEST}.prev" "$APP_DEST"
    fi
    return 1
  fi
}

if [ -w "/Applications" ]; then
  if ! install_with_rollback; then
    echo "Copy failed — restored previous version."
    read -r -p "Press Enter to close..."
    exit 1
  fi
else
  HELPER_SH="${TMP_WORK}/swap-app.sh"
  cat > "$HELPER_SH" << 'SWAPEOF'
#!/bin/bash
set -euo pipefail
BUILT_APP="$1"
APP_DEST="$2"
rm -rf "${APP_DEST}.prev"
if [ -d "$APP_DEST" ]; then mv "$APP_DEST" "${APP_DEST}.prev"; fi
if ditto "$BUILT_APP" "$APP_DEST" && [ -f "$APP_DEST/Contents/Info.plist" ]; then
  xattr -dr com.apple.quarantine "$APP_DEST" >/dev/null 2>&1 || true
  rm -rf "${APP_DEST}.prev"
  exit 0
else
  rm -rf "$APP_DEST"
  [ -d "${APP_DEST}.prev" ] && mv "${APP_DEST}.prev" "$APP_DEST"
  exit 1
fi
SWAPEOF
  chmod 700 "$HELPER_SH"
  if ! osascript - "$HELPER_SH" "$BUILT_APP" "$APP_DEST" << 'APPLESCRIPT'
on run argv
  set h to quoted form of item 1 of argv
  set src to quoted form of item 2 of argv
  set dst to quoted form of item 3 of argv
  do shell script h & " " & src & " " & dst with administrator privileges
end run
APPLESCRIPT
  then
    echo "Privileged update failed — previous version restored."
    read -r -p "Press Enter to close..."
    exit 1
  fi
fi

echo ""
echo "Done! Updated to v${NEW_VER}. Launching Prism Black..."
open -n "$APP_DEST"
