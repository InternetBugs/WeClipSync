#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=12.0
cargo build --locked --release -p weclipsync
contents=dist/WeClipSync.app/Contents
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 target/release/weclipsync "$contents/MacOS/WeClipSync"
install -m 644 desktop/assets/WeClipSync.icns "$contents/Resources/WeClipSync.icns"
cat > "$contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>WeClipSync</string>
    <key>CFBundleExecutable</key><string>WeClipSync</string>
    <key>CFBundleIconFile</key><string>WeClipSync.icns</string>
    <key>CFBundleIdentifier</key><string>app.weclipsync.desktop</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"
codesign --force --sign - dist/WeClipSync.app
codesign --verify --strict dist/WeClipSync.app
