#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-1.0.1}"
BINARY_PATH="${2:-target/release/hyperclack}"
OUT_DIR="${3:-dist}"
ARCH="${4:-amd64}"

STAGE_DIR="$(mktemp -d)"
PKG_ROOT="${STAGE_DIR}/hyperclack_${VERSION}_${ARCH}"

mkdir -p "${OUT_DIR}"
mkdir -p "${PKG_ROOT}/DEBIAN"
mkdir -p "${PKG_ROOT}/usr/bin"
mkdir -p "${PKG_ROOT}/usr/share/applications"
mkdir -p "${PKG_ROOT}/usr/share/icons/hicolor/512x512/apps"
mkdir -p "${PKG_ROOT}/usr/share/licenses/hyperclack"

install -m 755 "${BINARY_PATH}" "${PKG_ROOT}/usr/bin/hyperclack"
install -m 644 "crates/hyperclack/assets/hyperclack-512.png" "${PKG_ROOT}/usr/share/icons/hicolor/512x512/apps/hyperclack.png"
install -m 644 "LICENSE" "${PKG_ROOT}/usr/share/licenses/hyperclack/LICENSE"

cat > "${PKG_ROOT}/usr/share/applications/hyperclack.desktop" <<EOF
[Desktop Entry]
Name=HyperClack
Comment=Mechanical keyboard acoustic synthesizer
Exec=/usr/bin/hyperclack
Icon=hyperclack
Terminal=false
Type=Application
Categories=AudioVideo;Audio;Utility;
StartupWMClass=HyperClack
EOF

cat > "${PKG_ROOT}/DEBIAN/control" <<EOF
Package: hyperclack
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: ${ARCH}
Depends: libasound2 | libasound2t64
Maintainer: Joshua Santillan <jokwa135@users.noreply.github.com>
Homepage: https://github.com/jokwa135/hyperclack
Description: Standalone mechanical keyboard acoustic synthesizer
 Lightweight Rust mechanical keyboard sound synthesizer with 22 embedded
 remastered switch packs, 32-voice spatial audio mixer, and animated UI.
EOF

DEB_OUT="${OUT_DIR}/HyperClack-${VERSION}-linux-x64.deb"
dpkg-deb --build --root-owner-group "${PKG_ROOT}" "${DEB_OUT}"

TAR_STAGE="${STAGE_DIR}/HyperClack-${VERSION}-linux-x64"
mkdir -p "${TAR_STAGE}"
install -m 755 "${BINARY_PATH}" "${TAR_STAGE}/hyperclack"
install -m 644 "LICENSE" "${TAR_STAGE}/LICENSE"
install -m 644 "README.md" "${TAR_STAGE}/README.md"
tar -C "${STAGE_DIR}" -czf "${OUT_DIR}/HyperClack-${VERSION}-linux-x64.tar.gz" "HyperClack-${VERSION}-linux-x64"

rm -rf "${STAGE_DIR}"
echo "Built ${DEB_OUT} and ${OUT_DIR}/HyperClack-${VERSION}-linux-x64.tar.gz"
