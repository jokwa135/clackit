#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-1.1.1}"
BINARY_PATH="${2:-target/release/clackit}"
OUT_DIR="${3:-dist}"
ARCH="${4:-amd64}"

STAGE_DIR="$(mktemp -d)"
PKG_ROOT="${STAGE_DIR}/clackit_${VERSION}_${ARCH}"

mkdir -p "${OUT_DIR}"
mkdir -p "${PKG_ROOT}/DEBIAN"
mkdir -p "${PKG_ROOT}/usr/bin"
mkdir -p "${PKG_ROOT}/usr/share/applications"
mkdir -p "${PKG_ROOT}/usr/share/icons/hicolor/512x512/apps"
mkdir -p "${PKG_ROOT}/usr/share/licenses/clackit"

install -m 755 "${BINARY_PATH}" "${PKG_ROOT}/usr/bin/clackit"
install -m 644 "crates/clackit/assets/clackit-512.png" "${PKG_ROOT}/usr/share/icons/hicolor/512x512/apps/clackit.png"
install -m 644 "LICENSE" "${PKG_ROOT}/usr/share/licenses/clackit/LICENSE"
install -m 644 "THIRD_PARTY_NOTICES.md" "${PKG_ROOT}/usr/share/licenses/clackit/THIRD_PARTY_NOTICES.md"

cat > "${PKG_ROOT}/usr/share/applications/clackit.desktop" <<EOF
[Desktop Entry]
Name=CLACKit
Comment=Mechanical keyboard acoustic synthesizer
Exec=/usr/bin/clackit
Icon=clackit
Terminal=false
Type=Application
Categories=AudioVideo;Audio;Utility;
StartupWMClass=CLACKit
EOF

cat > "${PKG_ROOT}/DEBIAN/control" <<EOF
Package: clackit
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: ${ARCH}
Depends: libasound2 | libasound2t64
Recommends: zenity | kdialog
Maintainer: Joshua Santillan <jokwa135@users.noreply.github.com>
Homepage: https://github.com/jokwa135/clackit
Description: Standalone mechanical keyboard acoustic synthesizer
 Lightweight Rust mechanical keyboard sound synthesizer with 22 embedded
 remastered switch packs, 32-voice spatial audio mixer, and animated UI.
EOF

DEB_OUT="${OUT_DIR}/CLACKit-${VERSION}-linux-x64.deb"
dpkg-deb --build --root-owner-group "${PKG_ROOT}" "${DEB_OUT}"

TAR_STAGE="${STAGE_DIR}/CLACKit-${VERSION}-linux-x64"
mkdir -p "${TAR_STAGE}"
install -m 755 "${BINARY_PATH}" "${TAR_STAGE}/clackit"
install -m 644 "LICENSE" "${TAR_STAGE}/LICENSE"
install -m 644 "THIRD_PARTY_NOTICES.md" "${TAR_STAGE}/THIRD_PARTY_NOTICES.md"
install -m 644 "README.md" "${TAR_STAGE}/README.md"
tar -C "${STAGE_DIR}" -czf "${OUT_DIR}/CLACKit-${VERSION}-linux-x64.tar.gz" "CLACKit-${VERSION}-linux-x64"

rm -rf "${STAGE_DIR}"
echo "Built ${DEB_OUT} and ${OUT_DIR}/CLACKit-${VERSION}-linux-x64.tar.gz"
