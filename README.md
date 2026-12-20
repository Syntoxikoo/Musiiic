# MUSIIIC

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
app/gui/src/           MUSIIIC (the app; GPUI Kit: GPUI + gpui-component)
    main.rs            window, Dock icon (macOS)
    ui.rs              app state, jobs, actions, screen switching
    ui/home.rs         Home screen: job buttons, library card
    ui/download.rs     Download screen: song lists
    ui/settings_page.rs  Settings screen
    ui/dedup_review.rs the dialog after a duplicate scan
    ui/job_toast.rs    a running job's progress
    ui/settings_store.rs, ui/theme.rs   the UI's copy of the settings, their look
app/cli/src/           musiiic-cli (the same work without the window, on top of core)
    main.rs            commands, settings, status
    job.rs             runs a job in the foreground, prints its events (text or JSON lines)
app/gui/build.rs       embeds the icon in the Windows .exe
scripts/package-macos.sh       MUSIIIC.app (with musiiic-cli) → MUSIIIC.dmg
scripts/windows-installer.iss  MUSIIIC-setup.exe (both exes, on the PATH)
raycast/               Raycast script commands on top of musiiic-cli
app/gui/assets/        app icon: icon-source.png → make_icon.sh → icon.png, .ico, .icns
```

`cargo test` in `app/` tests all three; `cargo test -p music_core` skips the UI.

## Command line

`musiiic-cli` does what the app does without opening it (scripts, Raycast,
agents). It uses the same song lists, settings and library folder. It isn't
called `musiiic` because macOS ignores case in file names, so it would
overwrite `target/release/MUSIIIC`.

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
- One job at a time: a job started while another runs, in the app or the
  command line, stops at once (lock file `job.lock` in the app folder).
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
### Duplicates

1. **Exact**: files whose lengths are within 1 s are decoded with ffmpeg (mono,
   16 kHz) and hashed. Same hash = same audio, whatever the name and tags.
2. **Same title**: the cleaned-up titles match (regex: `(Official Video)`,
   accents, case, `(2)` copy suffixes…) and the lengths are within 2 s. 
3. **Laya** (only when turned on in the settings): titles that differ but share at least half their words, with lengths within 2 s. Laya chooses between *same recording*, *different version
   (remix, live, edit…)* and *different songs*.

The kept file is the one in `in-play/` (in a playlist), else the largest; ⇄ in the
dialog swaps it. Files only ever move to `duplicates/`; nothing is deleted.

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
```
