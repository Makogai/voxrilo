#!/bin/sh
# Builds dist/Voxrilo.app and dist/Voxrilo-<version>-macos-arm64.zip.
# CODESIGN_IDENTITY names a certificate; without it the signature is ad hoc.
set -eu
cd "$(dirname "$0")/.."
sh scripts/fetch-whisper.sh
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
arch=$(uname -m)
app=dist/Voxrilo.app
export MACOSX_DEPLOYMENT_TARGET=13.0
# No folder names of this computer in the program.
here=$(pwd -P)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
export RUSTFLAGS="--remap-path-prefix=$here=voxrilo --remap-path-prefix=$cargo_home=cargo"
export CFLAGS="-ffile-prefix-map=$here=voxrilo"
export CXXFLAGS="$CFLAGS" OBJCFLAGS="$CFLAGS"

cargo build --release --locked -p voxrilo
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/voxrilo "$app/Contents/MacOS/voxrilo"
strip -x "$app/Contents/MacOS/voxrilo"

cargo run --release --locked -p voxrilo-mac --example icon -- target/Voxrilo.iconset
iconutil --convert icns --output "$app/Contents/Resources/Voxrilo.icns" target/Voxrilo.iconset
[ ! -f LICENSE ] || cp LICENSE "$app/Contents/Resources/LICENSE"
cp third_party/whisper.cpp/LICENSE "$app/Contents/Resources/LICENSE-whisper.cpp"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>app.voxrilo</string>
  <key>CFBundleName</key><string>Voxrilo</string>
  <key>CFBundleDisplayName</key><string>Voxrilo</string>
  <key>CFBundleExecutable</key><string>voxrilo</string>
  <key>CFBundleIconFile</key><string>Voxrilo</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Voxrilo listens only while you dictate. Nothing you say leaves this computer.</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

codesign --force --sign "${CODESIGN_IDENTITY:--}" --identifier app.voxrilo "$app"
codesign --verify --strict "$app"
zip="dist/Voxrilo-$version-macos-$arch.zip"
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"
du -k "$zip" "$app"
