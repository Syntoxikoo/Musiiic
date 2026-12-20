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
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const AUDIO_EXTS: &[&str] = &[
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

pub fn to_download_list() -> PathBuf {
    app_dir().join(TO_DOWNLOAD)
}

pub fn to_redownload_list() -> PathBuf {
    app_dir().join(TO_REDOWNLOAD)
}

const TO_DOWNLOAD: &str = "song_to_download.txt";
const TO_REDOWNLOAD: &str = "songs_to_redownload.txt";

/// The lists used to live in the library folder: merge any left there into
/// the app's lists, then remove them.
pub fn adopt_old_lists(root: &Path) -> std::io::Result<()> {
    adopt_list(&root.join(TO_DOWNLOAD), &to_download_list())?;
    adopt_list(&root.join(TO_REDOWNLOAD), &to_redownload_list())
}

fn adopt_list(old: &Path, new: &Path) -> std::io::Result<()> {
    if !old.is_file() {
        return Ok(());
    }
    if let Some(dir) = new.parent() {
        fs::create_dir_all(dir)?;
    }
    append_lines(new, &fs::read_to_string(old)?)?;
    fs::remove_file(old)
}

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

pub fn read_list(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

pub fn write_list(path: &Path, items: &[String]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text: String = items.iter().map(|i| format!("{i}\n")).collect();
    fs::write(path, text)
}

/// Read the list again rather than keep a copy: the UI may have added songs meanwhile.
pub fn remove_from_list(path: &Path, item: &str) -> std::io::Result<()> {
    let items: Vec<String> = read_list(path).into_iter().filter(|i| i != item).collect();
    write_list(path, &items)
}

pub fn add_to_list(path: &Path, item: &str) -> std::io::Result<()> {
    append_lines(path, item).map(drop)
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

/// Length in seconds from the file's header, 0 if it can't be read.
pub fn duration(path: &Path) -> f64 {
    use lofty::file::AudioFile;
    lofty::read_from_path(path)
        .map(|f| f.properties().duration().as_secs_f64())
        .unwrap_or(0.0)
}

/// Add the non-empty lines of `text` that aren't in the list yet; returns how many.
pub fn append_lines(path: &Path, text: &str) -> std::io::Result<usize> {
    let mut items = read_list(path);
    let before = items.len();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !items.iter().any(|i| i == line) {
            items.push(line.to_string());
        }
    }
    write_list(path, &items)?;
    Ok(items.len() - before)
}

/// Where the app remembers which library folder to use.
#[derive(Debug, Serialize, Deserialize)]
pub struct AppConfig {
    pub library: PathBuf,
}

impl AppConfig {
    fn path() -> Option<PathBuf> {
        Some(
            dirs::config_dir()?
                .join("music_downloader")
                .join("config.json"),
        )
    }

    pub fn load() -> Self {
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

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::path().ok_or_else(|| anyhow::anyhow!("no config folder"))?;
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

/// "12,3 Go": metric (1 Go = 10⁹ octets), French decimal comma.
pub fn format_size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 {
        format!("{gb:.1} Go").replace('.', ",")
    } else {
        format!("{:.0} Mo", bytes as f64 / 1e6)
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
        let added = append_lines(&list, "A - B\n\n  C - D  \r\nhttps://youtu.be/x\n").unwrap();
        assert_eq!(added, 2);
        assert_eq!(read_list(&list), ["A - B", "C - D", "https://youtu.be/x"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_keep_songs_added_meanwhile() {
        let dir = std::env::temp_dir().join(format!("musicdl-list-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let list = dir.join("list.txt");
        write_list(&list, &["a".into(), "b".into()]).unwrap();
        add_to_list(&list, "c").unwrap();
        add_to_list(&list, "a").unwrap();
        remove_from_list(&list, "b").unwrap();
        assert_eq!(read_list(&list), ["a", "c"]);

        fs::write(dir.join("x.mp3"), "").unwrap();
        fs::write(dir.join("x (2).mp3"), "").unwrap();
        assert_eq!(unique_target(&dir, "x.mp3"), dir.join("x (3).mp3"));
        assert_eq!(unique_target(&dir, "y.mp3"), dir.join("y.mp3"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_lists_merge_into_the_app_lists() {
        let dir = std::env::temp_dir().join(format!("musicdl-adopt-{}", std::process::id()));
        let (old, new) = (dir.join("library/list.txt"), dir.join("app/list.txt"));
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        write_list(&old, &["a".into(), "b".into()]).unwrap();
        adopt_list(&old, &new).unwrap(); // creates the app folder
        assert!(!old.exists());
        write_list(&old, &["b".into(), "c".into()]).unwrap();
        adopt_list(&old, &new).unwrap();
        assert_eq!(read_list(&new), ["a", "b", "c"]);
        adopt_list(&old, &new).unwrap(); // nothing left: no-op
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sizes_are_metric() {
        assert_eq!(format_size(12_340_000_000), "12,3 Go");
        assert_eq!(format_size(456_000_000), "456 Mo");
    }
}
