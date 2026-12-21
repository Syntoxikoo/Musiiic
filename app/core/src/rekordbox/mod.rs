//! Keep the main folder for songs that are in a Rekordbox playlist ("mise à
//! jour des dossiers").
//!
//! Songs in the main folder that are in no playlist move to the unsorted
//! folder. Songs in unsorted that have since been added to a playlist move
//! back. The Rekordbox database (and the tracks' analysis files) is updated to
//! match, so no track goes missing. Rekordbox tracks that still point to an old
//! location are relinked to their file first. Port of musicdl `sort.py`.

mod anlz;
mod db;
mod files;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

use crate::library::{file_name, move_file, unique_target};
use db::{Content, Db, FileUpdate, PathUpdate};
use files::{LibraryIndex, path_key};

pub struct SortOptions {
    pub main: PathBuf,
    pub unsorted: PathBuf,
    pub apply: bool,
    pub rekordbox_dir: Option<PathBuf>,
}

pub struct SortOutcome {
    pub summary: String,
    pub can_apply: bool,
}

/// `mp3/` for `/music/mp3`.
fn folder_label(dir: &Path) -> String {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    format!("{name}/")
}

/// `info` receives the progress lines, in the current language.
pub fn sort_by_playlist(opts: &SortOptions, info: &mut dyn FnMut(String)) -> Result<SortOutcome> {
    let main_dir = resolve(&opts.main);
    let unsorted_dir = resolve(&opts.unsorted);
    if opts.apply && db::rekordbox_running() {
        bail!("{}", t!("rekordbox.running"));
    }

    let (mut db, db_path) =
        open_rekordbox(opts.rekordbox_dir.as_deref(), opts.apply).map_err(|e| {
            anyhow!(
                "{}",
                t!("rekordbox.db_unreadable", error = format!("{e:#}"))
            )
        })?;
    let contents = db.contents()?;
    let playlists = db.playlist_ids()?;
    let playlist_ids: Vec<&str> = playlists.iter().map(String::as_str).collect();
    let in_playlist = db.songs_in(&playlist_ids)?;

    let plan = Plan::new(&contents, &in_playlist, &main_dir, &unsorted_dir)?;
    let to_unsorted = plan
        .moves
        .iter()
        .filter(|(_, to)| *to == unsorted_dir)
        .count();
    // One "label : value" fact per line ("label: value" in English): the app
    // shows them as a table.
    info(t!("rekordbox.tracks", count = contents.len()).into());
    info(t!("rekordbox.playlists", count = playlist_ids.len()).into());
    info(t!("rekordbox.in_playlist", count = in_playlist.len()).into());
    info(t!("rekordbox.to_relink", count = plan.relink.len()).into());
    let (main, unsorted) = (folder_label(&main_dir), folder_label(&unsorted_dir));
    info(
        t!(
            "rekordbox.to_unsorted",
            main = main,
            unsorted = unsorted,
            count = to_unsorted
        )
        .into(),
    );
    info(
        t!(
            "rekordbox.to_main",
            main = main,
            unsorted = unsorted,
            count = plan.moves.len() - to_unsorted
        )
        .into(),
    );
    if !plan.lost.is_empty() {
        info(t!("rekordbox.lost", count = plan.lost.len()).into());
    }

    if !opts.apply {
        let changes = plan.moves.len() + plan.relink.len();
        return Ok(SortOutcome {
            summary: match changes {
                1 => t!("rekordbox.changes_one"),
                n => t!("rekordbox.changes_other", count = n),
            }
            .into(),
            can_apply: changes > 0,
        });
    }

    // Rekordbox keeps its own backups too, but take one we control
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M%S");
    let backup = db_path.with_file_name(format!("master.before-sort-{stamp}.db"));
    copy_with_mtime(&db_path, &backup).context(t!("rekordbox.backup"))?;

    let share_dir = db_path.parent().unwrap_or(Path::new("")).join("share");
    let mut done = Done::default();
    let result = apply(
        &mut db,
        &contents,
        &plan,
        &main_dir,
        &unsorted_dir,
        &share_dir,
        &mut done,
    );
    if result.is_err() {
        done.undo();
    }
    result?;
    Ok(SortOutcome {
        summary: match plan.moves.len() {
            1 => t!("rekordbox.moved_one", backup = file_name(&backup)),
            n => t!(
                "rekordbox.moved_other",
                count = n,
                backup = file_name(&backup)
            ),
        }
        .into(),
        can_apply: false,
    })
}

/// A song file whose audio was replaced by a better copy, at the same path.
pub struct ReplacedFile {
    pub path: PathBuf,
    pub file_size: u64,
    pub bit_rate: u32,
    pub sample_rate: u32,
    /// Only for the lossless formats: Rekordbox keeps 16 for the others.
    pub bit_depth: Option<u32>,
    pub length_s: u32,
}

/// Whether there is a Rekordbox database to keep up to date when songs are
/// replaced; an error while Rekordbox is open, since files must not change
/// under it.
pub fn ready_to_replace(rekordbox_dir: Option<&Path>) -> Result<bool> {
    let path = match rekordbox_dir {
        Some(dir) => dir.join("master.db"),
        None => match db::default_db_path() {
            Ok(path) => path,
            Err(_) => return Ok(false),
        },
    };
    if !path.is_file() {
        return Ok(false);
    }
    if db::rekordbox_running() {
        bail!("{}", t!("rekordbox.running"));
    }
    Ok(true)
}

/// Write the new size, bitrate, sample rate and length of replaced files
/// into the Rekordbox tracks that point to them. Their path doesn't change,
/// so their cues, playlists and analysis stay as they are. A copy of
/// master.db is kept first. Returns how many tracks were updated.
pub fn sync_replaced(rekordbox_dir: Option<&Path>, files: &[ReplacedFile]) -> Result<usize> {
    if db::rekordbox_running() {
        bail!("{}", t!("rekordbox.running"));
    }
    let (mut db, db_path) = open_rekordbox(rekordbox_dir, true).map_err(|e| {
        anyhow!(
            "{}",
            t!("rekordbox.db_unreadable", error = format!("{e:#}"))
        )
    })?;
    let by_path: HashMap<String, &ReplacedFile> = files
        .iter()
        .map(|f| (path_key(&resolve(&f.path)), f))
        .collect();
    let updates: Vec<FileUpdate> = db
        .contents()?
        .into_iter()
        .filter_map(|c| {
            let path: PathBuf = Path::new(&c.folder_path).components().collect();
            let file = by_path.get(&path_key(&path))?;
            Some(FileUpdate {
                id: c.id,
                file_size: file.file_size as i64,
                bit_rate: file.bit_rate.into(),
                sample_rate: file.sample_rate.into(),
                bit_depth: file.bit_depth.map(i64::from),
                length: file.length_s.into(),
            })
        })
        .collect();
    if updates.is_empty() {
        return Ok(0);
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M%S");
    let backup = db_path.with_file_name(format!("master.before-upgrade-{stamp}.db"));
    copy_with_mtime(&db_path, &backup).context(t!("rekordbox.backup"))?;
    db.update_files(&updates)?;
    Ok(updates.len())
}

fn open_rekordbox(dir: Option<&Path>, write: bool) -> Result<(Db, PathBuf)> {
    let path = match dir {
        Some(dir) => dir.join("master.db"),
        None => db::default_db_path()?,
    };
    Ok((Db::open(&path, write)?, path))
}

struct Plan {
    /// Tracks whose Rekordbox path is out of date, with their file.
    relink: Vec<(usize, PathBuf)>,
    /// File → target folder.
    moves: Vec<(PathBuf, PathBuf)>,
    /// Playlist tracks with no file in the library.
    lost: Vec<usize>,
    /// File key → the tracks pointing to it.
    entries_of: HashMap<String, Vec<usize>>,
}

impl Plan {
    fn new(
        contents: &[Content],
        in_playlist: &HashSet<Option<String>>,
        main_dir: &Path,
        unsorted_dir: &Path,
    ) -> Result<Self> {
        // 1. Link every Rekordbox track to its file in the library (if it has one)
        let index = LibraryIndex::scan(&[main_dir, unsorted_dir])?;
        let mut durations: HashMap<PathBuf, f64> = HashMap::new();
        let mut duration = |p: &Path| {
            *durations
                .entry(p.to_path_buf())
                .or_insert_with(|| crate::library::duration(p))
        };
        let mut file_of = Vec::with_capacity(contents.len());
        let mut relink = Vec::new();
        for (i, c) in contents.iter().enumerate() {
            let current: PathBuf = Path::new(&c.folder_path).components().collect();
            if current.exists() {
                file_of.push(Some(current));
                continue;
            }
            let found = files::find_file(&c.folder_path, c.length, &index, &mut duration);
            if let Some(f) = &found {
                relink.push((i, f.clone()));
            }
            file_of.push(found);
        }

        // 2. A file is "in a playlist" if any of its Rekordbox entries is
        let listed = |i: usize| in_playlist.contains(&Some(contents[i].id.clone()));
        let mut playlisted = HashSet::new();
        let mut entries_of: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, f) in file_of.iter().enumerate() {
            if let Some(f) = f {
                let k = path_key(f);
                if listed(i) {
                    playlisted.insert(k.clone());
                }
                entries_of.entry(k).or_default().push(i);
            }
        }

        let moves = index
            .files()
            .filter_map(|f| {
                let wanted = if playlisted.contains(&path_key(f)) {
                    main_dir
                } else {
                    unsorted_dir
                };
                (f.parent() != Some(wanted)).then(|| (f.clone(), wanted.to_path_buf()))
            })
            .collect();
        let lost = (0..contents.len())
            .filter(|&i| file_of[i].is_none() && listed(i))
            .collect();
        Ok(Self {
            relink,
            moves,
            lost,
            entries_of,
        })
    }
}

/// What `apply` changed on disk, so that a failure can put it back.
#[derive(Default)]
struct Done {
    moved: Vec<(PathBuf, PathBuf)>,
    anlz_written: Vec<(PathBuf, Vec<u8>)>,
}

impl Done {
    fn undo(&mut self) {
        for (path, original) in self.anlz_written.drain(..) {
            let _ = fs::write(path, original);
        }
        for (from, to) in self.moved.drain(..).rev() {
            let _ = move_file(&to, &from);
        }
    }
}

fn apply(
    db: &mut Db,
    contents: &[Content],
    plan: &Plan,
    main_dir: &Path,
    unsorted_dir: &Path,
    share_dir: &Path,
    done: &mut Done,
) -> Result<()> {
    let mut new_path: Vec<(usize, PathBuf)> = plan.relink.clone();
    let mut slot: HashMap<usize, usize> = new_path
        .iter()
        .enumerate()
        .map(|(s, (c, _))| (*c, s))
        .collect();

    for dir in [unsorted_dir, main_dir] {
        if let Err(e) = fs::create_dir(dir)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e).with_context(|| t!("rekordbox.create_dir", path = dir.display()));
        }
    }
    for (f, folder) in &plan.moves {
        let target = unique_target(folder, &file_name(f));
        move_file(f, &target).with_context(|| t!("rekordbox.move", path = f.display()))?;
        done.moved.push((f.clone(), target.clone()));
        for &c in plan.entries_of.get(&path_key(f)).into_iter().flatten() {
            match slot.get(&c) {
                Some(&s) => new_path[s].1 = target.clone(),
                None => {
                    slot.insert(c, new_path.len());
                    new_path.push((c, target.clone()));
                }
            }
        }
    }
    if db::rekordbox_running() {
        bail!("{}", t!("rekordbox.running"));
    }

    let mut updates = Vec::with_capacity(new_path.len());
    let mut anlz_writes = Vec::new();
    for (c, path) in &new_path {
        let c = &contents[*c];
        let posix = to_posix(&path.to_string_lossy());
        let name = posix.rsplit('/').next().unwrap_or_default().to_owned();
        let dir = anlz::anlz_dir(share_dir, &c.analysis_data_path);
        let update = if dir.is_dir() {
            for file in anlz::anlz_files(&dir)? {
                let data = fs::read(&file)?;
                let new = anlz::with_path(&data, &posix)
                    .with_context(|| format!("{}", file.display()))?;
                anlz_writes.push((file, data, new));
            }
            let org_matches = c
                .org_folder_path
                .as_deref()
                .is_some_and(|o| to_posix(o) == to_posix(&c.folder_path));
            let renamed = c.file_name_l.as_deref() != Some(name.as_str());
            PathUpdate {
                id: c.id.clone(),
                changes: 1 + i64::from(org_matches) + i64::from(renamed),
                org_folder_path: org_matches.then(|| posix.clone()),
                folder_path: posix,
                file_name_l: name,
            }
        } else {
            // never analysed: only the database knows the path
            PathUpdate {
                id: c.id.clone(),
                changes: 2,
                org_folder_path: None,
                folder_path: posix,
                file_name_l: name,
            }
        };
        updates.push(update);
    }

    db.update_paths(&updates, || {
        for (file, original, new) in anlz_writes {
            fs::write(&file, new).with_context(|| t!("rekordbox.write", path = file.display()))?;
            done.anlz_written.push((file, original));
        }
        Ok(())
    })?;
    done.moved.clear();
    done.anlz_written.clear();
    Ok(())
}

fn to_posix(path: &str) -> String {
    path.replace('\\', "/")
}

fn resolve(p: &Path) -> PathBuf {
    if !cfg!(windows)
        && let Ok(c) = p.canonicalize()
    {
        return c;
    }
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

fn copy_with_mtime(from: &Path, to: &Path) -> Result<()> {
    fs::copy(from, to)?;
    let modified = fs::metadata(from)?.modified()?;
    fs::File::options()
        .write(true)
        .open(to)?
        .set_modified(modified)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_database_is_a_french_error() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SortOptions {
            main: dir.path().join("in-play"),
            unsorted: dir.path().join("unsorted"),
            apply: false,
            rekordbox_dir: Some(dir.path().to_path_buf()),
        };
        crate::set_language("fr");
        let err = sort_by_playlist(&opts, &mut |_| {})
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.starts_with("Base Rekordbox introuvable ou illisible ("),
            "{err}"
        );
    }

    #[test]
    fn a_replaced_file_updates_its_tracks_and_nothing_else() {
        if db::rekordbox_running() {
            eprintln!("Rekordbox is open: skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let rb = dir.path().join("rb");
        fs::create_dir(&rb).unwrap();
        let master = rb.join("master.db");
        db::create_for_test(&master, 100).unwrap();
        let song = dir.path().join("in-play").join("Song.mp3");
        fs::create_dir_all(song.parent().unwrap()).unwrap();
        fs::write(&song, b"").unwrap();
        let song_path = to_posix(&resolve(&song).to_string_lossy());
        db::execute_for_test(
            &master,
            &format!(
                "INSERT INTO djmdContent (ID, FolderPath, FileNameL, Length, BitRate, BitDepth,
                    FileSize, SampleRate, rb_local_usn)
                 VALUES ('1', '{song_path}', 'Song.mp3', 200, 128, 16, 3200000, 44100, 7),
                        ('2', '/elsewhere/Other.mp3', 'Other.mp3', 100, 128, 16, 1600000, 44100, 8);"
            ),
        )
        .unwrap();

        let replaced = ReplacedFile {
            path: song.clone(),
            file_size: 8_000_000,
            bit_rate: 320,
            sample_rate: 44_100,
            bit_depth: None,
            length_s: 200,
        };
        assert_eq!(sync_replaced(Some(&rb), &[replaced]).unwrap(), 1);

        let rows = db::query_for_test(
            &master,
            "SELECT ID, FolderPath, FileSize, BitRate, BitDepth, SampleRate, Length, rb_local_usn,
                    updated_at IS NOT NULL
             FROM djmdContent ORDER BY ID",
        )
        .unwrap();
        assert_eq!(
            rows,
            [
                [
                    "1", &song_path, "8000000", "320", "16", "44100", "200", "104", "1"
                ],
                [
                    "2",
                    "/elsewhere/Other.mp3",
                    "1600000",
                    "128",
                    "16",
                    "44100",
                    "100",
                    "8",
                    "0"
                ],
            ]
        );
        let count = db::query_for_test(
            &master,
            "SELECT int_1 FROM agentRegistry WHERE registry_id = 'localUpdateCount'",
        )
        .unwrap();
        assert_eq!(count, [["104"]]);
        let backups = fs::read_dir(&rb)
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("master.before-upgrade-")
            })
            .count();
        assert_eq!(backups, 1);
    }

    #[test]
    fn no_track_for_the_file_changes_nothing() {
        if db::rekordbox_running() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        db::create_for_test(&dir.path().join("master.db"), 5).unwrap();
        let replaced = ReplacedFile {
            path: dir.path().join("Song.mp3"),
            file_size: 1,
            bit_rate: 320,
            sample_rate: 44_100,
            bit_depth: None,
            length_s: 1,
        };
        assert_eq!(sync_replaced(Some(dir.path()), &[replaced]).unwrap(), 0);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "no backup");
    }

    #[test]
    fn unreadable_database_is_a_french_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("master.db"), b"not a database").unwrap();
        let opts = SortOptions {
            main: dir.path().join("in-play"),
            unsorted: dir.path().join("unsorted"),
            apply: false,
            rekordbox_dir: Some(dir.path().to_path_buf()),
        };
        crate::set_language("fr");
        let err = sort_by_playlist(&opts, &mut |_| {})
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.starts_with("Base Rekordbox introuvable ou illisible ("),
            "{err}"
        );
    }
}
