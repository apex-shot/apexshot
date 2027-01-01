//! The card offering a newer release, in the corner of Settings and History.

use rune::{col, el, row, El, Tx};

use super::controls::{button, icon_button, styled};
use super::icons::Glyph;
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::{t, tfmt};

/// A newer release and what to do about it.
#[derive(Clone)]
pub(crate) struct Update {
    pub version: String,
    /// Where its release notes are.
    pub notes: Option<String>,
    /// Open the update window for this release.
    pub install: fn(&str),
    /// Stop offering this version for a while.
    pub snooze: fn(&str),
}

pub(crate) fn update_card<S: 'static>(
    version: &str,
    has_notes: bool,
    install: fn(&mut S, &mut Tx),
    notes: fn(&mut S, &mut Tx),
    close: fn(&mut S, &mut Tx),
    th: &Theme,
) -> El {
    let mut actions = row().w_full().gap(8.0).items_center();
    if has_notes {
        actions = actions.child(
            button("update-notes", &t("Release notes"), false, true, th)
                .on_press(move |s: &mut S, tx: &mut Tx| notes(s, tx)),
        );
    }
    actions = actions.child(el().grow(1.0)).child(
        button("update-install", &t("Update ApexShot"), true, true, th)
            .on_press(move |s: &mut S, tx: &mut Tx| install(s, tx)),
    );
    col()
        .key("update")
        .role("status")
        .w(360.0)
        .padding(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(10.0, 32.0, th.shadow)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(styled(t("Update available"), 13.5, 600.0, th.text).grow(1.0))
                .child(
                    icon_button("update-close", &t("Close"), Glyph::X, true, th)
                        .on_press(move |s: &mut S, tx: &mut Tx| close(s, tx)),
                ),
        )
        .child(
            styled(
                tfmt(
                    "ApexShot v{version} is ready. Your current work will not be interrupted.",
                    &[("version", version)],
                ),
                12.0,
                400.0,
                th.text_secondary,
            )
            .wrap(),
        )
        .child(actions)
}
