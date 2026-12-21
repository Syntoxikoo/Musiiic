//! Rekordbox analysis files (`ANLZnnnn.DAT/.EXT/.2EX`): the PPTH tag holds the
//! track's path. Only that tag is rewritten; every other byte is kept.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

/// Directory holding a track's analysis files (pyrekordbox `get_anlz_dir`).
pub fn anlz_dir(share_dir: &Path, analysis_data_path: &str) -> PathBuf {
    let rel = analysis_data_path.replace('\\', "/");
    let parent = Path::new(rel.trim_matches('/'))
        .parent()
        .unwrap_or(Path::new(""));
    share_dir.join(parent)
}

/// The DAT, EXT and 2EX files of a directory (pyrekordbox `get_anlz_paths`).
pub fn anlz_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    const KINDS: [&str; 3] = ["DAT", "EXT", "2EX"];
    let mut found: [Option<PathBuf>; 3] = Default::default();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let b = name.as_bytes();
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase();
        let matches = b.len() >= 12
            && b.starts_with(b"ANLZ")
            && b[4..8].iter().all(u8::is_ascii_digit)
            && KINDS.iter().any(|k| &b[9..12] == k.as_bytes());
        if let Some(i) = KINDS.iter().position(|k| *k == ext).filter(|_| matches) {
            found[i] = Some(path);
        }
    }
    Ok(found.into_iter().flatten().collect())
}

struct Ppth {
    start: usize,
    end: usize,
    path: String,
}

fn be32(data: &[u8], at: usize) -> Result<usize> {
    let bytes = data
        .get(at..at + 4)
        .context(t!("rekordbox.anlz_truncated"))?;
    Ok(u32::from_be_bytes(bytes.try_into()?) as usize)
}

fn find_ppth(data: &[u8]) -> Result<(usize, Ppth)> {
    ensure!(
        data.starts_with(b"PMAI"),
        "{}",
        t!("rekordbox.anlz_not_anlz")
    );
    let (len_header, len_file) = (be32(data, 4)?, be32(data, 8)?);
    ensure!(len_file <= data.len(), "{}", t!("rekordbox.anlz_truncated"));
    let mut i = len_header;
    while i < len_file {
        let len_tag = be32(data, i + 8)?;
        ensure!(
            len_tag >= 12 && i + len_tag <= len_file,
            "{}",
            t!("rekordbox.anlz_bad_tag")
        );
        if &data[i..i + 4] == b"PPTH" {
            ensure!(
                be32(data, i + 4)? == 16,
                "{}",
                t!("rekordbox.ppth_unexpected")
            );
            let len_path = be32(data, i + 12)?;
            let raw = data
                .get(i + 16..i + 16 + len_path.saturating_sub(2))
                .context(t!("rekordbox.ppth_truncated"))?;
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            let path = String::from_utf16(&units)?
                .trim_end_matches('\0')
                .to_owned();
            return Ok((
                len_file,
                Ppth {
                    start: i,
                    end: i + len_tag,
                    path,
                },
            ));
        }
        i += len_tag;
    }
    bail!("{}", t!("rekordbox.ppth_missing"))
}

#[cfg(test)]
fn read_path(data: &[u8]) -> Result<String> {
    Ok(find_ppth(data)?.1.path)
}

/// The file with its path tag set to `new_path` (a "/" path). Files that store
/// only "?/filename" keep that form, as pyrekordbox `update_content_path` does.
pub fn with_path(data: &[u8], new_path: &str) -> Result<Vec<u8>> {
    let (len_file, ppth) = find_ppth(data)?;
    let value = match ppth.path.starts_with("?/") {
        true => format!("?/{}", new_path.rsplit('/').next().unwrap_or(new_path)),
        false => new_path.to_owned(),
    };
    let encoded: Vec<u8> = value.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let len_path = encoded.len() + 2;

    let mut tag = Vec::with_capacity(16 + len_path);
    tag.extend_from_slice(b"PPTH");
    tag.extend_from_slice(&16u32.to_be_bytes());
    tag.extend_from_slice(&u32::try_from(16 + len_path)?.to_be_bytes());
    tag.extend_from_slice(&u32::try_from(len_path)?.to_be_bytes());
    tag.extend_from_slice(&encoded);
    tag.extend_from_slice(&[0, 0]);

    let mut out = Vec::with_capacity(len_file + tag.len());
    out.extend_from_slice(&data[..ppth.start]);
    out.extend_from_slice(&tag);
    out.extend_from_slice(&data[ppth.end..len_file]);
    let new_len = u32::try_from(out.len())?;
    out[8..12].copy_from_slice(&new_len.to_be_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut t = kind.to_vec();
        t.extend_from_slice(&12u32.to_be_bytes());
        t.extend_from_slice(&(12 + body.len() as u32).to_be_bytes());
        t.extend_from_slice(body);
        t
    }

    fn ppth(path: &str) -> Vec<u8> {
        let encoded: Vec<u8> = path.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut t = b"PPTH".to_vec();
        t.extend_from_slice(&16u32.to_be_bytes());
        t.extend_from_slice(&(16 + encoded.len() as u32 + 2).to_be_bytes());
        t.extend_from_slice(&(encoded.len() as u32 + 2).to_be_bytes());
        t.extend_from_slice(&encoded);
        t.extend_from_slice(&[0, 0]);
        t
    }

    fn file(tags: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = tags.concat();
        let mut f = b"PMAI".to_vec();
        f.extend_from_slice(&28u32.to_be_bytes());
        f.extend_from_slice(&(28 + body.len() as u32).to_be_bytes());
        f.extend_from_slice(&[7; 16]);
        f.extend_from_slice(&body);
        f
    }

    #[test]
    fn rewrites_full_path_and_keeps_other_tags() {
        let before = file(&[
            tag(b"PVBR", &[1, 2, 3]),
            ppth("/old/Song.mp3"),
            tag(b"PQTZ", &[9; 8]),
        ]);
        let after = with_path(&before, "/new/dir/Sóng (2).mp3").unwrap();
        let expected = file(&[
            tag(b"PVBR", &[1, 2, 3]),
            ppth("/new/dir/Sóng (2).mp3"),
            tag(b"PQTZ", &[9; 8]),
        ]);
        assert_eq!(after, expected);
        assert_eq!(read_path(&after).unwrap(), "/new/dir/Sóng (2).mp3");
    }

    #[test]
    fn keeps_filename_only_form() {
        let before = file(&[ppth("?/Song.mp3")]);
        let after = with_path(&before, "/new/Song (2).mp3").unwrap();
        assert_eq!(after, file(&[ppth("?/Song (2).mp3")]));
    }

    #[test]
    fn same_path_is_byte_identical() {
        let before = file(&[tag(b"PQTZ", &[1; 8]), ppth("?/Song.mp3")]);
        assert_eq!(with_path(&before, "/x/Song.mp3").unwrap(), before);
    }

    #[test]
    fn rejects_files_without_path_tag() {
        assert!(with_path(&file(&[tag(b"PQTZ", &[1; 8])]), "/x.mp3").is_err());
        assert!(with_path(b"nope", "/x.mp3").is_err());
    }

    #[test]
    fn anlz_dir_matches_pyrekordbox() {
        let share = Path::new("/rb/share");
        assert_eq!(
            anlz_dir(share, "/PIONEER/USBANLZ/be8/abc/ANLZ0000.DAT"),
            share.join("PIONEER/USBANLZ/be8/abc")
        );
        assert_eq!(anlz_dir(share, ""), share.join(""));
    }
}
