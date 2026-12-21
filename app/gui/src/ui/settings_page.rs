//! The Paramètres screen, built with gpui-kit's Settings: a Téléchargement
//! page (search filters, file format, speed) and a Général page (the library's main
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
use music_core::settings::{BROWSERS, CODECS, QUALITIES, SPEEDS, Settings};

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
                            .label("← Retour")
                            .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Home, cx))),
                    )
                    .child(
                        self.tour_target(
                            Target::Replay,
                            Button::new("tour-again")
                                .ghost()
                                .icon(IconName::Info)
                                .label("Revoir le tutoriel")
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

// ---- Téléchargement ---------------------------------------------------------

fn download_page(app: WeakEntity<MusicApp>) -> SettingPage {
    let defaults = Settings::default();
    SettingPage::new("Téléchargement")
        .icon(IconName::ArrowDown)
        .default_open(true)
        .group(
            SettingGroup::new()
                .title("Résultats acceptés")
                .description(
                    "Une recherche dont le premier résultat est refusé va dans « Échecs ».",
                )
                .item(
                    SettingItem::new(
                        "Durée minimale (secondes)",
                        number(
                            0.,
                            3600.,
                            10.,
                            defaults.min_duration_s,
                            |s| s.min_duration_s,
                            |s, v| s.min_duration_s = v,
                        ),
                    )
                    .description("Écarte les extraits et les intros."),
                )
                .item(
                    SettingItem::new(
                        "Durée maximale (secondes)",
                        number(
                            60.,
                            7200.,
                            30.,
                            defaults.max_duration_s,
                            |s| s.max_duration_s,
                            |s, v| s.max_duration_s = v,
                        ),
                    )
                    .description("Écarte les mixes et les albums entiers."),
                )
                .item(
                    SettingItem::new(
                        "Mots à éviter",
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
                    .description(
                        "Séparés par des virgules. Un titre qui contient l'un de ces mots \
                         entiers est refusé.",
                    ),
                ),
        )
        .group(
            SettingGroup::new()
                .title("Fichier")
                .item(SettingItem::new(
                    "Format",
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
                        "Qualité",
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
                    .description("Sans effet en flac et wav, qui ne perdent rien."),
                ),
        )
        .group(
            SettingGroup::new().title("Connexion").item(
                SettingItem::new(
                    "Vitesse",
                    SettingField::dropdown(
                        SPEEDS
                            .iter()
                            .map(|s| (s.to_string().into(), speed_name(s).into()))
                            .collect(),
                        |cx| settings_store::get(cx).speed.clone().into(),
                        |speed: SharedString, cx| {
                            settings_store::update(cx, |s| s.speed = speed.to_string())
                        },
                    )
                    .default_value(defaults.speed),
                )
                .description(
                    "Prudente : 2 morceaux à la fois, pour une connexion lente (< 50 Mb/s). \
                     Équilibrée : 3. Rapide : 4, pour la fibre (> 500 Mb/s). Plus rapide, \
                     YouTube risque de demander de prouver que vous n'êtes pas un robot.",
                ),
            ),
        )
        .group(
            SettingGroup::new()
                .title("Compte")
                .description(
                    "Des cookies pour que yt-dlp soit connecté à YouTube comme vous : utile \
                     quand YouTube demande de prouver que vous n'êtes pas un robot, ou pour \
                     les vidéos réservées aux adultes ou aux membres.",
                )
                .item(
                    SettingItem::new(
                        "Cookies du navigateur",
                        SettingField::dropdown(
                            std::iter::once((SharedString::default(), "Aucun".into()))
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
                    .description(
                        "yt-dlp lit les cookies de ce navigateur. Ignoré quand un fichier de \
                     cookies est choisi.",
                    ),
                )
                .item(
                    SettingItem::new(
                        "Fichier de cookies",
                        SettingField::render(move |_, _, cx| cookies_file_field(&app, cx)),
                    )
                    .description(
                        "Un cookies.txt au format Netscape, exporté par une extension de \
                     navigateur. A priorité sur le navigateur choisi ci-dessus.",
                    ),
                ),
        )
}

/// The chosen file's name, with Choisir… and, once one is chosen, Retirer.
fn cookies_file_field(app: &WeakEntity<MusicApp>, cx: &App) -> Div {
    let file = settings_store::get(cx).cookies_file.clone();
    let name = std::path::Path::new(&file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Aucun".into());
    let choose = {
        let app = app.clone();
        Button::new("choose-cookies-file")
            .outline()
            .label("Choisir…")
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
                    .label("Retirer")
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
            prompt: Some("Choisir".into()),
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
fn speed_name(key: &str) -> &'static str {
    match key {
        "conservative" => "Prudente",
        "aggressive" => "Rapide",
        _ => "Équilibrée",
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

// ---- Général ----------------------------------------------------------------

fn general_page(app: WeakEntity<MusicApp>, folders: Vec<String>, cx: &App) -> SettingPage {
    let app_for_command = app.clone();
    let library = library_group(&app, folders, cx);
    let defaults = Settings::default();
    let enabled = settings_store::get(cx).use_classifier;
    let installed = dedup::classifier_installed();
    let mut classifier = SettingGroup::new()
        .title("Classificateur de doublons")
        .description(
            "Laya, un modèle qui tourne sur cet ordinateur, départage les titres proches \
             que les règles ne savent pas classer (radio edit, remix…).",
        )
        .item(
            SettingItem::new(
                "Utiliser Laya",
                SettingField::render({
                    let app = app.clone();
                    move |_, _, cx| classifier_switch(&app, cx)
                }),
            )
            .description(match (enabled, installed) {
                (false, _) => {
                    "Désactivé : seuls les fichiers identiques et les titres identiques \
                     sont signalés. L'activer télécharge le modèle (≈ 840 Mo, une seule fois)."
                }
                (true, true) => "Activé : les titres proches sont aussi comparés par Laya.",
                (true, false) => {
                    "Activé, mais le modèle n'est pas encore là : il sera téléchargé \
                     à la prochaine recherche de doublons."
                }
            }),
        );
    if enabled {
        classifier = classifier.item(
            SettingItem::new(
                "Modèle Laya",
                SettingField::render(move |_, _, cx| classifier_button(&app, installed, cx)),
            )
            .description(if installed {
                "Installé sur cet ordinateur (≈ 840 Mo)."
            } else {
                "Pas encore téléchargé (≈ 840 Mo)."
            }),
        );
    }
    let page = SettingPage::new("Général")
        .icon(IconName::Settings)
        .group(library)
        .group(
            SettingGroup::new()
                .title("Apparence")
                .item(
                    SettingItem::new(
                        "Thème",
                        SettingField::scrollable_dropdown(
                            theme_options(cx),
                            |cx| settings_store::get(cx).theme.clone().into(),
                            |name: SharedString, cx| {
                                settings_store::update(cx, |s| s.theme = name.to_string())
                            },
                        )
                        .default_value(defaults.theme),
                    )
                    .description("Les thèmes intégrés de gpui-kit, clairs puis sombres."),
                )
                .item(SettingItem::new(
                    "Police",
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
                    "Taille du texte",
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
                        "Couleur principale",
                        SettingField::dropdown(
                            ACCENTS
                                .iter()
                                .map(|a| (a.key.into(), a.name.into()))
                                .collect(),
                            |cx| settings_store::get(cx).accent.clone().into(),
                            |key: SharedString, cx| {
                                settings_store::update(cx, |s| s.accent = key.to_string())
                            },
                        )
                        .default_value(defaults.accent),
                    )
                    .description("Boutons principaux et éléments sélectionnés."),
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
    SettingGroup::new().title("Bibliothèque").item(
        SettingItem::new(
            "Dossier principal",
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
        .description(
            "Le dossier de la bibliothèque pour les morceaux dans une playlist Rekordbox \
             et les nouveaux téléchargements. Les autres morceaux vont dans unsorted/.",
        ),
    )
}

// ---- Ligne de commande (macOS) ------------------------------------------------

/// On Windows the installer puts musiiic-cli on the PATH; without a
/// musiiic-cli next to the app there is nothing to link.
fn command_group(app: WeakEntity<MusicApp>) -> Option<SettingGroup> {
    let state = command_line::state();
    if !cfg!(target_os = "macos") || state == CommandState::NotBundled {
        return None;
    }
    let description = match state {
        CommandState::Missing => {
            "Pour utiliser MUSIIIC depuis le terminal, Raycast ou un agent : un lien \
             dans ~/.local/bin, sans mot de passe."
        }
        CommandState::Installed => {
            "Installée dans ~/.local/bin. Tapez musiiic-cli --help dans un terminal."
        }
        CommandState::NotInstalledApp => {
            "Déplacez d'abord MUSIIIC dans le dossier Applications, puis relancez-le."
        }
        CommandState::Taken => {
            "~/.local/bin/musiiic-cli existe déjà et n'est pas un lien vers MUSIIIC : \
             supprimez-le pour installer celui-ci."
        }
        CommandState::NotBundled => unreachable!(),
    };
    Some(
        SettingGroup::new().title("Ligne de commande").item(
            SettingItem::new(
                "Commande musiiic-cli",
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
        .label(if installed { "Vérifier" } else { "Installer" })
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
                    Some(false) => Notification::warning(
                        "~/.local/bin n'est pas dans le PATH du terminal. Ajoutez cette \
                         ligne à ~/.zshrc, puis ouvrez un nouveau terminal :\n\
                         export PATH=\"$HOME/.local/bin:$PATH\"",
                    )
                    .title("Commande musiiic-cli installée")
                    .autohide(false),
                    Some(true) | None => {
                        Notification::success("Tapez musiiic-cli --help dans un nouveau terminal.")
                            .title("Commande musiiic-cli installée")
                    }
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
        .accessibility_label("Utiliser Laya")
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
            "Retélécharger"
        } else {
            "Télécharger"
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
    std::iter::once((SharedString::default(), "Police du système".into()))
        .chain(fonts.iter().map(|n| (n.clone().into(), n.clone().into())))
        .collect()
}
