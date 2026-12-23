#!/usr/bin/env bash
# Packages the macOS build as Terminal.app and zips it for a release.
#
#   scripts/package_macos.sh          package only
#   scripts/package_macos.sh --upload package and attach it to the v<version> release
#
# The macOS package is built on a Mac, because GitHub's macOS runners are
# often unavailable. Only Apple Silicon is packaged.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app="dist/Terminal.app"
zip="dist/Terminal-${version}-macos-arm64.zip"

cargo build --release
rm -rf "$app" dist/AppIcon.iconset "$zip"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist/AppIcon.iconset
cp target/release/terminal "$app/Contents/MacOS/Terminal"

# The .icns system tools want, from the one icon master.
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/icon.png \
        --out "dist/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" assets/icon.png \
        --out "dist/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns dist/AppIcon.iconset -o "$app/Contents/Resources/AppIcon.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Terminal</string>
    <key>CFBundleDisplayName</key><string>Terminal</string>
    <key>CFBundleIdentifier</key><string>io.github.xing-shuyin.terminal</string>
    <key>CFBundleExecutable</key><string>Terminal</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${version}</string>
    <key>CFBundleVersion</key><string>${version}</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# Ad-hoc signature: enough for the app to launch locally. Without an Apple
# Developer ID it cannot be notarized, so a downloaded copy still needs
# right-click > Open (or removing the quarantine attribute) the first time.
codesign --force --deep --sign - "$app"
# Extended attributes and resource forks turn into AppleDouble "._" files in
# the zip, which break the signature when it is unpacked by anything but
# Archive Utility.
ditto -c -k --keepParent --norsrc --noextattr "$app" "$zip"
echo "$zip"

if [ "${1:-}" = "--upload" ]; then
    gh release upload "v${version}" "$zip" --clobber
fi
