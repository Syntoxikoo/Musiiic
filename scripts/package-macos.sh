#!/bin/sh
# Wraps the MUSIIIC binary in MUSIIIC.app, then in MUSIIIC.dmg (drag to Applications).
# musiiic-cli, next to <binary>, goes in the app too: Contents/MacOS/musiiic-cli.
# Ad-hoc signed only: without an Apple Developer ID, Gatekeeper asks once.
#
#   scripts/package-macos.sh <binary> <version> <out dir>
#   scripts/package-macos.sh app/target/release/MUSIIIC 0.1.0 dist
set -eu

[ $# -eq 3 ] || { echo "usage: $0 <binary> <version> <out dir>" >&2; exit 2; }
bin=$1 version=$2 out=$3
cli=$(dirname "$bin")/musiiic-cli
[ -f "$cli" ] || { echo "$cli missing: cargo build --release builds it" >&2; exit 1; }
assets=$(cd "$(dirname "$0")/../app/gui/assets" && pwd)

mkdir -p "$out"
app=$out/MUSIIIC.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/MUSIIIC"
cp "$cli" "$app/Contents/MacOS/musiiic-cli"
chmod +x "$app/Contents/MacOS/MUSIIIC" "$app/Contents/MacOS/musiiic-cli"
cp "$assets/icon.icns" "$app/Contents/Resources/MUSIIIC.icns"
sed "s/@VERSION@/$version/g" "$assets/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"

# Apple Silicon only runs signed code; ad-hoc also seals Info.plist and the icon.
# The extra tool first: the app's signature covers it, it doesn't sign it.
codesign --force --sign - "$app/Contents/MacOS/musiiic-cli"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
cp -R "$app" "$staging/"
ln -s /Applications "$staging/Applications"
hdiutil create -quiet -volname MUSIIIC -srcfolder "$staging" -fs HFS+ -format UDZO \
    -ov "$out/MUSIIIC.dmg"
echo "$app"
echo "$out/MUSIIIC.dmg"
