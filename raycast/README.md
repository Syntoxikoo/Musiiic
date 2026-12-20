# Raycast

Script commands for [Raycast](https://raycast.com) on top of `musiiic-cli`.

## Install

1. Install MUSIIIC in Applications (the app carries `musiiic-cli`), or
   `cargo install --path app/cli` from the source.
2. Raycast → Settings → Extensions → **+** → *Add Script Directory* → this folder.

Raycast runs scripts without your shell's PATH: they use the first of
`$MUSIIIC_CLI`, `~/.cargo/bin/musiiic-cli`, and `musiiic-cli` inside
`/Applications/MUSIIIC.app` or `~/Applications/MUSIIIC.app`.

## Commands

| Script | Raycast | What it does |
|---|---|---|
| `musiiic-add.sh` | Ajouter un morceau | adds "Artist - Title" or a URL to the list |
| `musiiic-add-clipboard.sh` | Ajouter le presse-papier | adds every line of the clipboard (a tracklist, URLs) |
| `musiiic-download.sh` | Télécharger la liste | downloads in the background, a notification gives the result; full log in `$TMPDIR/musiiic-download.log` |
| `musiiic-list.sh` | Liste à télécharger | the list, or the failed songs |
| `musiiic-retry.sh` | Réessayer les échecs | failed songs back into the list |
| `musiiic-dedup.sh` | Chercher les doublons | scan, or scan and move the copies to `duplicates/` |
| `musiiic-sort.sh` | Ranger selon Rekordbox | dry run, or apply (Rekordbox closed) |
| `musiiic-status.sh` | État de la bibliothèque | library, lists, installed tools |

Each script is standalone (Raycast imports files one by one): to add one,
copy a script, change its `@raycast.*` lines and the `musiiic-cli` call.
