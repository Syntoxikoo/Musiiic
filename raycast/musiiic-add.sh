#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Ajouter un morceau
# @raycast.mode compact
# @raycast.packageName MUSIIIC
# @raycast.icon icon.png
# @raycast.argument1 { "type": "text", "placeholder": "Artiste - Titre ou URL" }
# @raycast.description Ajoute un morceau à la liste à télécharger

# $MUSIIIC_CLI, a cargo install, or the one inside MUSIIIC.app
for CLI in "$MUSIIIC_CLI" "$HOME/.cargo/bin/musiiic-cli" \
  /Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli \
  "$HOME/Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli"; do
  [ -n "$CLI" ] && [ -x "$CLI" ] && break
  CLI=
done
[ -n "$CLI" ] || { echo "musiiic-cli introuvable : installez MUSIIIC dans Applications"; exit 1; }
"$CLI" add "$1" 2>&1
