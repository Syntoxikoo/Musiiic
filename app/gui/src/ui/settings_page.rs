//! The Settings screen, built with gpui-kit's Settings: a Downloads
//! page (search filters, file format, speed) and a General page (the library's main
//! folder, theme, font, main colour, the optional Laya classifier, the
//! musiiic-cli command on macOS).

use std::sync::OnceLock;

use gpui_kit::SharedString;
use gpui_kit::component::setting::{
    NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage,
    Settings as SettingsView,
};
use gpui_kit::component::switch::Switch;

use super::settings_store;
use super::theme::{ACCENTS, theme_options};
use super::*;
use music_core::command_line::{self, State as CommandState};
use music_core::dedup;
use music_core::settings::{BROWSERS, CODECS, LANGUAGES, QUALITIES, SPEEDS, Settings};

impl MusicApp {
    pub(super) fn settings_screen(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let app = cx.entity().downgrade();
        // read the folders here: reading MusicApp through its entity while it
        // renders panics ("already being updated")
        let folders = self.library.folders();
        let pages = [download_page(app.clone()), general_page(app, folders, cx)];
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("settings-back")
                            .ghost()
                            .label(t!("common.back"))
                            .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Home, cx))),
                    )
                    .child(
                        self.tour_target(
                            Target::Replay,
                            Button::new("tour-again")
                                .ghost()
                                .icon(IconName::Info)
                                .label(t!("tutorial.replay"))
                                .on_click(cx.listener(|app, _, _, cx| app.start_tour(cx))),
                            cx,
                        ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(
                        SettingsView::new("settings")
                            .searchable(false)
                            .sidebar_width(px(200.))
                            .pages(pages),
                    ),
            )
    }
}

// ---- Downloads --------------------------------------------------------------

fn download_page(app: WeakEntity<MusicApp>) -> SettingPage {
    let defaults = Settings::default();
    SettingPage::new(t!("settings.download_page"))
        .icon(IconName::ArrowDown)
        .default_open(true)
        .group(
            SettingGroup::new()
                .title(t!("settings.accepted_results"))
                .description(t!("settings.accepted_results_description"))
                .item(
                    SettingItem::new(
                        t!("settings.min_duration"),
                        number(
                            0.,
                            3600.,
                            10.,
                            defaults.min_duration_s,
                            |s| s.min_duration_s,
                            |s, v| s.min_duration_s = v,
                        ),
                    )
                    .description(ts!("settings.min_duration_description")),
                )
                .item(
                    SettingItem::new(
                        t!("settings.max_duration"),
                        number(
                            60.,
                            7200.,
                            30.,
                            defaults.max_duration_s,
                            |s| s.max_duration_s,
                            |s, v| s.max_duration_s = v,
                        ),
                    )
                    .description(ts!("settings.max_duration_description")),
                )
                .item(
                    SettingItem::new(
                        t!("settings.unwanted_words"),
                        SettingField::input(
                            |cx| settings_store::get(cx).unwanted_words.join(", ").into(),
                            |text: SharedString, cx| {
                                let words = text
                                    .split(',')
                                    .map(str::trim)
                                    .filter(|w| !w.is_empty())
                                    .map(String::from)
                                    .collect();
                                settings_store::update(cx, |s| s.unwanted_words = words)
                            },
                        )
                        .default_value(defaults.unwanted_words.join(", ")),
                    )
                    .description(ts!("settings.unwanted_words_description")),
                ),
        )
        .group(
            SettingGroup::new()
                .title(t!("settings.file"))
                .item(SettingItem::new(
                    t!("settings.format"),
                    SettingField::dropdown(
                        CODECS
                            .iter()
                            .map(|c| (c.to_string().into(), c.to_string().into()))
                            .collect(),
                        |cx| settings_store::get(cx).codec.clone().into(),
                        |codec: SharedString, cx| {
                            settings_store::update(cx, |s| s.codec = codec.to_string())
                        },
                    )
                    .default_value(defaults.codec),
                ))
                .item(
                    SettingItem::new(
                        t!("settings.quality"),
                        SettingField::dropdown(
                            QUALITIES
                                .iter()
                                .map(|q| (q.to_string().into(), format!("{q} kb/s").into()))
                                .collect(),
                            |cx| settings_store::get(cx).quality_kbps.to_string().into(),
                            |q: SharedString, cx| {
                                if let Ok(q) = q.parse() {
                                    settings_store::update(cx, |s| s.quality_kbps = q)
                                }
                            },
                        )
                        .default_value(defaults.quality_kbps.to_string()),
                    )
                    .description(ts!("settings.quality_description")),
                ),
        )
        .group(
            SettingGroup::new().title(t!("settings.connection")).item(
                SettingItem::new(
                    t!("settings.speed"),
                    SettingField::dropdown(
                        SPEEDS
                            .iter()
                            .map(|s| (s.to_string().into(), speed_name(s)))
                            .collect(),
                        |cx| settings_store::get(cx).speed.clone().into(),
                        |speed: SharedString, cx| {
                            settings_store::update(cx, |s| s.speed = speed.to_string())
                        },
                    )
                    .default_value(defaults.speed),
                )
                .description(ts!("settings.speed_description")),
            ),
        )
        .group(
            SettingGroup::new()
                .title(t!("settings.account"))
                .description(t!("settings.account_description"))
                .item(
                    SettingItem::new(
                        t!("settings.browser_cookies"),
                        SettingField::dropdown(
                            std::iter::once((SharedString::default(), ts!("settings.none")))
                                .chain(
                                    BROWSERS
                                        .iter()
                                        .map(|b| (b.to_string().into(), browser_name(b).into())),
                                )
                                .collect(),
                            |cx| settings_store::get(cx).cookies_browser.clone().into(),
                            |browser: SharedString, cx| {
                                settings_store::update(cx, |s| {
                                    s.cookies_browser = browser.to_string()
                                })
                            },
                        )
                        .default_value(defaults.cookies_browser),
                    )
                    .description(ts!("settings.browser_cookies_description")),
                )
                .item(
                    SettingItem::new(
                        t!("settings.cookies_file"),
                        SettingField::render(move |_, _, cx| cookies_file_field(&app, cx)),
                    )
                    .description(ts!("settings.cookies_file_description")),
                ),
        )
}

/// The chosen file's name, with Choose… and, once one is chosen, Remove.
fn cookies_file_field(app: &WeakEntity<MusicApp>, cx: &App) -> Div {
    let file = settings_store::get(cx).cookies_file.clone();
    let name = std::path::Path::new(&file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| t!("settings.none").into_owned());
    let choose = {
        let app = app.clone();
        Button::new("choose-cookies-file")
            .outline()
            .label(t!("settings.choose_file"))
            .on_click(move |_, window, cx| {
                let _ = app.update(cx, |app, cx| app.choose_cookies_file(window, cx));
            })
    };
    h_flex()
        .gap_2()
        .child(div().text_color(cx.theme().muted_foreground).child(name))
        .child(choose)
        .when(!file.is_empty(), |row| {
            row.child(
                Button::new("remove-cookies-file")
                    .ghost()
                    .label(t!("settings.remove_file"))
                    .on_click(|_, _, cx| {
                        settings_store::update(cx, |s| s.cookies_file.clear());
                        cx.refresh_windows();
                    }),
            )
        })
}

impl MusicApp {
    fn choose_cookies_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(ts!("common.choose")),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |_, cx| {
                    let path = path.display().to_string();
                    settings_store::update(cx, |s| s.cookies_file = path);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

/// A `SPEEDS` key as the menu shows it.
fn speed_name(key: &str) -> SharedString {
    match key {
        "conservative" => ts!("settings.speed_conservative"),
        "aggressive" => ts!("settings.speed_aggressive"),
        _ => ts!("settings.speed_balanced"),
    }
}

/// "chrome" → "Chrome", "edge" → "Edge".
fn browser_name(key: &str) -> String {
    let mut chars = key.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A whole-number field bound to one setting.
fn number(
    min: f64,
    max: f64,
    step: f64,
    default: u32,
    get: fn(&Settings) -> u32,
    set: fn(&mut Settings, u32),
) -> SettingField<f64> {
    SettingField::number_input(
        NumberFieldOptions { min, max, step },
        move |cx| get(settings_store::get(cx)) as f64,
        move |v, cx| settings_store::update(cx, |s| set(s, v.round().clamp(min, max) as u32)),
    )
    .default_value(default as f64)
}

// ---- General ----------------------------------------------------------------

fn general_page(app: WeakEntity<MusicApp>, folders: Vec<String>, cx: &App) -> SettingPage {
    let app_for_command = app.clone();
    let library = library_group(&app, folders, cx);
    let defaults = Settings::default();
    let enabled = settings_store::get(cx).use_classifier;
    let installed = dedup::classifier_installed();
    let mut classifier = SettingGroup::new()
        .title(t!("settings.classifier"))
        .description(t!("settings.classifier_description"))
        .item(
            SettingItem::new(
                t!("settings.use_laya"),
                SettingField::render({
                    let app = app.clone();
                    move |_, _, cx| classifier_switch(&app, cx)
                }),
            )
            .description(match (enabled, installed) {
                (false, _) => ts!("settings.laya_off"),
                (true, true) => ts!("settings.laya_on"),
                (true, false) => ts!("settings.laya_on_missing"),
            }),
        );
    if enabled {
        classifier = classifier.item(
            SettingItem::new(
                t!("settings.laya_model"),
                SettingField::render(move |_, _, cx| classifier_button(&app, installed, cx)),
            )
            .description(if installed {
                ts!("settings.laya_installed")
            } else {
                ts!("settings.laya_not_downloaded")
            }),
        );
    }
    let page = SettingPage::new(t!("settings.general_page"))
        .icon(IconName::Settings)
        .group(library)
        .group(
            SettingGroup::new()
                .title(t!("settings.appearance"))
                .item(
                    SettingItem::new(
                        t!("settings.language"),
                        SettingField::dropdown(
                            LANGUAGES
                                .iter()
                                .map(|(key, name)| ((*key).into(), (*name).into()))
                                .collect(),
                            |cx| settings_store::get(cx).language.clone().into(),
                            |key: SharedString, cx| {
                                settings_store::update(cx, |s| s.language = key.to_string())
                            },
                        )
                        .default_value(defaults.language.clone()),
                    )
                    .description(ts!("settings.language_description")),
                )
                .item(
                    SettingItem::new(
                        t!("settings.theme"),
                        SettingField::scrollable_dropdown(
                            theme_options(cx),
                            |cx| settings_store::get(cx).theme.clone().into(),
                            |name: SharedString, cx| {
                                settings_store::update(cx, |s| s.theme = name.to_string())
                            },
                        )
                        .default_value(defaults.theme),
                    )
                    .description(ts!("settings.theme_description")),
                )
                .item(SettingItem::new(
                    t!("settings.font"),
                    SettingField::scrollable_dropdown(
                        font_options(cx),
                        |cx| settings_store::get(cx).font_family.clone().into(),
                        |font: SharedString, cx| {
                            settings_store::update(cx, |s| s.font_family = font.to_string())
                        },
                    )
                    .default_value(defaults.font_family),
                ))
                .item(SettingItem::new(
                    t!("settings.font_size"),
                    number(
                        12.,
                        22.,
                        1.,
                        defaults.font_size,
                        |s| s.font_size,
                        |s, v| s.font_size = v,
                    ),
                ))
                .item(
                    SettingItem::new(
                        t!("settings.accent"),
                        SettingField::dropdown(
                            ACCENTS.iter().map(|a| (a.key.into(), a.name())).collect(),
                            |cx| settings_store::get(cx).accent.clone().into(),
                            |key: SharedString, cx| {
                                settings_store::update(cx, |s| s.accent = key.to_string())
                            },
                        )
                        .default_value(defaults.accent),
                    )
                    .description(ts!("settings.accent_description")),
                ),
        )
        .group(classifier);
    match command_group(app_for_command) {
        Some(group) => page.group(group),
        None => page,
    }
}

/// Which of the library's folders holds the songs in a playlist and the new downloads.
fn library_group(app: &WeakEntity<MusicApp>, mut folders: Vec<String>, cx: &App) -> SettingGroup {
    let current = settings_store::get(cx).main_folder.clone();
    if !folders.contains(&current) {
        folders.insert(0, current);
    }
    let app = app.clone();
    SettingGroup::new().title(t!("settings.library")).item(
        SettingItem::new(
            t!("settings.main_folder"),
            SettingField::scrollable_dropdown(
                folders
                    .into_iter()
                    .map(|f| (f.clone().into(), format!("{f}/").into()))
                    .collect(),
                |cx| settings_store::get(cx).main_folder.clone().into(),
                move |name: SharedString, cx| {
                    settings_store::update(cx, |s| s.main_folder = name.to_string());
                    let _ = app.update(cx, |app, cx| {
                        let root = app.library.root.clone();
                        let (library, errors) = Library::open(root, &name);
                        for e in errors {
                            eprintln!("{e}");
                        }
                        app.switch_library(library, cx);
                    });
                },
            )
            .default_value(Settings::default().main_folder),
        )
        .description(ts!("settings.main_folder_description")),
    )
}

// ---- Command line (macOS) -----------------------------------------------------

/// On Windows the installer puts musiiic-cli on the PATH; without a
/// musiiic-cli next to the app there is nothing to link.
fn command_group(app: WeakEntity<MusicApp>) -> Option<SettingGroup> {
    let state = command_line::state();
    if !cfg!(target_os = "macos") || state == CommandState::NotBundled {
        return None;
    }
    let description = match state {
        CommandState::Missing => ts!("settings.command_missing"),
        CommandState::Installed => ts!("settings.command_installed"),
        CommandState::NotInstalledApp => ts!("settings.command_not_installed_app"),
        CommandState::Taken => ts!("settings.command_taken"),
        CommandState::NotBundled => unreachable!(),
    };
    Some(
        SettingGroup::new().title(t!("settings.command_line")).item(
            SettingItem::new(
                t!("settings.command"),
                SettingField::render(move |_, _, _| command_button(&app, &state)),
            )
            .description(description),
        ),
    )
}

fn command_button(app: &WeakEntity<MusicApp>, state: &CommandState) -> Button {
    let app = app.clone();
    let installed = *state == CommandState::Installed;
    Button::new("install-command")
        .label(if installed {
            t!("settings.command_check")
        } else {
            t!("settings.command_install")
        })
        .when(!installed, |b| b.primary())
        .when(installed, |b| b.outline())
        .disabled(matches!(
            state,
            CommandState::NotInstalledApp | CommandState::Taken
        ))
        .on_click(move |_, window, cx| {
            let _ = app.update(cx, |app, cx| app.install_command(window, cx));
        })
}

impl MusicApp {
    /// Link the command, then ask the user's shell whether it will find it.
    fn install_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let link = match command_line::install() {
            Ok(link) => link,
            Err(e) => {
                window.push_notification(Notification::error(e.to_string()), cx);
                return;
            }
        };
        cx.notify();
        let dir = link
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default();
        let check = cx
            .background_executor()
            .spawn(async move { command_line::on_terminal_path(&dir) });
        cx.spawn_in(window, async move |this, cx| {
            let on_path = check.await;
            let _ = this.update_in(cx, |_, window, cx| {
                let note = match on_path {
                    Some(false) => Notification::warning(ts!("settings.command_not_on_path"))
                        .title(ts!("settings.command_done"))
                        .autohide(false),
                    Some(true) | None => Notification::success(ts!("settings.command_ready"))
                        .title(ts!("settings.command_done")),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }
}

/// The running job, if any.
fn current_job(app: &WeakEntity<MusicApp>, cx: &App) -> Option<JobKind> {
    app.upgrade()
        .and_then(|a| a.read(cx).job.as_ref().map(Job::kind))
}

/// Turning Laya on downloads its model, unless it is already there.
fn classifier_switch(app: &WeakEntity<MusicApp>, cx: &App) -> Switch {
    let app = app.clone();
    Switch::new("use-classifier")
        .accessibility_label(t!("settings.use_laya"))
        .checked(settings_store::get(cx).use_classifier)
        .disabled(current_job(&app, cx) == Some(JobKind::Classifier))
        .on_click(move |on: &bool, window, cx| {
            settings_store::update(cx, |s| s.use_classifier = *on);
            if *on && !dedup::classifier_installed() {
                // if another job is running, the next scan downloads it instead
                let _ = app.update(cx, |app, cx| {
                    app.start(jobs::Task::FetchClassifier, window, cx)
                });
            }
        })
}

fn classifier_button(app: &WeakEntity<MusicApp>, installed: bool, cx: &App) -> Button {
    let job = current_job(app, cx);
    let app = app.clone();
    Button::new("fetch-classifier")
        .label(if installed {
            t!("settings.laya_download_again")
        } else {
            t!("settings.laya_download")
        })
        .when(!installed, |b| b.primary())
        .when(installed, |b| b.outline())
        .loading(job == Some(JobKind::Classifier))
        .disabled(job.is_some())
        .on_click(move |_, window, cx| {
            let _ = app.update(cx, |app, cx| {
                app.start(jobs::Task::FetchClassifier, window, cx)
            });
        })
}

/// The system font first, then the installed families.
fn font_options(cx: &App) -> Vec<(SharedString, SharedString)> {
    static FONTS: OnceLock<Vec<String>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut names: Vec<String> = cx
            .text_system()
            .all_font_names()
            .into_iter()
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    });
    std::iter::once((SharedString::default(), ts!("settings.font_system")))
        .chain(fonts.iter().map(|n| (n.clone().into(), n.clone().into())))
        .collect()
}
