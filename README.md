# Music Downloader

A small desktop app (macOS, Windows) for downloading batches of songs, cleaning up
duplicates and sorting the library by Rekordbox playlist. Made for friends who are not
developers. All Rust, one binary: nothing to install.

```
app/src/
    main.rs        window
    ui.rs          the two screens (GPUI Kit: GPUI + gpui-component)
    jobs.rs        runs a task on a background thread, sends Events to the UI
    download.rs    yt-dlp crate: search, download, encode
    dedup.rs       exact copies (ffmpeg + sha256), same title (regex), Laya
    rekordbox/     sort by playlist: Rekordbox master.db (SQLCipher) + analysis files
    titles.rs      YouTube title cleanup, comparison keys
    library.rs     app and library folder layout, lists, settings.json
    tools.rs       yt-dlp and ffmpeg binaries, installed on first use
```

## External pieces

- **yt-dlp** ([crate](https://docs.rs/yt-dlp)): the crate wraps the yt-dlp
  program (a standalone binary; Python inside, but nothing for the user to
  install). On first use it downloads yt-dlp and ffmpeg into the app's data
  folder (`~/Library/Application Support/music_downloader/bin`,
  `%LOCALAPPDATA%\music_downloader\bin`, about 90 MB). yt-dlp is refreshed when it
  is older than 14 days, since YouTube changes often. The crate fetches the
  audio stream; the app encodes it itself (the crate's mp3 is fixed at 192 kb/s,
  `settings.json` asks for 320).
- **Laya** ([laya-rs](https://docs.rs/laya-rs)): a local text model (candle),
  asked about title pairs the regex can't settle. Its weights (≈ 840 MB) are
  downloaded from Hugging Face the first time a scan has such pairs, into the
  Hugging Face cache (`~/.cache/huggingface`). Without a network the scan
  carries on without it. About 0.15 s per pair on a Mac (Accelerate); slower on
  Windows (plain CPU).

## Screens

| Screen | Button | What it does |
|---|---|---|
| Home | Télécharger de la musique | opens the Download screen |
| Home | Nettoyer les doublons | scans, then opens a dialog listing each pair (kept file, file to move, why they match); the ticked files, or all with **Tout nettoyer**, move to `duplicates/` |
| Home | Mettre à jour les dossiers | reports first in a toast, whose **Appliquer** button moves files between `mp3/` and `unsorted/` and updates Rekordbox |
| Home | Stats | library size, track counts, and the lengths of both lists |
| Download | Coller du presse-papier | adds each line in the clipboard to `song_to_download.txt` |
| Download | Procéder au téléchargement | downloads the list, showing per-track progress |
| Download | the two lists | `song_to_download.txt` / `songs_to_redownload.txt` (failed downloads) |

Every background task shows a toast with its progress while it runs, replaced by a
summary toast when it ends. The tasks that change files (duplicates and sort) only
report first: nothing changes until the user confirms in the dialog or the toast.

### Duplicates

1. **Exact**: files whose lengths are within 1 s are decoded with ffmpeg (mono,
   16 kHz) and hashed. Same hash = same audio, whatever the name and tags. Ticked
   by default in the dialog.
2. **Same title**: the cleaned-up titles match (regex: `(Official Video)`,
   accents, case, `(2)` copy suffixes…) and the lengths are within 2 s. Left
   unticked for the user to check.
3. **Laya**: titles that differ but share at least half their words, with
   lengths within 2 s. Laya chooses between *same recording*, *different version
   (remix, live, edit…)* and *different songs*; pairs judged the same recording
   are left unticked for the user to check. In tests it tells a radio edit or a remix
   from the original, but it can still call a live version "the same".

The kept file is the one in `mp3/` (in a playlist), else the largest; ⇄ in the
dialog swaps it. Files only ever move to `duplicates/`; nothing is deleted.

## App folder

The app keeps its own files in the OS local data folder
(`~/Library/Application Support/music_downloader`, `%LOCALAPPDATA%\music_downloader`;
`$MUSICDL_DATA` overrides it), so the lists stay the same whichever library is open:

```
music_downloader/
    song_to_download.txt     one "Artist - Title" or URL per line
    songs_to_redownload.txt  the ones that failed (the reasons are in the toast at the end)
    bin/                     yt-dlp and ffmpeg, installed on first use
```

Lists found in a library folder (where older versions kept them) are merged into these
when that library is opened, then removed from it.

## Library folder

Chosen in the app with **Changer de dossier…**. The choice is saved in the OS config
folder (`music_downloader/config.json`).

```
<library>/
    settings.json            optional: min/max duration, unwanted words, codec, bitrate
    mp3/                     new downloads + songs in a Rekordbox playlist
    unsorted/                songs in no playlist
    duplicates/              copies moved out from the duplicates dialog
```

## Development

```sh
cd app
cargo test                          # unit tests (the dedup test needs ffmpeg, see below)
cargo test -- --include-ignored     # + the real Laya model (downloads it once)
cargo run                           # the window
```

Environment overrides, handy for tests: `MUSICDL_TOOLS` (folder for yt-dlp and
ffmpeg), `MUSICDL_LAYA_MODEL` (Hub id or local folder), `MUSICDL_REKORDBOX_DIR`
(folder holding `master.db`), `HF_HOME` (Hugging Face cache).

Dependencies are optimised even in dev builds (`[profile.dev.package."*"]`):
unoptimised, Laya takes ~6 s a pair instead of 0.3 s.

The UI is `gpui-kit` (1.x on crates.io). It pins GPUI 0.3 with `runtime_shaders` on,
so it builds without full Xcode (the Command Line Tools have no Metal compiler).
Components come from `gpui_kit::component` (Button, Progress, Notification…):
https://gpui-kit.com/llms.txt

To check the running window without clicking by hand (debug builds only):

```sh
cat > /tmp/check.txt <<'EOS'
click label:"Télécharger de la musique"
screenshot /tmp/download.png
EOS
GPUI_KIT_DRIVER=stdin cargo run --features driver < /tmp/check.txt
```

## Changes from the original scripts (Documents/Media/Audio)

- `Music_downloader/youtube_download` → `download.rs`. Same filters. A song that fails
  or is filtered out moves to `songs_to_redownload.txt` instead of staying in the
  list. YouTube titles are cleaned up (`(Official Video)`, `[HD]`… are removed;
  remix/edit tags are kept); titles from "Topic" channels get the artist in front.
- `find_duplicates.py` → `dedup.rs`. No essentia or tensorflow (no Windows build):
  exact copies by decoded-audio hash, plus same-title and Laya reports.
- `sort_by_playlist.py` → `rekordbox/`. Same logic, without pyrekordbox.

## To do

- [ ] Packaging: `.app` bundle and Windows `.exe`; nothing else to ship, the tools
  install themselves on first use.
- [ ] Signing: macOS Gatekeeper (right-click → Open, or an Apple Developer ID);
  Windows SmartScreen warning.
- [ ] Settings screen for `settings.json` ("paramètres de téléchargement").
- [ ] Windows: faster Laya (candle's `mkl` feature) and check that yt-dlp and
  ffmpeg run without a console window flashing (the crate spawns them).
- [ ] Storage ring: draw it as a real arc of used vs free disk space.
