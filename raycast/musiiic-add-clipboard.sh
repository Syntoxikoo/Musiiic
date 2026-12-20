#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Ajouter le presse-papier
# @raycast.mode compact
# @raycast.packageName MUSIIIC
# @raycast.icon ../app/gui/assets/icon.png
# @raycast.description Ajoute chaque ligne du presse-papier (tracklist, URLs) à la liste

CLI="${MUSIIIC_CLI:-$HOME/.cargo/bin/musiiic-cli}"
[ -x "$CLI" ] || { echo "musiiic-cli introuvable : cargo install --path app/cli"; exit 1; }
pbpaste | "$CLI" add 2>&1
