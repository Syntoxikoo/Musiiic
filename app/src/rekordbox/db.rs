//! Rekordbox 6/7 `master.db`: the reads and the path update the sort needs,
//! written the way pyrekordbox writes them.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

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

pub struct Playlist {
    pub id: String,
    pub name: Option<String>,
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

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path, write: bool) -> Result<Self> {
        if !path.is_file() {
            bail!("le fichier '{}' n'existe pas", path.display());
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

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut stmt = self
            .conn
            .prepare("SELECT ID, Name FROM djmdPlaylist ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| {
            Ok(Playlist {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?;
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

    /// Writes the new paths in one transaction, bumping USNs like pyrekordbox's
    /// `commit(autoinc=True)`: the local update count grows by one per recorded
    /// change, each row gets the count reached after its own changes, and the
    /// changed rows' `updated_at` is set to now (UTC). `before_commit` runs
    /// inside the transaction; if it fails nothing is committed.
    pub fn update_paths(
        &mut self,
        updates: &[PathUpdate],
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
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
            .ok_or_else(|| anyhow!("agentRegistry.localUpdateCount introuvable"))?;
        for u in updates {
            usn += u.changes;
            let n = tx.execute(
                "UPDATE djmdContent SET FolderPath = ?1, FileNameL = ?2,
                        OrgFolderPath = coalesce(?3, OrgFolderPath), rb_local_usn = ?4, updated_at = ?5
                 WHERE ID = ?6",
                params![u.folder_path, u.file_name_l, u.org_folder_path, usn, now, u.id],
            )?;
            if n != 1 {
                bail!("morceau {} introuvable dans la base", u.id);
            }
        }
        if !updates.is_empty() {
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

/// Where Rekordbox 6/7 keeps master.db, as written in rekordboxAgent's options.json.
pub fn default_db_path() -> Result<PathBuf> {
    let app_data = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA").context("APPDATA non défini")?)
    } else {
        PathBuf::from(std::env::var_os("HOME").context("HOME non défini")?)
            .join("Library/Application Support")
    };
    let options = app_data.join("Pioneer/rekordboxAgent/storage/options.json");
    let text = std::fs::read_to_string(&options)
        .with_context(|| format!("lecture de '{}'", options.display()))?;
    let json: serde_json::Value = serde_json::from_str(&text)?;
    json["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o[0] == "db-path")
        .and_then(|o| o[1].as_str())
        .map(PathBuf::from)
        .with_context(|| format!("pas de db-path dans '{}'", options.display()))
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

fn database_key() -> Result<String> {
    let data = b85decode(BLOB)?;
    let xored: Vec<u8> = data
        .iter()
        .zip(BLOB_KEY.iter().cycle())
        .map(|(b, k)| b ^ k)
        .collect();
    let plain =
        miniz_oxide::inflate::decompress_to_vec_zlib(&xored).map_err(|e| anyhow!("clé : {e:?}"))?;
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
                .context("base85 invalide")?;
            acc = acc * 85 + v as u64;
        }
        let word = u32::try_from(acc).context("base85 invalide")?;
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
