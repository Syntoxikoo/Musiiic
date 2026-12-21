//! A grade for each song's audio quality, kept in its tags next to the measurements it comes
//! from, so a later scan skips songs already analysed.
//!
//! Two fields are written (see [`tags`](crate::tags)):
//! - `MUSIIIC_ANALYSIS`: the [`Report`] as JSON,
//! - `MUSIIIC_GRADE`: the [`Grade`] letter.
//!
//! A song is analysed again only when its report is missing, unreadable or from an older
//! [`REPORT_VERSION`]. When only the grading rules change, the grade is recomputed from the
//! stored report, without decoding.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::audio_analysis::{self, REPORT_VERSION, Report};
use crate::jobs::{Emitter, Event, Stop};
use crate::library::Library;
use crate::tags;

pub const ANALYSIS_KEY: &str = "MUSIIIC_ANALYSIS";
pub const GRADE_KEY: &str = "MUSIIIC_GRADE";

/// From A (nothing audibly lost) to E (heavily low-passed); F is broken: silent, or with
/// audio missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Grade {
    A,
    B,
    C,
    D,
    E,
    F,
}

impl Grade {
    pub const ALL: [Grade; 6] = [Grade::A, Grade::B, Grade::C, Grade::D, Grade::E, Grade::F];

    pub fn as_str(self) -> &'static str {
        match self {
            Grade::A => "A",
            Grade::B => "B",
            Grade::C => "C",
            Grade::D => "D",
            Grade::E => "E",
            Grade::F => "F",
        }
    }

    /// One step worse (E stays E: only a broken file is F).
    fn lower(self) -> Self {
        match self {
            Grade::A => Grade::B,
            Grade::B => Grade::C,
            Grade::C => Grade::D,
            Grade::D | Grade::E => Grade::E,
            Grade::F => Grade::F,
        }
    }
}

impl fmt::Display for Grade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Grade {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Grade::ALL
            .into_iter()
            .find(|g| g.as_str() == s.trim())
            .ok_or(())
    }
}

/// Lowest cutoff for each grade. An mp3 encoder low-passes according to the bitrate (LAME:
/// 320 kb/s → 20.5 kHz, 256 → 19.7, 192 → 18.6, 128 → 17.0, 96 → 15.1), so the cutoff tells the
/// bitrate the song really had, whatever its file claims now.
const CUTOFF_FLOORS_HZ: [(Grade, u32); 4] = [
    (Grade::A, 19_500), // ≥ 256 kb/s, or lossless
    (Grade::B, 18_500), // 192-224 kb/s
    (Grade::C, 16_500), // 128-160 kb/s
    (Grade::D, 15_000), // ~ 96-112 kb/s, YouTube's 128 kb/s AAC
];
/// More audio than this missing (a cut-off end, a corrupt stretch) makes the file broken.
const BROKEN_MISSING_S: f64 = 0.5;
/// Less than that, but more than this or any bad packet, is an audible glitch: one grade lower.
const GLITCH_MISSING_S: f64 = 0.05;
/// A true peak above this clips on the way to the speakers: one grade lower too (strict: loud
/// masters often go a little over once encoded).
const CLIPPING_DBTP: f64 = 0.0;
/// Integrated loudness reported for silence (see `audio_analysis`).
const SILENT_LUFS: f64 = -70.0;

pub fn grade(r: &Report) -> Grade {
    if r.duration_s == 0.0 || r.integrated_lufs <= SILENT_LUFS || r.missing_s > BROKEN_MISSING_S {
        return Grade::F;
    }
    let by_bandwidth = CUTOFF_FLOORS_HZ
        .iter()
        .find(|(_, floor)| r.cutoff_hz >= *floor)
        .map_or(Grade::E, |(g, _)| *g);
    let glitch = r.bad_packets > 0 || r.missing_s > GLITCH_MISSING_S;
    if glitch || r.true_peak_dbtp > CLIPPING_DBTP {
        by_bandwidth.lower()
    } else {
        by_bandwidth
    }
}

/// What a song's tags say, if they hold a report of the current version.
pub fn stored(path: &Path) -> Option<(Report, Option<Grade>)> {
    let [analysis, grade]: [Option<String>; 2] = tags::read(path, &[ANALYSIS_KEY, GRADE_KEY])
        .ok()?
        .try_into()
        .ok()?;
    let report: Report = serde_json::from_str(&analysis?).ok()?;
    (report.version == REPORT_VERSION).then(|| (report, grade.and_then(|g| g.parse().ok())))
}

/// The report and grade in the tags of each song of the library that has a current report:
/// tags only, nothing decoded, on all cores.
pub fn library_reports(lib: &Library) -> HashMap<PathBuf, (Report, Grade)> {
    let files = lib.audio_files();
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
    let chunk = files.len().div_ceil(workers).max(1);
    std::thread::scope(|s| {
        let parts: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .filter_map(|path| {
                            let (report, stored_grade) = stored(path)?;
                            // a grade lost from the tags is the report's
                            let grade = stored_grade.unwrap_or_else(|| grade(&report));
                            Some((path.clone(), (report, grade)))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap_or_default())
            .collect()
    })
}

/// How a song was handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Decoded and measured, tags written.
    Analyzed,
    /// Report already there; only the grade was rewritten, if it had changed.
    Kept,
}

/// Grade one song: reuse the report in its tags unless `force`, else analyse it, then write
/// whatever changed.
pub fn grade_file(path: &Path, force: bool) -> anyhow::Result<(Report, Grade)> {
    grade_file_inner(path, force).map(|(r, g, _)| (r, g))
}

fn grade_file_inner(path: &Path, force: bool) -> anyhow::Result<(Report, Grade, Outcome)> {
    let previous = if force { None } else { stored(path) };
    let (report, old_grade, outcome) = match previous {
        Some((report, old)) => (report, old, Outcome::Kept),
        None => (
            audio_analysis::analyze(path)?.report(),
            None,
            Outcome::Analyzed,
        ),
    };
    let grade = grade(&report);
    match outcome {
        Outcome::Analyzed => tags::write(
            path,
            &[
                (ANALYSIS_KEY, &serde_json::to_string(&report)?),
                (GRADE_KEY, grade.as_str()),
            ],
        )?,
        _ if old_grade != Some(grade) => tags::write(path, &[(GRADE_KEY, grade.as_str())])?,
        _ => {}
    }
    Ok((report, grade, outcome))
}

/// The library job: grade every song in in-play/ and unsorted/, on all cores. Stops after the
/// songs under way when asked.
pub fn grade_library(lib: &Library, force: bool, stop: &Stop, out: &Emitter) -> anyhow::Result<()> {
    let files = lib.audio_files();
    let total = files.len();
    out.emit(Event::Start { total });

    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let tally = Mutex::new(Tally::default());
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..workers.min(total) {
            s.spawn(|| {
                while !stop.requested() {
                    let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    let result = grade_file_inner(path, force);
                    tally.lock().unwrap().add(&result);
                    match result {
                        Ok((report, grade, _)) => out.emit(Event::Graded {
                            file: path.clone(),
                            grade,
                            report,
                        }),
                        Err(e) => out.info(t!(
                            "quality.failed",
                            file = relative(path, lib),
                            error = format!("{e:#}")
                        )),
                    }
                    let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                    out.emit(Event::Progress { done, total });
                }
            });
        }
    });

    out.emit(Event::Done {
        summary: tally.into_inner().unwrap().summary(stop.requested()),
        can_apply: false,
    });
    Ok(())
}

fn relative(path: &Path, lib: &Library) -> String {
    path.strip_prefix(&lib.root)
        .unwrap_or(path)
        .display()
        .to_string()
}

#[derive(Default)]
struct Tally {
    analyzed: usize,
    kept: usize,
    failed: usize,
    grades: [usize; Grade::ALL.len()],
}

impl Tally {
    fn add(&mut self, result: &anyhow::Result<(Report, Grade, Outcome)>) {
        match result {
            Ok((_, grade, outcome)) => {
                self.grades[*grade as usize] += 1;
                match outcome {
                    Outcome::Analyzed => self.analyzed += 1,
                    _ => self.kept += 1,
                }
            }
            Err(_) => self.failed += 1,
        }
    }

    fn summary(&self, stopped: bool) -> String {
        let grades: Vec<String> = Grade::ALL
            .iter()
            .zip(self.grades)
            .filter(|(_, n)| *n > 0)
            .map(|(g, n)| t!("quality.grade_count", grade = g, count = n).to_string())
            .collect();
        let mut s = t!(
            "quality.summary",
            analyzed = self.analyzed,
            kept = self.kept,
            failed = self.failed
        )
        .to_string();
        if !grades.is_empty() {
            s = t!(
                "quality.summary_with_grades",
                summary = s,
                grades = grades.join(", ")
            )
            .to_string();
        }
        if stopped {
            s = t!("quality.summary_stopped", summary = s).to_string();
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(cutoff_hz: u32) -> Report {
        Report {
            version: REPORT_VERSION,
            codec: "mp3".into(),
            sample_rate: 44_100,
            channels: 2,
            duration_s: 200.0,
            bitrate_kbps: 320,
            missing_s: 0.0,
            bad_packets: 0,
            integrated_lufs: -9.0,
            lra: 6.0,
            true_peak_dbtp: -0.5,
            cutoff_hz,
        }
    }

    #[test]
    fn bandwidth_sets_the_grade() {
        for (cutoff, g) in [
            (22_050, Grade::A),
            (20_500, Grade::A),
            (19_700, Grade::A),
            (18_600, Grade::B),
            (17_000, Grade::C),
            (16_000, Grade::D),
            (11_000, Grade::E),
        ] {
            assert_eq!(grade(&report(cutoff)), g, "{cutoff} Hz");
        }
    }

    #[test]
    fn a_glitch_costs_one_grade_and_missing_audio_breaks_it() {
        let glitch = Report {
            bad_packets: 2,
            ..report(22_050)
        };
        assert_eq!(grade(&glitch), Grade::B);
        let low = Report {
            bad_packets: 2,
            ..report(11_000)
        };
        assert_eq!(grade(&low), Grade::E);
        let cut = Report {
            missing_s: 3.0,
            ..report(22_050)
        };
        assert_eq!(grade(&cut), Grade::F);
    }

    #[test]
    fn a_true_peak_above_0_dbtp_costs_one_grade() {
        let at = |dbtp| Report {
            true_peak_dbtp: dbtp,
            ..report(22_050)
        };
        assert_eq!(grade(&at(0.0)), Grade::A);
        assert_eq!(grade(&at(0.1)), Grade::B);
        // clipping and a glitch together still cost one grade
        let both = Report {
            bad_packets: 1,
            ..at(1.5)
        };
        assert_eq!(grade(&both), Grade::B);
    }

    #[test]
    fn silence_and_empty_files_are_broken() {
        assert_eq!(
            grade(&Report {
                integrated_lufs: -70.0,
                ..report(22_050)
            }),
            Grade::F
        );
        assert_eq!(
            grade(&Report {
                duration_s: 0.0,
                ..report(22_050)
            }),
            Grade::F
        );
    }

    #[test]
    fn grade_letters_round_trip() {
        for g in Grade::ALL {
            assert_eq!(g.as_str().parse(), Ok(g));
        }
        assert!("X".parse::<Grade>().is_err());
    }

    fn fixture_copy() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.mp3");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/complete_xing.mp3");
        std::fs::copy(src, &path).unwrap();
        (dir, path)
    }

    #[test]
    fn a_graded_file_is_not_analysed_again() {
        let (_dir, path) = fixture_copy();
        assert!(stored(&path).is_none());

        let (report, grade, outcome) = grade_file_inner(&path, false).unwrap();
        assert_eq!(outcome, Outcome::Analyzed);
        assert_eq!(stored(&path), Some((report.clone(), Some(grade))));

        let (again, _, outcome) = grade_file_inner(&path, false).unwrap();
        assert_eq!(outcome, Outcome::Kept);
        assert_eq!(again, report);

        let (_, _, outcome) = grade_file_inner(&path, true).unwrap();
        assert_eq!(outcome, Outcome::Analyzed);
    }

    #[test]
    fn a_stale_grade_is_rewritten_without_decoding() {
        let (_dir, path) = fixture_copy();
        let (report, grade, _) = grade_file_inner(&path, false).unwrap();
        let wrong = if grade == Grade::A {
            Grade::E
        } else {
            Grade::A
        };
        tags::write(&path, &[(GRADE_KEY, wrong.as_str())]).unwrap();

        let (_, regraded, outcome) = grade_file_inner(&path, false).unwrap();
        assert_eq!((regraded, outcome), (grade, Outcome::Kept));
        assert_eq!(stored(&path), Some((report, Some(grade))));
    }

    #[test]
    fn library_reports_lists_only_analysed_songs() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::new(dir.path().to_path_buf(), "in-play");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/complete_xing.mp3");
        let (graded, new) = (lib.main().join("a.mp3"), lib.unsorted().join("b.mp3"));
        for path in [&graded, &new] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(&src, path).unwrap();
        }
        let (report, grade) = grade_file(&graded, false).unwrap();

        assert_eq!(
            library_reports(&lib),
            HashMap::from([(graded, (report, grade))])
        );
    }

    #[test]
    fn an_older_report_version_is_analysed_again() {
        let (_dir, path) = fixture_copy();
        let old = Report {
            version: REPORT_VERSION - 1,
            ..report(16_000)
        };
        tags::write(
            &path,
            &[(ANALYSIS_KEY, &serde_json::to_string(&old).unwrap())],
        )
        .unwrap();
        assert!(stored(&path).is_none());
        let (_, _, outcome) = grade_file_inner(&path, false).unwrap();
        assert_eq!(outcome, Outcome::Analyzed);
    }
}
