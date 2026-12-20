//! The Paramètres screen, built with gpui-kit's Settings: a Téléchargement
//! page (search filters, file format) and a Général page (theme, font, main colour,
//! the optional Laya classifier).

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
use music_core::dedup;
use music_core::settings::{CODECS, QUALITIES, Settings};

impl MusicApp {
    pub(super) fn settings_screen(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let pages = [download_page(), general_page(cx.entity().downgrade(), cx)];
        v_flex()
            .gap_3()
            .child(
                h_flex().child(
                    Button::new("settings-back")
                        .ghost()
                        .label("← Retour")
                        .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Home, cx))),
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

fn download_page() -> SettingPage {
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

fn general_page(app: WeakEntity<MusicApp>, cx: &App) -> SettingPage {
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
    SettingPage::new("Général")
        .icon(IconName::Settings)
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
        .group(classifier)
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
