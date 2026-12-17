#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

cd "$ROOT_DIR"

APP_DIR="$ROOT_DIR/dist/Dictor.app"
INSTALL_DIR="/Applications/Dictor.app"
INSTALL_APP=0
PACKAGE_APP=0
BUILD_TARGET="${CARGO_BUILD_TARGET:-}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --install)
      INSTALL_APP=1
      ;;
    --package)
      PACKAGE_APP=1
      ;;
    --target)
      shift
      if [ "$#" -eq 0 ]; then
        echo "Missing value for --target" >&2
        exit 1
      fi
      BUILD_TARGET="$1"
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Usage: $0 [--install] [--package] [--target <triple>]" >&2
      exit 1
      ;;
  esac
  shift
done

echo "==> Building release binary (dictor-fa)..."
if [ -n "$BUILD_TARGET" ]; then
  cargo build --release --locked --target "$BUILD_TARGET"
  BIN_PATH="$ROOT_DIR/target/$BUILD_TARGET/release/dictor-fa"
else
  cargo build --release --locked
  BIN_PATH="$ROOT_DIR/target/release/dictor-fa"
fi

echo "==> Staging Dictor.app..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/dictor"
chmod 755 "$APP_DIR/Contents/MacOS/dictor"
cp "$ROOT_DIR/assets/macos/Info.plist" "$APP_DIR/Contents/Info.plist"
cp "$ROOT_DIR/assets/macos/Dictor.icns" "$APP_DIR/Contents/Resources/Dictor.icns"
mkdir -p "$APP_DIR/Contents/Resources/fa.lproj"
cat > "$APP_DIR/Contents/Resources/fa.lproj/InfoPlist.strings" <<'STRINGS'
"CFBundleDisplayName" = "دیکتور";
"NSMicrophoneUsageDescription" = "دیکتور برای تبدیل گفتار شما به متن، روی همین مک و بدون اینترنت، به میکروفون نیاز دارد.";
STRINGS

# Поддерживаем CFBundleShortVersionString в Info.plist в актуальном состоянии из Cargo.toml
CARGO_PKG_VER="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n 1)"
if [ -n "$CARGO_PKG_VER" ] && [ -x /usr/libexec/PlistBuddy ]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $CARGO_PKG_VER" "$APP_DIR/Contents/Info.plist"
fi

DEFAULT_CERT_NAME="Dictor Local Signing"
if [ -n "${CODESIGN_IDENTITY:-}" ]; then
  SIGN_ID="$CODESIGN_IDENTITY"
elif security find-identity -v -p codesigning 2>/dev/null | grep -Fq "\"$DEFAULT_CERT_NAME\""; then
  SIGN_ID="$DEFAULT_CERT_NAME"
else
  SIGN_ID="-"
fi

if [ "$SIGN_ID" = "-" ]; then
  echo "==> Ad-hoc signing Dictor.app (trusted '$DEFAULT_CERT_NAME' identity not found)..."
else
  echo "==> Signing Dictor.app with identity: $SIGN_ID..."
fi

if [ -n "${DICTOR_CI_KEYCHAIN:-}" ] && [ "$SIGN_ID" != "-" ]; then
  codesign --force --deep --keychain "$DICTOR_CI_KEYCHAIN" --sign "$SIGN_ID" --identifier com.tinyasr.dictor "$APP_DIR"
else
  codesign --force --deep --sign "$SIGN_ID" --identifier com.tinyasr.dictor "$APP_DIR"
fi
codesign --verify --deep --strict "$APP_DIR"
codesign -dvv "$APP_DIR" 2>&1 | grep -E '^(Identifier|Authority|Signature|TeamIdentifier|CDHash)=' || true

echo "==> Checking dynamic library dependencies..."
otool -L "$APP_DIR/Contents/MacOS/dictor"

stop_running_installed_app() {
  local bin_pattern="$INSTALL_DIR/Contents/MacOS/dictor"
  if ! pgrep -f "$bin_pattern" >/dev/null 2>&1; then
    return 0
  fi

  echo "==> Stopping running Dictor.app safely before update..."
  osascript -e 'tell application id "com.tinyasr.dictor" to quit' >/dev/null 2>&1 || true

  local i
  for i in 1 2 3 4 5 6 7 8 9 10; do
    if ! pgrep -f "$bin_pattern" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done

  pkill -TERM -f "$bin_pattern" >/dev/null 2>&1 || true
  for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
    if ! pgrep -f "$bin_pattern" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done

  echo "ERROR: $INSTALL_DIR is still running; refusing unsafe live overwrite." >&2
  return 1
}

if [ "$INSTALL_APP" -eq 1 ]; then
  stop_running_installed_app

  echo "==> Installing atomically to $INSTALL_DIR..."
  INSTALL_PARENT="$(dirname "$INSTALL_DIR")"
  STAGING_DIR="$INSTALL_PARENT/.Dictor.app.staging.$$"
  BACKUP_DIR="$INSTALL_PARENT/.Dictor.app.backup.$$"
  cleanup_install_temps() {
    rm -rf "$STAGING_DIR"
  }
  trap cleanup_install_temps EXIT

  rm -rf "$STAGING_DIR" "$BACKUP_DIR"
  ditto "$APP_DIR" "$STAGING_DIR"
  codesign --verify --deep --strict "$STAGING_DIR"

  OLD_CDHASH=""
  if [ "$SIGN_ID" = "-" ] && [ -d "$INSTALL_DIR" ]; then
    OLD_CDHASH="$(codesign -dvvv "$INSTALL_DIR" 2>&1 | awk -F= '/^CDHash=/{print $2; exit}' || true)"
  fi
  NEW_CDHASH="$(codesign -dvvv "$STAGING_DIR" 2>&1 | awk -F= '/^CDHash=/{print $2; exit}' || true)"

  if [ -d "$INSTALL_DIR" ]; then
    mv "$INSTALL_DIR" "$BACKUP_DIR"
  fi
  if mv "$STAGING_DIR" "$INSTALL_DIR"; then
    rm -rf "$BACKUP_DIR"
  else
    if [ -d "$BACKUP_DIR" ] && [ ! -e "$INSTALL_DIR" ]; then
      mv "$BACKUP_DIR" "$INSTALL_DIR" || true
    fi
    exit 1
  fi

  codesign --verify --deep --strict "$INSTALL_DIR"

  if [ "$SIGN_ID" = "-" ] && [ -n "$OLD_CDHASH" ] && [ "$OLD_CDHASH" != "$NEW_CDHASH" ]; then
    echo "==> Ad-hoc CDHash changed; resetting stale Accessibility TCC entry..."
    tccutil reset Accessibility com.tinyasr.dictor >/dev/null 2>&1 || true
  fi

  echo "==> Done: $INSTALL_DIR"
else
  echo "==> Built: $APP_DIR (run with --install to copy to $INSTALL_DIR)"
fi

if [ "$PACKAGE_APP" -eq 1 ]; then
  ZIP_PATH="$ROOT_DIR/dist/Dictor-macos-arm64.zip"
  DMG_PATH="$ROOT_DIR/dist/Dictor-macos-arm64.dmg"
  DMG_STAGE="$ROOT_DIR/dist/.dmg-stage.$$"
  cleanup_pkg_temps() {
    rm -rf "$DMG_STAGE"
  }
  trap cleanup_pkg_temps EXIT

  echo "==> Packaging $ZIP_PATH..."
  rm -f "$ZIP_PATH" "$DMG_PATH"
  ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_PATH"

  echo "==> Packaging $DMG_PATH..."
  rm -rf "$DMG_STAGE"
  mkdir -p "$DMG_STAGE"
  ditto "$APP_DIR" "$DMG_STAGE/Dictor.app"
  ln -s /Applications "$DMG_STAGE/Applications"
  cp "$ROOT_DIR/assets/macos/README-MACOS.txt" "$DMG_STAGE/Как открыть на Mac.txt"
  for attempt in 1 2 3; do
    if hdiutil create -volname "Dictor" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH"; then
      break
    fi
    if [ "$attempt" -eq 3 ]; then
      echo "ERROR: hdiutil create failed after 3 attempts" >&2
      exit 1
    fi
    sleep 2
  done
  rm -rf "$DMG_STAGE"
  echo "==> Packaged: $ZIP_PATH and $DMG_PATH"
fi
