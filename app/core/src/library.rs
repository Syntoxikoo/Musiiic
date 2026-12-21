//! Where things live: the app's own folder and the music library folder.
//!
//! ```text
//! <app folder>/                ~/Library/Application Support/musiiic,
//!                              %LOCALAPPDATA%\musiiic
//!     settings.json            the app's settings (see settings.rs)
//!     song_to_download.txt     one search ("Artist - Title") or URL per line
//!     songs_to_redownload.txt  the ones that failed
//!     bin/                     yt-dlp and ffmpeg (see tools.rs)
//!
//! <library>/
//!     in-play/                 songs in a Rekordbox playlist (and new downloads);
//!                              its name is a setting (`main_folder`)
//!     unsorted/                songs in no playlist
//!     duplicates/              exact duplicates moved out by the duplicate scan
//!     replaced/                songs a better copy took the place of (see upgrade.rs)
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::titles::clean_query;

const AUDIO_EXTS: &[&str] = &[
    "mp3", "wav", "flac", "m4a", "aiff", "aif", "ogg", "aac", "opus",
];

/// The main folder's name when none is set.
pub const DEFAULT_MAIN_FOLDER: &str = "in-play";
const UNSORTED: &str = "unsorted";
const DUPLICATES: &str = "duplicates";
const REPLACED: &str = "replaced";

#[derive(Debug, Clone)]
pub struct Library {
    pub root: PathBuf,
    /// The name of the folder in `root` for songs in a playlist (and new downloads).
    pub main_folder: String,
}

#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub bytes: u64,
    pub in_playlists: usize,
    pub unsorted: usize,
}

impl Library {
    /// The folder chosen last time, or `<Music>/Musiiic`.
    pub fn last_used() -> PathBuf {
        AppConfig::load().library
    }

    /// `main_folder` as the main folder, or `in-play` if it isn't a usable name.
    pub fn new(root: PathBuf, main_folder: &str) -> Self {
        let main_folder =
            folder_name(main_folder).unwrap_or_else(|| DEFAULT_MAIN_FOLDER.to_string());
        Library { root, main_folder }
    }

    /// Use this folder from now on: create it and remember it for next time.
    /// The library is usable even when one of these fails: returns the
    /// problems to show.
    pub fn open(root: PathBuf, main_folder: &str) -> (Self, Vec<String>) {
        let lib = Library::new(root, main_folder);
        let mut problems = Vec::new();
        if let Err(e) = fs::create_dir_all(lib.main()) {
            problems.push(
                t!(
                    "library.create_failed",
                    path = lib.root.display(),
                    error = e
                )
                .into(),
            );
        }
        let config = AppConfig {
            library: lib.root.clone(),
        };
        if let Err(e) = config.save() {
            problems.push(t!("library.config_not_saved", error = e).into());
        }
        (lib, problems)
    }

    pub fn main(&self) -> PathBuf {
        self.root.join(&self.main_folder)
    }

    pub fn unsorted(&self) -> PathBuf {
        self.root.join(UNSORTED)
    }

    pub fn duplicates(&self) -> PathBuf {
        self.root.join(DUPLICATES)
    }

    /// Where a song goes when a better copy takes its place.
    pub fn replaced(&self) -> PathBuf {
        self.root.join(REPLACED)
    }

    /// The folders in the library that could be the main one, sorted:
    /// not unsorted/, duplicates/, replaced/ or a hidden one.
    pub fn folders(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| folder_name(&e.file_name().to_string_lossy()))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    /// Every audio file in the main folder and unsorted/, recursively.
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
/// `$MUSIIIC_DATA`, or `<local data dir>/musiiic`.
pub fn app_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MUSIIIC_DATA") {
        return dir.into();
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("musiiic")
}

/// `text` as a main folder name: one folder, not hidden, and not one the
/// library already uses for something else. A trailing `/` is dropped.
pub fn folder_name(text: &str) -> Option<String> {
    let name = text.trim().trim_end_matches(['/', '\\']);
    let usable = !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && ![UNSORTED, DUPLICATES, REPLACED].contains(&name);
    usable.then(|| name.to_string())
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
        Some(dirs::config_dir()?.join("musiiic").join("config.json"))
    }

    fn load() -> Self {
        Self::path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| AppConfig {
                library: dirs::audio_dir()
                    .or_else(dirs::home_dir)
                    .unwrap_or_default()
                    .join("Musiiic"),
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
        let dir = std::env::temp_dir().join(format!("musiiic-test-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("musiiic-list-{}", std::process::id()));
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

    #[test]
    fn main_folder_is_one_plain_folder() {
        assert_eq!(folder_name(" mp3/ ").as_deref(), Some("mp3"));
        for bad in [
            "",
            "  ",
            ".",
            "..",
            ".hidden",
            "a/b",
            "unsorted",
            "duplicates",
        ] {
            assert_eq!(folder_name(bad), None, "{bad:?}");
        }
        let lib = Library::new("/m".into(), "a/b");
        assert_eq!(lib.main(), Path::new("/m").join(DEFAULT_MAIN_FOLDER));
    }

    #[test]
    fn folders_leaves_out_the_other_library_folders() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["mp3", "in-play", "unsorted", "duplicates", ".git", "Sets"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        fs::write(dir.path().join("notes.txt"), "").unwrap();
        let lib = Library::new(dir.path().to_path_buf(), "mp3");
        assert_eq!(lib.folders(), ["in-play", "mp3", "Sets"]);
    }
}
