//! Where things live: the app's own folder and the music library folder.
//!
//! ```text
//! <app folder>/                ~/Library/Application Support/music_downloader,
//!                              %LOCALAPPDATA%\music_downloader
//!     settings.json            the app's settings (see settings.rs)
//!     song_to_download.txt     one search ("Artist - Title") or URL per line
//!     songs_to_redownload.txt  the ones that failed
//!     bin/                     yt-dlp and ffmpeg (see tools.rs)
//!
//! <library>/
//!     mp3/                     songs in a Rekordbox playlist (and new downloads)
//!     unsorted/                songs in no playlist
//!     duplicates/              exact duplicates moved out by the duplicate scan
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::titles::clean_query;

const AUDIO_EXTS: &[&str] = &[
    "mp3", "wav", "flac", "m4a", "aiff", "aif", "ogg", "aac", "opus",
];

#[derive(Debug, Clone)]
pub struct Library {
    pub root: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub bytes: u64,
    pub in_playlists: usize,
    pub unsorted: usize,
}

impl Library {
    /// The folder chosen last time, or `<Music>/MusicDownloader`.
    pub fn last_used() -> PathBuf {
        AppConfig::load().library
    }

    /// Use this folder from now on: create it and remember it for next time.
    /// The library is usable even when one of these fails: returns the
    /// problems to show.
    pub fn open(root: PathBuf) -> (Self, Vec<String>) {
        let lib = Library { root };
        let mut problems = Vec::new();
        if let Err(e) = fs::create_dir_all(lib.main()) {
            problems.push(format!("Impossible de créer {} : {e}", lib.root.display()));
        }
        let config = AppConfig {
            library: lib.root.clone(),
        };
        if let Err(e) = config.save() {
            problems.push(format!("Réglage non enregistré : {e}"));
        }
        (lib, problems)
    }

    pub fn main(&self) -> PathBuf {
        self.root.join("mp3")
    }

    pub fn unsorted(&self) -> PathBuf {
        self.root.join("unsorted")
    }

    pub fn duplicates(&self) -> PathBuf {
        self.root.join("duplicates")
    }

    /// Every audio file in mp3/ and unsorted/, recursively.
    pub fn audio_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for dir in [self.main(), self.unsorted()] {
            collect_audio(&dir, &mut files);
        }
        files
    }

    pub fn stats(&self) -> Stats {
        let (bytes_main, in_playlists) = count_audio(&self.main());
        let (bytes_unsorted, unsorted) = count_audio(&self.unsorted());
        Stats {
            bytes: bytes_main + bytes_unsorted,
            in_playlists,
            unsorted,
        }
    }
}

/// The app's own folder, the same whatever the library:
/// `$MUSICDL_DATA`, or `<local data dir>/music_downloader`.
pub fn app_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MUSICDL_DATA") {
        return dir.into();
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("music_downloader")
}

// ---- song lists ------------------------------------------------------------

/// The two song lists, kept in the app's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    ToDownload,
    /// Downloads that failed or that the filters skipped.
    Failed,
}

impl List {
    fn path(self) -> PathBuf {
        app_dir().join(match self {
            List::ToDownload => "song_to_download.txt",
            List::Failed => "songs_to_redownload.txt",
        })
    }

    pub fn read(self) -> Vec<String> {
        read_list(&self.path())
    }

    /// Add the non-empty lines of `text` that aren't in the list yet; returns how many.
    pub fn add_lines(self, text: &str) -> io::Result<usize> {
        append_lines(&self.path(), text)
    }

    pub fn remove(self, item: &str) -> io::Result<()> {
        remove_from_list(&self.path(), item)
    }

    pub fn clear(self) -> io::Result<()> {
        write_list(&self.path(), &[])
    }
}

/// Put every failed song back in the download list.
pub fn retry_failed() -> io::Result<()> {
    List::ToDownload.add_lines(&List::Failed.read().join("\n"))?;
    List::Failed.clear()
}

fn read_list(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

fn write_list(path: &Path, items: &[String]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text: String = items.iter().map(|i| format!("{i}\n")).collect();
    fs::write(path, text)
}

/// Read the list again rather than keep a copy: the UI may have added songs meanwhile.
fn remove_from_list(path: &Path, item: &str) -> io::Result<()> {
    let items: Vec<String> = read_list(path).into_iter().filter(|i| i != item).collect();
    write_list(path, &items)
}

/// Each line is cleaned up first ([`clean_query`]): track numbers,
/// timestamps and odd separators go, lines with no song in them are dropped.
fn append_lines(path: &Path, text: &str) -> io::Result<usize> {
    let mut items = read_list(path);
    let before = items.len();
    for line in text.lines().filter_map(clean_query) {
        if !items.contains(&line) {
            items.push(line);
        }
    }
    write_list(path, &items)?;
    Ok(items.len() - before)
}

// ---- files -----------------------------------------------------------------

/// Total size and number of audio files under `dir`, recursively.
fn count_audio(dir: &Path) -> (u64, usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let (mut bytes, mut count) = (0, 0);
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let (b, c) = count_audio(&path);
            bytes += b;
            count += c;
        } else if is_audio(&path) {
            bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
            count += 1;
        }
    }
    (bytes, count)
}

fn collect_audio(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            collect_audio(&path, out);
        } else if is_audio(&path) {
            out.push(path);
        }
    }
}

/// An audio file, and not a macOS `._` resource fork.
pub fn is_audio(path: &Path) -> bool {
    let hidden = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("._"));
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase);
    !hidden && ext.is_some_and(|e| AUDIO_EXTS.contains(&e.as_str()))
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `folder/name`, or `folder/"name (2).ext"` etc. if it is taken.
pub fn unique_target(folder: &Path, name: &str) -> PathBuf {
    let name = Path::new(name);
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let ext = name
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut target = folder.join(name);
    let mut n = 2;
    while target.exists() {
        target = folder.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    target
}

/// Rename, or copy then delete when the target is on another disk.
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)?;
    fs::remove_file(from)
}

/// Length in seconds from the file's header (tags not read), 0 if it can't be read.
pub fn duration(path: &Path) -> f64 {
    use lofty::config::ParseOptions;
    use lofty::file::AudioFile;
    use lofty::probe::Probe;
    let read = || -> anyhow::Result<f64> {
        let file = Probe::open(path)?
            .options(ParseOptions::new().read_tags(false))
            .guess_file_type()?
            .read()?;
        Ok(file.properties().duration().as_secs_f64())
    };
    read().unwrap_or(0.0)
}

// ---- which library ---------------------------------------------------------

/// Where the app remembers which library folder to use.
#[derive(Debug, Serialize, Deserialize)]
struct AppConfig {
    library: PathBuf,
}

impl AppConfig {
    fn path() -> Option<PathBuf> {
        Some(
            dirs::config_dir()?
                .join("music_downloader")
                .join("config.json"),
        )
    }

    fn load() -> Self {
        Self::path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| AppConfig {
                library: dirs::audio_dir()
                    .or_else(dirs::home_dir)
                    .unwrap_or_default()
                    .join("MusicDownloader"),
            })
    }

    fn save(&self) -> anyhow::Result<()> {
        let path = Self::path().ok_or_else(|| anyhow::anyhow!("no config folder"))?;
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_skips_blanks_and_songs_already_listed() {
        let dir = std::env::temp_dir().join(format!("musicdl-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let list = dir.join("list.txt");
        write_list(&list, &["A - B".into()]).unwrap();
        let added = append_lines(
            &list,
            "A - B\n\n  C - D  \r\nhttps://youtu.be/x\n00:00\n001-a   --- b\n",
        )
        .unwrap();
        assert_eq!(added, 3);
        assert_eq!(
            read_list(&list),
            ["A - B", "C - D", "https://youtu.be/x", "a - b"]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_keep_songs_added_meanwhile() {
        let dir = std::env::temp_dir().join(format!("musicdl-list-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let list = dir.join("list.txt");
        write_list(&list, &["a".into(), "b".into()]).unwrap();
        append_lines(&list, "c").unwrap();
        append_lines(&list, "a").unwrap();
        remove_from_list(&list, "b").unwrap();
        assert_eq!(read_list(&list), ["a", "c"]);

        fs::write(dir.join("x.mp3"), "").unwrap();
        fs::write(dir.join("x (2).mp3"), "").unwrap();
        assert_eq!(unique_target(&dir, "x.mp3"), dir.join("x (3).mp3"));
        assert_eq!(unique_target(&dir, "y.mp3"), dir.join("y.mp3"));
        fs::remove_dir_all(dir).unwrap();
    }
}
