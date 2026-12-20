#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title État de la bibliothèque
# @raycast.mode fullOutput
# @raycast.packageName MUSIIIC
# @raycast.icon icon.png
# @raycast.description Bibliothèque, listes, outils installés

# $MUSIIIC_CLI, a cargo install, or the one inside MUSIIIC.app
for CLI in "$MUSIIIC_CLI" "$HOME/.cargo/bin/musiiic-cli" \
  /Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli \
  "$HOME/Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli"; do
  [ -n "$CLI" ] && [ -x "$CLI" ] && break
  CLI=
done
[ -n "$CLI" ] || { echo "musiiic-cli introuvable : installez MUSIIIC dans Applications"; exit 1; }
"$CLI" status 2>&1
