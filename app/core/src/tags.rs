//! The app's own text fields in a song's tags, whatever its format:
//!
//! | format                 | tag         | field                                 |
//! |------------------------|-------------|---------------------------------------|
//! | mp3, wav, aiff, aac    | ID3v2       | `TXXX` frame, described by the key    |
//! | m4a                    | MP4 `ilst`  | `----:com.apple.iTunes:<key>` atom    |
//! | flac, ogg, opus        | Vorbis      | comment `<key>=<value>`               |
//!
//! Every other tag and field of the file is kept as it is.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use lofty::aac::AacFile;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType};
use lofty::flac::FlacFile;
use lofty::id3::v2::{Id3v2Tag, Id3v2Version};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OpusFile, VorbisFile};
use lofty::probe::Probe;

/// The value of each key (`None` where the field is absent), in the order asked.
pub fn read(path: &Path, keys: &[&str]) -> anyhow::Result<Vec<Option<String>>> {
    let file = &mut File::open(path)?;
    let options = ParseOptions::new()
        .read_properties(false)
        .read_cover_art(false);
    fn values<T: Fields>(tag: Option<&T>, keys: &[&str]) -> Vec<Option<String>> {
        keys.iter()
            .map(|key| tag.and_then(|t| t.get(key)))
            .collect()
    }
    Ok(match file_type(path)? {
        FileType::Mpeg => values(MpegFile::read_from(file, options)?.id3v2(), keys),
        FileType::Wav => values(WavFile::read_from(file, options)?.id3v2(), keys),
        FileType::Aiff => values(AiffFile::read_from(file, options)?.id3v2(), keys),
        FileType::Aac => values(AacFile::read_from(file, options)?.id3v2(), keys),
        FileType::Mp4 => values(Mp4File::read_from(file, options)?.ilst(), keys),
        FileType::Flac => values(FlacFile::read_from(file, options)?.vorbis_comments(), keys),
        FileType::Opus => values(
            Some(OpusFile::read_from(file, options)?.vorbis_comments()),
            keys,
        ),
        FileType::Vorbis => values(
            Some(VorbisFile::read_from(file, options)?.vorbis_comments()),
            keys,
        ),
        other => bail!(
            "{}",
            t!("tags.unsupported_format", format = format!("{other:?}"))
        ),
    })
}

/// Set these `(key, value)` fields, adding the tag if the file has none.
///
/// The edit is made on a copy next to the file, which then replaces it: a crash or a full disk
/// midway leaves the song as it was.
pub fn write(path: &Path, fields: &[(&str, &str)]) -> anyhow::Result<()> {
    let file_type = file_type(path)?;
    let tmp = temp_path(path);
    fs::copy(path, &tmp).with_context(|| t!("tags.copy", path = path.display()))?;
    let edited = (|| -> anyhow::Result<()> {
        let mut file = OpenOptions::new().read(true).write(true).open(&tmp)?;
        write_to(&mut file, file_type, fields)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    match edited.and_then(|()| Ok(fs::rename(&tmp, path)?)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Put the tag of `from` (every field, cover art included) on `to`, a file
/// of the same format, in place of its own. A `from` with no tag leaves `to`
/// as it is.
pub fn copy_all(from: &Path, to: &Path) -> anyhow::Result<()> {
    let kind = file_type(from)?;
    if file_type(to)? != kind {
        bail!(
            "{}",
            t!(
                "tags.different_formats",
                from = from.display(),
                to = to.display()
            )
        );
    }
    let source = &mut File::open(from)?;
    let target = &mut OpenOptions::new().read(true).write(true).open(to)?;
    // The tag in the slot `$get` (set with `$set`) of a file of type `$file`.
    macro_rules! move_tag {
        ($file:ty, $get:ident, $set:ident) => {
            transplant::<$file, _>(
                source,
                target,
                |f| f.$get().cloned(),
                |f, t| {
                    f.$set(t);
                },
            )
        };
    }
    match kind {
        FileType::Mpeg => move_tag!(MpegFile, id3v2, set_id3v2),
        FileType::Wav => move_tag!(WavFile, id3v2, set_id3v2),
        FileType::Aiff => move_tag!(AiffFile, id3v2, set_id3v2),
        FileType::Aac => move_tag!(AacFile, id3v2, set_id3v2),
        FileType::Mp4 => move_tag!(Mp4File, ilst, set_ilst),
        // FLAC keeps its pictures with the comments
        FileType::Flac => move_tag!(FlacFile, vorbis_comments, set_vorbis_comments),
        FileType::Opus => transplant::<OpusFile, _>(
            source,
            target,
            |f| Some(f.vorbis_comments().clone()),
            |f, t| *f.vorbis_comments_mut() = t,
        ),
        FileType::Vorbis => transplant::<VorbisFile, _>(
            source,
            target,
            |f| Some(f.vorbis_comments().clone()),
            |f, t| *f.vorbis_comments_mut() = t,
        ),
        other => bail!(
            "{}",
            t!("tags.unsupported_format", format = format!("{other:?}"))
        ),
    }
}

fn transplant<F: AudioFile, T: Fields>(
    source: &mut File,
    target: &mut File,
    get: impl FnOnce(&F) -> Option<T>,
    set: impl FnOnce(&mut F, T),
) -> anyhow::Result<()> {
    let Some(tag) = get(&F::read_from(source, ParseOptions::new())?) else {
        return Ok(());
    };
    let options = tag.write_options();
    let mut audio = F::read_from(target, ParseOptions::new())?;
    set(&mut audio, tag);
    target.rewind()?;
    audio.save_to(target, options)?;
    Ok(())
}

/// `dir/.name.ext.tmp`: hidden, and not an audio extension, so the library ignores it.
fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.tmp"))
}

fn file_type(path: &Path) -> anyhow::Result<FileType> {
    Probe::open(path)?
        .guess_file_type()?
        .file_type()
        .with_context(|| t!("tags.unknown_format", path = path.display()))
}

fn write_to(file: &mut File, file_type: FileType, fields: &[(&str, &str)]) -> anyhow::Result<()> {
    // Tags whose slot is optional: add an empty one when the file has none.
    macro_rules! or_new {
        ($get:ident, $get_mut:ident, $set:ident) => {
            |f| {
                if f.$get().is_none() {
                    f.$set(Default::default());
                }
                f.$get_mut().unwrap()
            }
        };
    }
    match file_type {
        FileType::Mpeg => edit::<MpegFile, _>(file, fields, or_new!(id3v2, id3v2_mut, set_id3v2)),
        FileType::Wav => edit::<WavFile, _>(file, fields, or_new!(id3v2, id3v2_mut, set_id3v2)),
        FileType::Aiff => edit::<AiffFile, _>(file, fields, or_new!(id3v2, id3v2_mut, set_id3v2)),
        FileType::Aac => edit::<AacFile, _>(file, fields, or_new!(id3v2, id3v2_mut, set_id3v2)),
        FileType::Mp4 => edit::<Mp4File, _>(file, fields, or_new!(ilst, ilst_mut, set_ilst)),
        FileType::Flac => edit::<FlacFile, _>(
            file,
            fields,
            or_new!(vorbis_comments, vorbis_comments_mut, set_vorbis_comments),
        ),
        FileType::Opus => edit::<OpusFile, _>(file, fields, |f| f.vorbis_comments_mut()),
        FileType::Vorbis => edit::<VorbisFile, _>(file, fields, |f| f.vorbis_comments_mut()),
        other => bail!(
            "{}",
            t!("tags.unsupported_format", format = format!("{other:?}"))
        ),
    }
}

fn edit<F: AudioFile, T: Fields>(
    file: &mut File,
    fields: &[(&str, &str)],
    tag_of: impl FnOnce(&mut F) -> &mut T,
) -> anyhow::Result<()> {
    // Default options: cover art is read, so that it is written back.
    let mut audio = F::read_from(file, ParseOptions::new())?;
    let tag = tag_of(&mut audio);
    for (key, value) in fields {
        tag.set(key, value);
    }
    let options = tag.write_options();
    file.rewind()?;
    audio.save_to(file, options)?;
    Ok(())
}

/// A tag that can hold free-form text fields.
trait Fields {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&mut self, key: &str, value: &str);
    fn write_options(&self) -> WriteOptions {
        WriteOptions::default()
    }
}

impl Fields for Id3v2Tag {
    fn get(&self, key: &str) -> Option<String> {
        self.get_user_text(key).map(str::to_owned)
    }
    fn set(&mut self, key: &str, value: &str) {
        self.insert_user_text(key.to_owned(), value.to_owned());
    }
    /// Keep an ID3v2.3 tag in 2.3 (lofty writes 2.4 otherwise), for older players.
    fn write_options(&self) -> WriteOptions {
        WriteOptions::default().use_id3v23(self.original_version() == Id3v2Version::V3)
    }
}

impl Fields for VorbisComments {
    fn get(&self, key: &str) -> Option<String> {
        VorbisComments::get(self, key).map(str::to_owned)
    }
    fn set(&mut self, key: &str, value: &str) {
        self.insert(key.to_owned(), value.to_owned());
    }
}

/// iTunes-style freeform atom, the usual home of custom fields in m4a.
fn freeform(key: &str) -> AtomIdent<'static> {
    AtomIdent::Freeform {
        mean: "com.apple.iTunes".into(),
        name: key.to_owned().into(),
    }
}

impl Fields for Ilst {
    fn get(&self, key: &str) -> Option<String> {
        Ilst::get(self, &freeform(key))?
            .data()
            .find_map(|d| match d {
                AtomData::UTF8(s) | AtomData::UTF16(s) => Some(s.clone()),
                _ => None,
            })
    }
    fn set(&mut self, key: &str, value: &str) {
        self.replace_atom(Atom::new(freeform(key), AtomData::UTF8(value.to_owned())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    /// A copy of `src` named `name` in a fresh tempdir.
    fn copy(src: &Path, name: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        fs::copy(src, &path).unwrap();
        (dir, path)
    }

    fn round_trip(path: &Path) {
        // symphonia has no Opus decoder: those are only checked to stay readable by lofty
        let decodes = crate::audio_analysis::analyze(path).is_ok();
        assert_eq!(read(path, &["A", "B"]).unwrap(), [None, None]);

        write(path, &[("A", "{\"x\":1}"), ("B", "C")]).unwrap();
        write(path, &[("B", "D")]).unwrap(); // replaces, keeps A

        assert_eq!(
            read(path, &["A", "B", "Z"]).unwrap(),
            [Some("{\"x\":1}".into()), Some("D".into()), None]
        );
        // still a song, and no copy left behind
        lofty::read_from_path(path).unwrap();
        assert_eq!(
            crate::audio_analysis::analyze(path).is_ok(),
            decodes,
            "{}",
            path.display()
        );
        assert!(!temp_path(path).exists());
    }

    #[test]
    fn a_copy_takes_every_field_of_the_original() {
        let (_dir, original) = copy(&fixture("complete_xing.mp3"), "old.mp3");
        let (_dir2, new) = copy(&fixture("complete_xing.mp3"), "new.mp3");
        write(&original, &[("A", "kept"), ("B", "too")]).unwrap();
        write(&new, &[("A", "youtube"), ("Z", "gone")]).unwrap();

        copy_all(&original, &new).unwrap();
        assert_eq!(
            read(&new, &["A", "B", "Z"]).unwrap(),
            [Some("kept".into()), Some("too".into()), None]
        );
        crate::audio_analysis::analyze(&new).unwrap();
    }

    #[test]
    fn mp3_fields_round_trip() {
        let (_dir, path) = copy(&fixture("complete_xing.mp3"), "s.mp3");
        round_trip(&path);
    }

    /// Other formats come from ffmpeg, skipped when it isn't installed.
    fn encode(codec_args: &[&str], name: &str) -> Option<(tempfile::TempDir, PathBuf)> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=1000:duration=1"])
            .args(codec_args)
            .arg(&path)
            .status()
            .ok()?;
        status.success().then_some((dir, path))
    }

    #[test]
    fn other_formats_round_trip() {
        for (args, name) in [
            (&["-c:a", "flac"][..], "s.flac"),
            (&["-c:a", "aac"][..], "s.m4a"),
            (&["-c:a", "libopus"][..], "s.opus"),
            (&["-c:a", "pcm_s16le"][..], "s.wav"),
        ] {
            let Some((_dir, path)) = encode(args, name) else {
                eprintln!("ffmpeg missing: {name} skipped");
                continue;
            };
            round_trip(&path);
        }
    }
}
