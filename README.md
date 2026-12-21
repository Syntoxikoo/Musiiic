# MUSIIIC

A small desktop app (macOS, Windows) for downloading batches of songs, cleaning up
duplicates and sorting the library by Rekordbox playlist. 


## Command line

`musiiic-cli` does what the app does without opening it (scripts, Raycast,
agents). It uses the same song lists, settings and library folder.

It ships with the app:

- **macOS**: `scripts/package-macos.sh` puts it in
  `MUSIIIC.app/Contents/MacOS/musiiic-cli`; **Paramètres → Général → Ligne de
  commande → Installer** links it into `~/.local/bin` (no password) and says
  if that folder isn't on the terminal's PATH (`core/src/command_line.rs`).
- **Windows**: the installer (`scripts/windows-installer.iss`, Inno Setup)
  puts `MUSIIIC.exe` and `musiiic-cli.exe` in `%LOCALAPPDATA%\Programs\MUSIIIC`
  and that folder on the user's PATH; the uninstaller takes it off.
- **From the source**: `cargo install --path app/cli` (into `~/.cargo/bin`).

```
musiiic-cli add "Artist - Title" [URL …]   add to the list (no argument: one per line on stdin)
musiiic-cli list [--failed]                 the list, or the failed songs
musiiic-cli remove <song> [--failed]
musiiic-cli clear [--failed]
musiiic-cli retry                           failed songs back into the list
musiiic-cli download                        download the list
musiiic-cli dedup [--clean]                 find duplicates; --clean moves the copies to duplicates/
musiiic-cli sort [--apply]                  Rekordbox playlist sort; a dry run without --apply
musiiic-cli upgrade <file> […]              replace songs by a better copy from YouTube (Rekordbox closed)
musiiic-cli status                          library, lists, installed tools
musiiic-cli library [<folder>]              show or change the library folder
musiiic-cli config [<key> [<value>]]        codec, quality, min-duration, max-duration,
                                            unwanted-words (comma-separated), laya (on/off),
                                            cookies-browser (chrome, firefox, safari… or none),
                                            cookies-file (a Netscape cookies.txt path or none;
                                            wins over cookies-browser)
```

- `--json`: one JSON value, or for `download`, `dedup` and `sort` one event
  per line (`track_start`, `track_done`, `track_failed`, `duplicate`, `info`,
  `done`); an error is `{"error": …}`.
- `--library <folder>`: that library for this command only.
- Exit code: 0 ok, 1 error, 2 a download finished with failures.
- The open app keeps its own copy of the settings: changes made with `config`
  reach it at its next start.

## External pieces

- **yt-dlp** ([crate](https://docs.rs/yt-dlp)): the crate wraps the yt-dlp
  program. On first use it downloads yt-dlp and ffmpeg into the app's data
  folder (`~/Library/Application Support/musiiic/bin`,
  `%LOCALAPPDATA%\musiiic\bin`, ~90 MB). yt-dlp is refreshed when it
  is older than 14 days, since YouTube changes often. 

- **Laya** ([laya-rs](https://docs.rs/laya-rs)): a local text model,
  asked about title pairs the regex can't settle. Optional and off by default.
  turns it on and downloads its weights (≈ 840 MB) from Hugging Face into
  the Hugging Face cache (`~/.cache/huggingface`). 

## Audio management
The project is meant to help DJs manage their music and audio files, for this purpose, a *duplicates-finder* 
### Duplicates
how duplicates are found:
1. **Exact**: files whose lengths are within 1 s are decoded with ffmpeg (mono,
   16 kHz) and hashed. Same hash = same audio, whatever the name and tags.
2. **Same title**: the cleaned-up titles match (regex: `(Official Video)`,
   accents, case, `(2)` copy suffixes…) and the lengths are within 2 s. 
3. **Laya** (only when turned on in the settings): titles that differ but share at least half their words, with lengths within 2 s. Laya chooses between *same recording*, *different version
   (remix, live, edit…)* and *different songs*.

once the duplicates finder has ran, a pop up open and let the user pick the file to keep

Each group shows one card per version, with its grade. The highlighted card is
the one kept, the others go to `duplicates/`: click another card to keep it
instead, or the highlighted one to keep every version. By default the kept file
is the best graded, then the one in `in-play/` (in a playlist), then the
largest. Files only ever move to `duplicates/`; nothing is deleted.

### Better versions

A click on a bar of the quality chart lists its songs; the ticked ones are
looked for on YouTube by their file name (like a download), trying the 3 best
results. A result replaces the song only if it is the **same recording**
(the starts of both, decoded at 11 kHz, correlate at 70 % or more), it
lacks neither the song's start nor its end, and its grade, measured on the
encoded copy, is **better**.

The copy is **lined up** on the song to the sample: what it has before the
song (a video's intro) is cut, missing silence is added, its end is cut at
the song's length. Rekordbox's cues, loops and beat grid are in milliseconds
from the file's start, so they stay on the beat. It is encoded in the song's
own format and sample rate (the settings' bitrate), takes the song's tags
(cover, comments, ratings…) and its path; the old file goes to `replaced/`.

Rekordbox must be closed. Its tracks for the song keep their path, cues and
playlists; their size, bitrate, sample rate and length are updated in
master.db (backed up first as `master.before-upgrade-<date>.db`).

## App folder

The app keeps its own files in the OS local data folder
(`~/Library/Application Support/musiiic`, `%LOCALAPPDATA%\musiiic`;
`$MUSIIIC_DATA` overrides it), so the lists stay the same whichever library is open:

```
musiiic/
    settings.json            written by the Paramètres screen
    song_to_download.txt     one "Artist - Title" or URL per line; pasted lines lose
                             track numbers ("001-", "1."), timestamps and odd
                             separators ("---", "–", "|")
    songs_to_redownload.txt  the ones that failed (the reasons are in the toast at the end)
    job.lock                 held by the running job, so the app and musiiic-cli take turns
    bin/                     yt-dlp and ffmpeg, installed on first use
```

## Library folder

Chosen in the app with **Changer de dossier…**. The choice is saved in the OS config
folder (`musiiic/config.json`).

```
<library>/
    in-play/                 new downloads + songs in a Rekordbox playlist
    unsorted/                songs in no playlist
    duplicates/              copies moved out from the duplicates dialog
    replaced/                songs a better copy took the place of
```
