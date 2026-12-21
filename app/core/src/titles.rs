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

/// "00:00", "1:02:33", "[3:12]", "(5:32)".
const TIMESTAMP: &str = r"[\[(]?\d{1,2}:\d{2}(?::\d{2})?[\])]?";
/// What a tracklist puts before a song: bullets, timestamps or ranges
/// ("0:00 - 3:45"), track numbers ("001-", "1.", "12)", "[03]", "A1  " vinyl
/// sides). A number followed by a single space stays: "808 State", "D12 - …".
static LINE_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^(?:[•·▪►▶*#>]+|{TIMESTAMP}(?:\s*[-–—]\s*{TIMESTAMP})?|[\[(]\d{{1,3}}[\])]|[A-H]?\d{{1,3}}(?:[-.)\]:_]|\t|\s{{2,}}))\s*[-–—|:.]?\s*"
    ))
    .unwrap()
});
/// A timestamp or length after the song: "Artist - Title 5:32".
static LINE_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\s*[-–—|]?\s*{TIMESTAMP}\s*$")).unwrap());
/// "---", "–", "—", "|", or a dash with a space on one side; not the dash
/// inside "Jay-Z" or "mad-e-fact".
static SEPARATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*(?:-{2,}|[–—|｜])\s*|\s+-\s*|\s*-\s+").unwrap());
static REPEATED_SEPARATOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" -(?: -)+ ").unwrap());
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:track\s*list(?:ing)?|set\s*list|playlist|tracks?)\s*:?$").unwrap()
});
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://\S+").unwrap());

/// One pasted line made into a search ("Artist - Title") or a URL, or None
/// when there is no song in it (blank, a lone timestamp, "Tracklist:").
/// Cleaning a clean line changes nothing.
pub fn clean_query(line: &str) -> Option<String> {
    if let Some(url) = URL.find(line) {
        return Some(url.as_str().into());
    }
    let mut line = line.trim().to_string();
    loop {
        let stripped = LINE_PREFIX.replace(&line, "").into_owned();
        if stripped == line {
            break;
        }
        line = stripped;
    }
    let line = LINE_SUFFIX.replace(&line, "");
    let line = SEPARATOR.replace_all(&line, " - ");
    let line = SPACES.replace_all(&line, " ");
    let line = REPEATED_SEPARATOR.replace_all(&line, " - ");
    let line = line.trim_matches([' ', '-']);
    let has_letters = line.chars().any(char::is_alphabetic);
    (has_letters && !HEADER.is_match(line)).then(|| line.into())
}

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

/// What to search for to find a song file again: its name, tidied, without
/// the "(2)" a taken name got. "Artist - Title (2)" → "Artist - Title".
pub fn search_query(stem: &str) -> String {
    COPY_SUFFIX.replace(&clean_title(stem), "").into_owned()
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
    fn cleans_a_pasted_tracklist() {
        let pasted = "\
001-maniac                   --- rotterdam terror corps
002-something special        --- da bulldozer project
006-the hustle               --- mad-e-fact
007-there's only one terror  --- rotterdam terror corps";
        let cleaned: Vec<_> = pasted.lines().filter_map(clean_query).collect();
        assert_eq!(
            cleaned,
            [
                "maniac - rotterdam terror corps",
                "something special - da bulldozer project",
                "the hustle - mad-e-fact",
                "there's only one terror - rotterdam terror corps",
            ]
        );
    }

    #[test]
    fn cleans_query_lines() {
        for (raw, clean) in [
            ("00:00 Artist - Title", "Artist - Title"),
            ("[1:02:33] Artist - Title", "Artist - Title"),
            ("0:00 - 3:45 Artist - Title", "Artist - Title"),
            ("12:30 - Artist - Title", "Artist - Title"),
            ("Artist - Title 5:32", "Artist - Title"),
            ("Artist - Title (5:32)", "Artist - Title"),
            ("1. Artist – Title", "Artist - Title"),
            ("12) Artist — Title", "Artist - Title"),
            ("[03] Artist - Title", "Artist - Title"),
            ("01. [00:00] Artist - Title", "Artist - Title"),
            ("A1\tArtist – Title\t5:32", "Artist - Title"),
            ("B2  Artist - Title", "Artist - Title"),
            ("• Artist | Title", "Artist - Title"),
            ("- Artist - Title", "Artist - Title"),
            ("Artist -- - Title", "Artist - Title"),
            ("Artist -Title", "Artist - Title"),
            // names that start with a number, or have dashes, stay whole
            ("808 State - Pacific", "808 State - Pacific"),
            ("2 Unlimited - No Limit", "2 Unlimited - No Limit"),
            ("311 - Amber", "311 - Amber"),
            ("D12 - My Band", "D12 - My Band"),
            ("Jay-Z - 99 Problems", "Jay-Z - 99 Problems"),
            ("01 Song", "01 Song"),
            ("https://youtu.be/x?t=3", "https://youtu.be/x?t=3"),
            ("3. https://youtu.be/x", "https://youtu.be/x"),
        ] {
            assert_eq!(clean_query(raw).as_deref(), Some(clean), "{raw:?}");
            assert_eq!(
                clean_query(clean).as_deref(),
                Some(clean),
                "again {clean:?}"
            );
        }
        for empty in ["", "   ", "00:00", "[1:02:33]", "---", "Tracklist:", "12."] {
            assert_eq!(clean_query(empty), None, "{empty:?}");
        }
    }

    #[test]
    fn a_file_name_searches_as_its_song() {
        assert_eq!(
            search_query("Justice - D.A.N.C.E (2)"),
            "Justice - D.A.N.C.E"
        );
        assert_eq!(
            search_query("Artist - Song (Official Video)"),
            "Artist - Song"
        );
        assert_eq!(search_query("Song (Remix)"), "Song (Remix)");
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
