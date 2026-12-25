#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
out="${1:-$PWD}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --release --manifest-path src-tauri/Cargo.toml
app="$out/REA Studio.app"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
new="$stage/REA Studio.app"
mkdir -p "$new/Contents/MacOS" "$new/Contents/Resources"
cp "$CARGO_TARGET_DIR/release/rea-studio-app" "$new/Contents/MacOS/REA Studio"
cp src-tauri/icons/icon.icns "$new/Contents/Resources/icon.icns"
cp ../../LICENSE "$new/Contents/Resources/LICENSE"
cat > "$new/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>id</string>
  <key>CFBundleDisplayName</key><string>REA Studio</string>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Aplikasi</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>com.apple.application-bundle</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Paket aplikasi</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>CFBundleTypeExtensions</key>
      <array><string>apk</string><string>apks</string><string>xapk</string><string>ipa</string><string>asar</string><string>exe</string></array>
    </dict>
  </array>
  <key>CFBundleExecutable</key><string>REA Studio</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundleIdentifier</key><string>dev.rea.studio</string>
  <key>CFBundleName</key><string>REA Studio</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>2.0.0</string>
  <key>CFBundleVersion</key><string>2.0.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint -s "$new/Contents/Info.plist"
codesign --force --sign - "$new"
codesign --verify --strict "$new"
if [ -e "$app" ]; then
  echo "Sudah ada: $app. Pindahkan dulu, lalu jalankan lagi." >&2
  exit 1
fi
mv "$new" "$app"
echo "$app"
