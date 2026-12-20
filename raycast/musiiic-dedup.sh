#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Chercher les doublons
# @raycast.mode fullOutput
# @raycast.packageName MUSIIIC
# @raycast.icon icon.png
# @raycast.argument1 { "type": "dropdown", "placeholder": "Action", "data": [{"title": "Chercher seulement", "value": "scan"}, {"title": "Chercher et ranger les copies", "value": "clean"}] }
# @raycast.description Cherche les doublons ; « ranger » déplace les copies dans duplicates/ (rien n'est supprimé)

# $MUSIIIC_CLI, a cargo install, or the one inside MUSIIIC.app
for CLI in "$MUSIIIC_CLI" "$HOME/.cargo/bin/musiiic-cli" \
  /Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli \
  "$HOME/Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli"; do
  [ -n "$CLI" ] && [ -x "$CLI" ] && break
  CLI=
done
[ -n "$CLI" ] || { echo "musiiic-cli introuvable : installez MUSIIIC dans Applications"; exit 1; }
if [ "$1" = "clean" ]; then
  "$CLI" dedup --clean 2>&1
else
  "$CLI" dedup 2>&1
fi
