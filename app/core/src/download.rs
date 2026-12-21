//! Download every song in song_to_download.txt with the yt-dlp crate.
//!
//! A song that downloads leaves the list. One that fails or is skipped by the
//! filters moves to songs_to_redownload.txt. A few songs download at once: most
//! of a song's time goes to the search and to ffmpeg, not to the transfer.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use anyhow::{Context as _, bail};
use futures_util::{StreamExt as _, future, stream};
use yt_dlp::Downloader;
use yt_dlp::download::SpeedProfile;

use crate::jobs::{Emitter, Event, Stop};
use crate::library::{self, Library, List, file_name};
use crate::search;
use crate::settings::{DEFAULT_SPEED, Settings};
use crate::titles::clean_title;
use crate::tools;

/// The crate's speed profile for the `speed` setting (parallel requests per
/// file), and how many songs download at once. Kept low: above 4 or so,
/// YouTube starts refusing (HTTP 429, bot checks).
fn speed(name: &str) -> (SpeedProfile, usize) {
    match name {
        "conservative" => (SpeedProfile::Conservative, 2),
        "aggressive" => (SpeedProfile::Aggressive, 4),
        "balanced" => (SpeedProfile::Balanced, 3),
        _ => speed(DEFAULT_SPEED),
    }
}

pub fn download_all(
    lib: &Library,
    settings: &Settings,
    stop: &Stop,
    out: &Emitter,
) -> anyhow::Result<()> {
    let scratch = std::env::temp_dir().join(format!("musiiic-{}", std::process::id()));
    // The runtime goes before the scratch folder: a download cut short by a
    // stop runs on its own task until then.
    let result = tools::runtime()?.block_on(download_all_async(lib, settings, stop, &scratch, out));
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

async fn download_all_async(
    lib: &Library,
    settings: &Settings,
    stop: &Stop,
    scratch: &Path,
    out: &Emitter,
) -> anyhow::Result<()> {
    let songs = List::ToDownload.read();
    out.emit(Event::Start { total: songs.len() });
    if songs.is_empty() {
        out.emit(Event::Done {
            summary: t!("download.nothing").into(),
            can_apply: false,
        });
        return Ok(());
    }

    // Not cut short by a stop: a half-installed tool would look installed.
    let libraries = tools::ensure(out).await?;
    let ffmpeg = libraries.ffmpeg.clone();
    let main = lib.main();
    std::fs::create_dir_all(&main)?;
    std::fs::create_dir_all(scratch)?;
    let (downloader, at_once) = downloader(libraries, scratch, settings).await?;

    let total = songs.len();
    let (downloader, ffmpeg, main) = (&downloader, &ffmpeg, &main);
    let mut under_way = stream::iter(songs.iter().enumerate())
        // no new song once a stop is asked
        .take_while(|_| future::ready(!stop.requested()))
        .map(|(i, query)| async move {
            let index = i + 1;
            out.emit(Event::TrackStart {
                query: query.clone(),
                index,
                total,
            });
            let song = Song { query, index };
            let result =
                download_one(downloader, ffmpeg, &song, settings, scratch, main, out).await;
            (song, result)
        })
        .buffer_unordered(at_once);

    // Only this loop writes the lists, so the songs under way never race on them.
    let (mut ok, mut failed, mut handled) = (0, 0, 0);
    loop {
        // The songs cut short by a stop stay in the list, to be downloaded next time.
        let (song, result) = tokio::select! {
            // a song that just finished counts, even with a stop pending
            biased;
            next = under_way.next() => match next {
                Some(next) => next,
                None => break,
            },
            () = stop.wait() => break,
        };
        handled += 1;
        List::ToDownload.remove(song.query)?;
        match result {
            Ok(path) => {
                ok += 1;
                out.emit(Event::TrackDone {
                    index: song.index,
                    file: file_name(&path),
                });
            }
            Err(e) => {
                failed += 1;
                List::Failed.add_lines(song.query)?;
                let reason: String = format!("{e:#}").chars().take(200).collect();
                out.emit(Event::TrackFailed {
                    index: song.index,
                    query: song.query.clone(),
                    reason,
                });
            }
        }
    }
    let mut summary = t!("download.summary", ok = ok, failed = failed).to_string();
    if handled < total {
        summary = t!(
            "download.stopped",
            summary = summary,
            remaining = total - handled
        )
        .to_string();
    }
    out.emit(Event::Done {
        summary,
        can_apply: false,
    });
    Ok(())
}

/// yt-dlp set up with the settings' speed and cookies, saving into `scratch`,
/// and how many songs to download at once.
pub(crate) async fn downloader(
    libraries: yt_dlp::client::Libraries,
    scratch: &Path,
    settings: &Settings,
) -> anyhow::Result<(Downloader, usize)> {
    let (profile, at_once) = speed(&settings.speed);
    let mut builder = Downloader::builder(libraries, scratch).with_speed_profile(profile);
    // Never both: yt-dlp would save the browser's cookies over the file.
    if !settings.cookies_file.is_empty() {
        let file = PathBuf::from(&settings.cookies_file);
        if !file.is_file() {
            bail!(
                "{}",
                t!("download.cookies_not_found", path = file.display())
            );
        }
        builder = builder.with_cookies(file);
    } else if !settings.cookies_browser.is_empty() {
        builder = builder.with_cookies_from_browser(&settings.cookies_browser);
    }
    let downloader = builder
        .build()
        .await
        .context(t!("download.yt_dlp_not_started"))?;
    Ok((downloader, at_once))
}

/// A line of the download list, and its place in it (from 1).
struct Song<'a> {
    query: &'a String,
    index: usize,
}

async fn download_one(
    downloader: &Downloader,
    ffmpeg: &Path,
    song: &Song<'_>,
    settings: &Settings,
    scratch: &Path,
    main: &Path,
    out: &Emitter,
) -> anyhow::Result<PathBuf> {
    let (query, index) = (song.query.as_str(), song.index);
    let video = if query.starts_with("http://") || query.starts_with("https://") {
        let video = downloader
            .fetch_video_infos(query.to_string())
            .await
            .map_err(|e| {
                eprintln!("{query}: {e}");
                anyhow::anyhow!(
                    "{}",
                    t!("download.video_not_found", error = search::short_error(&e))
                )
            })?;
        if let Some(why) = search::rejected(&video.title, video.duration.unwrap_or(0), settings) {
            bail!(why.to_string());
        }
        video
    } else {
        search::find_video(downloader, query, settings).await?
    };

    // The index keeps apart two lines that find the same video.
    let original = scratch.join(format!("{index}-{}.mka", video.id));
    download_audio(downloader, &video, &original, index, out).await?;

    let name = format!(
        "{}.{}",
        song_name(&video.title, video.channel.as_deref()),
        settings.codec
    );
    // Taken at once (no await in between), so a song finishing alongside
    // with the same name gets another one.
    let target = library::unique_target(main, &name);
    std::fs::File::create_new(&target)
        .with_context(|| t!("download.create_failed", path = target.display()))?;
    let unfinished = Unfinished(&target);
    encode(
        ffmpeg,
        &original,
        &target,
        &settings.codec,
        settings.quality_kbps,
        None,
    )
    .await?;
    std::mem::forget(unfinished);
    let _ = std::fs::remove_file(&original);
    Ok(target)
}

/// The video's original audio stream, untouched (Matroska takes any codec),
/// into `original`; its progress goes out as song `index`'s. The crate's own
/// mp3 encoding is fixed at 192 kb/s, so [`encode`] does that.
pub(crate) async fn download_audio(
    downloader: &Downloader,
    video: &yt_dlp::model::Video,
    original: &Path,
    index: usize,
    out: &Emitter,
) -> anyhow::Result<()> {
    let last = Arc::new(AtomicU8::new(0));
    let progress = {
        let (out, last) = (out.clone(), last.clone());
        move |fraction: f64| {
            let percent = (fraction * 100.0) as u8;
            if percent >= last.load(Ordering::Relaxed).saturating_add(5) || percent == 100 {
                last.store(percent, Ordering::Relaxed);
                out.emit(Event::TrackProgress { index, percent });
            }
        }
    };
    downloader
        .download(video, original)
        .audio_only()
        .with_progress(progress)
        .execute()
        .await
        .map_err(|e| anyhow::anyhow!("{}", t!("download.download_failed", error = e)))?;
    Ok(())
}

/// Deletes a song file whose encoding failed or was cut short by a stop,
/// unless forgotten once it is done.
pub(crate) struct Unfinished<'a>(pub(crate) &'a Path);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

/// "Artist - Title": YouTube's "Topic" channels title their videos without
/// the artist, so take it from the channel name then.
fn song_name(title: &str, channel: Option<&str>) -> String {
    let title = clean_title(title);
    match channel.map(|c| c.trim_end_matches(" - Topic").trim()) {
        Some(artist) if !artist.is_empty() && !title.contains(" - ") => {
            clean_title(&format!("{artist} - {title}"))
        }
        _ => title,
    }
}

/// Encode `input` as `format` (a file extension), lossy ones at `kbps`;
/// `filter` is an ffmpeg audio filter chain run first.
pub(crate) async fn encode(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    format: &str,
    kbps: u32,
    filter: Option<&str>,
) -> anyhow::Result<()> {
    let bitrate = format!("{kbps}k");
    let codec: &[&str] = match format {
        "mp3" => &["-c:a", "libmp3lame", "-b:a", &bitrate],
        "m4a" => &["-c:a", "aac", "-b:a", &bitrate],
        "opus" => &["-c:a", "libopus", "-b:a", &bitrate],
        "flac" => &["-c:a", "flac", "-sample_fmt", "s16"],
        "wav" => &["-c:a", "pcm_s16le"],
        "aiff" | "aif" => &["-c:a", "pcm_s16be"],
        other => bail!("{}", t!("download.unknown_format", format = other)),
    };
    let mut command = tools::command(ffmpeg);
    command
        .args(["-v", "error", "-y", "-i"])
        .arg(input)
        .args(["-vn", "-map_metadata", "0"]);
    if let Some(filter) = filter {
        command.args(["-af", filter]);
    }
    command.args(codec).arg(output);
    // Async, so the other songs go on meanwhile; killed if a stop cuts it short.
    let result = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .output()
        .await
        .context(t!("align.ffmpeg_not_started"))?;
    if !result.status.success() {
        bail!(
            "{}",
            t!(
                "download.encode_failed",
                error = String::from_utf8_lossy(&result.stderr).trim()
            )
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_songs_artist_dash_title() {
        assert_eq!(
            song_name("A New Error", Some("Moderat - Topic")),
            "Moderat - A New Error"
        );
        assert_eq!(
            song_name(
                "Justice - D.A.N.C.E. (Official Video)",
                Some("Ed Banger Records")
            ),
            "Justice - D.A.N.C.E"
        );
        assert_eq!(song_name("Song", None), "Song");
    }

    #[test]
    fn every_speed_is_known() {
        for name in crate::settings::SPEEDS {
            let fallback = name != &DEFAULT_SPEED && speed(name) == speed(DEFAULT_SPEED);
            assert!(!fallback, "{name} falls back to the default");
        }
        assert_eq!(speed("warp"), speed(DEFAULT_SPEED));
    }
}
