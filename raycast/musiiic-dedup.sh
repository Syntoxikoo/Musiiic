#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Chercher les doublons
# @raycast.mode fullOutput
# @raycast.packageName MUSIIIC
# @raycast.icon ../app/gui/assets/icon.png
# @raycast.argument1 { "type": "dropdown", "placeholder": "Action", "data": [{"title": "Chercher seulement", "value": "scan"}, {"title": "Chercher et ranger les copies", "value": "clean"}] }
# @raycast.description Cherche les doublons ; « ranger » déplace les copies dans duplicates/ (rien n'est supprimé)

CLI="${MUSIIIC_CLI:-$HOME/.cargo/bin/musiiic-cli}"
[ -x "$CLI" ] || { echo "musiiic-cli introuvable : cargo install --path app/cli"; exit 1; }
if [ "$1" = "clean" ]; then
  "$CLI" dedup --clean 2>&1
else
  "$CLI" dedup 2>&1
fi
