//! Find songs that are in the library twice.
//!
//! - exact: the same audio, whatever the filename and tags. Compared by
//!   decoding to PCM with ffmpeg and hashing it; only files of the same length
//!   (±1 s) are decoded, and only those whose first seconds match are decoded
//!   in full.
//! - same title: cleaned-up titles match (regex) and lengths are within 2 s.
//! - Laya (if turned on in the settings): titles that share most of their
//!   words and lengths within 2 s, which the Laya model judges to be the same
//!   recording.
//!
//! The scan changes nothing: it reports groups, each with a suggested copy to
//! keep (the best grade), and the user picks what [`move_to_duplicates`] moves
//! (nothing is ever deleted).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::jobs::{Emitter, Event};
use crate::library::{self, Library, file_name};
use crate::quality::{self, Grade};
use crate::titles::{song_key, word_overlap};
use crate::tools;

const SAME_LENGTH_S: f64 = 2.0;
/// Seconds decoded from every candidate: only files that start the same are decoded in full.
const OPENING_S: u32 = 15;
/// Titles sharing at least this share of words go to Laya.
const LAYA_MIN_OVERLAP: f32 = 0.5;
/// The Laya answer that makes two files a likely duplicate.
const SAME_RECORDING: &str = "same recording";
/// Hub id or local folder; override with $MUSIIIC_LAYA_MODEL.
const LAYA_MODEL: &str = "convaiinnovations/laya";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DuplicateKind {
    /// Same decoded audio.
    Exact,
    /// Same cleaned-up title and length.
    SameTitle,
    /// Laya judged the two titles to be the same recording, with this probability.
    Laya(f32),
}

/// Files that look like the same song; `files[keep]` is the copy suggested to
/// keep, the others would go.
#[derive(Debug, Clone, PartialEq)]
pub struct DuplicateGroup {
    pub kind: DuplicateKind,
    pub files: Vec<SongFile>,
    pub keep: usize,
}

impl DuplicateGroup {
    /// The files that would go to duplicates/.
    pub fn copies(&self) -> impl Iterator<Item = &SongFile> {
        let keep = self.keep;
        self.files
            .iter()
            .enumerate()
            .filter(move |(i, _)| *i != keep)
            .map(|(_, f)| f)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SongFile {
    pub path: PathBuf,
    pub seconds: f64,
    pub bytes: u64,
    /// From the tags, if the song was graded.
    pub grade: Option<Grade>,
}

/// `use_laya`: also ask Laya about near-matching titles (downloads it if missing).
pub fn find_duplicates(lib: &Library, use_laya: bool, out: &Emitter) -> anyhow::Result<()> {
    let files = lib.audio_files();
    out.info(match files.len() {
        1 => t!("dedup.to_analyze_one"),
        n => t!("dedup.to_analyze_other", count = n),
    });
    let lengths: HashMap<PathBuf, f64> = files
        .par_iter()
        .map(|p| (p.clone(), library::duration(p)))
        .collect();

    // 1. exact duplicates
    let candidates: Vec<&PathBuf> = same_length_groups(&lengths).into_iter().flatten().collect();
    let mut by_hash: HashMap<[u8; 32], Vec<&PathBuf>> = HashMap::new();
    if !candidates.is_empty() {
        let ffmpeg = tools::ensure_blocking(out)?.ffmpeg;
        out.info(t!("dedup.comparing_audio", count = candidates.len()));
        let mut same_start: Vec<&PathBuf> = hash_all(&ffmpeg, &candidates, Some(OPENING_S), out)
            .into_values()
            .filter(|g| g.len() > 1)
            .flatten()
            .collect();
        same_start.sort();
        if !same_start.is_empty() {
            out.info(t!("dedup.same_start", count = same_start.len()));
            by_hash = hash_all(&ffmpeg, &same_start, None, out);
        }
    }
    let mut exact: Vec<Vec<PathBuf>> = by_hash
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|g| g.into_iter().cloned().collect())
        .collect();
    exact.sort();
    let in_exact: HashSet<&PathBuf> = exact.iter().flatten().collect();

    // 2. same title (regex), not already exact
    let rest: Vec<&PathBuf> = files.iter().filter(|p| !in_exact.contains(p)).collect();
    let keys: HashMap<&PathBuf, String> = rest.iter().map(|p| (*p, song_key(&stem(p)))).collect();
    let mut by_key: HashMap<&str, Vec<PathBuf>> = HashMap::new();
    for p in &rest {
        by_key.entry(&keys[p]).or_default().push((*p).clone());
    }
    let mut same_title: Vec<Vec<PathBuf>> = by_key
        .into_values()
        .filter(|g| g.len() > 1 && spread(g, &lengths) <= SAME_LENGTH_S)
        .collect();
    same_title.sort();

    // 3. Laya, on near-matching titles the regex couldn't settle
    let pairs = if use_laya {
        laya_candidates(&rest, &keys, &lengths)
    } else {
        Vec::new()
    };
    let laya = if pairs.is_empty() {
        Vec::new()
    } else {
        judge_with_laya(&pairs, out)
    };

    let group = |kind, paths: &[PathBuf]| {
        let files: Vec<SongFile> = paths
            .iter()
            .map(|path| SongFile {
                path: path.clone(),
                seconds: lengths[path],
                bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                grade: quality::stored(path).and_then(|(_, grade)| grade),
            })
            .collect();
        let keep = keeper(&files, &lib.main());
        DuplicateGroup { kind, files, keep }
    };
    let mut groups: Vec<DuplicateGroup> = exact
        .iter()
        .map(|g| group(DuplicateKind::Exact, g))
        .chain(
            same_title
                .iter()
                .map(|g| group(DuplicateKind::SameTitle, g)),
        )
        .collect();
    for &(a, b, p) in &laya {
        groups.push(group(
            DuplicateKind::Laya(p as f32),
            &[a.clone(), b.clone()],
        ));
    }

    let summary = match groups.len() {
        0 => t!("dedup.found_none").to_string(),
        1 => t!("dedup.found_one").to_string(),
        n => t!("dedup.found_other", count = n).to_string(),
    };
    for group in groups {
        out.emit(Event::Duplicate(group));
    }
    out.emit(Event::Done {
        summary,
        can_apply: false,
    });
    Ok(())
}

/// Move the chosen files to duplicates/. Files already gone are skipped.
pub fn move_to_duplicates(lib: &Library, files: &[PathBuf], out: &Emitter) -> anyhow::Result<()> {
    std::fs::create_dir_all(lib.duplicates())?;
    let mut moved = 0;
    for (i, path) in files.iter().enumerate() {
        out.emit(Event::Progress {
            done: i + 1,
            total: files.len(),
        });
        if !path.exists() {
            continue;
        }
        library::move_file(
            path,
            &library::unique_target(&lib.duplicates(), &file_name(path)),
        )?;
        moved += 1;
    }
    out.emit(Event::Done {
        summary: match moved {
            1 => t!("dedup.moved_one"),
            n => t!("dedup.moved_other", count = n),
        }
        .into(),
        can_apply: false,
    });
    Ok(())
}

/// The files grouped by [`audio_hash`], one ffmpeg per core. Files that can't
/// be decoded are reported and left out.
fn hash_all<'a>(
    ffmpeg: &Path,
    paths: &[&'a PathBuf],
    seconds: Option<u32>,
    out: &Emitter,
) -> HashMap<[u8; 32], Vec<&'a PathBuf>> {
    let done = AtomicUsize::new(0);
    let hashes: Vec<_> = paths
        .par_iter()
        .map(|path| {
            let hash = audio_hash(ffmpeg, path, seconds);
            out.emit(Event::Progress {
                done: done.fetch_add(1, Ordering::Relaxed) + 1,
                total: paths.len(),
            });
            hash
        })
        .collect();
    let mut groups: HashMap<[u8; 32], Vec<&PathBuf>> = HashMap::new();
    for (path, hash) in paths.iter().zip(hashes) {
        match hash {
            Ok(hash) => groups.entry(hash).or_default().push(path),
            Err(e) => out.info(t!("dedup.unreadable", file = file_name(path), error = e)),
        }
    }
    groups
}

/// Hash of the decoded audio (mono, 16 kHz, 16-bit), ignoring tags; with
/// `seconds`, of its start only.
fn audio_hash(ffmpeg: &Path, path: &Path, seconds: Option<u32>) -> anyhow::Result<[u8; 32]> {
    let mut command = tools::command(ffmpeg);
    command.args(["-v", "error", "-i"]).arg(path);
    if let Some(seconds) = seconds {
        command.args(["-t", &seconds.to_string()]);
    }
    let output = command
        .args(["-ac", "1", "-ar", "16000", "-f", "s16le", "-"])
        .output()?;
    if !output.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(Sha256::digest(&output.stdout).into())
}

/// Files whose lengths are within 1 s of each other: the only ones worth decoding.
fn same_length_groups(lengths: &HashMap<PathBuf, f64>) -> Vec<Vec<&PathBuf>> {
    let mut sorted: Vec<&PathBuf> = lengths.keys().collect();
    sorted.sort_by(|a, b| lengths[*a].total_cmp(&lengths[*b]).then(a.cmp(b)));
    let mut groups: Vec<Vec<&PathBuf>> = Vec::new();
    for path in sorted {
        match groups.last_mut() {
            Some(g) if lengths[path] - lengths[*g.last().unwrap()] <= 1.0 => g.push(path),
            _ => groups.push(vec![path]),
        }
    }
    groups.retain(|g| g.len() > 1);
    groups
}

/// Pairs of files with different keys but mostly the same words and length.
fn laya_candidates<'a>(
    files: &[&'a PathBuf],
    keys: &HashMap<&PathBuf, String>,
    lengths: &HashMap<PathBuf, f64>,
) -> Vec<(&'a PathBuf, &'a PathBuf)> {
    let mut sorted = files.to_vec();
    sorted.sort_by(|a, b| lengths[*a].total_cmp(&lengths[*b]));
    let mut pairs = Vec::new();
    for (i, a) in sorted.iter().enumerate() {
        for b in &sorted[i + 1..] {
            if lengths[*b] - lengths[*a] > SAME_LENGTH_S {
                break;
            }
            let (ka, kb) = (&keys[a], &keys[b]);
            if ka != kb && word_overlap(ka, kb) >= LAYA_MIN_OVERLAP {
                pairs.push((*a, *b));
            }
        }
    }
    pairs
}

fn laya_model() -> String {
    std::env::var("MUSIIIC_LAYA_MODEL").unwrap_or_else(|_| LAYA_MODEL.into())
}

/// Load Laya, downloading its weights into the Hugging Face cache the first time.
fn load_laya() -> anyhow::Result<laya::Agent> {
    laya::agent::parse_dtype("float32")
        .and_then(|dtype| {
            laya::Agent::from_pretrained_with(
                &laya_model(),
                None,
                None,
                laya::AgentBuilder::new().dtype(dtype),
            )
        })
        .map_err(|e| anyhow::anyhow!("{e}"))
}

/// Download Laya when it is turned on, rather than during the next duplicate scan.
pub fn fetch_classifier(out: &Emitter) -> anyhow::Result<()> {
    out.info(t!("dedup.downloading_laya"));
    load_laya().map_err(|e| anyhow::anyhow!("{}", t!("dedup.laya_unavailable", error = e)))?;
    out.emit(Event::Done {
        summary: t!("dedup.laya_ready").into(),
        can_apply: false,
    });
    Ok(())
}

/// Whether Laya's weights are on this computer: a local folder, or a
/// snapshot in the Hugging Face cache (`$HF_HUB_CACHE`, `$HF_HOME/hub`,
/// `~/.cache/huggingface/hub`).
pub fn classifier_installed() -> bool {
    let model = laya_model();
    if Path::new(&model).is_dir() {
        return true;
    }
    let hub = std::env::var_os("HF_HUB_CACHE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HF_HOME").map(|h| PathBuf::from(h).join("hub")))
        .or_else(|| dirs::home_dir().map(|h| h.join(".cache/huggingface/hub")));
    let Some(hub) = hub else {
        return false;
    };
    let snapshots = hub
        .join(format!("models--{}", model.replace('/', "--")))
        .join("snapshots");
    std::fs::read_dir(snapshots)
        .into_iter()
        .flatten()
        .flatten()
        .any(|snapshot| snapshot.path().join("model.safetensors").is_file())
}

/// Ask Laya about each pair; the ones it judges to be the same recording.
/// If the model can't load (offline...), the scan goes on without it.
fn judge_with_laya<'a>(
    pairs: &[(&'a PathBuf, &'a PathBuf)],
    out: &Emitter,
) -> Vec<(&'a PathBuf, &'a PathBuf, f64)> {
    out.info(match pairs.len() {
        1 => t!("dedup.laya_pairs_one"),
        n => t!("dedup.laya_pairs_other", count = n),
    });
    let agent = match load_laya() {
        Ok(agent) => agent,
        Err(e) => {
            out.info(t!("dedup.laya_skipped", error = e));
            return Vec::new();
        }
    };
    // A choice tells versions apart much better than a yes/no question.
    let question = json!({
        "relation": {
            "type": "choice",
            "instructions": "How do these two music files relate?",
            "criteria": [
                SAME_RECORDING,
                "different version of the same song (remix, live, edit, extended)",
                "different songs"
            ]
        }
    });
    let mut found = Vec::new();
    for (i, (a, b)) in pairs.iter().enumerate() {
        out.emit(Event::Progress {
            done: i + 1,
            total: pairs.len(),
        });
        let state = json!(format!("File A: {}\nFile B: {}", stem(a), stem(b)));
        let prediction = agent.predict(&state, &question);
        let Some(answer) = prediction.as_ref().ok().and_then(|p| p.answer("relation")) else {
            continue;
        };
        if answer.choice.as_deref() == Some(SAME_RECORDING) {
            found.push((*a, *b, answer.probabilities[0]));
        }
    }
    found
}

/// The index of the copy to keep: the best grade (graded before ungraded),
/// then one in in-play/ (in a playlist), then the largest.
fn keeper(files: &[SongFile], main: &Path) -> usize {
    files
        .iter()
        .enumerate()
        .max_by_key(|(_, f)| {
            (
                f.grade.map(std::cmp::Reverse),
                f.path.starts_with(main),
                f.bytes,
            )
        })
        .map(|(i, _)| i)
        .expect("a group has files")
}

fn spread(group: &[PathBuf], lengths: &HashMap<PathBuf, f64>) -> f64 {
    let ls = group.iter().map(|p| lengths[p]);
    ls.clone().fold(f64::MIN, f64::max) - ls.fold(f64::MAX, f64::min)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::Msg;

    fn tone(ffmpeg: &Path, path: &Path, freq: u32) {
        let status = tools::command(ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("sine=frequency={freq}:duration=3"))
            .arg("-metadata")
            .arg(format!("title={}", stem(path)))
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn events(rx: &async_channel::Receiver<Msg>) -> Vec<Event> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|m| match m {
                Msg::Event(e) => Some(e),
                Msg::Finished(_) => None,
            })
            .collect()
    }

    /// Needs ffmpeg in the tools folder (installed on first app run).
    #[test]
    fn finds_exact_copies_and_moves_only_the_chosen_ones() {
        let ffmpeg = tools::ffmpeg_path();
        if !ffmpeg.exists() {
            eprintln!("skipped: no ffmpeg at {}", ffmpeg.display());
            return;
        }
        let root = std::env::temp_dir().join(format!("musiiic-dedup-{}", std::process::id()));
        let lib = Library::new(root.clone(), "in-play");
        std::fs::create_dir_all(lib.main()).unwrap();
        std::fs::create_dir_all(lib.unsorted()).unwrap();
        tone(&ffmpeg, &lib.main().join("A - Song.mp3"), 440);
        tone(&ffmpeg, &lib.unsorted().join("A - Song (2).mp3"), 440);
        tone(&ffmpeg, &lib.unsorted().join("B - Other.mp3"), 880);

        let (out, rx) = Emitter::for_test();
        find_duplicates(&lib, false, &out).unwrap();
        let groups: Vec<DuplicateGroup> = events(&rx)
            .into_iter()
            .filter_map(|e| match e {
                Event::Duplicate(group) => Some(group),
                _ => None,
            })
            .collect();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].kind, DuplicateKind::Exact);
        assert_eq!(
            groups[0].files[groups[0].keep].path,
            lib.main().join("A - Song.mp3")
        );
        let copies: Vec<&SongFile> = groups[0].copies().collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].path, lib.unsorted().join("A - Song (2).mp3"));
        assert!(copies[0].bytes > 0 && copies[0].seconds > 2.0);
        // the scan alone moves nothing
        assert!(!lib.duplicates().exists());

        let chosen = vec![copies[0].path.clone(), lib.main().join("gone.mp3")];
        move_to_duplicates(&lib, &chosen, &out).unwrap();
        let moved: Vec<_> = std::fs::read_dir(lib.duplicates())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(moved, ["A - Song (2).mp3"]);
        assert!(lib.unsorted().join("B - Other.mp3").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_best_grade_is_kept_before_in_play_and_size() {
        let main = Path::new("/lib/in-play");
        let song = |path: &str, bytes, grade| SongFile {
            path: PathBuf::from(path),
            seconds: 200.0,
            bytes,
            grade,
        };
        let files = [
            song("/lib/in-play/a.mp3", 9, Some(Grade::C)),
            song("/lib/unsorted/b.mp3", 1, Some(Grade::A)),
            song("/lib/unsorted/c.mp3", 5, None),
        ];
        assert_eq!(keeper(&files, main), 1);
        // same grade: the one in in-play/
        let files = [
            song("/lib/unsorted/b.mp3", 9, Some(Grade::B)),
            song("/lib/in-play/a.mp3", 1, Some(Grade::B)),
        ];
        assert_eq!(keeper(&files, main), 1);
        // none graded: in-play/, then the largest
        let files = [
            song("/lib/unsorted/b.mp3", 9, None),
            song("/lib/unsorted/c.mp3", 3, None),
        ];
        assert_eq!(keeper(&files, main), 0);
    }

    #[test]
    fn laya_only_sees_near_matches_of_the_same_length() {
        let files: Vec<PathBuf> = [
            "Artist - Song",
            "Artist - Song (Radio Edit)",
            "Artist - Song (Radio Edit) (2)",
            "Other - Thing",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let lengths: HashMap<PathBuf, f64> = files.iter().map(|p| (p.clone(), 200.0)).collect();
        let refs: Vec<&PathBuf> = files.iter().collect();
        let keys: HashMap<&PathBuf, String> =
            refs.iter().map(|p| (*p, song_key(&stem(p)))).collect();
        let pairs = laya_candidates(&refs, &keys, &lengths);
        // the "(2)" copy has the same key as its original: that's the regex's job
        assert_eq!(pairs.len(), 2);
        assert!(
            pairs
                .iter()
                .all(|(a, b)| !a.starts_with("Other") && !b.starts_with("Other"))
        );
    }
}

#[cfg(test)]
mod laya_tests {
    use super::*;
    use crate::jobs::Msg;

    #[test]
    #[ignore]
    fn laya_tells_versions_apart() {
        let pairs = [
            (
                "Daft Punk - One More Time",
                "Daft Punk - One More Time (Radio Edit)",
            ),
            ("Daft Punk - One More Time", "Daft punk - one more time"),
            (
                "Moderat - A New Error",
                "Moderat - A New Error (Ellen Allien Remix)",
            ),
            ("Bicep - Glue", "Bicep - Apricots"),
        ];
        let paths: Vec<(PathBuf, PathBuf)> = pairs
            .iter()
            .map(|(a, b)| {
                (
                    PathBuf::from(format!("{a}.mp3")),
                    PathBuf::from(format!("{b}.mp3")),
                )
            })
            .collect();
        let refs: Vec<(&PathBuf, &PathBuf)> = paths.iter().map(|(a, b)| (a, b)).collect();
        let (out, rx) = Emitter::for_test();
        let start = std::time::Instant::now();
        let found = judge_with_laya(&refs, &out);
        for m in std::iter::from_fn(|| rx.try_recv().ok()) {
            if let Msg::Event(Event::Info { message }) = m {
                eprintln!("info: {message}");
            }
        }
        eprintln!("{} pairs in {:?}", pairs.len(), start.elapsed());
        let found: Vec<(String, String)> =
            found.iter().map(|(a, b, _)| (stem(a), stem(b))).collect();
        assert_eq!(
            found,
            [(
                "Daft Punk - One More Time".into(),
                "Daft punk - one more time".into()
            )]
        );
    }
}
