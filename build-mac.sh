#!/usr/bin/env bash
# Builds the Persian macOS app and installs it in /Applications. Log: build.log
cd "$(dirname "$0")" || exit 1
exec > >(tee build.log) 2>&1
set -euo pipefail

if ! xcode-select -p >/dev/null 2>&1; then
  xcode-select --install || true
  echo "Apple's Command Line Tools are being installed. When that finishes, run this command again."
  exit 1
fi

export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v rustup >/dev/null 2>&1; then
  echo "==> Installing Rust..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
fi
rustup toolchain install stable --profile minimal
export RUSTUP_TOOLCHAIN=stable

bash scripts/build-macos-app.sh --install
open /Applications/Dictor.app
echo "Done. Dictor is running; look for its icon in the menu bar."
