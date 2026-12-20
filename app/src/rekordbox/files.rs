//! The music folders: matching Rekordbox tracks to files and moving files.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use lofty::config::ParseOptions;
use lofty::file::AudioFile;
use lofty::probe::Probe;
use unicode_normalization::UnicodeNormalization;

pub const AUDIO_EXTS: &[&str] = &[
    ".mp3", ".wav", ".flac", ".m4a", ".aiff", ".aif", ".ogg", ".aac", ".opus",
];

const SAME_SONG_TOLERANCE_S: f64 = 2.0;

pub fn key(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

/// Key of a whole path, so that the same file compares equal whatever the slashes.
pub fn path_key(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) {
        key(&s.replace('/', "\\"))
    } else {
        key(&s)
    }
}

/// `(stem, suffix)` with Python's `PurePath.stem` / `.suffix` rules.
pub fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

pub fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Audio files of the library folders, grouped by lowercase filename in the
/// order the names were first seen.
#[derive(Default)]
pub struct LibraryIndex {
    groups: Vec<(String, Vec<PathBuf>)>,
    pos: HashMap<String, usize>,
}

impl LibraryIndex {
    pub fn scan(folders: &[&Path]) -> io::Result<Self> {
        let mut index = Self::default();
        for folder in folders.iter().filter(|f| f.is_dir()) {
            for entry in fs::read_dir(folder)? {
                let name = entry?.file_name().to_string_lossy().into_owned();
                let ext = split_name(&name).1.to_lowercase();
                if AUDIO_EXTS.contains(&ext.as_str()) && !name.starts_with("._") {
                    index.insert(folder.join(&name));
                }
            }
        }
        Ok(index)
    }

    pub fn insert(&mut self, path: PathBuf) {
        let k = key(&file_name(&path));
        match self.pos.get(&k) {
            Some(&i) => self.groups[i].1.push(path),
            None => {
                self.pos.insert(k.clone(), self.groups.len());
                self.groups.push((k, vec![path]));
            }
        }
    }

    pub fn get(&self, k: &str) -> &[PathBuf] {
        self.pos.get(k).map_or(&[], |&i| &self.groups[i].1)
    }

    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.groups.iter().flat_map(|(_, files)| files)
    }
}

/// The file a Rekordbox track belongs to, or None.
///
/// Matches by filename, also accepting "Name (suffix).mp3" (songs renamed
/// because another song had the same name), and by duration so that two
/// different songs sharing a name are not confused.
pub fn find_file(
    folder_path: &str,
    length: i64,
    index: &LibraryIndex,
    duration: &mut dyn FnMut(&Path) -> f64,
) -> Option<PathBuf> {
    let old_name = file_name(Path::new(folder_path));
    let (stem, suffix) = split_name(&old_name);
    let (stem, suffix) = (key(stem), key(suffix));
    let exact = format!("{stem}{suffix}");
    let variant = format!("{stem} (");

    let mut candidates: Vec<&PathBuf> = index.get(&exact).iter().collect();
    for (k, files) in &index.groups {
        if k.starts_with(&variant) && k.ends_with(&suffix) {
            candidates.extend(files);
        }
    }
    candidates
        .retain(|p| length == 0 || (duration(p) - length as f64).abs() <= SAME_SONG_TOLERANCE_S);
    candidates.sort_by_key(|p| key(&file_name(p)) != exact);
    candidates.first().map(|p| (*p).clone())
}

/// Audio duration in seconds, 0 when the file cannot be read.
pub fn duration(path: &Path) -> f64 {
    let read = || -> anyhow::Result<f64> {
        let file = Probe::open(path)?
            .options(ParseOptions::new().read_tags(false))
            .guess_file_type()?
            .read()?;
        Ok(file.properties().duration().as_secs_f64())
    };
    read().unwrap_or(0.0)
}

/// `folder/name`, or `folder/"name (2).ext"` etc. if it is taken.
pub fn unique_target(folder: &Path, name: &str) -> PathBuf {
    let (stem, suffix) = split_name(name);
    let mut target = folder.join(name);
    let mut n = 2;
    while target.exists() {
        target = folder.join(format!("{stem} ({n}){suffix}"));
        n += 1;
    }
    target
}

/// Rename, or copy then delete when the target is on another volume.
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)?;
    fs::remove_file(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index_of(paths: &[&str]) -> LibraryIndex {
        let mut index = LibraryIndex::default();
        for p in paths {
            index.insert(PathBuf::from(p));
        }
        index
    }

    fn durations<'a>(table: &'a [(&'a str, f64)]) -> impl FnMut(&Path) -> f64 + 'a {
        move |p| {
            table
                .iter()
                .find(|(n, _)| Path::new(n) == p)
                .map_or(0.0, |(_, d)| *d)
        }
    }

    #[test]
    fn split_name_follows_python() {
        assert_eq!(split_name("a.b.mp3"), ("a.b", ".mp3"));
        assert_eq!(split_name(".mp3"), (".mp3", ""));
        assert_eq!(split_name("a."), ("a.", ""));
        assert_eq!(split_name("..mp3"), (".", ".mp3"));
        assert_eq!(split_name("a"), ("a", ""));
    }

    #[test]
    fn key_is_nfc_and_lowercase() {
        assert_eq!(key("Cafe\u{301}.MP3"), key("café.mp3"));
    }

    #[test]
    fn finds_exact_name_case_insensitively() {
        let index = index_of(&["/m/mp3/Song.MP3", "/m/mp3/Other.mp3"]);
        let found = find_file("/old/song.mp3", 0, &index, &mut |_| 0.0);
        assert_eq!(found, Some(PathBuf::from("/m/mp3/Song.MP3")));
    }

    #[test]
    fn finds_numbered_variant_and_prefers_exact_name() {
        let index = index_of(&["/m/u/Song (2).mp3", "/m/mp3/Song.mp3", "/m/u/Song (3).wav"]);
        let table = [("/m/u/Song (2).mp3", 200.0), ("/m/mp3/Song.mp3", 200.5)];
        let found = find_file("/old/Song.mp3", 200, &index, &mut durations(&table));
        assert_eq!(found, Some(PathBuf::from("/m/mp3/Song.mp3")));
    }

    #[test]
    fn duration_tells_same_named_songs_apart() {
        let index = index_of(&["/m/mp3/Song.mp3", "/m/u/Song (2).mp3"]);
        let table = [("/m/mp3/Song.mp3", 100.0), ("/m/u/Song (2).mp3", 241.9)];
        let found = find_file("/old/Song.mp3", 240, &index, &mut durations(&table));
        assert_eq!(found, Some(PathBuf::from("/m/u/Song (2).mp3")));

        let table = [("/m/mp3/Song.mp3", 100.0), ("/m/u/Song (2).mp3", 242.1)];
        assert_eq!(
            find_file("/old/Song.mp3", 240, &index, &mut durations(&table)),
            None
        );
    }

    #[test]
    fn unknown_length_accepts_any_duration() {
        let index = index_of(&["/m/u/Song (2).mp3"]);
        let found = find_file("/old/Song.mp3", 0, &index, &mut |_| 999.0);
        assert_eq!(found, Some(PathBuf::from("/m/u/Song (2).mp3")));
    }

    #[test]
    fn variant_needs_same_extension_and_space_paren() {
        let index = index_of(&[
            "/m/u/Song (2).wav",
            "/m/u/Song(2).mp3",
            "/m/u/Songs (2).mp3",
        ]);
        assert_eq!(find_file("/old/Song.mp3", 0, &index, &mut |_| 0.0), None);
    }

    #[test]
    fn unique_target_picks_next_free_number() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            unique_target(dir.path(), "Song.mp3"),
            dir.path().join("Song.mp3")
        );
        fs::write(dir.path().join("Song.mp3"), b"").unwrap();
        fs::write(dir.path().join("Song (2).mp3"), b"").unwrap();
        assert_eq!(
            unique_target(dir.path(), "Song.mp3"),
            dir.path().join("Song (3).mp3")
        );
    }

    #[test]
    fn scan_skips_non_audio_and_resource_forks() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.MP3", "._a.mp3", "b.txt", "c.flac"] {
            fs::write(dir.path().join(name), b"").unwrap();
        }
        let index = LibraryIndex::scan(&[dir.path(), &dir.path().join("missing")]).unwrap();
        let mut names: Vec<_> = index.files().map(|p| file_name(p)).collect();
        names.sort();
        assert_eq!(names, ["a.MP3", "c.flac"]);
    }
}
