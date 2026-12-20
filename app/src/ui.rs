//! The two screens: Home ("UI") and Download ("UI 2"), built with gpui-component.
//!
//! Background jobs report in a toast with their progress; when one ends, a
//! summary toast takes its place. A duplicate scan ends with a dialog where
//! the user picks the files to move.

mod settings_page;

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::chart::PieChart;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Div, Hsla, IntoElement, ParentElement as _, PathPromptOptions,
    Render, Styled as _, Task, WeakEntity, Window, div, prelude::*, px, rgb,
};

use crate::jobs::{self, DuplicateKind, DuplicatePair, Event, JobKind, Msg, SongFile};
use crate::library::{self, AppConfig, Library, Stats};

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
    title: &'static str,
    /// The newest thing the job said: shown in its toast
    line: String,
    /// Everything it said, for the summary (the sort's breakdown)
    details: Vec<String>,
    failures: Vec<String>,
    percent: u8,
    done: usize,
    total: usize,
    summary: Option<String>,
    can_apply: bool,
    /// Dropping the task would stop listening to the job
    _task: Task<()>,
}

impl Job {
    fn kind(&self) -> JobKind {
        self.task.kind()
    }
}

pub struct MusicApp {
    screen: Screen,
    library: Library,
    stats: Stats,
    to_download: Vec<String>,
    failed: Vec<String>,
    job: Option<Job>,
    /// Pairs reported by the running duplicate scan
    found: Vec<DuplicatePair>,
}

impl MusicApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut app = MusicApp {
            screen: Screen::Home,
            library: Library {
                root: PathBuf::new(),
            },
            stats: Stats::default(),
            to_download: vec![],
            failed: vec![],
            job: None,
            found: vec![],
        };
        let errors = app.set_library(AppConfig::load().library, cx);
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

    /// Switch library; returns the problems to show.
    fn set_library(&mut self, root: PathBuf, cx: &mut App) -> Vec<String> {
        let mut errors = Vec::new();
        if let Err(e) = std::fs::create_dir_all(root.join("mp3")) {
            errors.push(format!("Impossible de créer {} : {e}", root.display()));
        }
        if let Err(e) = library::adopt_old_lists(&root) {
            errors.push(format!("Listes de {} non reprises : {e}", root.display()));
        }
        match crate::settings::adopt_library_settings(&root) {
            Ok(true) => crate::settings::reload(cx),
            Ok(false) => {}
            Err(e) => errors.push(format!("Paramètres de {} non repris : {e}", root.display())),
        }
        self.library = Library { root: root.clone() };
        if let Err(e) = (AppConfig { library: root }).save() {
            errors.push(format!("Réglage non enregistré : {e}"));
        }
        self.reload();
        errors
    }

    /// Read the lists and sizes again from disk.
    fn reload(&mut self) {
        self.to_download = library::read_list(&library::to_download_list());
        self.failed = library::read_list(&library::to_redownload_list());
        self.stats = self.library.stats();
    }

    // ---- jobs -------------------------------------------------------------

    fn start(&mut self, task: jobs::Task, window: &mut Window, cx: &mut Context<Self>) {
        if self.job.is_some() {
            return;
        }
        window.remove_notification::<SortToast>(cx);
        self.found.clear();
        let title = match &task {
            jobs::Task::Download => "Téléchargement",
            jobs::Task::FindDuplicates => "Recherche des doublons",
            jobs::Task::CleanDuplicates(_) => "Rangement des doublons",
            jobs::Task::Sort { apply: false } => "Analyse des playlists Rekordbox",
            jobs::Task::Sort { apply: true } => "Mise à jour des dossiers",
            jobs::Task::FetchClassifier => "Classificateur Laya",
        };

        let rx = jobs::run(task.clone(), self.library.root.clone());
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
            title,
            line: String::new(),
            details: vec![],
            failures: vec![],
            percent: 0,
            done: 0,
            total: 0,
            summary: None,
            can_apply: false,
            _task: listener,
        });
        window.push_notification(job_toast(cx.entity().downgrade()), cx);
        cx.notify();
    }

    fn on_job(&mut self, msg: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match msg {
            Msg::Event(event) => self.on_event(event),
            Msg::Finished(result) => {
                let job = self.job.take();
                window.remove_notification::<JobToast>(cx);
                self.reload();
                match (result, job) {
                    (Err(e), _) => window.push_notification(
                        Notification::error(e).title("Erreur").autohide(false),
                        cx,
                    ),
                    (Ok(()), Some(job)) => self.finished(job, window, cx),
                    (Ok(()), None) => {}
                }
            }
        }
    }

    fn on_event(&mut self, event: Event) {
        if let Event::Duplicate(pair) = event {
            self.found.push(pair);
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
                (job.line, job.percent, job.done, job.total) = (query, 0, index - 1, total);
            }
            Event::TrackProgress { percent } => job.percent = percent,
            Event::Progress { done, total } => (job.done, job.total) = (done, total),
            Event::TrackDone { file } => {
                job.line = format!("✓ {file}");
                self.reload();
            }
            Event::TrackFailed { query, reason } => {
                job.line = format!("✗ {query}");
                job.failures.push(format!("✗ {query} : {reason}"));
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
        }
    }

    /// The toast (or dialog) that follows a job that went well.
    fn finished(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let summary = job.summary.clone().unwrap_or_else(|| "Terminé".into());
        let note = match job.task {
            jobs::Task::FindDuplicates if !self.found.is_empty() => {
                self.review_duplicates(window, cx);
                return;
            }
            jobs::Task::Sort { apply: false } if job.can_apply => {
                let app = cx.entity().downgrade();
                Notification::new()
                    .id::<SortToast>()
                    .title(summary)
                    .message(format!(
                        "{}\nFermez Rekordbox avant d'appliquer.",
                        job.details.join("\n")
                    ))
                    .action(move |_, _, _| {
                        let app = app.clone();
                        Button::new("sort-apply")
                            .primary()
                            .label("Appliquer")
                            .on_click(move |_, window, cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.start(jobs::Task::Sort { apply: true }, window, cx)
                                });
                            })
                    })
            }
            jobs::Task::Sort { apply: false } => Notification::info(job.details.join("\n"))
                .title(summary)
                .autohide(false),
            jobs::Task::Download if !job.failures.is_empty() => {
                let mut lines = job.failures.iter().take(5).cloned().collect::<Vec<_>>();
                if job.failures.len() > 5 {
                    lines.push(format!("… et {} autre(s)", job.failures.len() - 5));
                }
                Notification::warning(lines.join("\n"))
                    .title(summary)
                    .autohide(false)
            }
            _ => Notification::success(summary),
        };
        window.push_notification(note, cx);
    }

    fn review_duplicates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<Row> = std::mem::take(&mut self.found)
            .into_iter()
            .map(|pair| Row {
                // only identical audio is ticked: the rest needs a look
                selected: pair.kind == DuplicateKind::Exact,
                pair,
            })
            .collect();
        let title = format!("{} doublon(s) trouvé(s)", rows.len());
        let app = cx.entity().downgrade();
        let root = self.library.root.clone();
        let review = cx.new(|_| DedupReview { app, root, rows });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(900.))
                .child(review.clone())
        });
    }

    // ---- actions ----------------------------------------------------------

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            window.push_notification(
                Notification::error("Le presse-papier ne contient pas de texte"),
                cx,
            );
            return;
        };
        let note = match library::append_lines(&library::to_download_list(), &text) {
            Ok(0) => Notification::info("Ces morceaux sont déjà dans la liste"),
            Ok(n) => Notification::success(format!("{n} morceau(x) ajouté(s)")),
            Err(e) => Notification::error(format!("Erreur : {e}")),
        };
        window.push_notification(note, cx);
        self.reload();
        cx.notify();
    }

    fn retry_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let failed = self.failed.join("\n");
        let result = library::append_lines(&library::to_download_list(), &failed)
            .and_then(|_| library::write_list(&library::to_redownload_list(), &[]));
        if let Err(e) = result {
            window.push_notification(Notification::error(format!("Erreur : {e}")), cx);
        }
        self.reload();
        cx.notify();
    }

    fn clear_list(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = library::write_list(&path, &[]) {
            window.push_notification(Notification::error(format!("Erreur : {e}")), cx);
        }
        self.reload();
        cx.notify();
    }

    fn choose_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choisir".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |app, window, cx| {
                    for e in app.set_library(path, cx) {
                        window.push_notification(Notification::error(e), cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn go(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.screen = screen;
        cx.notify();
    }

    // ---- views ------------------------------------------------------------

    fn home(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.job.is_some();
        let running = |kind| self.job.as_ref().is_some_and(|j| j.kind() == kind);
        let theme = cx.theme();
        let stats = &self.stats;

        // Two full-height columns: the buttons centred vertically, the stats card
        h_flex()
            .items_stretch()
            .gap_4()
            .child(
                v_flex()
                    .justify_center()
                    .gap_3()
                    .w(px(320.))
                    .child(
                        Button::new("go-download")
                            .primary()
                            .label("Télécharger de la musique")
                            .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Download, cx))),
                    )
                    .child(
                        Button::new("dedup")
                            .label("Nettoyer les doublons")
                            .loading(running(JobKind::Dedup))
                            .disabled(busy)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.start(jobs::Task::FindDuplicates, window, cx)
                            })),
                    )
                    .child(
                        Button::new("sort")
                            .label("Mettre à jour les dossiers")
                            .loading(running(JobKind::Sort))
                            .disabled(busy)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.start(jobs::Task::Sort { apply: false }, window, cx)
                            })),
                    ),
            )
            .child(
                card(cx)
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child("MUSIQUE"),
                            )
                            .child(div().text_xl().child(library::format_size(stats.bytes))),
                    )
                    .child(library_donut(stats, cx))
                    .child(
                        v_flex()
                            .w_full()
                            .gap_2()
                            .child(series_line(
                                "Dans une playlist (mp3/)",
                                stats.in_playlists,
                                MP3_COLOR,
                                theme.muted_foreground,
                            ))
                            .child(series_line(
                                "Non triés (unsorted/)",
                                stats.unsorted,
                                unsorted_color(cx),
                                theme.muted_foreground,
                            ))
                            .child(div().h(px(1.)).my_1().bg(theme.border))
                            .child(stat_line(
                                "À télécharger",
                                self.to_download.len(),
                                theme.muted_foreground,
                            ))
                            .child(stat_line(
                                "Échecs",
                                self.failed.len(),
                                theme.muted_foreground,
                            )),
                    ),
            )
    }

    fn download(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.job.is_some();
        let downloading = self.job.as_ref().filter(|j| j.kind() == JobKind::Download);
        let current = downloading.map(|j| j.line.clone());

        let start = Button::new("start")
            .primary()
            .label(match downloading {
                Some(job) => format!("Téléchargement {}/{}…", job.done + 1, job.total.max(1)),
                None => "Procéder au téléchargement".into(),
            })
            .loading(downloading.is_some())
            .disabled(busy || self.to_download.is_empty())
            .on_click(
                cx.listener(|app, _, window, cx| app.start(jobs::Task::Download, window, cx)),
            );

        let clear = |id: &'static str, empty: bool, list: fn() -> PathBuf| {
            Button::new(id)
                .ghost()
                .label("Vider")
                .disabled(busy || empty)
                .on_click(cx.listener(move |app, _, window, cx| {
                    if app.job.is_none() {
                        app.clear_list(list(), window, cx);
                    }
                }))
        };
        let todo_footer = h_flex()
            .justify_end()
            .child(clear(
                "clear-todo",
                self.to_download.is_empty(),
                library::to_download_list,
            ))
            .into_any_element();
        let failed_footer = h_flex()
            .justify_end()
            .gap_2()
            .when(!self.failed.is_empty(), |d| {
                d.child(
                    Button::new("retry")
                        .outline()
                        .label("Tout remettre à télécharger")
                        .disabled(busy)
                        .on_click(cx.listener(|app, _, window, cx| {
                            if app.job.is_none() {
                                app.retry_failed(window, cx);
                            }
                        })),
                )
            })
            .child(clear(
                "clear-failed",
                self.failed.is_empty(),
                library::to_redownload_list,
            ))
            .into_any_element();

        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Button::new("back")
                            .ghost()
                            .label("← Retour")
                            .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Home, cx))),
                    )
                    .child(
                        Button::new("paste")
                            .flex_1()
                            .label("Coller du presse-papier")
                            .on_click(cx.listener(|app, _, window, cx| app.paste(window, cx))),
                    ),
            )
            .child(start)
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .flex_1()
                    .min_h_0()
                    .child(song_list(
                        "todo",
                        format!("À télécharger ({})", self.to_download.len()),
                        &self.to_download,
                        current.as_deref(),
                        Some(todo_footer),
                        cx,
                    ))
                    .child(song_list(
                        "failed",
                        format!("Échec du téléchargement ({})", self.failed.len()),
                        &self.failed,
                        None,
                        Some(failed_footer),
                        cx,
                    )),
            )
    }
}

impl Render for MusicApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                            .child(format!("Bibliothèque : {}", self.library.root.display())),
                    )
                    .child(
                        Button::new("settings")
                            .ghost()
                            .icon(IconName::Settings)
                            .label("Paramètres")
                            .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Settings, cx))),
                    )
                    .child(
                        Button::new("library")
                            .outline()
                            .label("Changer de dossier…")
                            .disabled(self.job.is_some())
                            .on_click(cx.listener(|app, _, window, cx| {
                                if app.job.is_none() {
                                    app.choose_library(window, cx);
                                }
                            })),
                    ),
            )
            .child(screen.flex_1().min_h_0())
    }
}

// ---- job toast ------------------------------------------------------------

/// A toast that stays while the job runs and redraws with the app.
fn job_toast(app: WeakEntity<MusicApp>) -> Notification {
    Notification::new()
        .id::<JobToast>()
        .autohide(false)
        .content(move |_, _, cx| {
            let Some(app) = app.upgrade() else {
                return div().into_any_element();
            };
            match &app.read(cx).job {
                Some(job) => job_progress(job, cx).into_any_element(),
                None => div().into_any_element(),
            }
        })
}

fn job_progress(job: &Job, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let (heading, value) = match job.kind() {
        JobKind::Download if job.total > 0 => (
            format!(
                "{} {}/{}",
                job.title,
                (job.done + 1).min(job.total),
                job.total
            ),
            Some(job.percent as f32),
        ),
        _ if job.total > 0 => (
            job.title.to_string(),
            Some(100. * job.done as f32 / job.total as f32),
        ),
        // nothing to count yet (installing tools, loading Laya...)
        _ => (job.title.to_string(), None),
    };
    v_flex()
        .w_full()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().font_semibold().child(heading))
                .when(value.is_none(), |d| d.child(Spinner::new().small())),
        )
        .when(!job.line.is_empty(), |d| {
            d.child(div().text_sm().text_color(muted).child(job.line.clone()))
        })
        .when_some(value, |d, value| {
            d.child(Progress::new("job-progress").value(value))
        })
}

// ---- duplicate review -----------------------------------------------------

struct Row {
    pair: DuplicatePair,
    /// Move `pair.remove` to duplicates/
    selected: bool,
}

/// The dialog's content: one row per pair, ticked rows get cleaned.
struct DedupReview {
    app: WeakEntity<MusicApp>,
    root: PathBuf,
    rows: Vec<Row>,
}

impl DedupReview {
    fn clean(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut files: Vec<PathBuf> = self
            .rows
            .iter()
            .filter(|r| all || r.selected)
            .map(|r| r.pair.remove.path.clone())
            .collect();
        files.sort();
        files.dedup();
        window.close_dialog(cx);
        if files.is_empty() {
            return;
        }
        let _ = self.app.update(cx, |app, cx| {
            app.start(jobs::Task::CleanDuplicates(files), window, cx)
        });
    }

    fn row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_3()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Checkbox::new(("dup", ix))
                    .checked(row.selected)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.rows[ix].selected = *checked;
                        cx.notify();
                    })),
            )
            .child(song_cell(&row.pair.keep, &self.root, cx).flex_1().min_w_0())
            .child(
                Button::new(("swap", ix))
                    .ghost()
                    .small()
                    .label("⇄")
                    .tooltip("Garder l'autre fichier")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let pair = &mut this.rows[ix].pair;
                        std::mem::swap(&mut pair.keep, &mut pair.remove);
                        cx.notify();
                    })),
            )
            .child(
                song_cell(&row.pair.remove, &self.root, cx)
                    .flex_1()
                    .min_w_0(),
            )
            .child(info_cell(&row.pair, cx).w(px(160.)))
    }
}

impl Render for DedupReview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let selected = self.rows.iter().filter(|r| r.selected).count();
        let all = selected == self.rows.len();
        let header = h_flex()
            .gap_3()
            .px_2()
            .text_xs()
            .text_color(muted)
            .child(
                Checkbox::new("dup-all")
                    .checked(all)
                    .indeterminate(selected > 0 && !all)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        for row in &mut this.rows {
                            row.selected = *checked;
                        }
                        cx.notify();
                    })),
            )
            .child(div().flex_1().child("TITRE 1 · GARDÉ"))
            // the width of the swap button
            .child(div().w(px(28.)))
            .child(div().flex_1().child("TITRE 2 · DÉPLACÉ"))
            .child(div().w(px(160.)).child("INFOS"));
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| self.row(ix, row, cx).into_any_element())
            .collect();

        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(
                "Les fichiers cochés de la colonne « Titre 2 » vont dans duplicates/ \
                 (rien n'est supprimé). ⇄ change le fichier gardé.",
            ))
            .child(header)
            .child(
                v_flex()
                    .id("dup-rows")
                    .max_h(px(360.))
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("dup-cancel")
                            .ghost()
                            .label("Annuler")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("dup-all-clean")
                            .outline()
                            .label("Tout nettoyer")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.clean(true, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("dup-clean")
                            .primary()
                            .label(format!("Nettoyer la sélection ({selected})"))
                            .disabled(selected == 0)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.clean(false, window, cx)),
                            ),
                    ),
            )
    }
}

/// Title on top; folder, length, size and format below.
fn song_cell(file: &SongFile, root: &Path, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let title = file
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = file
        .path
        .parent()
        .and_then(|p| p.strip_prefix(root).ok())
        .map(|p| format!("{}/", p.display()))
        .unwrap_or_default();
    let format = file
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();
    v_flex()
        .gap_0p5()
        .child(div().text_sm().truncate().child(title))
        .child(div().text_xs().text_color(muted).truncate().child(format!(
            "{folder} · {} · {} · {format}",
            minutes(file.seconds),
            library::format_size(file.bytes)
        )))
}

/// Why the two files were paired, and how far apart their lengths are.
fn info_cell(pair: &DuplicatePair, cx: &App) -> Div {
    let theme = cx.theme();
    let (label, color) = match pair.kind {
        DuplicateKind::Exact => ("Son identique".to_string(), theme.success),
        DuplicateKind::SameTitle => ("Même titre".to_string(), theme.warning),
        DuplicateKind::Laya(p) => (format!("Laya {:.0} %", p * 100.0), theme.warning),
    };
    let detail = match pair.kind {
        DuplicateKind::Exact => "Copie exacte".to_string(),
        _ => {
            let gap = (pair.keep.seconds - pair.remove.seconds).abs();
            format!("À vérifier · Δ {} s", format!("{gap:.1}").replace('.', ","))
        }
    };
    v_flex()
        .gap_0p5()
        .child(div().text_sm().text_color(color).child(label))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(detail),
        )
}

/// 245.3 → "4:05"
fn minutes(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

// ---- small building blocks ------------------------------------------------

fn card(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .p_4()
        .rounded(theme.radius_lg)
        .bg(theme.group_box)
        .border_1()
        .border_color(theme.border)
}

// Donut colours, checked for colour-blind separation on the card surface.
const MP3_COLOR: u32 = 0x1d4ed8;

fn unsorted_color(cx: &App) -> u32 {
    if cx.theme().is_dark() { 0x5b9ef7 } else { 0x60a5fa }
}

/// One slice of the library donut.
struct Slice {
    name: &'static str,
    count: usize,
    color: u32,
}

/// Rounded share of `part` in `total`, in percent.
fn percent(part: usize, total: usize) -> usize {
    if total == 0 { 0 } else { (part * 100 + total / 2) / total }
}

/// mp3/ against unsorted/, with the sorted share in the hole.
fn library_donut(stats: &Stats, cx: &App) -> Div {
    let theme = cx.theme();
    let total = stats.in_playlists + stats.unsorted;
    let slices = [
        Slice { name: "Dans une playlist", count: stats.in_playlists, color: MP3_COLOR },
        Slice { name: "Non triés", count: stats.unsorted, color: unsorted_color(cx) },
    ];
    let centre = if total == 0 {
        "—".to_string()
    } else {
        format!("{}\u{202f}%", percent(stats.in_playlists, total))
    };
    div()
        .relative()
        .size(px(220.))
        // The centre text sits under the chart, so the slices keep the hover
        .child(
            v_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .child(div().text_3xl().child(centre))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("triés"),
                ),
        )
        .when(total > 0, |this| {
            this.child(
                PieChart::new(slices)
                    .value(|s: &Slice| s.count as f32)
                    .color(|s: &Slice| rgb(s.color))
                    .outer_radius(100.)
                    .inner_radius_ratio(0.68)
                    .pad_angle(0.02)
                    .tooltip_name(|s: &Slice| s.name.into())
                    .tooltip_value(|s: &Slice, _, share| {
                        format!("{} ({:.0}\u{202f}%)", s.count, share).into()
                    })
                    .accessibility_label(format!(
                        "{} morceaux dans une playlist, {} non triés",
                        stats.in_playlists, stats.unsorted
                    )),
            )
        })
}

/// A stat line with a colour dot: the donut's legend and its exact counts.
fn series_line(label: &'static str, value: usize, color: u32, muted: Hsla) -> Div {
    h_flex()
        .w_full()
        .gap_2()
        .child(div().size(px(10.)).rounded_full().bg(rgb(color)))
        .child(div().flex_1().text_color(muted).child(label))
        .child(value.to_string())
}

fn stat_line(label: &'static str, value: usize, muted: Hsla) -> Div {
    h_flex()
        .w_full()
        .gap_4()
        .justify_between()
        .child(div().text_color(muted).child(label))
        .child(value.to_string())
}

fn song_list(
    id: &'static str,
    title: String,
    songs: &[String],
    current: Option<&str>,
    footer: Option<AnyElement>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    card(cx)
        .flex_1()
        .h_full()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(title),
        )
        .child(
            TextView::markdown(id, songs_markdown(songs, current))
                .flex_1()
                .min_h_0()
                .scrollable(true)
                .selectable(true),
        )
        .children(footer)
}

/// One bullet per song; the one downloading now is in bold.
fn songs_markdown(songs: &[String], current: Option<&str>) -> String {
    songs
        .iter()
        .map(|song| {
            let text = escape_markdown(song);
            if current == Some(song.as_str()) {
                format!("- **{text}**\n")
            } else {
                format!("- {text}\n")
            }
        })
        .collect()
}

/// Song names can hold `*`, `_`, `[`, `#`…: escape them so they show as typed.
fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_as_minutes() {
        assert_eq!(minutes(245.3), "4:05");
        assert_eq!(minutes(59.6), "1:00");
    }
}
