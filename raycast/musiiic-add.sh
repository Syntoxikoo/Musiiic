#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Ajouter un morceau
# @raycast.mode compact
# @raycast.packageName MUSIIIC
# @raycast.icon ../app/gui/assets/icon.png
# @raycast.argument1 { "type": "text", "placeholder": "Artiste - Titre ou URL" }
# @raycast.description Ajoute un morceau à la liste à télécharger

CLI="${MUSIIIC_CLI:-$HOME/.cargo/bin/musiiic-cli}"
[ -x "$CLI" ] || { echo "musiiic-cli introuvable : cargo install --path app/cli"; exit 1; }
"$CLI" add "$1" 2>&1
