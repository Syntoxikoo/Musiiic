//! Rekordbox 6/7 `master.db`: the reads and the path update the sort needs,
//! written the way pyrekordbox writes them.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

/// The SQLCipher key, obfuscated the same way as in pyrekordbox.
const BLOB: &[u8] =
    br#"PN_Pq^*N>(JYe*u^8;Yg76HuZ<mR13S?=>)b9;DpoTXV(6ItkU`}8*m6tx_I{Solh_N#dfe{v="#;
const BLOB_KEY: &[u8] = b"657f48f84c437cc1";

pub struct Content {
    pub id: String,
    pub folder_path: String,
    pub length: i64,
    pub analysis_data_path: String,
    pub org_folder_path: Option<String>,
    pub file_name_l: Option<String>,
}

/// New path of one track. `changes` is how many attribute assignments
/// pyrekordbox records for it: each one consumes a local USN.
pub struct PathUpdate {
    pub id: String,
    pub folder_path: String,
    pub file_name_l: String,
    pub org_folder_path: Option<String>,
    pub changes: i64,
}

/// What changed in a track's file when a better copy took its place, at the
/// same path. `bit_depth` is only set for the lossless formats.
pub struct FileUpdate {
    pub id: String,
    pub file_size: i64,
    pub bit_rate: i64,
    pub sample_rate: i64,
    pub bit_depth: Option<i64>,
    pub length: i64,
}

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path, write: bool) -> Result<Self> {
        if !path.is_file() {
            bail!("{}", t!("rekordbox.file_missing", path = path.display()));
        }
        let flags = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.pragma_update(None, "key", database_key()?)?;
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
        Ok(Self { conn })
    }

    pub fn contents(&self) -> Result<Vec<Content>> {
        let mut stmt = self.conn.prepare(
            "SELECT ID, FolderPath, Length, AnalysisDataPath, OrgFolderPath, FileNameL
             FROM djmdContent ORDER BY rowid",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Content {
                id: r.get(0)?,
                folder_path: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                length: r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                analysis_data_path: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                org_folder_path: r.get(4)?,
                file_name_l: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn playlist_ids(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT ID FROM djmdPlaylist ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Distinct content IDs (NULL included) of the songs in the given playlists.
    pub fn songs_in(&self, playlist_ids: &[&str]) -> Result<HashSet<Option<String>>> {
        let mut stmt = self
            .conn
            .prepare("SELECT ContentID FROM djmdSongPlaylist WHERE PlaylistID = ?1")?;
        let mut ids = HashSet::new();
        for pl in playlist_ids {
            for id in stmt.query_map([pl], |r| r.get::<_, Option<String>>(0))? {
                ids.insert(id?);
            }
        }
        Ok(ids)
    }

    /// Writes the new paths in one transaction (see [`Db::write_tracks`]).
    /// `before_commit` runs inside the transaction; if it fails nothing is
    /// committed.
    pub fn update_paths(
        &mut self,
        updates: &[PathUpdate],
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.write_tracks(
            updates,
            |u| u.changes,
            |tx, u, usn, now| {
                Ok(tx.execute(
                    "UPDATE djmdContent SET FolderPath = ?1, FileNameL = ?2,
                            OrgFolderPath = coalesce(?3, OrgFolderPath), rb_local_usn = ?4, updated_at = ?5
                     WHERE ID = ?6",
                    params![u.folder_path, u.file_name_l, u.org_folder_path, usn, now, u.id],
                )?)
            },
            before_commit,
        )
    }

    /// Writes the new file facts of tracks whose audio was replaced, in one
    /// transaction, with the USNs bumped as in [`Db::update_paths`].
    pub fn update_files(&mut self, updates: &[FileUpdate]) -> Result<()> {
        self.write_tracks(
            updates,
            // one change per attribute set
            |u| 4 + i64::from(u.bit_depth.is_some()),
            |tx, u, usn, now| {
                Ok(tx.execute(
                    "UPDATE djmdContent SET FileSize = ?1, BitRate = ?2, SampleRate = ?3,
                            BitDepth = coalesce(?4, BitDepth), Length = ?5,
                            rb_local_usn = ?6, updated_at = ?7
                     WHERE ID = ?8",
                    params![
                        u.file_size,
                        u.bit_rate,
                        u.sample_rate,
                        u.bit_depth,
                        u.length,
                        usn,
                        now,
                        u.id
                    ],
                )?)
            },
            || Ok(()),
        )
    }

    /// Runs `write` for each track in one transaction, bumping USNs like
    /// pyrekordbox's `commit(autoinc=True)`: the local update count grows by
    /// `changes` per track, each row gets the count reached after its own
    /// changes, and `updated_at` is now (UTC). `write` returns how many rows
    /// it changed: anything but one is an error. `before_commit` runs inside
    /// the transaction; if it fails nothing is committed.
    fn write_tracks<U>(
        &mut self,
        tracks: &[U],
        changes: impl Fn(&U) -> i64,
        write: impl Fn(&Transaction, &U, i64, &str) -> Result<usize>,
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<()>
    where
        U: Track,
    {
        let tx = self.conn.transaction()?;
        let now = chrono::Utc::now()
            .format("%Y-%m-%d %H:%M:%S%.3f +00:00")
            .to_string();
        let mut usn: i64 = tx
            .query_row(
                "SELECT int_1 FROM agentRegistry WHERE registry_id = 'localUpdateCount'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| anyhow!("{}", t!("rekordbox.no_update_count")))?;
        for track in tracks {
            usn += changes(track);
            if write(&tx, track, usn, &now)? != 1 {
                bail!("{}", t!("rekordbox.track_not_found", id = track.id()));
            }
        }
        if !tracks.is_empty() {
            tx.execute(
                "UPDATE agentRegistry SET int_1 = ?1, updated_at = ?2 WHERE registry_id = 'localUpdateCount'",
                params![usn, now],
            )?;
        }
        before_commit()?;
        tx.commit()?;
        Ok(())
    }
}

/// A row of `djmdContent` to write.
trait Track {
    fn id(&self) -> &str;
}

impl Track for PathUpdate {
    fn id(&self) -> &str {
        &self.id
    }
}

impl Track for FileUpdate {
    fn id(&self) -> &str {
        &self.id
    }
}

/// Where Rekordbox 6/7 keeps master.db, as written in rekordboxAgent's options.json.
pub fn default_db_path() -> Result<PathBuf> {
    let app_data = if cfg!(windows) {
        PathBuf::from(
            std::env::var_os("APPDATA").context(t!("rekordbox.env_unset", name = "APPDATA"))?,
        )
    } else {
        PathBuf::from(std::env::var_os("HOME").context(t!("rekordbox.env_unset", name = "HOME"))?)
            .join("Library/Application Support")
    };
    let options = app_data.join("Pioneer/rekordboxAgent/storage/options.json");
    let text = std::fs::read_to_string(&options)
        .with_context(|| t!("rekordbox.read", path = options.display()))?;
    let json: serde_json::Value = serde_json::from_str(&text)?;
    json["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o[0] == "db-path")
        .and_then(|o| o[1].as_str())
        .map(PathBuf::from)
        .with_context(|| t!("rekordbox.no_db_path", path = options.display()))
}

pub fn rekordbox_running() -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};
    let Ok(mut sys) = System::new_with_specifics(RefreshKind::nothing()) else {
        return false;
    };
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    sys.processes().values().any(|p| {
        let name = p.name().to_string_lossy();
        let trimmed = name.trim_start_matches('.');
        let base = match trimmed.rfind('.') {
            Some(i) => &name[..name.len() - trimmed.len() + i],
            None => &name[..],
        };
        base == "rekordbox"
    })
}

/// An empty master.db with the columns this module uses, encrypted like
/// Rekordbox's, and its update count at `usn`.
#[cfg(test)]
pub fn create_for_test(path: &Path, usn: i64) -> Result<()> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "key", database_key()?)?;
    conn.execute_batch(&format!(
        "CREATE TABLE djmdContent (ID VARCHAR(255) PRIMARY KEY, FolderPath VARCHAR(255),
            FileNameL VARCHAR(255), Length INTEGER, BitRate INTEGER, BitDepth INTEGER,
            AnalysisDataPath VARCHAR(255), FileSize INTEGER, SampleRate INTEGER,
            OrgFolderPath VARCHAR(255), rb_local_usn BIGINT, updated_at DATETIME);
         CREATE TABLE djmdPlaylist (ID VARCHAR(255) PRIMARY KEY);
         CREATE TABLE djmdSongPlaylist (ID VARCHAR(255), PlaylistID VARCHAR(255),
            ContentID VARCHAR(255));
         CREATE TABLE agentRegistry (registry_id VARCHAR(255) PRIMARY KEY, int_1 BIGINT,
            updated_at DATETIME);
         INSERT INTO agentRegistry VALUES ('localUpdateCount', {usn}, NULL);"
    ))?;
    Ok(())
}

/// Runs `sql` on a database made by [`create_for_test`].
#[cfg(test)]
pub fn execute_for_test(path: &Path, sql: &str) -> Result<()> {
    let db = Db::open(path, true)?;
    db.conn.execute_batch(sql)?;
    Ok(())
}

/// The rows `sql` returns, each column as text.
#[cfg(test)]
pub fn query_for_test(path: &Path, sql: &str) -> Result<Vec<Vec<String>>> {
    let db = Db::open(path, false)?;
    let mut stmt = db.conn.prepare(sql)?;
    let columns = stmt.column_count();
    let rows = stmt.query_map([], |r| {
        (0..columns)
            .map(|i| {
                Ok(match r.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => "NULL".to_string(),
                    rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                    rusqlite::types::ValueRef::Real(x) => x.to_string(),
                    v => v.as_str().unwrap_or_default().to_string(),
                })
            })
            .collect::<rusqlite::Result<Vec<_>>>()
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn database_key() -> Result<String> {
    let data = b85decode(BLOB)?;
    let xored: Vec<u8> = data
        .iter()
        .zip(BLOB_KEY.iter().cycle())
        .map(|(b, k)| b ^ k)
        .collect();
    let plain = miniz_oxide::inflate::decompress_to_vec_zlib(&xored)
        .map_err(|e| anyhow!("{}", t!("rekordbox.key", error = format!("{e:?}"))))?;
    Ok(String::from_utf8(plain)?)
}

/// Python's `base64.b85decode`.
fn b85decode(input: &[u8]) -> Result<Vec<u8>> {
    const ALPHABET: &[u8] =
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";
    let pad = (5 - input.len() % 5) % 5;
    let mut out = Vec::with_capacity(input.len() / 5 * 4 + 4);
    let padded = input
        .iter()
        .copied()
        .chain(std::iter::repeat_n(b'~', pad))
        .collect::<Vec<_>>();
    for chunk in padded.chunks(5) {
        let mut acc: u64 = 0;
        for c in chunk {
            let v = ALPHABET
                .iter()
                .position(|a| a == c)
                .context(t!("rekordbox.bad_base85"))?;
            acc = acc * 85 + v as u64;
        }
        let word = u32::try_from(acc).context(t!("rekordbox.bad_base85"))?;
        out.extend_from_slice(&word.to_be_bytes());
    }
    out.truncate(out.len() - pad);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b85_matches_python() {
        assert_eq!(b85decode(b"Xk~0{Zy<MXa%^NF").unwrap(), b"hello world!");
        assert_eq!(b85decode(b"Xk~0{Zv").unwrap(), b"hello");
    }

    #[test]
    fn key_looks_valid() {
        let key = database_key().unwrap();
        assert!(key.starts_with("402fd") && key.len() == 64);
    }
}
