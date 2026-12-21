//! Replace songs with a better copy from YouTube.
//!
//! Each song is looked for by its file name, as a download would be, and the
//! best results are tried in turn. A result takes the song's place only if:
//!
//! 1. it is the same recording ([`align`]), lined up on the song to the
//!    sample, so Rekordbox's cues, loops and beat grid stay on the beat;
//! 2. it lacks neither the song's start nor its end (what it has beyond the
//!    song, a video's intro or outro, is cut);
//! 3. its grade, measured on the encoded copy, is better than the song's.
//!
//! The copy is encoded in the song's own format and sample rate (the
//! settings' bitrate), takes the song's tags (cover art, comments,
//! ratings…) and its place at the same path; the song goes to `replaced/`.
//! Rekordbox's tracks for it keep their path, cues and playlists, and get
//! the copy's size, bitrate and length. Rekordbox must be closed: files must
//! not change under it.
//!
//! Songs go a few at once, like downloads; only the loop that gathers them
//! touches the library, so a stop never leaves a song half-replaced.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, anyhow, bail};
use futures_util::{StreamExt as _, future, stream};
use yt_dlp::Downloader;
use yt_dlp::model::playlist::PlaylistEntry;

use crate::align::{self, Alignment};
use crate::audio_analysis::{self, Report};
use crate::download::{self, Unfinished};
use crate::jobs::{Emitter, Event, Stop};
use crate::library::{self, Library, file_name};
use crate::quality::{self, ANALYSIS_KEY, GRADE_KEY, Grade};
use crate::rekordbox::{self, ReplacedFile};
use crate::search;
use crate::settings::Settings;
use crate::titles::search_query;
use crate::{tags, tools};

/// How many search results to try per song.
const TRIES: usize = 3;
/// The formats a copy can be encoded in: the song's own.
const FORMATS: &[&str] = &["mp3", "m4a", "opus", "flac", "wav", "aiff", "aif"];
const LOSSLESS: &[&str] = &["flac", "wav", "aiff", "aif"];
/// After encoding, the copy's start may be off by this much (half a
/// millisecond); more, and it is cut again.
const MAX_OFFSET_S: f64 = 0.0005;
/// Lacking more than this of the song's start, a copy is another version.
const MAX_MISSING_START_S: f64 = 0.5;
/// Lacking more than this of its end too.
const MAX_MISSING_END_S: f64 = 1.0;
/// A result longer than the song by more than this is another version
/// (extended mix, a video with a long skit): not downloaded.
const MAX_EXTRA_S: f64 = 40.0;

pub fn upgrade_songs(
    lib: &Library,
    files: &[PathBuf],
    settings: &Settings,
    stop: &Stop,
    out: &Emitter,
) -> anyhow::Result<()> {
    let rekordbox_dir = std::env::var_os("MUSIIIC_REKORDBOX_DIR").map(PathBuf::from);
    // before anything is downloaded: an open Rekordbox stops it all
    let rekordbox = rekordbox::ready_to_replace(rekordbox_dir.as_deref())?;
    let scratch = std::env::temp_dir().join(format!("musiiic-upgrade-{}", std::process::id()));
    let job = Job {
        lib,
        settings,
        stop,
        out,
        scratch: &scratch,
    };
    let result = tools::runtime()?.block_on(job.run(files));
    let _ = fs::remove_dir_all(&scratch);
    let replaced = result?;

    let mut summary = replaced.summary;
    if rekordbox && !replaced.files.is_empty() {
        match rekordbox::sync_replaced(rekordbox_dir.as_deref(), &replaced.files) {
            Ok(0) => {}
            Ok(1) => summary = t!("upgrade.rekordbox_synced_one", summary = summary).into(),
            Ok(n) => {
                summary = t!(
                    "upgrade.rekordbox_synced_other",
                    summary = summary,
                    count = n
                )
                .into()
            }
            Err(e) => {
                summary = t!(
                    "upgrade.rekordbox_not_synced",
                    summary = summary,
                    error = format!("{e:#}")
                )
                .into()
            }
        }
    }
    out.emit(Event::Done {
        summary,
        can_apply: false,
    });
    Ok(())
}

struct Job<'a> {
    lib: &'a Library,
    settings: &'a Settings,
    stop: &'a Stop,
    out: &'a Emitter,
    scratch: &'a Path,
}

/// What the songs came to.
struct Outcome {
    summary: String,
    files: Vec<ReplacedFile>,
}

/// One song's search.
enum Found {
    Better(Candidate),
    /// Why none of the results would do.
    NoneBetter(String),
}

/// A copy ready to take a song's place.
struct Candidate {
    file: PathBuf,
    report: Report,
    grade: Grade,
    old_grade: Grade,
}

impl Job<'_> {
    async fn run(&self, files: &[PathBuf]) -> anyhow::Result<Outcome> {
        let total = files.len();
        self.out.emit(Event::Start { total });
        if files.is_empty() {
            return Ok(Outcome {
                summary: t!("upgrade.nothing").into(),
                files: vec![],
            });
        }
        let libraries = tools::ensure(self.out).await?;
        let ffmpeg = libraries.ffmpeg.clone();
        fs::create_dir_all(self.scratch)?;
        let (downloader, at_once) =
            download::downloader(libraries, self.scratch, self.settings).await?;

        let (downloader, ffmpeg) = (&downloader, &ffmpeg);
        let mut under_way = stream::iter(files.iter().enumerate())
            .take_while(|_| future::ready(!self.stop.requested()))
            .map(|(i, path)| async move {
                let index = i + 1;
                self.out.emit(Event::TrackStart {
                    query: song_name(path),
                    index,
                    total,
                });
                let found = self.find_better(downloader, ffmpeg, path, index).await;
                (index, path, found)
            })
            .buffer_unordered(at_once);

        let mut replaced = Vec::new();
        let (mut none_better, mut failed, mut handled) = (0, 0, 0);
        loop {
            let (index, path, found) = tokio::select! {
                biased;
                next = under_way.next() => match next {
                    Some(next) => next,
                    None => break,
                },
                () = self.stop.wait() => break,
            };
            handled += 1;
            let failure = match found {
                Ok(Found::Better(copy)) => match self.replace(path, &copy) {
                    Ok(file) => {
                        replaced.push(file);
                        self.out.emit(Event::Graded {
                            file: path.clone(),
                            grade: copy.grade,
                            report: copy.report,
                        });
                        self.out.emit(Event::TrackDone {
                            index,
                            file: format!(
                                "{} ({} → {})",
                                file_name(path),
                                copy.old_grade,
                                copy.grade
                            ),
                        });
                        continue;
                    }
                    Err(e) => {
                        failed += 1;
                        t!("upgrade.replace_failed", error = format!("{e:#}")).into()
                    }
                },
                Ok(Found::NoneBetter(why)) => {
                    none_better += 1;
                    why
                }
                Err(e) => {
                    failed += 1;
                    format!("{e:#}")
                }
            };
            self.out.emit(Event::TrackFailed {
                index,
                query: song_name(path),
                reason: failure.chars().take(200).collect(),
            });
        }

        let mut summary = t!(
            "upgrade.summary",
            replaced = replaced.len(),
            none_better = none_better,
            failed = failed
        )
        .to_string();
        if handled < total {
            summary = t!(
                "download.stopped",
                summary = summary,
                remaining = total - handled
            )
            .to_string();
        }
        Ok(Outcome {
            summary,
            files: replaced,
        })
    }

    /// Search for `path`'s song and try the best results, until one is better.
    async fn find_better(
        &self,
        downloader: &Downloader,
        ffmpeg: &Path,
        path: &Path,
        index: usize,
    ) -> anyhow::Result<Found> {
        let format = extension(path);
        if !FORMATS.contains(&format.as_str()) {
            bail!("{}", t!("upgrade.unsupported_format", format = format));
        }
        let song = path.to_path_buf();
        let (report, grade) =
            tokio::task::spawn_blocking(move || quality::grade_file(&song, false))
                .await
                .map_err(|e| anyhow!("{e}"))?
                .context(t!("upgrade.analyzing_song"))?;
        if grade == Grade::A {
            return Ok(Found::NoneBetter(t!("upgrade.already_a").into()));
        }
        let song = Song {
            format,
            report,
            grade,
            samples: align::decode(ffmpeg, path, align::NEEDED_S).await?,
            index,
        };

        let query = search_query(&song_name(path));
        let results = search::candidates(downloader, &query, self.settings).await?;
        let mut refused = Vec::new();
        for (n, entry) in results.iter().take(TRIES).enumerate() {
            match self.try_result(downloader, ffmpeg, &song, entry, n).await {
                Ok(copy) => return Ok(Found::Better(copy)),
                Err(why) => refused.push(format!("{why:#}")),
            }
        }
        let key = if refused.len() == 1 {
            "upgrade.tried_one"
        } else {
            "upgrade.tried_other"
        };
        let reasons = refused.join(&t!("upgrade.reason_separator"));
        Ok(Found::NoneBetter(
            t!(key, count = refused.len(), reasons = reasons).into(),
        ))
    }

    /// The copy of the song in this search result, if it is a better one;
    /// else why not.
    async fn try_result(
        &self,
        downloader: &Downloader,
        ffmpeg: &Path,
        song: &Song,
        entry: &PlaylistEntry,
        n: usize,
    ) -> anyhow::Result<Candidate> {
        let length = song.length();
        let duration = entry.duration.unwrap_or(0.0);
        if duration > 0.0 && duration < length - MAX_MISSING_START_S - MAX_MISSING_END_S {
            bail!("{}", t!("upgrade.shorter", length = minutes(duration)));
        }
        if duration > length + MAX_EXTRA_S {
            bail!("{}", t!("upgrade.longer", length = minutes(duration)));
        }
        let video = downloader
            .fetch_video_infos(search::video_url(&entry.id))
            .await
            .map_err(|e| {
                anyhow!(
                    "{}",
                    t!("upgrade.video_unavailable", error = search::short_error(&e))
                )
            })?;
        let original = self
            .scratch
            .join(format!("{}-{n}-{}.mka", song.index, video.id));
        let _downloaded = Unfinished(&original);
        download::download_audio(downloader, &video, &original, song.index, self.out).await?;

        let found = align::compare(
            &song.samples,
            &align::decode(ffmpeg, &original, align::NEEDED_S).await?,
        )
        .ok_or_else(|| anyhow!("{}", t!("upgrade.compare_failed")))?;
        if !found.same_recording() {
            bail!(
                "{}",
                t!(
                    "upgrade.other_recording",
                    percent = format!("{:.0}", found.similarity * 100.0)
                )
            );
        }
        if found.shift_s < -MAX_MISSING_START_S {
            bail!(
                "{}",
                t!("upgrade.start_missing", seconds = decimal(-found.shift_s))
            );
        }

        let encoded = self
            .scratch
            .join(format!("{}-{n}.{}", song.index, song.format));
        self.encode_lined_up(ffmpeg, song, &original, &encoded, found)
            .await?;
        let file = encoded.clone();
        let report = tokio::task::spawn_blocking(move || audio_analysis::analyze(&file))
            .await
            .map_err(|e| anyhow!("{e}"))?
            .context(t!("upgrade.analyzing_copy"))?
            .report();
        if report.duration_s < length - MAX_MISSING_END_S {
            bail!(
                "{}",
                t!("upgrade.end_missing", length = minutes(report.duration_s))
            );
        }
        let grade = quality::grade(&report);
        if grade >= song.grade {
            bail!(
                "{}",
                t!("upgrade.not_better", grade = grade, old = song.grade)
            );
        }
        Ok(Candidate {
            file: encoded,
            report,
            grade,
            old_grade: song.grade,
        })
    }

    /// Encode `original` into `encoded`, its start cut or padded to line up
    /// with the song's and its end cut to the song's length; checked on the
    /// encoded file, and done again once if the encoder moved it.
    async fn encode_lined_up(
        &self,
        ffmpeg: &Path,
        song: &Song,
        original: &Path,
        encoded: &Path,
        found: Alignment,
    ) -> anyhow::Result<()> {
        let mut shift = found.shift_s;
        for _ in 0..2 {
            let filter = line_up(shift, song.report.sample_rate, song.length());
            download::encode(
                ffmpeg,
                original,
                encoded,
                &song.format,
                self.settings.quality_kbps,
                Some(&filter),
            )
            .await?;
            let check = align::decode(ffmpeg, encoded, align::NEEDED_S).await?;
            let Some(left) = align::compare(&song.samples, &check) else {
                bail!("{}", t!("upgrade.compare_after_encoding_failed"));
            };
            if left.shift_s.abs() <= MAX_OFFSET_S {
                return Ok(());
            }
            shift += left.shift_s;
        }
        bail!("{}", t!("upgrade.line_up_failed"))
    }

    /// Put `copy` in the song's place: the song's tags on it, the song in
    /// replaced/. On a failure the song is put back.
    fn replace(&self, song: &Path, copy: &Candidate) -> anyhow::Result<ReplacedFile> {
        tags::copy_all(song, &copy.file).context(t!("upgrade.tags"))?;
        tags::write(
            &copy.file,
            &[
                (ANALYSIS_KEY, &serde_json::to_string(&copy.report)?),
                (GRADE_KEY, copy.grade.as_str()),
            ],
        )?;
        let name = file_name(song);
        let folder = song.parent().context(t!("upgrade.song_folder"))?;
        // next to the song first: from the scratch folder, it may be a copy
        // across disks, and it must not take the song's name half-written
        let incoming = folder.join(format!(".{name}.new"));
        library::move_file(&copy.file, &incoming)?;
        let undo_incoming = Unfinished(&incoming);
        fs::create_dir_all(self.lib.replaced())?;
        let kept = library::unique_target(&self.lib.replaced(), &name);
        library::move_file(song, &kept).context(t!("upgrade.moving_to_replaced"))?;
        if let Err(e) = fs::rename(&incoming, song) {
            let _ = library::move_file(&kept, song);
            return Err(e).context(t!("upgrade.putting_in_place"));
        }
        std::mem::forget(undo_incoming);
        let format = extension(song);
        Ok(ReplacedFile {
            path: song.to_path_buf(),
            file_size: fs::metadata(song)?.len(),
            bit_rate: copy.report.bitrate_kbps,
            sample_rate: copy.report.sample_rate,
            bit_depth: LOSSLESS.contains(&format.as_str()).then_some(16),
            length_s: copy.report.duration_s.round() as u32,
        })
    }
}

/// A song being upgraded.
struct Song {
    /// Its extension, lowercase: the copy's format
    format: String,
    report: Report,
    grade: Grade,
    /// Its start, for [`align::compare`]
    samples: Vec<f32>,
    /// Its place in the job (from 1)
    index: usize,
}

impl Song {
    /// How long the song really is: what decoded, and what was missing.
    fn length(&self) -> f64 {
        self.report.duration_s + self.report.missing_s
    }
}

/// The ffmpeg filters that line a copy up on a song: resampled to the
/// song's rate, `shift_s` cut from its start (or silence added, when
/// negative), cut at `length_s`.
fn line_up(shift_s: f64, rate: u32, length_s: f64) -> String {
    let samples = (shift_s.abs() * rate as f64).round() as u64;
    let mut filters = vec![format!("aresample={rate}")];
    if shift_s > 0.0 && samples > 0 {
        filters.push(format!("atrim=start_sample={samples}"));
        filters.push("asetpts=PTS-STARTPTS".into());
    } else if samples > 0 {
        filters.push(format!("adelay={samples}S:all=1"));
    }
    let end = (length_s * rate as f64).round() as u64;
    filters.push(format!("atrim=end_sample={end}"));
    filters.join(",")
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// The file name without its extension: what the song is called.
fn song_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 245.3 → "4:05"
fn minutes(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// 1.25 → "1,3" in French, "1.3" in English
fn decimal(x: f64) -> String {
    format!("{x:.1}").replace('.', &t!("upgrade.decimal_separator"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_cut_or_padded_to_the_songs_start_and_length() {
        assert_eq!(
            line_up(1.5, 44_100, 200.0),
            "aresample=44100,atrim=start_sample=66150,asetpts=PTS-STARTPTS,atrim=end_sample=8820000"
        );
        assert_eq!(
            line_up(-0.02, 48_000, 10.0),
            "aresample=48000,adelay=960S:all=1,atrim=end_sample=480000"
        );
        assert_eq!(
            line_up(0.0, 44_100, 1.0),
            "aresample=44100,atrim=end_sample=44100"
        );
    }
}
