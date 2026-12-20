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

use db::{Content, Db, PathUpdate};
use files::{LibraryIndex, file_name, path_key};

pub struct SortOptions {
    pub main: PathBuf,
    pub unsorted: PathBuf,
    pub apply: bool,
    pub ignore: Vec<String>,
    pub rekordbox_dir: Option<PathBuf>,
}

pub struct SortOutcome {
    pub summary: String,
    pub can_apply: bool,
}

const RUNNING: &str = "Rekordbox est ouvert : fermez-le puis relancez.";

/// `info` receives the French progress lines.
pub fn sort_by_playlist(opts: &SortOptions, info: &mut dyn FnMut(String)) -> Result<SortOutcome> {
    let main_dir = resolve(&opts.main);
    let unsorted_dir = resolve(&opts.unsorted);
    if opts.apply && db::rekordbox_running() {
        bail!(RUNNING);
    }

    let (mut db, db_path) = open_rekordbox(opts.rekordbox_dir.as_deref(), opts.apply)
        .map_err(|e| anyhow!("Base Rekordbox introuvable ou illisible ({e:#})"))?;
    let contents = db.contents()?;
    let all_playlists = db.playlists()?;
    let names: HashSet<&str> = all_playlists
        .iter()
        .filter_map(|p| p.name.as_deref())
        .collect();
    let mut unknown: Vec<&str> = opts
        .ignore
        .iter()
        .map(String::as_str)
        .filter(|n| !names.contains(n))
        .collect();
    if !unknown.is_empty() {
        unknown.sort();
        unknown.dedup();
        bail!("Aucune playlist nommée : {}", unknown.join(", "));
    }
    let playlist_ids: Vec<&str> = all_playlists
        .iter()
        .filter(|p| p.name.as_ref().is_none_or(|n| !opts.ignore.contains(n)))
        .map(|p| p.id.as_str())
        .collect();
    let in_playlist = db.songs_in(&playlist_ids)?;

    let plan = Plan::new(&contents, &in_playlist, &main_dir, &unsorted_dir)?;
    let to_unsorted = plan
        .moves
        .iter()
        .filter(|(_, to)| *to == unsorted_dir)
        .count();
    info(format!(
        "Rekordbox : {} morceaux, {} playlists, {} morceaux dans une playlist",
        contents.len(),
        playlist_ids.len(),
        in_playlist.len()
    ));
    info(format!(
        "Chemins Rekordbox à corriger : {}",
        plan.relink.len()
    ));
    info(format!(
        "mp3/ → unsorted/ (dans aucune playlist) : {to_unsorted}"
    ));
    info(format!(
        "unsorted/ → mp3/ (ajoutés à une playlist) : {}",
        plan.moves.len() - to_unsorted
    ));
    if !plan.lost.is_empty() {
        info(format!(
            "Morceaux de playlist sans fichier dans la bibliothèque (ignorés) : {}",
            plan.lost.len()
        ));
    }

    if !opts.apply {
        let changes = plan.moves.len() + plan.relink.len();
        return Ok(SortOutcome {
            summary: format!("{changes} changement(s) à appliquer"),
            can_apply: changes > 0,
        });
    }

    // Rekordbox keeps its own backups too, but take one we control
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M%S");
    let backup = db_path.with_file_name(format!("master.before-sort-{stamp}.db"));
    copy_with_mtime(&db_path, &backup).context("sauvegarde de master.db")?;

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
        summary: format!(
            "{} morceau(x) déplacé(s). Sauvegarde Rekordbox : {}",
            plan.moves.len(),
            file_name(&backup)
        ),
        can_apply: false,
    })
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
                .or_insert_with(|| files::duration(p))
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
            let _ = files::move_file(&to, &from);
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
            return Err(e).with_context(|| format!("création de {}", dir.display()));
        }
    }
    for (f, folder) in &plan.moves {
        let target = files::unique_target(folder, &file_name(f));
        files::move_file(f, &target).with_context(|| format!("déplacement de {}", f.display()))?;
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
        bail!(RUNNING);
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
            fs::write(&file, new).with_context(|| format!("écriture de {}", file.display()))?;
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
            main: dir.path().join("mp3"),
            unsorted: dir.path().join("unsorted"),
            apply: false,
            ignore: vec![],
            rekordbox_dir: Some(dir.path().to_path_buf()),
        };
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
    fn unreadable_database_is_a_french_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("master.db"), b"not a database").unwrap();
        let opts = SortOptions {
            main: dir.path().join("mp3"),
            unsorted: dir.path().join("unsorted"),
            apply: false,
            ignore: vec![],
            rekordbox_dir: Some(dir.path().to_path_buf()),
        };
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
