#!/usr/bin/env bash
set -euo pipefail

export PATH="${CARGO_HOME:-${HOME}/.cargo}/bin:${PATH}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_DIR="${INSTALL_DIR:-${HOME}/.local/bin}"
BIN_TARGET="${INSTALL_DIR}/superpower-mcp"

echo "==> Installing Ubuntu/Kubuntu Wayland runtime dependencies..."
if command -v apt-get >/dev/null 2>&1; then
  PORTAL_PKG="xdg-desktop-portal-gnome"
  if echo "${XDG_CURRENT_DESKTOP:-}" | grep -qi "kde"; then
    PORTAL_PKG="xdg-desktop-portal-kde"
  fi
  sudo apt-get update
  sudo apt-get install -y \
    "${PORTAL_PKG}" \
    pipewire \
    gstreamer1.0-pipewire \
    gstreamer1.0-plugins-base \
    gstreamer1.0-plugins-good \
    gstreamer1.0-plugins-bad \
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
