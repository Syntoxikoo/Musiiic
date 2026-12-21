//! The toast that shows a running job's progress.

use std::cell::OnceCell;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{App, Div, ParentElement as _, Styled as _, WeakEntity, div, prelude::*};
use music_core::jobs::JobKind;

use super::{Job, JobToast, MusicApp};

/// A toast that stays while the job runs and redraws with the app.
pub(super) fn job_toast(app: WeakEntity<MusicApp>) -> Notification {
    // The toast is its own view, and GPUI reuses a view nobody notified: it
    // must follow the app's notifies to redraw as the job moves on. Kept here,
    // the subscription ends with the toast.
    let follow_app = OnceCell::new();
    Notification::new()
        .id::<JobToast>()
        .autohide(false)
        .content(move |_, _, cx| {
            let Some(app) = app.upgrade() else {
                return div().into_any_element();
            };
            follow_app.get_or_init(|| cx.observe(&app, |_, _, cx| cx.notify()));
            match &app.read(cx).job {
                Some(job) => job_progress(job, cx).into_any_element(),
                None => div().into_any_element(),
            }
        })
}

fn job_progress(job: &Job, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let (heading, value) = match job.kind() {
        JobKind::Download | JobKind::Upgrade if job.total > 0 => (
            format!(
                "{} {}/{}",
                job.title,
                (job.done + 1).min(job.total),
                job.total
            ),
            Some(job.download_percent()),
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
