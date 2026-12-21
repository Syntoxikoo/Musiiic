# Structure of the repository

```
app/core/src/          music_core (library)
    lib.rs             what the UI may use: dedup, jobs, library, settings
    jobs.rs            runs a task on a background thread, sends Events to the UI
    download.rs        yt-dlp crate: search, download, encode
    dedup.rs           exact copies (ffmpeg + sha256), same title (regex), Laya
    rekordbox/         sort by playlist: Rekordbox master.db (SQLCipher) + analysis files
    upgrade.rs         replace songs by a better copy of the same recording
    align.rs           same recording? and how far shifted (cross-correlation)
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
