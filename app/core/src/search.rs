//! Find the YouTube video for a search line.
//!
//! Looks at the top results, not only the first one. Drops the ones the
//! filters refuse, ranks the rest by how much they look like the song asked
//! for, and takes the best one YouTube will serve. When nothing fits, the
//! error says why, so a failed song can be told apart from a missing one.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use anyhow::anyhow;
use regex::Regex;
use yt_dlp::Downloader;
use yt_dlp::model::Video;
use yt_dlp::model::playlist::PlaylistEntry;

use crate::settings::Settings;
use crate::titles::song_key;

/// How many search results to look at. They come from one flat search, so
/// more costs little.
const RESULTS: usize = 10;
/// How many of the best candidates to try before giving up, when YouTube
/// refuses them (age check, region lock, members only...).
const TRIES: usize = 3;
/// Words that mark another take on the song, unless the search asks for one.
/// Not "mix" or "edit": "Extended Mix" and "Radio Edit" are the same song.
const OTHER_VERSION: &[&str] = &[
    "remix",
    "rmx",
    "bootleg",
    "mashup",
    "rework",
    "flip",
    "vip",
    "nightcore",
    "slowed",
    "sped",
    "reverb",
    "karaoke",
    "8d",
    "reaction",
    "tutorial",
];

/// The video for `query`, or why there is none.
pub async fn find_video(
    downloader: &Downloader,
    query: &str,
    settings: &Settings,
) -> anyhow::Result<Video> {
    let candidates = candidates(downloader, query, settings).await?;
    let mut refused = Vec::new();
    for entry in candidates.iter().take(TRIES) {
        let url = video_url(&entry.id);
        match downloader.fetch_video_infos(&url).await {
            Ok(video) => return Ok(video),
            Err(e) => {
                eprintln!("{query}: {url}: {e}");
                refused.push(short_error(&e));
            }
        }
    }
    let key = if refused.len() == 1 {
        "search.unavailable_one"
    } else {
        "search.unavailable_other"
    };
    Err(anyhow!(
        "{}",
        t!(
            key,
            count = refused.len(),
            error = refused.last().map_or("", String::as_str)
        )
    ))
}

/// The search results for `query` the filters let through, best first, or
/// why there is none.
pub async fn candidates(
    downloader: &Downloader,
    query: &str,
    settings: &Settings,
) -> anyhow::Result<Vec<PlaylistEntry>> {
    let results = downloader
        .youtube_extractor()
        .search(query, RESULTS)
        .await
        .map_err(|e| anyhow!("{}", t!("search.search_failed", error = short_error(&e))))?;
    let ranked = rank(query, &results.entries, settings).map_err(|e| anyhow!(e))?;
    Ok(ranked.into_iter().cloned().collect())
}

pub fn video_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// Why the filters refuse a video.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rejection {
    /// Its length in seconds is out of the settings' range.
    Duration(i64),
    /// Its title has this unwanted word.
    Unwanted(String),
    /// Its title and channel share no word with the search.
    Unrelated,
}

impl Rejection {
    /// The kind, without the details, for counting: the key of its
    /// "<count> <kind>" message. The keys sort like the French kinds.
    fn kind(&self) -> &'static str {
        match self {
            Rejection::Duration(_) => "search.dropped_duration",
            Rejection::Unwanted(_) => "search.dropped_unwanted",
            Rejection::Unrelated => "search.dropped_unrelated",
        }
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rejection::Duration(s) => {
                let duration = format!("{}:{:02}", s / 60, s % 60);
                f.write_str(&t!("search.rejected_duration", duration = duration))
            }
            Rejection::Unwanted(word) => f.write_str(&t!("search.rejected_unwanted", word = word)),
            Rejection::Unrelated => f.write_str(&t!("search.rejected_unrelated")),
        }
    }
}

/// Why the duration and unwanted-word filters refuse this video, if they do.
pub fn rejected(title: &str, duration: i64, settings: &Settings) -> Option<Rejection> {
    let range = settings.min_duration_s as i64..=settings.max_duration_s as i64;
    if !range.contains(&duration) {
        return Some(Rejection::Duration(duration));
    }
    let title = title.to_lowercase();
    settings
        .unwanted_words
        .iter()
        .find(|w| {
            Regex::new(&format!(r"\b{}\b", regex::escape(&w.to_lowercase())))
                .is_ok_and(|re| re.is_match(&title))
        })
        .map(|w| Rejection::Unwanted(w.clone()))
}

/// The results the filters let through, best first; or, when none is left,
/// why each was dropped ("aucun des 10 résultats ne convient : 7 durée hors
/// limites, 3 version non voulue").
fn rank<'a>(
    query: &str,
    entries: &'a [PlaylistEntry],
    settings: &Settings,
) -> Result<Vec<&'a PlaylistEntry>, String> {
    if entries.is_empty() {
        return Err(t!("search.no_results").into());
    }
    let wanted = words(query);
    let mut kept = Vec::new();
    let mut dropped: BTreeMap<&str, usize> = BTreeMap::new();
    for (position, entry) in entries.iter().enumerate() {
        let duration = entry.duration.unwrap_or(0.0).round() as i64;
        let result = rejected(&entry.title, duration, settings)
            .map_or_else(|| score(&wanted, entry, position), Err);
        match result {
            Ok(score) => kept.push((score, entry)),
            Err(why) => *dropped.entry(why.kind()).or_default() += 1,
        }
    }
    if kept.is_empty() {
        let counts: Vec<_> = dropped
            .iter()
            .map(|(why, n)| t!(*why, count = n).to_string())
            .collect();
        return Err(t!(
            "search.none_fits",
            count = entries.len(),
            reasons = counts.join(", ")
        )
        .into());
    }
    // stable: equal scores keep YouTube's order
    kept.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(kept.into_iter().map(|(_, entry)| entry).collect())
}

/// How much a result looks like the song searched for (about 0 to 1.1).
///
/// Mostly the share of the search's words found in its title and channel,
/// since a tracklist line names the artist and YouTube's "Topic" channels
/// leave the artist out of the title. Then a little for an official "Topic"
/// upload, a little off for each word the search did not ask for, more off
/// for a remix or a slowed version nobody asked for, and a hair off per
/// place down YouTube's list, so ties keep YouTube's order.
fn score(
    wanted: &HashSet<String>,
    entry: &PlaylistEntry,
    position: usize,
) -> Result<f32, Rejection> {
    let channel = entry.uploader.as_deref().unwrap_or("");
    let topic = channel.ends_with(" - Topic");
    let artist = words(channel.trim_end_matches(" - Topic"));
    let title = words(&entry.title);
    if wanted.is_empty() {
        return Ok(1.0 - position as f32 * 0.01);
    }
    let found = wanted
        .iter()
        .filter(|w| title.contains(*w) || artist.contains(*w))
        .count();
    if found == 0 {
        return Err(Rejection::Unrelated);
    }
    let extra = title
        .iter()
        .filter(|w| !wanted.contains(*w) && !artist.contains(*w))
        .count();
    let other_version = OTHER_VERSION
        .iter()
        .any(|v| title.contains(*v) && !wanted.contains(*v));

    let mut score = found as f32 / wanted.len() as f32;
    score -= (extra as f32 * 0.03).min(0.2);
    if other_version {
        score -= 0.3;
    }
    if topic {
        score += 0.1;
    }
    Ok(score - position as f32 * 0.01)
}

/// The words of a title, lowercased, without accents or punctuation.
fn words(text: &str) -> HashSet<String> {
    song_key(text)
        .split_whitespace()
        .map(String::from)
        .collect()
}

/// yt-dlp's own reason ("Sign in to confirm your age"), not the whole
/// command line and its stderr.
pub fn short_error(e: &impl fmt::Display) -> String {
    let text = e.to_string();
    let line = text
        .lines()
        .rev()
        .find(|l| l.contains("ERROR:"))
        .or_else(|| text.lines().next())
        .unwrap_or("");
    // "ERROR: [youtube] dQw4w9WgXcQ: Video unavailable" -> "Video unavailable"
    let reason = match line.split_once("ERROR:") {
        Some((_, rest)) => {
            let rest = rest.trim();
            match rest.strip_prefix('[').and_then(|r| r.split_once("] ")) {
                Some((_, after)) => after.split_once(": ").map_or(after, |(_, why)| why),
                None => rest,
            }
        }
        None => line,
    };
    reason.trim().chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, channel: &str, duration: f64) -> PlaylistEntry {
        serde_json::from_value(serde_json::json!({
            "id": title, "title": title, "url": "", "duration": duration, "uploader": channel,
        }))
        .unwrap()
    }

    fn titles(ranked: &[&PlaylistEntry]) -> Vec<String> {
        ranked.iter().map(|e| e.title.clone()).collect()
    }

    #[test]
    fn filter_rejects_short_and_unwanted() {
        let s = Settings::default();
        assert_eq!(rejected("Undercover Lover", 200, &s), None);
        assert_eq!(rejected("x", 30, &s), Some(Rejection::Duration(30)));
        assert_eq!(
            rejected("Song (Live at Wembley)", 200, &s),
            Some(Rejection::Unwanted("live".into()))
        );
    }

    #[test]
    fn skips_results_the_filters_refuse() {
        let entries = [
            entry(
                "Rotterdam Terror Corps - Maniac (1 hour mix)",
                "Mixes",
                3600.0,
            ),
            entry("Rotterdam Terror Corps - Maniac (Live)", "Fan", 400.0),
            entry("Rotterdam Terror Corps - Maniac", "Gabberflow", 418.0),
        ];
        let ranked = rank(
            "maniac - rotterdam terror corps",
            &entries,
            &Settings::default(),
        );
        assert_eq!(
            titles(&ranked.unwrap()),
            ["Rotterdam Terror Corps - Maniac"]
        );
    }

    #[test]
    fn prefers_the_song_to_a_remix_or_a_lookalike() {
        let entries = [
            entry("Pyromaniac", "Rotterdam Terror Corps - Topic", 347.0),
            entry("Maniac (Nightcore)", "Rotterdam Terror Corps", 200.0),
            entry(
                "Rotterdam Terror Corps - Maniac (Bass Remix)",
                "Someone",
                300.0,
            ),
            entry(
                "Maniac (2019 Remaster)",
                "Rotterdam Terror Corps - Topic",
                417.0,
            ),
            entry("Rotterdam Terror Corps Maniac", "Gabberflow", 418.0),
        ];
        let ranked = rank(
            "maniac - rotterdam terror corps",
            &entries,
            &Settings::default(),
        )
        .unwrap();
        assert_eq!(
            titles(&ranked)[..2],
            ["Maniac (2019 Remaster)", "Rotterdam Terror Corps Maniac"]
        );
    }

    #[test]
    fn a_remix_wins_when_asked_for() {
        let entries = [
            entry("Artist - Song", "Artist - Topic", 200.0),
            entry("Artist - Song (Bass Remix)", "Someone", 300.0),
        ];
        let ranked = rank("Artist - Song (Bass Remix)", &entries, &Settings::default()).unwrap();
        assert_eq!(titles(&ranked)[0], "Artist - Song (Bass Remix)");
    }

    #[test]
    fn says_why_nothing_fits() {
        let entries = [
            entry("Artist - Song (Live)", "Fan", 200.0),
            entry("Artist - Song (Cover)", "Fan", 200.0),
            entry("Artist - Song (Full Album)", "Fan", 3000.0),
            entry("Cat video", "Cats", 200.0),
        ];
        crate::set_language("fr");
        let why = rank("Artist - Song", &entries, &Settings::default()).unwrap_err();
        assert_eq!(
            why,
            "aucun des 4 résultats ne convient : 1 durée hors limites, 1 sans rapport, 2 version non voulue"
        );
        assert_eq!(
            rank("x", &[], &Settings::default()).unwrap_err(),
            "aucun résultat sur YouTube"
        );
    }

    #[test]
    fn keeps_youtubes_reason() {
        let e = "Command 'yt-dlp' failed (exit code: 1): WARNING: x\nERROR: [youtube] dQw4w9WgXcQ: Sign in to confirm your age\n";
        assert_eq!(short_error(&e), "Sign in to confirm your age");
        let e = "ERROR: [youtube] abc: Video unavailable: removed by the uploader";
        assert_eq!(
            short_error(&e),
            "Video unavailable: removed by the uploader"
        );
        assert_eq!(
            short_error(&"Timeout after 30s while fetching"),
            "Timeout after 30s while fetching"
        );
    }
}
