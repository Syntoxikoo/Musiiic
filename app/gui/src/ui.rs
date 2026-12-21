//! The three screens: Home, Download and Settings, built with gpui-component.
//!
//! Background jobs report in a toast with their progress; when one ends, a
//! summary toast takes its place. A duplicate scan ends with a dialog where
//! the user picks the files to move. A click on a bar of the quality chart
//! lists its songs in another, where the ticked ones can be replaced by a
//! better copy. At the first launch, a guided tour points at the main
//! controls one by one (`tutorial.rs`).

mod bin_songs;
mod dedup_review;
mod download;
mod home;
mod job_toast;
mod quality_chart;
mod settings_page;
mod settings_store;
mod theme;
mod tutorial;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use gpui_kit::base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, Theme, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Div, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, Styled as _, Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};
use music_core::audio_analysis::Report;
use music_core::dedup::DuplicateGroup;
use music_core::jobs::{self, Event, JobKind, Msg};
use music_core::library::{Library, List, Stats};
use music_core::quality::{self, Grade};
use tutorial::Target;

/// Load the settings and apply their look. After `gpui_kit::init`.
pub fn init(cx: &mut App) {
    settings_store::init(cx);
}

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Home,
    Download,
    Settings,
}

/// Ids for the toasts that get replaced or removed.
struct JobToast;
struct SortToast;

/// A job that is running.
struct Job {
    task: jobs::Task,
    /// The newest thing the job said: shown in its toast
    line: String,
    /// Everything it said, for the summary (the sort's breakdown)
    details: Vec<String>,
    /// The songs that failed and why
    failures: Vec<(String, String)>,
    /// The songs downloading (their place in the list) and how far each is, in percent
    under_way: BTreeMap<usize, u8>,
    done: usize,
    total: usize,
    summary: Option<String>,
    can_apply: bool,
    stop: jobs::Stop,
    /// A stop was asked: the job ends after the current song
    stopping: bool,
    /// Dropping the task would stop listening to the job
    _task: Task<()>,
}

impl Job {
    fn kind(&self) -> JobKind {
        self.task.kind()
    }

    /// What the job does, for its toast: looked up each time, so it follows
    /// a change of language.
    fn title(&self) -> SharedString {
        match &self.task {
            jobs::Task::Download => ts!("job.download"),
            jobs::Task::FindDuplicates => ts!("job.find_duplicates"),
            jobs::Task::CleanDuplicates(_) => ts!("job.clean_duplicates"),
            jobs::Task::Sort { apply: false } => ts!("job.sort_preview"),
            jobs::Task::Sort { apply: true } => ts!("job.sort_apply"),
            jobs::Task::FetchClassifier => ts!("job.classifier"),
            jobs::Task::GradeLibrary { .. } => ts!("job.grade"),
            jobs::Task::Upgrade(_) => ts!("job.upgrade"),
        }
    }

    /// How far the download is, in percent: the songs handled plus their share
    /// of the songs under way.
    fn download_percent(&self) -> f32 {
        let under_way: f32 = self.under_way.values().map(|&p| p as f32 / 100.).sum();
        100. * (self.done as f32 + under_way) / self.total.max(1) as f32
    }
}

pub struct MusicApp {
    screen: Screen,
    library: Library,
    stats: Stats,
    to_download: Vec<String>,
    failed: Vec<String>,
    job: Option<Job>,
    /// Groups reported by the running duplicate scan
    found: Vec<DuplicateGroup>,
    /// The report and grade stored in each song's tags, for the songs
    /// analysed so far
    analyses: HashMap<PathBuf, (Report, Grade)>,
    /// Reading them again; dropped when a job starts, since a job's own
    /// events are newer than what it would find
    analyses_scan: Option<Task<()>>,
    /// What the quality chart counts
    metric: quality_chart::Metric,
    /// The guided tour: its step, and where its control is
    tour: tutorial::Tour,
    /// Light or dark with the system, while no theme is chosen
    _appearance: Subscription,
}

impl MusicApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let main_folder = settings_store::get(cx).main_folder.clone();
        let (library, errors) = Library::open(Library::last_used(), &main_folder);
        let mut app = MusicApp {
            screen: Screen::Home,
            library,
            stats: Stats::default(),
            to_download: vec![],
            failed: vec![],
            job: None,
            found: vec![],
            analyses: HashMap::new(),
            analyses_scan: None,
            metric: quality_chart::Metric::Grade,
            tour: tutorial::Tour::default(),
            _appearance: cx.observe_window_appearance(window, |_, window, cx| {
                if settings_store::get(cx).theme.is_empty() {
                    Theme::sync_system_appearance(Some(window), cx);
                }
            }),
        };
        app.reload();
        app.scan_analyses(cx);
        if !settings_store::get(cx).tutorial_done {
            app.start_tour(cx);
        }
        if !errors.is_empty() {
            // the window's toast layer exists once this view is in place
            cx.defer_in(window, move |_, window, cx| {
                for e in &errors {
                    window.push_notification(Notification::error(e.clone()), cx);
                }
            });
        }
        app
    }

    /// Read the lists and sizes again from disk.
    fn reload(&mut self) {
        self.to_download = List::ToDownload.read();
        self.failed = List::Failed.read();
        self.stats = self.library.stats();
    }

    /// Read every song's report and grade from its tags, in the background:
    /// songs were added, moved or graded.
    fn scan_analyses(&mut self, cx: &mut Context<Self>) {
        let library = self.library.clone();
        self.analyses_scan = Some(cx.spawn(async move |this, cx| {
            let analyses = cx
                .background_spawn(async move { quality::library_reports(&library) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.analyses = analyses;
                app.analyses_scan = None;
                cx.notify();
            });
        }));
    }

    // ---- jobs -------------------------------------------------------------

    fn start(&mut self, task: jobs::Task, window: &mut Window, cx: &mut Context<Self>) {
        if self.job.is_some() {
            return;
        }
        window.remove_notification::<SortToast>(cx);
        self.found.clear();
        self.analyses_scan = None;

        let settings = settings_store::get(cx).clone();
        let (rx, stop) = jobs::run(task.clone(), self.library.clone(), settings);
        let listener = cx.spawn_in(window, async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let alive = this.update_in(cx, |app, window, cx| {
                    app.on_job(msg, window, cx);
                    cx.notify();
                });
                if alive.is_err() {
                    break; // window closed
                }
            }
        });
        self.job = Some(Job {
            task,
            line: String::new(),
            details: vec![],
            failures: vec![],
            under_way: BTreeMap::new(),
            done: 0,
            total: 0,
            summary: None,
            can_apply: false,
            stop,
            stopping: false,
            _task: listener,
        });
        window.push_notification(job_toast::job_toast(cx.entity().downgrade()), cx);
        cx.notify();
    }

    /// Ask the running job to stop (the download and the grading listen).
    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.job.as_mut() {
            job.stop.stop();
            job.stopping = true;
            cx.notify();
        }
    }

    fn on_job(&mut self, msg: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match msg {
            Msg::Event(event) => self.on_event(event),
            Msg::Finished(result) => {
                let job = self.job.take();
                window.remove_notification::<JobToast>(cx);
                self.reload();
                self.scan_analyses(cx);
                match (result, job) {
                    (Err(e), _) => window.push_notification(
                        Notification::error(e)
                            .title(ts!("common.error"))
                            .autohide(false),
                        cx,
                    ),
                    (Ok(()), Some(job)) => self.finished(job, window, cx),
                    (Ok(()), None) => {}
                }
            }
        }
    }

    fn on_event(&mut self, event: Event) {
        if let Event::Duplicate(group) = event {
            self.found.push(group);
            return;
        }
        let Some(job) = self.job.as_mut() else {
            return;
        };
        match event {
            Event::Start { total } => job.total = total,
            Event::TrackStart {
                query,
                index,
                total,
            } => {
                (job.line, job.total) = (query, total);
                job.under_way.insert(index, 0);
            }
            Event::TrackProgress { index, percent } => {
                if let Some(p) = job.under_way.get_mut(&index) {
                    *p = percent;
                }
            }
            Event::Progress { done, total } => (job.done, job.total) = (done, total),
            Event::TrackDone { index, file } => {
                job.under_way.remove(&index);
                job.done += 1;
                job.line = format!("✓ {file}");
                self.reload();
            }
            Event::TrackFailed {
                index,
                query,
                reason,
            } => {
                job.under_way.remove(&index);
                job.done += 1;
                job.line = format!("✗ {query}");
                job.failures.push((query, reason));
                self.reload();
            }
            Event::Info { message } => {
                job.line = message.clone();
                job.details.push(message);
            }
            Event::Done { summary, can_apply } => {
                job.summary = Some(summary);
                job.can_apply = can_apply;
            }
            Event::Duplicate(_) => unreachable!("handled above"),
            Event::Graded {
                file,
                grade,
                report,
            } => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                job.line = format!("{grade} · {name}");
                self.analyses.insert(file, (report, grade));
            }
        }
    }

    /// The toast (or dialog) that follows a job that went well.
    fn finished(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let summary = job
            .summary
            .clone()
            .unwrap_or_else(|| t!("job.done").into_owned());
        let note = match job.task {
            jobs::Task::FindDuplicates if !self.found.is_empty() => {
                self.review_duplicates(window, cx);
                return;
            }
            jobs::Task::Sort { apply: false } if job.can_apply => {
                let app = cx.entity().downgrade();
                let details = job.details.clone();
                Notification::new()
                    .id::<SortToast>()
                    .title(summary)
                    // The button goes under the table, not beside it (as `.action`
                    // would): beside it, it takes half the toast's width.
                    .content(move |_, _, cx| {
                        let app = app.clone();
                        let apply = Button::new("sort-apply")
                            .primary()
                            .small()
                            .label(t!("job.sort_apply_button"))
                            .on_click(move |_, window, cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.start(jobs::Task::Sort { apply: true }, window, cx)
                                });
                            });
                        v_flex()
                            .gap_3()
                            .child(parse_details(&details, cx))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().warning)
                                            .child(ts!("job.sort_close_rekordbox")),
                                    )
                                    .child(apply),
                            )
                            .into_any_element()
                    })
            }
            jobs::Task::Sort { apply: false } => {
                let details = job.details.clone();
                Notification::new()
                    .title(summary)
                    .content(move |_, _, cx| parse_details(&details, cx).into_any_element())
                    .autohide(false)
            }
            jobs::Task::Download | jobs::Task::Upgrade(_) if !job.failures.is_empty() => {
                let mut lines = job
                    .failures
                    .iter()
                    .take(5)
                    .map(|(query, reason)| t!("job.failure", query = query, reason = reason))
                    .collect::<Vec<_>>();
                if job.failures.len() > 5 {
                    lines.push(t!("job.more_failures", count = job.failures.len() - 5));
                }
                Notification::warning(lines.join("\n"))
                    .title(summary)
                    .autohide(false)
            }
            _ => Notification::success(summary),
        };
        window.push_notification(note, cx);
    }

    // ---- actions ----------------------------------------------------------

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            window.push_notification(Notification::error(ts!("job.clipboard_empty")), cx);
            return;
        };
        let note = match List::ToDownload.add_lines(&text) {
            Ok(0) => Notification::info(ts!("job.already_listed")),
            Ok(1) => Notification::success(ts!("job.songs_added_one", count = 1)),
            Ok(n) => Notification::success(ts!("job.songs_added", count = n)),
            Err(e) => Notification::error(ts!("common.error_detail", error = e)),
        };
        window.push_notification(note, cx);
        self.reload();
        cx.notify();
    }

    /// Run a change to the song lists, then show them again.
    fn change_lists(
        &mut self,
        change: impl FnOnce() -> std::io::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = change() {
            window.push_notification(
                Notification::error(ts!("common.error_detail", error = e)),
                cx,
            );
        }
        self.reload();
        cx.notify();
    }

    fn choose_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(ts!("common.choose")),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |app, window, cx| {
                    let main_folder = settings_store::get(cx).main_folder.clone();
                    let (library, errors) = Library::open(path, &main_folder);
                    app.switch_library(library, cx);
                    for e in errors {
                        window.push_notification(Notification::error(e), cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Another folder, or the same one with another main folder: count and read it again.
    fn switch_library(&mut self, library: Library, cx: &mut Context<Self>) {
        self.library = library;
        self.reload();
        self.analyses.clear();
        self.scan_analyses(cx);
        cx.notify();
    }

    fn go(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.screen = screen;
        self.tour_follow(screen);
        cx.notify();
    }
}

impl Render for MusicApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tour_frame_start();
        let screen = match self.screen {
            Screen::Home => self.home(cx),
            Screen::Download => self.download(cx),
            Screen::Settings => self.settings_screen(cx),
        };
        let theme = cx.theme();
        v_flex()
            .size_full()
            .gap_4()
            .p_5()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .gap_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .child(ts!("common.library", path = self.library.root.display())),
                    )
                    .child(
                        self.tour_target(
                            Target::Settings,
                            Button::new("settings")
                                .ghost()
                                .icon(IconName::Settings)
                                .label(t!("common.settings"))
                                .on_click(
                                    cx.listener(|app, _, _, cx| app.go(Screen::Settings, cx)),
                                ),
                            cx,
                        ),
                    )
                    .child(
                        self.tour_target(
                            Target::Library,
                            Button::new("library")
                                .outline()
                                .label(t!("common.change_folder"))
                                .disabled(self.job.is_some())
                                .on_click(cx.listener(|app, _, window, cx| {
                                    if app.job.is_none() {
                                        app.choose_library(window, cx);
                                    }
                                })),
                            cx,
                        ),
                    ),
            )
            .child(screen.flex_1().min_h_0())
            // last: the screens and the header have marked the tour's control
            .children(self.tour_overlay(window, cx))
    }
}

// ---- shared building blocks ---------------------------------------------

fn card(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .p_4()
        .rounded(theme.radius_lg)
        .bg(theme.group_box)
        .border_1()
        .border_color(theme.border)
}

fn format_size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 {
        let value = decimal(&format!("{gb:.1}"));
        t!("common.gigabytes", value = value).into_owned()
    } else {
        let value = format!("{:.0}", bytes as f64 / 1e6);
        t!("common.megabytes", value = value).into_owned()
    }
}

/// A formatted number with the UI language's decimal mark ("4.5" → "4,5" in French).
fn decimal(number: &str) -> String {
    number.replace('.', &t!("common.decimal_separator"))
}

/// 245.3 → "4:05"
fn minutes(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The sort's "label : value" lines (from `music_core`; "label: value" in
/// English) as a table.
fn parse_details(lines: &[String], cx: &App) -> Div {
    details_table(
        lines
            .iter()
            // "label : value" in French, "label: value" in English
            .map(|line| match line.rsplit_once(": ") {
                Some((label, value)) => (label.trim_end(), value),
                None => (line.as_str(), ""),
            }),
        cx,
    )
}

/// Label and value pairs as a table: muted label, bold value on the right.
fn details_table<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .mt_1()
        .gap_1p5()
        .text_sm()
        .children(rows.into_iter().map(|(label, value)| {
            h_flex()
                .items_start()
                .gap_4()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .gap_x_1()
                        .text_color(muted)
                        .children(label_parts(label, cx)),
                )
                // never squeezed: the label wraps instead
                .child(div().flex_none().font_semibold().child(value.to_string()))
        }))
}

/// A label's words, with folder names (`in-play/`) as code chips.
fn label_parts(label: &str, cx: &App) -> Vec<AnyElement> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, parts: &mut Vec<AnyElement>| {
        if !text.is_empty() {
            parts.push(div().child(std::mem::take(text)).into_any_element());
        }
    };
    for word in label.split_whitespace() {
        if word.ends_with('/') {
            flush(&mut text, &mut parts);
            parts.push(code(word, cx).into_any_element());
        } else {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
    }
    flush(&mut text, &mut parts);
    parts
}

/// A path or folder name, set apart like inline code.
fn code(text: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .px_1()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .text_color(theme.foreground)
        .child(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_as_minutes() {
        assert_eq!(minutes(245.3), "4:05");
        assert_eq!(minutes(59.6), "1:00");
    }

    #[test]
    fn sizes_are_metric() {
        // the locale is global: tests only ever set French
        music_core::set_language("fr");
        assert_eq!(format_size(12_340_000_000), "12,3 Go");
        assert_eq!(format_size(456_000_000), "456 Mo");
    }
}
