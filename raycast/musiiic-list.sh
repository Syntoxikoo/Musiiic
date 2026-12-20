#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Liste à télécharger
# @raycast.mode fullOutput
# @raycast.packageName MUSIIIC
# @raycast.icon ../app/gui/assets/icon.png
# @raycast.argument1 { "type": "dropdown", "placeholder": "Liste", "data": [{"title": "À télécharger", "value": "todo"}, {"title": "Échecs", "value": "failed"}] }
# @raycast.description Affiche la liste à télécharger ou les échecs

CLI="${MUSIIIC_CLI:-$HOME/.cargo/bin/musiiic-cli}"
[ -x "$CLI" ] || { echo "musiiic-cli introuvable : cargo install --path app/cli"; exit 1; }
if [ "$1" = "failed" ]; then
  items=$("$CLI" list --failed 2>&1)
  [ -n "$items" ] && echo "$items" || echo "Aucun échec"
else
  items=$("$CLI" list 2>&1)
  [ -n "$items" ] && echo "$items" || echo "La liste est vide"
fi
