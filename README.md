# Music Downloader

A small desktop app (macOS, Windows) for downloading batches of songs, cleaning up
duplicates and sorting the library by Rekordbox playlist. 

A Cargo workspace in `app/`: `core` does the work and knows nothing of the
window (it doesn't depend on GPUI), `gui` draws it.

```
app/core/src/          music_core (library)
    lib.rs             what the UI may use: dedup, jobs, library, settings
    jobs.rs            runs a task on a background thread, sends Events to the UI
    download.rs        yt-dlp crate: search, download, encode
    dedup.rs           exact copies (ffmpeg + sha256), same title (regex), Laya
    rekordbox/         sort by playlist: Rekordbox master.db (SQLCipher) + analysis files
    titles.rs          YouTube title cleanup, comparison keys
    library.rs         app and library folder layout, song lists, file helpers
    settings.rs        the app's settings (settings.json)
    tools.rs           yt-dlp and ffmpeg binaries, installed on first use
app/gui/src/           music_downloader (the app; GPUI Kit: GPUI + gpui-component)
    main.rs            window, Dock icon (macOS)
    ui.rs              app state, jobs, actions, screen switching
    ui/home.rs         Home screen: job buttons, library card
    ui/download.rs     Download screen: song lists
    ui/settings_page.rs  Settings screen
    ui/dedup_review.rs the dialog after a duplicate scan
    ui/job_toast.rs    a running job's progress
    ui/settings_store.rs, ui/theme.rs   the UI's copy of the settings, their look
app/gui/build.rs       embeds the icon in the Windows .exe
app/gui/assets/        app icon: icon-source.png → make_icon.sh → icon.png, .ico, .icns
```

`cargo test` in `app/` tests both; `cargo test -p music_core` skips the UI.

## External pieces

- **yt-dlp** ([crate](https://docs.rs/yt-dlp)): the crate wraps the yt-dlp
  program. On first use it downloads yt-dlp and ffmpeg into the app's data
  folder (`~/Library/Application Support/music_downloader/bin`,
  `%LOCALAPPDATA%\music_downloader\bin`, ~90 MB). yt-dlp is refreshed when it
  is older than 14 days, since YouTube changes often. 

- **Laya** ([laya-rs](https://docs.rs/laya-rs)): a local text model,
  asked about title pairs the regex can't settle. Optional and off by default.
  turns it on and downloads its weights (≈ 840 MB) from Hugging Face into
  the Hugging Face cache (`~/.cache/huggingface`). 
### Duplicates

1. **Exact**: files whose lengths are within 1 s are decoded with ffmpeg (mono,
   16 kHz) and hashed. Same hash = same audio, whatever the name and tags.
2. **Same title**: the cleaned-up titles match (regex: `(Official Video)`,
   accents, case, `(2)` copy suffixes…) and the lengths are within 2 s. 
3. **Laya** (only when turned on in the settings): titles that differ but share at least half their words, with lengths within 2 s. Laya chooses between *same recording*, *different version
   (remix, live, edit…)* and *different songs*.

The kept file is the one in `mp3/` (in a playlist), else the largest; ⇄ in the
dialog swaps it. Files only ever move to `duplicates/`; nothing is deleted.

## App folder

The app keeps its own files in the OS local data folder
(`~/Library/Application Support/music_downloader`, `%LOCALAPPDATA%\music_downloader`;
`$MUSICDL_DATA` overrides it), so the lists stay the same whichever library is open:

```
music_downloader/
    settings.json            written by the Paramètres screen
    song_to_download.txt     one "Artist - Title" or URL per line
    songs_to_redownload.txt  the ones that failed (the reasons are in the toast at the end)
    bin/                     yt-dlp and ffmpeg, installed on first use
```

## Library folder

Chosen in the app with **Changer de dossier…**. The choice is saved in the OS config
folder (`music_downloader/config.json`).

```
<library>/
    mp3/                     new downloads + songs in a Rekordbox playlist
    unsorted/                songs in no playlist
    duplicates/              copies moved out from the duplicates dialog
```
