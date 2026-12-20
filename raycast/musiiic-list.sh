#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Liste à télécharger
# @raycast.mode fullOutput
# @raycast.packageName MUSIIIC
# @raycast.icon icon.png
# @raycast.argument1 { "type": "dropdown", "placeholder": "Liste", "data": [{"title": "À télécharger", "value": "todo"}, {"title": "Échecs", "value": "failed"}] }
# @raycast.description Affiche la liste à télécharger ou les échecs

# $MUSIIIC_CLI, a cargo install, or the one inside MUSIIIC.app
for CLI in "$MUSIIIC_CLI" "$HOME/.cargo/bin/musiiic-cli" \
  /Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli \
  "$HOME/Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli"; do
  [ -n "$CLI" ] && [ -x "$CLI" ] && break
  CLI=
done
[ -n "$CLI" ] || { echo "musiiic-cli introuvable : installez MUSIIIC dans Applications"; exit 1; }
if [ "$1" = "failed" ]; then
  items=$("$CLI" list --failed 2>&1)
  [ -n "$items" ] && echo "$items" || echo "Aucun échec"
else
  items=$("$CLI" list 2>&1)
  [ -n "$items" ] && echo "$items" || echo "La liste est vide"
fi
