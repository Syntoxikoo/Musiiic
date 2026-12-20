#!/bin/sh
# Rebuilds the app icons from icon-source.png (needs ImageMagick 7: `brew install imagemagick`).
#   icon.png  512 px, macOS layout (rounded square inside a margin): the Dock icon, set at start
#   icon.ico  16–256 px, full-bleed rounded square: embedded in the Windows .exe by build.rs
#   icon.icns for a .app bundle
# At 48 px and below the ASCII characters blur into grey, so those sizes use thickened art.
set -eu
cd "$(dirname "$0")"
BG="#0f172a" # the art's own background
TMP=$(mktemp -d)
trap 'rm -r "$TMP"' EXIT
magick icon-source.png -morphology Dilate Disk:4 "$TMP/bold.png"

# $1 = art, $2 = canvas, $3 = square side, $4 = art width, $5 = output (radius ≈ 22 % of the side)
square() {
  off=$(( ($2 - $3) / 2 )); end=$(( off + $3 - 1 )); r=$(( $3 * 22 / 100 ))
  magick -size "$2x$2" xc:none -fill "$BG" -draw "roundrectangle $off,$off $end,$end $r,$r" \
    \( "$1" -resize "$4x" \) -gravity center -composite "$5"
}

# macOS: 824 px square on a 1024 px canvas, as Apple's icon grid has it
square icon-source.png 1024 824 660 "$TMP/mac.png"
magick "$TMP/mac.png" -resize 512x512 -depth 8 icon.png
mkdir "$TMP/icon.iconset"
for s in 16 32 64 128 256 512 1024; do
  art=icon-source.png; [ "$s" -le 48 ] && art="$TMP/bold.png"
  square "$art" 1024 824 660 "$TMP/m.png"
  magick "$TMP/m.png" -resize "${s}x${s}" "$TMP/mac_$s.png"
done
for s in 16 32 128 256 512; do
  cp "$TMP/mac_$s.png" "$TMP/icon.iconset/icon_${s}x${s}.png"
  cp "$TMP/mac_$(( s * 2 )).png" "$TMP/icon.iconset/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$TMP/icon.iconset" -o icon.icns

# Windows: full bleed, one image per size
ico=""
for s in 256 128 64 48 32 24 16; do
  art=icon-source.png; [ "$s" -le 48 ] && art="$TMP/bold.png"
  square "$art" 1024 1024 860 "$TMP/w.png"
  magick "$TMP/w.png" -resize "${s}x${s}" "$TMP/win_$s.png"
  ico="$ico $TMP/win_$s.png"
done
# shellcheck disable=SC2086
magick $ico icon.ico
