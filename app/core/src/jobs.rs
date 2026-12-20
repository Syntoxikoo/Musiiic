//! Long tasks (download, duplicate scan, sort) run on their own thread and
//! report to the UI through a channel of [`Event`]s.

use std::path::PathBuf;

use crate::dedup::{self, DuplicatePair};
use crate::library::Library;
use crate::settings::Settings;
use crate::{download, rekordbox};

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Start {
        total: usize,
    },
    TrackStart {
        query: String,
        index: usize,
        total: usize,
    },
    TrackProgress {
        percent: u8,
    },
    TrackDone {
        file: String,
    },
    TrackFailed {
        query: String,
        reason: String,
    },
    Progress {
        done: usize,
        total: usize,
    },
    Duplicate(DuplicatePair),
    Info {
        message: String,
    },
    Done {
        summary: String,
        can_apply: bool,
    },
}

/// What the job thread sends to the UI.
#[derive(Debug)]
pub enum Msg {
    Event(Event),
    /// The job ended; `Err` holds the message to show.
    Finished(Result<(), String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Download,
    Dedup,
    Sort,
    Classifier,
}

/// What a job should do.
#[derive(Debug, Clone, PartialEq)]
pub enum Task {
    Download,
    /// Scan only: report the pairs, change nothing.
    FindDuplicates,
    /// Move these files to duplicates/.
    CleanDuplicates(Vec<PathBuf>),
    /// Without `apply`, only say what would change.
    Sort {
        apply: bool,
    },
    /// Download the Laya model (when it is turned on in the settings).
    FetchClassifier,
}

impl Task {
    pub fn kind(&self) -> JobKind {
        match self {
            Task::Download => JobKind::Download,
            Task::FindDuplicates | Task::CleanDuplicates(_) => JobKind::Dedup,
            Task::Sort { .. } => JobKind::Sort,
            Task::FetchClassifier => JobKind::Classifier,
        }
    }
}

/// The job's side of the channel.
#[derive(Clone)]
pub struct Emitter(async_channel::Sender<Msg>);

impl Emitter {
    pub fn emit(&self, event: Event) {
        // the UI may have gone away: nothing to do then
        let _ = self.0.send_blocking(Msg::Event(event));
    }

    pub fn info(&self, message: impl Into<String>) {
        self.emit(Event::Info {
            message: message.into(),
        });
    }

    #[cfg(test)]
    pub fn for_test() -> (Self, async_channel::Receiver<Msg>) {
        let (tx, rx) = async_channel::unbounded();
        (Self(tx), rx)
    }
}

/// Start a job with these settings. Messages arrive on the returned channel,
/// ending with [`Msg::Finished`].
pub fn run(task: Task, lib: Library, settings: Settings) -> async_channel::Receiver<Msg> {
    let (tx, rx) = async_channel::unbounded();
    let out = Emitter(tx.clone());
    std::thread::spawn(move || {
        let result = match task {
            Task::Download => download::download_all(&lib, &settings, &out),
            Task::FindDuplicates => dedup::find_duplicates(&lib, settings.use_classifier, &out),
            Task::CleanDuplicates(files) => dedup::move_to_duplicates(&lib, &files, &out),
            Task::Sort { apply } => sort(&lib, apply, &out),
            Task::FetchClassifier => dedup::fetch_classifier(&out),
        };
        let _ = tx.send_blocking(Msg::Finished(result.map_err(|e| format!("{e:#}"))));
    });
    rx
}

fn sort(lib: &Library, apply: bool, out: &Emitter) -> anyhow::Result<()> {
    let opts = rekordbox::SortOptions {
        main: lib.main(),
        unsorted: lib.unsorted(),
        apply,
        rekordbox_dir: std::env::var_os("MUSICDL_REKORDBOX_DIR").map(PathBuf::from),
    };
    let outcome = rekordbox::sort_by_playlist(&opts, &mut |line| out.info(line))?;
    out.emit(Event::Done {
        summary: outcome.summary,
        can_apply: outcome.can_apply,
    });
    Ok(())
}
