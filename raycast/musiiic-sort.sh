#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Ranger selon Rekordbox
# @raycast.mode fullOutput
# @raycast.packageName MUSIIIC
# @raycast.icon ../app/gui/assets/icon.png
# @raycast.argument1 { "type": "dropdown", "placeholder": "Action", "data": [{"title": "Simuler", "value": "dry"}, {"title": "Appliquer (Rekordbox fermé)", "value": "apply"}] }
# @raycast.description Range mp3/ et unsorted/ selon les playlists Rekordbox

CLI="${MUSIIIC_CLI:-$HOME/.cargo/bin/musiiic-cli}"
[ -x "$CLI" ] || { echo "musiiic-cli introuvable : cargo install --path app/cli"; exit 1; }
if [ "$1" = "apply" ]; then
  "$CLI" sort --apply 2>&1
else
  "$CLI" sort 2>&1
fi
