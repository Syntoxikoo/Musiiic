//! The guided tour: a bubble that points at one control at a time and says
//! what it is for. It opens at the first launch, and again from Paramètres.
//!
//! Each step names its target. The page that draws that control passes it
//! through `spot`, which hangs the bubble on it while that step is current.
//! Opening the next step's screen yourself (with the control the bubble
//! points at) moves the tour along, like Suivant.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{
    ActiveTheme as _, Selectable, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Context, Div, IntoElement, ParentElement as _,
    StyleRefinement, Styled as _, WeakEntity, Window, div, prelude::*, px,
};

use super::{MusicApp, Screen, settings_store};

/// The controls the tour points at.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Library,
    GoDownload,
    Paste,
    Start,
    Dedup,
    Sort,
    Grade,
    Settings,
}

struct Step {
    target: Target,
    /// The screen the target is on, opened by Suivant and Précédent
    screen: Screen,
    title: &'static str,
    text: &'static str,
}

const STEPS: &[Step] = &[
    Step {
        target: Target::Library,
        screen: Screen::Home,
        title: "Votre bibliothèque",
        text: "Le dossier de votre musique, dont le chemin est affiché à gauche. \
               Changez-le ici : l'app rouvre le dernier choisi.",
    },
    Step {
        target: Target::GoDownload,
        screen: Screen::Home,
        title: "Télécharger",
        text: "Ouvre l'écran de téléchargement. Cliquez dessus pour continuer.",
    },
    Step {
        target: Target::Paste,
        screen: Screen::Download,
        title: "Ajouter des morceaux",
        text: "Copiez des « Artiste - Titre » ou des liens, un par ligne, puis \
               collez-les ici : ils rejoignent la liste « À télécharger ».",
    },
    Step {
        target: Target::Start,
        screen: Screen::Download,
        title: "Lancer le téléchargement",
        text: "Télécharge toute la liste. Un morceau refusé ou introuvable va dans \
               « Échec du téléchargement », d'où vous pouvez le relancer.",
    },
    Step {
        target: Target::Dedup,
        screen: Screen::Home,
        title: "Doublons",
        text: "Cherche les morceaux en double. Vous choisissez ensuite les copies \
               à mettre de côté dans duplicates/.",
    },
    Step {
        target: Target::Sort,
        screen: Screen::Home,
        title: "Ranger selon Rekordbox",
        text: "Lit vos playlists Rekordbox et montre ce qui changerait de dossier. \
               Rien ne bouge avant que vous cliquiez « Appliquer ».",
    },
    Step {
        target: Target::Grade,
        screen: Screen::Home,
        title: "Qualité audio",
        text: "Note la qualité de chaque morceau. Un graphique apparaît ensuite \
               sous la bibliothèque : cliquez sur une barre pour voir ses morceaux \
               et remplacer les moins bons.",
    },
    Step {
        target: Target::Settings,
        screen: Screen::Home,
        title: "Paramètres",
        text: "Format, qualité, mots à éviter, thème… Vous pouvez aussi y revoir \
               ce tutoriel.",
    },
];

impl Target {
    /// Where the bubble sits: beside the Home column's buttons, under the others.
    fn anchor(self) -> Anchor {
        match self {
            Target::Library | Target::Settings => Anchor::TopRight,
            Target::Paste | Target::Start => Anchor::TopCenter,
            Target::GoDownload | Target::Dedup | Target::Sort | Target::Grade => Anchor::LeftCenter,
        }
    }

    /// The control stretches in its row (`flex_1`): the bubble's wrapper must too.
    fn grows(self) -> bool {
        matches!(self, Target::Paste | Target::Start)
    }
}

impl MusicApp {
    /// Open the tour at its first step.
    pub(super) fn start_tour(&mut self, cx: &mut Context<Self>) {
        self.show_step(0, cx);
    }

    fn show_step(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tour = Some(index);
        self.screen = STEPS[index].screen;
        cx.notify();
    }

    /// Finished or skipped: it won't open at launch again.
    fn end_tour(&mut self, cx: &mut Context<Self>) {
        self.tour = None;
        settings_store::update(cx, |s| s.tutorial_done = true);
        cx.notify();
    }

    /// `screen` was just opened: if the next step is on it, go on to it.
    pub(super) fn tour_follow(&mut self, screen: Screen) {
        if let Some(index) = self.tour
            && STEPS[index].screen != screen
            && STEPS
                .get(index + 1)
                .is_some_and(|next| next.screen == screen)
        {
            self.tour = Some(index + 1);
        }
    }

    /// `control`, with the tour's bubble on it while its step is current.
    pub(super) fn spot<T>(&self, target: Target, control: T, cx: &mut Context<Self>) -> AnyElement
    where
        T: Selectable + IntoElement + 'static,
    {
        let Some(index) = self.tour.filter(|&i| STEPS[i].target == target) else {
            return control.into_any_element();
        };
        let app = cx.entity().downgrade();
        // A click on the control itself closes a popover: `open` keeps it
        // open, and the control still gets its click.
        Popover::new(("tour", index))
            .anchor(target.anchor())
            .arrow(true)
            .open(true)
            .overlay_closable(false)
            .when(target.grows(), |p| {
                p.trigger_style(StyleRefinement::default().flex_1())
            })
            .trigger(control)
            .content(move |_, _, cx| bubble(index, app.clone(), cx))
            .into_any_element()
    }
}

/// The step's title and text, how far the tour is, and its buttons.
fn bubble(index: usize, app: WeakEntity<MusicApp>, cx: &App) -> Div {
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
        .w(px(300.))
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

    /// Each control is pointed at once, so its bubble's id stays apart.
    #[test]
    fn each_target_has_one_step() {
        for (i, a) in STEPS.iter().enumerate() {
            assert!(STEPS[i + 1..].iter().all(|b| b.target != a.target));
        }
    }
}
