//! Run a core job in the foreground and print its events: readable lines, or
//! one JSON object per line with `--json`.

use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::Path;

use music_core::dedup::{DuplicateGroup, DuplicateKind, SongFile};
use music_core::jobs::{self, Event, Msg, Task};
use music_core::library::Library;
use music_core::settings::Settings;
use serde_json::{Value, json};

/// What the caller needs once the job has ended well.
#[derive(Default)]
pub struct Outcome {
    pub failed_tracks: usize,
    pub groups: Vec<DuplicateGroup>,
    pub can_apply: bool,
}

/// Run `task` to its end. `Err` holds the job's error message.
pub fn run(task: Task, lib: &Library, settings: Settings, json: bool) -> anyhow::Result<Outcome> {
    // Ctrl-C stops it well enough: each song leaves the list once handled.
    let (rx, _stop) = jobs::run(task, lib.clone(), settings);
    let mut printer = Printer::new(&lib.root, json);
    let mut outcome = Outcome::default();
    while let Ok(msg) = rx.recv_blocking() {
        match msg {
            Msg::Event(event) => {
                match &event {
                    Event::TrackFailed { .. } => outcome.failed_tracks += 1,
                    Event::Duplicate(group) => outcome.groups.push(group.clone()),
                    Event::Done { can_apply, .. } => outcome.can_apply = *can_apply,
                    _ => {}
                }
                printer.event(&event);
            }
            Msg::Finished(result) => {
                printer.clear_progress();
                return result.map(|()| outcome).map_err(anyhow::Error::msg);
            }
        }
    }
    anyhow::bail!("la tâche s'est arrêtée sans répondre")
}

struct Printer<'a> {
    root: &'a Path,
    json: bool,
    /// Progress goes to stderr, on one line, only when someone is watching.
    live: bool,
    progress_shown: bool,
    /// Songs in the download list, for the `[index/total]` prefix
    total: usize,
    /// The songs downloading (their place in the list) and how far each is, in percent
    under_way: BTreeMap<usize, u8>,
}

impl<'a> Printer<'a> {
    fn new(root: &'a Path, json: bool) -> Self {
        let live = !json && std::io::stderr().is_terminal();
        Printer {
            root,
            json,
            live,
            progress_shown: false,
            total: 0,
            under_way: BTreeMap::new(),
        }
    }

    fn event(&mut self, event: &Event) {
        match event {
            Event::Start { total } => self.total = *total,
            Event::TrackStart { index, .. } => {
                self.under_way.insert(*index, 0);
            }
            Event::TrackProgress { index, percent } => {
                self.under_way.insert(*index, *percent);
            }
            Event::TrackDone { index, .. } | Event::TrackFailed { index, .. } => {
                self.under_way.remove(index);
            }
            _ => {}
        }
        if self.json {
            if let Some(value) = to_json(event) {
                println!("{value}");
            }
            return;
        }
        match event {
            Event::TrackProgress { .. } => {
                let line: Vec<String> = (self.under_way.iter())
                    .map(|(index, percent)| format!("[{index}] {percent} %"))
                    .collect();
                self.progress(&line.join("   "));
            }
            Event::Progress { done, total } => self.progress(&format!("{done}/{total}")),
            other => {
                if let Some(line) = self.text(other) {
                    self.clear_progress();
                    println!("{line}");
                }
            }
        }
    }

    fn text(&self, event: &Event) -> Option<String> {
        Some(match event {
            Event::TrackStart {
                query,
                index,
                total,
            } => format!("[{index}/{total}] {query}"),
            Event::TrackDone { index, file } => format!("[{index}/{}] ✓ {file}", self.total),
            Event::TrackFailed {
                index,
                query,
                reason,
            } => format!("[{index}/{}] ✗ {query} : {reason}", self.total),
            Event::Duplicate(group) => {
                let line = |label: &str, song: &SongFile| {
                    let grade = song.grade.map_or("-", |g| g.as_str());
                    format!("{label}  {grade}  {}", self.relative(&song.path))
                };
                let mut text = format!(
                    "{:<11} {}",
                    kind_label(group.kind),
                    line("garde", &group.files[group.keep])
                );
                for copy in group.copies() {
                    text += &format!("\n{:<11} {}", "", line("copie", copy));
                }
                text
            }
            Event::Graded {
                file,
                grade,
                report,
            } => format!(
                "{grade}  {:>5.1} kHz  {:>4} kb/s  {:>5.1} LUFS  {}",
                report.cutoff_hz as f64 / 1000.0,
                report.bitrate_kbps,
                report.integrated_lufs,
                self.relative(file),
            ),
            Event::Info { message } => message.clone(),
            Event::Done { summary, .. } => summary.clone(),
            Event::Start { .. } | Event::TrackProgress { .. } | Event::Progress { .. } => {
                return None;
            }
        })
    }

    fn relative(&self, path: &Path) -> String {
        path.strip_prefix(self.root)
            .unwrap_or(path)
            .display()
            .to_string()
    }

    fn progress(&mut self, text: &str) {
        if self.live {
            eprint!("\r\x1b[2K  {text}");
            let _ = std::io::stderr().flush();
            self.progress_shown = true;
        }
    }

    fn clear_progress(&mut self) {
        if self.progress_shown {
            eprint!("\r\x1b[2K");
            self.progress_shown = false;
        }
    }
}

fn kind_label(kind: DuplicateKind) -> String {
    match kind {
        DuplicateKind::Exact => "identique".into(),
        DuplicateKind::SameTitle => "même titre".into(),
        DuplicateKind::Laya(p) => format!("Laya {:.0} %", p * 100.0),
    }
}

/// Progress events are left out: too many lines for an agent to read.
fn to_json(event: &Event) -> Option<Value> {
    Some(match event {
        Event::Start { total } => json!({"event": "start", "total": total}),
        Event::TrackStart {
            query,
            index,
            total,
        } => json!({"event": "track_start", "query": query, "index": index, "total": total}),
        Event::TrackDone { index, file } => {
            json!({"event": "track_done", "index": index, "file": file})
        }
        Event::TrackFailed {
            index,
            query,
            reason,
        } => json!({"event": "track_failed", "index": index, "query": query, "reason": reason}),
        Event::Duplicate(group) => {
            let (kind, confidence) = match group.kind {
                DuplicateKind::Exact => ("exact", None),
                DuplicateKind::SameTitle => ("same_title", None),
                DuplicateKind::Laya(p) => ("laya", Some(p)),
            };
            json!({
                "event": "duplicate",
                "kind": kind,
                "confidence": confidence,
                "keep": song_json(&group.files[group.keep]),
                "remove": group.copies().map(song_json).collect::<Vec<_>>(),
            })
        }
        Event::Graded {
            file,
            grade,
            report,
        } => json!({"event": "graded", "file": file, "grade": grade, "report": report}),
        Event::Info { message } => json!({"event": "info", "message": message}),
        Event::Done { summary, can_apply } => {
            json!({"event": "done", "summary": summary, "can_apply": can_apply})
        }
        Event::TrackProgress { .. } | Event::Progress { .. } => return None,
    })
}

fn song_json(song: &SongFile) -> Value {
    json!({
        "path": song.path,
        "seconds": song.seconds,
        "bytes": song.bytes,
        "grade": song.grade,
    })
}
