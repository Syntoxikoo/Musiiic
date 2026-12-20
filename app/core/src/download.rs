//! Download every song in song_to_download.txt with the yt-dlp crate.
//!
//! A song that downloads leaves the list. One that fails or is skipped by the
//! filters moves to songs_to_redownload.txt.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use anyhow::{Context as _, bail};
use regex::Regex;
use yt_dlp::Downloader;

use crate::jobs::{Emitter, Event, Stop};
use crate::library::{self, Library, List, file_name};
use crate::settings::Settings;
use crate::titles::clean_title;
use crate::tools;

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
            summary: "Rien à télécharger".into(),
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
    let mut builder = Downloader::builder(libraries, scratch);
    // Never both: yt-dlp would save the browser's cookies over the file.
    if !settings.cookies_file.is_empty() {
        let file = PathBuf::from(&settings.cookies_file);
        if !file.is_file() {
            bail!("fichier de cookies introuvable : {}", file.display());
        }
        builder = builder.with_cookies(file);
    } else if !settings.cookies_browser.is_empty() {
        builder = builder.with_cookies_from_browser(&settings.cookies_browser);
    }
    let downloader = builder.build().await.context("yt-dlp n'a pas démarré")?;

    let (mut ok, mut failed, mut handled) = (0, 0, 0);
    for (i, query) in songs.iter().enumerate() {
        if stop.requested() {
            break;
        }
        out.emit(Event::TrackStart {
            query: query.clone(),
            index: i + 1,
            total: songs.len(),
        });
        // A song cut short stays in the list, to be downloaded next time.
        let result = tokio::select! {
            // a song that just finished counts, even with a stop pending
            biased;
            result = download_one(&downloader, &ffmpeg, query, settings, scratch, &main, out) => result,
            () = stop.wait() => break,
        };
        handled += 1;
        List::ToDownload.remove(query)?;
        match result {
            Ok(path) => {
                ok += 1;
                out.emit(Event::TrackDone {
                    file: file_name(&path),
                });
            }
            Err(e) => {
                failed += 1;
                List::Failed.add_lines(query)?;
                let reason: String = format!("{e:#}").chars().take(200).collect();
                out.emit(Event::TrackFailed {
                    query: query.clone(),
                    reason,
                });
            }
        }
    }
    let mut summary = format!("{ok} téléchargé(s), {failed} échec(s)");
    if handled < songs.len() {
        summary = format!("Arrêté : {summary}, {} restant(s)", songs.len() - handled);
    }
    out.emit(Event::Done {
        summary,
        can_apply: false,
    });
    Ok(())
}

async fn download_one(
    downloader: &Downloader,
    ffmpeg: &Path,
    query: &str,
    settings: &Settings,
    scratch: &Path,
    main: &Path,
    out: &Emitter,
) -> anyhow::Result<PathBuf> {
    let video = if query.starts_with("http://") || query.starts_with("https://") {
        downloader.fetch_video_infos(query.to_string()).await
    } else {
        downloader.youtube_extractor().search_first(query).await
    }
    .map_err(|e| {
        eprintln!("{query}: {e}");
        anyhow::anyhow!("aucun résultat")
    })?;
    if let Some(reason) = rejected(&video.title, video.duration.unwrap_or(0), settings) {
        bail!(reason);
    }

    // The original audio stream, untouched (Matroska takes any codec); the
    // crate's own mp3 encoding is fixed at 192 kb/s, so we encode it ourselves.
    let last = Arc::new(AtomicU8::new(0));
    let progress = {
        let (out, last) = (out.clone(), last.clone());
        move |fraction: f64| {
            let percent = (fraction * 100.0) as u8;
            if percent >= last.load(Ordering::Relaxed).saturating_add(5) || percent == 100 {
                last.store(percent, Ordering::Relaxed);
                out.emit(Event::TrackProgress { percent });
            }
        }
    };
    let original = scratch.join(format!("{}.mka", video.id));
    downloader
        .download(&video, &original)
        .audio_only()
        .with_progress(progress)
        .execute()
        .await
        .map_err(|e| anyhow::anyhow!("téléchargement échoué ({e})"))?;

    let name = format!(
        "{}.{}",
        song_name(&video.title, video.channel.as_deref()),
        settings.codec
    );
    let target = library::unique_target(main, &name);
    encode(ffmpeg, &original, &target, settings)?;
    let _ = std::fs::remove_file(&original);
    Ok(target)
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

/// Why the filters reject this video, if they do.
fn rejected(title: &str, duration: i64, settings: &Settings) -> Option<String> {
    let title = title.to_lowercase();
    if !(settings.min_duration_s as i64..=settings.max_duration_s as i64).contains(&duration) {
        return Some(format!(
            "durée {}:{:02} hors limites",
            duration / 60,
            duration % 60
        ));
    }
    let unwanted = settings.unwanted_words.iter().any(|w| {
        Regex::new(&format!(r"\b{}\b", regex::escape(&w.to_lowercase())))
            .is_ok_and(|re| re.is_match(&title))
    });
    unwanted.then(|| "version non voulue (cover, live...)".into())
}

fn encode(ffmpeg: &Path, input: &Path, output: &Path, settings: &Settings) -> anyhow::Result<()> {
    let bitrate = format!("{}k", settings.quality_kbps);
    let codec: &[&str] = match settings.codec.as_str() {
        "mp3" => &["-c:a", "libmp3lame", "-b:a", &bitrate],
        "m4a" => &["-c:a", "aac", "-b:a", &bitrate],
        "opus" => &["-c:a", "libopus", "-b:a", &bitrate],
        "flac" => &["-c:a", "flac"],
        "wav" => &["-c:a", "pcm_s16le"],
        other => bail!("format {other} inconnu (mp3, m4a, opus, flac ou wav)"),
    };
    let result = tools::command(ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(input)
        .args(["-vn", "-map_metadata", "0"])
        .args(codec)
        .arg(output)
        .output()
        .context("ffmpeg n'a pas démarré")?;
    if !result.status.success() {
        let _ = std::fs::remove_file(output);
        bail!(
            "conversion échouée : {}",
            String::from_utf8_lossy(&result.stderr).trim()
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
    fn filter_rejects_short_and_unwanted() {
        let s = Settings::default();
        assert_eq!(rejected("Undercover Lover", 200, &s), None);
        assert!(rejected("x", 30, &s).is_some());
        assert!(rejected("Song (Live at Wembley)", 200, &s).is_some());
    }
}
