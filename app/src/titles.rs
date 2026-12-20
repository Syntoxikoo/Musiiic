//! Clean up music titles, and compare them to spot the same song twice.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Bracketed noise: "(Official Video)", "[HD]", "(Lyrics)", "(Audio officiel)"...
/// Remix/edit/mix brackets are kept: they make a different version.
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*[\(\[]\s*(?:official|officiel|offizielles?)?\s*(?:music\s+)?(?:video|vidéo|clip|audio|lyrics?|paroles|visuali[sz]er|hd|hq|4k|explicit)(?:\s+(?:video|vidéo|clip|audio|officiel|version))?\s*[\)\]]",
    )
    .unwrap()
});
/// "Song (2)", added when a filename was taken.
static COPY_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\(\d+\)$").unwrap());
static ILLEGAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[<>:"/\\|?*]"#).unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static NOT_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\w]+").unwrap());

/// A YouTube title made into a tidy filename stem.
pub fn clean_title(title: &str) -> String {
    let title: String = title.nfc().collect();
    let title = NOISE.replace_all(&title, "");
    let title = title.replace('｜', "|").replace('⧸', "/");
    // characters Windows refuses in filenames
    let title = ILLEGAL.replace_all(&title, "-");
    let title = SPACES.replace_all(&title, " ");
    let title = title.trim_matches([' ', '.', '-']);
    if title.is_empty() {
        "untitled".into()
    } else {
        title.into()
    }
}

/// Comparison key: two files with the same key are probably the same song.
pub fn song_key(stem: &str) -> String {
    let cleaned = clean_title(stem);
    let stem = COPY_SUFFIX.replace(&cleaned, "").to_lowercase();
    let plain: String = stem.nfkd().filter(|c| !is_combining_mark(*c)).collect();
    NOT_WORD.replace_all(&plain, " ").trim().into()
}

/// Share of words two keys have in common (0 to 1).
pub fn word_overlap(a: &str, b: &str) -> f32 {
    use std::collections::HashSet;
    let a: HashSet<_> = a.split_whitespace().collect();
    let b: HashSet<_> = b.split_whitespace().collect();
    let union = a.union(&b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f32 / union as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_titles() {
        for (raw, clean) in [
            (
                "Daft Punk - One More Time (Official Video)",
                "Daft Punk - One More Time",
            ),
            ("Artist - Song [HD] (Lyrics)", "Artist - Song"),
            ("Artist - Song (Clip Officiel)", "Artist - Song"),
            (
                "Artist - Song (Extended Mix)",
                "Artist - Song (Extended Mix)",
            ),
            (r#"AC/DC - What? "Yes""#, "AC-DC - What- -Yes"),
        ] {
            assert_eq!(clean_title(raw), clean, "{raw}");
        }
    }

    #[test]
    fn song_key_ignores_noise_case_accents_and_copy_suffix() {
        assert_eq!(
            song_key("Pino DÁmbino - Up & Down (2)"),
            song_key("pino dambino - up down (Official Audio)")
        );
        assert_ne!(song_key("Song (Remix)"), song_key("Song"));
    }

    #[test]
    fn overlap_counts_shared_words() {
        assert_eq!(word_overlap("a b c", "a b c"), 1.0);
        assert_eq!(word_overlap("a b", "c d"), 0.0);
        assert_eq!(word_overlap("song radio edit", "song"), 1.0 / 3.0);
    }
}
