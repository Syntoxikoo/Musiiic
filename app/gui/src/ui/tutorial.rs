//! The guided tour: it dims the window around one control at a time and
//! says, in a bubble beside it, what the control is for. It opens at the
//! first launch, and again from Paramètres.
//!
//! Each step names its target. A page marks the control with `tour_target`,
//! which reports where the control is drawn. The overlay, drawn by the app on
//! top of everything, cuts its hole there and sets the bubble beside it. Only
//! the hole and the bubble take clicks: the user can press the control
//! itself, and opening the next step's screen that way moves the tour along.
//!
//! The current step's control is not always drawn: a job can replace it, or
//! the user can open another screen. The overlay then gives way to a small
//! card that says the tour is paused and can bring its screen back.

use std::cell::Cell;

use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Context, Div, IntoElement, ParentElement as _,
    Pixels, Styled as _, WeakEntity, Window, anchored, deferred, div, point, prelude::*, px,
};

use super::{MusicApp, Screen, settings_store};

/// The controls the tour points at.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Target {
    Library,
    GoDownload,
    Paste,
    Start,
    Dedup,
    Sort,
    Grade,
    Settings,
    Replay,
}

/// Where the bubble goes, next to the hole.
#[derive(Clone, Copy)]
enum Side {
    /// To the right, top edges level: the Home column's buttons
    Right,
    /// Underneath, right edges level: the header's buttons
    BelowEnd,
    /// Underneath, centred: the Download screen's wide buttons
    Below,
}

struct Step {
    target: Target,
    /// The screen the target is on, opened by Suivant and Précédent
    screen: Screen,
    side: Side,
    title: &'static str,
    text: &'static str,
}

const STEPS: &[Step] = &[
    Step {
        target: Target::Library,
        screen: Screen::Home,
        side: Side::BelowEnd,
        title: "Votre bibliothèque",
        text: "Le dossier de votre musique, dont le chemin est affiché à gauche. \
               Changez-le ici : l'app rouvre le dernier choisi.",
    },
    Step {
        target: Target::GoDownload,
        screen: Screen::Home,
        side: Side::Right,
        title: "Télécharger",
        text: "Ouvre l'écran de téléchargement. Cliquez dessus pour continuer.",
    },
    Step {
        target: Target::Paste,
        screen: Screen::Download,
        side: Side::Below,
        title: "Ajouter des morceaux",
        text: "Copiez des « Artiste - Titre » ou des liens, un par ligne, puis \
               collez-les ici : ils rejoignent la liste « À télécharger ».",
    },
    Step {
        target: Target::Start,
        screen: Screen::Download,
        side: Side::Below,
        title: "Lancer le téléchargement",
        text: "Télécharge toute la liste. Un morceau refusé ou introuvable va dans \
               « Échec du téléchargement », d'où vous pouvez le relancer.",
    },
    Step {
        target: Target::Dedup,
        screen: Screen::Home,
        side: Side::Right,
        title: "Doublons",
        text: "Cherche les morceaux en double. Vous choisissez ensuite les copies \
               à mettre de côté dans duplicates/.",
    },
    Step {
        target: Target::Sort,
        screen: Screen::Home,
        side: Side::Right,
        title: "Ranger selon Rekordbox",
        text: "Lit vos playlists Rekordbox et montre ce qui changerait de dossier. \
               Rien ne bouge avant que vous cliquiez « Appliquer ».",
    },
    Step {
        target: Target::Grade,
        screen: Screen::Home,
        side: Side::Right,
        title: "Qualité audio",
        text: "Note la qualité de chaque morceau. Un graphique apparaît ensuite \
               sous la bibliothèque : cliquez sur une barre pour voir ses morceaux \
               et remplacer les moins bons.",
    },
    Step {
        target: Target::Settings,
        screen: Screen::Home,
        side: Side::BelowEnd,
        title: "Paramètres",
        text: "Format, qualité, mots à éviter, thème… Cliquez dessus pour les ouvrir.",
    },
    Step {
        target: Target::Replay,
        screen: Screen::Settings,
        side: Side::BelowEnd,
        title: "Revoir le tutoriel",
        text: "Relancez ce tutoriel d'ici quand vous voulez.",
    },
];

/// Room left around the control inside the hole.
const HOLE_PAD: f32 = 6.;
/// Between the hole and the bubble.
const GAP: f32 = 12.;
const BUBBLE_WIDTH: f32 = 320.;

/// The tour's state in the app.
#[derive(Default)]
pub(super) struct Tour {
    /// The current step, while the tour is open
    step: Option<usize>,
    /// Where the current step's control was last drawn
    spot: Option<(Target, Bounds<Pixels>)>,
    /// Set while the app renders, by the page that draws the current
    /// step's control
    drawn: Cell<bool>,
}

impl MusicApp {
    /// Open the tour at its first step.
    pub(super) fn start_tour(&mut self, cx: &mut Context<Self>) {
        self.show_step(0, cx);
    }

    fn show_step(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tour.step = Some(index);
        self.screen = STEPS[index].screen;
        cx.notify();
    }

    /// Finished or skipped: it won't open at launch again.
    fn end_tour(&mut self, cx: &mut Context<Self>) {
        self.tour.step = None;
        settings_store::update(cx, |s| s.tutorial_done = true);
        cx.notify();
    }

    /// `screen` was just opened: go on to its next step, or back to its
    /// last one if the tour has passed it.
    pub(super) fn tour_follow(&mut self, screen: Screen) {
        if let Some(index) = self.tour.step
            && STEPS[index].screen != screen
            && let Some(other) = nearest_step(index, screen)
        {
            self.tour.step = Some(other);
        }
    }

    /// `control`, marked as `target`: while its step is current, the overlay
    /// learns where it is drawn. The wrapper takes the control's place in
    /// the layout: give it `flex_1` where the control grows.
    pub(super) fn tour_target(
        &self,
        target: Target,
        control: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        let wrapper = div().child(control);
        if self.tour.step.is_none_or(|i| STEPS[i].target != target) {
            return wrapper;
        }
        self.tour.drawn.set(true);
        let app = cx.entity().downgrade();
        wrapper.relative().on_prepaint(move |bounds, window, _| {
            // The app can't change while it draws: next frame.
            window.on_next_frame(move |_, cx| {
                let _ = app.update(cx, |app, cx| {
                    if app.tour.spot != Some((target, bounds)) {
                        app.tour.spot = Some((target, bounds));
                        cx.notify();
                    }
                });
            });
        })
    }

    /// Before the screens render: they say again whether they draw the
    /// current step's control.
    pub(super) fn tour_frame_start(&self) {
        self.tour.drawn.set(false);
    }

    /// The dimmed window with its hole and bubble, the paused card, or
    /// nothing. After the screens are rendered.
    pub(super) fn tour_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let index = self.tour.step?;
        // A dialog (the duplicates, a bar's songs) goes above all else.
        if window.has_active_dialog(cx) {
            return None;
        }
        let app = cx.entity().downgrade();
        let job = self.job.as_ref().map(|job| job.title);
        if job.is_some() || !self.tour.drawn.get() {
            return Some(layer(paused_card(index, job, app, window, cx)));
        }
        // Drawn this frame but not measured yet: the next frame has it.
        let (target, bounds) = self.tour.spot?;
        if target != STEPS[index].target {
            return None;
        }
        Some(layer(
            div()
                .child(dimmed(bounds, window, cx))
                .child(bubble_beside(index, bounds, app, cx)),
        ))
    }
}

/// The next step on `screen` after `index`, or else the last one before it.
fn nearest_step(index: usize, screen: Screen) -> Option<usize> {
    let on_screen = |i: &usize| STEPS[*i].screen == screen;
    (index + 1..STEPS.len())
        .find(on_screen)
        .or_else(|| (0..index).rev().find(on_screen))
}

/// Above the rest of the window, and out of its layout.
fn layer(content: impl IntoElement) -> AnyElement {
    div()
        .absolute()
        .child(deferred(content).with_priority(1))
        .into_any_element()
}

/// The window dimmed around `control`: four blocks that take the clicks,
/// and a ring around the hole that leaves the control free.
fn dimmed(control: Bounds<Pixels>, window: &Window, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let view = window.viewport_size();
    let hole = control.dilate(px(HOLE_PAD));
    let shade = gpui_kit::black().opacity(0.55);
    let block = |left: Pixels, top: Pixels, width: Pixels, height: Pixels| {
        div()
            .absolute()
            .left(left)
            .top(top)
            .w(width.max(px(0.)))
            .h(height.max(px(0.)))
            .bg(shade)
            .occlude()
    };
    anchored().position(point(px(0.), px(0.))).child(
        div()
            .w(view.width)
            .h(view.height)
            // above the hole, below it, then its two sides
            .child(block(px(0.), px(0.), view.width, hole.top()))
            .child(block(
                px(0.),
                hole.bottom(),
                view.width,
                view.height - hole.bottom(),
            ))
            .child(block(px(0.), hole.top(), hole.left(), hole.size.height))
            .child(block(
                hole.right(),
                hole.top(),
                view.width - hole.right(),
                hole.size.height,
            ))
            .child(
                div()
                    .absolute()
                    .left(hole.left())
                    .top(hole.top())
                    .w(hole.size.width)
                    .h(hole.size.height)
                    .rounded(theme.radius_lg)
                    .border_2()
                    .border_color(theme.ring),
            ),
    )
}

/// The step's bubble on its side of the hole, kept inside the window.
fn bubble_beside(
    index: usize,
    control: Bounds<Pixels>,
    app: WeakEntity<MusicApp>,
    cx: &App,
) -> impl IntoElement {
    let hole = control.dilate(px(HOLE_PAD));
    let gap = px(GAP);
    let (anchor, position) = match STEPS[index].side {
        Side::Right => (Anchor::TopLeft, point(hole.right() + gap, hole.top())),
        Side::BelowEnd => (Anchor::TopRight, point(hole.right(), hole.bottom() + gap)),
        Side::Below => (
            Anchor::TopCenter,
            point(hole.center().x, hole.bottom() + gap),
        ),
    };
    anchored()
        .anchor(anchor)
        .position(position)
        .snap_to_window_with_margin(px(8.))
        .child(surface(cx).child(step_content(index, app, cx)))
}

/// The card shown while the step's control isn't on screen.
fn paused_card(
    index: usize,
    job: Option<&'static str>,
    app: WeakEntity<MusicApp>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let why = match job {
        Some(title) => format!("Il reprend à la fin de « {title} »."),
        None => "Son étape est sur un autre écran.".to_string(),
    };
    anchored()
        .anchor(Anchor::BottomLeft)
        .position(point(px(20.), window.viewport_size().height - px(20.)))
        .child(
            surface(cx).child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_semibold()
                            .child(format!("Tutoriel en pause · {}", STEPS[index].title)),
                    )
                    .child(div().text_sm().text_color(muted).child(why))
                    .child(
                        h_flex()
                            .mt_1()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("tour-skip")
                                    .ghost()
                                    .small()
                                    .label("Passer")
                                    .on_click(act(&app, MusicApp::end_tour)),
                            )
                            .when(job.is_none(), |row| {
                                row.child(
                                    Button::new("tour-resume")
                                        .primary()
                                        .small()
                                        .label("Reprendre")
                                        .on_click(act(&app, move |app, cx| {
                                            app.show_step(index, cx)
                                        })),
                                )
                            }),
                    ),
            ),
        )
}

/// A popover's look; it takes the clicks on it.
fn surface(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .occlude()
        .w(px(BUBBLE_WIDTH))
        .p_4()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow_lg()
}

/// The step's title and text, how far the tour is, and its buttons.
fn step_content(index: usize, app: WeakEntity<MusicApp>, cx: &App) -> Div {
    let step = &STEPS[index];
    let last = index + 1 == STEPS.len();
    let muted = cx.theme().muted_foreground;
    let next = Button::new("tour-next").primary().small();
    let next = if last {
        next.label("Terminer")
            .on_click(act(&app, MusicApp::end_tour))
    } else {
        next.label("Suivant")
            .on_click(act(&app, move |app, cx| app.show_step(index + 1, cx)))
    };
    v_flex()
        .gap_2()
        .child(div().font_semibold().child(step.title))
        .child(div().text_sm().text_color(muted).child(step.text))
        .child(
            h_flex()
                .mt_2()
                .gap_2()
                .items_center()
                .child(div().flex_1().text_xs().text_color(muted).child(format!(
                    "{} / {}",
                    index + 1,
                    STEPS.len()
                )))
                .when(!last, |row| {
                    row.child(
                        Button::new("tour-skip")
                            .ghost()
                            .small()
                            .label("Passer")
                            .on_click(act(&app, MusicApp::end_tour)),
                    )
                })
                .when(index > 0, |row| {
                    row.child(
                        Button::new("tour-back")
                            .outline()
                            .small()
                            .label("Précédent")
                            .on_click(act(&app, move |app, cx| app.show_step(index - 1, cx))),
                    )
                })
                .child(next),
        )
}

/// A click handler that runs `f` on the app.
fn act(
    app: &WeakEntity<MusicApp>,
    f: impl Fn(&mut MusicApp, &mut Context<MusicApp>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let app = app.clone();
    move |_, _, cx| {
        let _ = app.update(cx, |app, cx| f(app, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each control is pointed at once: the overlay finds a step by its target.
    #[test]
    fn each_target_has_one_step() {
        for (i, a) in STEPS.iter().enumerate() {
            assert!(STEPS[i + 1..].iter().all(|b| b.target != a.target));
        }
    }

    #[test]
    fn opening_a_screen_finds_its_nearest_step() {
        // Télécharger → the Download screen: on to its first step
        assert_eq!(nearest_step(1, Screen::Download), Some(2));
        // a Download step → Home: on to the next Home step
        assert_eq!(nearest_step(2, Screen::Home), Some(4));
        // the last step → Home: back to the last Home step
        assert_eq!(nearest_step(8, Screen::Home), Some(7));
        assert_eq!(nearest_step(7, Screen::Settings), Some(8));
    }
}
