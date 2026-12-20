#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Télécharger la liste
# @raycast.mode compact
# @raycast.packageName MUSIIIC
# @raycast.icon icon.png
# @raycast.description Télécharge la liste en arrière-plan ; une notification annonce la fin

# $MUSIIIC_CLI, a cargo install, or the one inside MUSIIIC.app
for CLI in "$MUSIIIC_CLI" "$HOME/.cargo/bin/musiiic-cli" \
  /Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli \
  "$HOME/Applications/MUSIIIC.app/Contents/MacOS/musiiic-cli"; do
  [ -n "$CLI" ] && [ -x "$CLI" ] && break
  CLI=
done
[ -n "$CLI" ] || { echo "musiiic-cli introuvable : installez MUSIIIC dans Applications"; exit 1; }
count=$("$CLI" list | wc -l | tr -d ' ')
if [ "$count" -eq 0 ]; then
  echo "Rien à télécharger"
  exit 0
fi

# In the background, so Raycast can close; the log keeps every line.
log="${TMPDIR:-/tmp}/musiiic-download.log"
(
  "$CLI" download >"$log" 2>&1
  # the summary, or the error: the last line but the "list --failed" hint
  summary=$(grep -v '^Les échecs' "$log" | tail -n 1)
  osascript -e 'on run argv' \
    -e 'display notification (item 1 of argv) with title "MUSIIIC" sound name "Glass"' \
    -e 'end run' "$summary"
) </dev/null >/dev/null 2>&1 &
disown

echo "Téléchargement de $count morceau(x) lancé"
