#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Ajouter le presse-papier
# @raycast.mode compact
# @raycast.packageName MUSIIIC
# @raycast.icon icon.png
# @raycast.description Ajoute chaque ligne du presse-papier (tracklist, URLs) à la liste

# $MUSIIIC_CLI, a cargo install, or the one inside MUSIIIC.app
for CLI in "$MUSIIIC_CLI" "$HOME/.cargo/bin/musiiic-cli" \
  /Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli \
  "$HOME/Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli"; do
  [ -n "$CLI" ] && [ -x "$CLI" ] && break
  CLI=
done
[ -n "$CLI" ] || { echo "musiiic-cli introuvable : installez MUSIIIC dans Applications"; exit 1; }
pbpaste | "$CLI" add 2>&1
