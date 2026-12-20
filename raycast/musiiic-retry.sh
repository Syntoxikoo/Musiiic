#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Réessayer les échecs
# @raycast.mode compact
# @raycast.packageName MUSIIIC
# @raycast.icon ../app/gui/assets/icon.png
# @raycast.description Remet les morceaux en échec dans la liste à télécharger

CLI="${MUSIIIC_CLI:-$HOME/.cargo/bin/musiiic-cli}"
[ -x "$CLI" ] || { echo "musiiic-cli introuvable : cargo install --path app/cli"; exit 1; }
"$CLI" retry 2>&1
