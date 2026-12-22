#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-1.0.0}"
BINARY_PATH="${2:-target/release/hyperclack}"
OUT_DIR="${3:-dist}"
ARCH_LABEL="${4:-universal}"

APP_NAME="HyperClack"
BUNDLE_ID="com.jokwa135.hyperclack"
STAGE_DIR="$(mktemp -d)"
APP_DIR="${STAGE_DIR}/${APP_NAME}.app"
DMG_PATH="${OUT_DIR}/${APP_NAME}-${VERSION}-macos-${ARCH_LABEL}.dmg"

mkdir -p "${OUT_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS"
mkdir -p "${APP_DIR}/Contents/Resources"

cp "${BINARY_PATH}" "${APP_DIR}/Contents/MacOS/hyperclack"
chmod +x "${APP_DIR}/Contents/MacOS/hyperclack"

# Build multi-resolution macOS .icns icon from 512x512 PNG
ICON_SRC="crates/hyperclack/assets/hyperclack-512.png"
if [[ -f "${ICON_SRC}" ]]; then
  ICONSET="${STAGE_DIR}/HyperClack.iconset"
  mkdir -p "${ICONSET}"
  for sz in 16 32 128 256 512; do
    sips -z "${sz}" "${sz}" "${ICON_SRC}" --out "${ICONSET}/icon_${sz}x${sz}.png" >/dev/null
    dbl=$((sz * 2))
    if [[ "${dbl}" -le 1024 ]]; then
      sips -z "${dbl}" "${dbl}" "${ICON_SRC}" --out "${ICONSET}/icon_${sz}x${sz}@2x.png" >/dev/null
    fi
  done
  iconutil -c icns "${ICONSET}" -o "${APP_DIR}/Contents/Resources/HyperClack.icns"
fi

cat > "${APP_DIR}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>hyperclack</string>
  <key>CFBundleIconFile</key>
  <string>HyperClack</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSHumanReadableCopyright</key>
  <string>MIT License - Joshua Santillan</string>
</dict>
</plist>
EOF

# Ad-hoc sign so macOS Gatekeeper accepts the bundle cleanly after user approval
codesign --force --deep --sign - "${APP_DIR}"

# Build drag-to-Applications DMG installer
DMG_ROOT="${STAGE_DIR}/dmg"
mkdir -p "${DMG_ROOT}"
cp -R "${APP_DIR}" "${DMG_ROOT}/"
ln -s /Applications "${DMG_ROOT}/Applications"

rm -f "${DMG_PATH}"
hdiutil create \
  -volname "${APP_NAME} ${VERSION}" \
  -srcfolder "${DMG_ROOT}" \
  -ov \
  -format UDZO \
  "${DMG_PATH}"

rm -rf "${STAGE_DIR}"
echo "Built ${DMG_PATH}"
