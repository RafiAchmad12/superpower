#!/usr/bin/env bash
set -euo pipefail

export PATH="${HOME}/.cargo/bin:${PATH}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_DIR="${HOME}/.local/bin"
BIN_TARGET="${INSTALL_DIR}/superpower-mcp"

echo "==> Installing Ubuntu Wayland runtime dependencies (optional components skipped if non-apt)..."
if command -v apt-get >/dev/null 2>&1; then
  sudo apt-get update
  sudo apt-get install -y \
    xdg-desktop-portal-gnome \
    pipewire \
    gstreamer1.0-pipewire \
    gstreamer1.0-plugins-base \
    gstreamer1.0-plugins-good \
    tesseract-ocr \
    wl-clipboard
fi

echo "==> Building release binary..."
cargo build --manifest-path "${ROOT_DIR}/src/Cargo.toml" --release

echo "==> Installing to ${BIN_TARGET}..."
install -Dm755 "${ROOT_DIR}/src/target/release/superpower-mcp" "${BIN_TARGET}"

echo "==> Running 1-time setup..."
"${BIN_TARGET}" setup --all-clients

echo "==> Diagnostics:"
"${BIN_TARGET}" doctor
