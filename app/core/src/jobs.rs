//! Long tasks (download, duplicate scan, sort) run on their own thread and
//! report to the UI through a channel of [`Event`]s.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::audio_analysis::Report;
use crate::dedup::{self, DuplicateGroup};
use crate::library::Library;
use crate::quality::{self, Grade};
use crate::settings::Settings;
use crate::{download, rekordbox, upgrade};

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Start {
        total: usize,
    },
    /// A song starts. A few download at once, so the `Track*` events of
    /// different songs interleave: `index` (its place in the list, from 1)
    /// tells them apart.
    TrackStart {
        query: String,
        index: usize,
        total: usize,
    },
    TrackProgress {
        index: usize,
        percent: u8,
    },
    TrackDone {
        index: usize,
        file: String,
    },
    TrackFailed {
        index: usize,
        query: String,
        reason: String,
    },
    Progress {
        done: usize,
        total: usize,
    },
    Duplicate(DuplicateGroup),
    /// A song's grade, new or read back from its tags.
    Graded {
        file: PathBuf,
        grade: Grade,
        report: Report,
    },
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
    Grade,
    Upgrade,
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
    /// Grade the audio quality of every song; with `force`, analyse again songs already graded.
    GradeLibrary {
        force: bool,
    },
    /// Look on YouTube for a better copy of each of these songs, and put the
    /// ones found in their place (see `upgrade.rs`).
    Upgrade(Vec<PathBuf>),
}

impl Task {
    pub fn kind(&self) -> JobKind {
        match self {
            Task::Download => JobKind::Download,
            Task::FindDuplicates | Task::CleanDuplicates(_) => JobKind::Dedup,
            Task::Sort { .. } => JobKind::Sort,
            Task::FetchClassifier => JobKind::Classifier,
            Task::GradeLibrary { .. } => JobKind::Grade,
            Task::Upgrade(_) => JobKind::Upgrade,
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

/// Asks a running job to stop. The download drops the songs under way, which
/// stay in the list, so a later download resumes there; the upgrade drops
/// them too, leaving them as they were; the grading ends after the songs
/// under way. The other jobs don't listen.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn requested(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Resolves once a stop is asked.
    pub(crate) async fn wait(&self) {
        while !self.requested() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// Start a job with these settings. Messages arrive on the returned channel,
/// ending with [`Msg::Finished`]; the [`Stop`] asks the job to end early.
///
/// One job at a time across processes (the app and the command line): a job
/// that finds another one running ends at once with an error.
pub fn run(task: Task, lib: Library, settings: Settings) -> (async_channel::Receiver<Msg>, Stop) {
    let (tx, rx) = async_channel::unbounded();
    let out = Emitter(tx.clone());
    let stop = Stop::default();
    let job_stop = stop.clone();
    std::thread::spawn(move || {
        let _lock = match lock() {
            Ok(lock) => lock,
            Err(e) => {
                let _ = tx.send_blocking(Msg::Finished(Err(e)));
                return;
            }
        };
        let result = match task {
            Task::Download => download::download_all(&lib, &settings, &job_stop, &out),
            Task::FindDuplicates => dedup::find_duplicates(&lib, settings.use_classifier, &out),
            Task::CleanDuplicates(files) => dedup::move_to_duplicates(&lib, &files, &out),
            Task::Sort { apply } => sort(&lib, apply, &out),
            Task::FetchClassifier => dedup::fetch_classifier(&out),
            Task::GradeLibrary { force } => quality::grade_library(&lib, force, &job_stop, &out),
            Task::Upgrade(files) => {
                upgrade::upgrade_songs(&lib, &files, &settings, &job_stop, &out)
            }
        };
        let _ = tx.send_blocking(Msg::Finished(result.map_err(|e| format!("{e:#}"))));
    });
    (rx, stop)
}

/// An exclusive lock on `<app folder>/job.lock`, released when the returned
/// file is dropped or the process ends (so a crash leaves no stale lock).
/// When the file can't be opened at all, the job runs unlocked.
fn lock() -> Result<Option<std::fs::File>, String> {
    let dir = crate::library::app_dir();
    let _ = std::fs::create_dir_all(&dir);
    let Ok(file) = std::fs::File::create(dir.join("job.lock")) else {
        return Ok(None);
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err("Une autre tâche est déjà en cours (dans MUSIIIC ou musiiic-cli)".into())
        }
        Err(std::fs::TryLockError::Error(_)) => Ok(None),
    }
}

fn sort(lib: &Library, apply: bool, out: &Emitter) -> anyhow::Result<()> {
    let opts = rekordbox::SortOptions {
        main: lib.main(),
        unsorted: lib.unsorted(),
        apply,
        rekordbox_dir: std::env::var_os("MUSIIIC_REKORDBOX_DIR").map(PathBuf::from),
    };
    let outcome = rekordbox::sort_by_playlist(&opts, &mut |line| out.info(line))?;
    out.emit(Event::Done {
        summary: outcome.summary,
        can_apply: outcome.can_apply,
    });
    Ok(())
}
