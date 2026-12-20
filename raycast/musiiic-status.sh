#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title État de la bibliothèque
# @raycast.mode fullOutput
# @raycast.packageName MUSIIIC
# @raycast.icon ../app/gui/assets/icon.png
# @raycast.description Bibliothèque, listes, outils installés

CLI="${MUSIIIC_CLI:-$HOME/.cargo/bin/musiiic-cli}"
[ -x "$CLI" ] || { echo "musiiic-cli introuvable : cargo install --path app/cli"; exit 1; }
"$CLI" status 2>&1
