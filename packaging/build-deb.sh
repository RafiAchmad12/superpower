#!/usr/bin/env bash
set -euo pipefail

export PATH="${CARGO_HOME:-${HOME}/.cargo}/bin:${PATH}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(grep '^version' "${ROOT_DIR}/src/Cargo.toml" | head -n1 | cut -d'"' -f2)"
ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
PKG_NAME="superpower-mcp_${VERSION}_${ARCH}"
STAGING="${ROOT_DIR}/dist/${PKG_NAME}"

echo "==> Building release binary for ${PKG_NAME}..."
cargo build --manifest-path "${ROOT_DIR}/src/Cargo.toml" --release

rm -rf "${STAGING}"
mkdir -p "${STAGING}/DEBIAN" "${STAGING}/usr/bin" "${STAGING}/usr/share/doc/superpower-mcp"

install -m755 "${ROOT_DIR}/src/target/release/superpower-mcp" "${STAGING}/usr/bin/superpower-mcp"
install -m644 "${ROOT_DIR}/README.md" "${STAGING}/usr/share/doc/superpower-mcp/README.md"

cat > "${STAGING}/DEBIAN/control" <<EOF
Package: superpower-mcp
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: Superpower Contributors <superpower-mcp@users.noreply.github.com>
Recommends: xdg-desktop-portal-gnome | xdg-desktop-portal-kde | xdg-desktop-portal-gtk, pipewire, gstreamer1.0-pipewire, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, tesseract-ocr, wl-clipboard
Description: Cross-distro Wayland desktop automation MCP server
 Provides AI agents with reliable, token-efficient Ubuntu/Wayland desktop
 automation via 1-time XDG RemoteDesktop persistence, libei, AT-SPI2 semantic
 UI inspection, and local OCR fallback.
EOF

dpkg-deb --build --root-owner-group "${STAGING}" "${ROOT_DIR}/dist/${PKG_NAME}.deb"
echo "==> Built ${ROOT_DIR}/dist/${PKG_NAME}.deb"
