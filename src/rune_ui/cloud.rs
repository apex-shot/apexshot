//! What the Cloud cards say, whether in a window of their own or over an
//! editor.

use rune::{col, Color, El};

use super::card::{self, Action, Card, Feature};
use super::{styled, Icon};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::cloud::sign_in::{format_countdown, Intro};
use crate::cloud::upload::{CloudLimit, CloudLimitKind};
use crate::i18n::{t, tfmt};

/// A free limit reached, or `almost` reached.
pub(crate) fn limit(limit: &CloudLimit, almost: bool) -> Card {
    let (title, body, note) = crate::cloud::upgrade::copy_for(limit, almost);
    let mut card = Card::new(Feature::Cloud, Icon::Storage, title, body);
    card.notes = note.into_iter().collect();
    card.main = Some(Action::new("limit-go-pro", t("Go Pro")));
    if limit.kind == CloudLimitKind::Storage {
        card.others
            .push(Action::new("limit-manage", t("Manage uploads")));
    }
    card.others
        .push(Action::new("limit-keep", t("Keep working")));
    card
}

/// Why to connect, before a code is asked for.
pub(crate) fn sign_in_intro(intro: Intro) -> Card {
    let mut card = Card::new(Feature::Cloud, Icon::SignIn, intro.headline, intro.lede);
    card.main = Some(Action::new("signin-connect", intro.primary));
    card.others = vec![Action::new("signin-not-now", t("Not now"))];
    card
}

/// The code step as it stands.
pub(crate) struct Code<'a> {
    /// `None` while the code is being asked for.
    pub code: Option<&'a str>,
    pub seconds_left: u64,
    /// The page to open by hand, when no browser would start.
    pub link: Option<&'a str>,
    pub copied: bool,
}

/// The one-time code, with the browser and copy actions. `copy_on_click` makes
/// the code itself a way to copy it.
pub(crate) fn sign_in_code(th: &Theme, step: Code, copy_on_click: impl FnOnce(El) -> El) -> Card {
    let ready = step.code.is_some();
    let cells = card::code_cells(th, step.code.unwrap_or("    -    "));
    let (status, color): (String, Color) = if ready {
        let waiting = t("Waiting for you to authorize…");
        let left = tfmt(
            "Expires in {time}",
            &[("time", &format_countdown(step.seconds_left))],
        );
        // The last minute is worth noticing.
        let color = if step.seconds_left <= 60 {
            th.danger
        } else {
            th.text_muted
        };
        (format!("{waiting} · {left}"), color)
    } else {
        (t("Starting…"), th.text_muted)
    };
    let mut card = Card::new(
        Feature::Cloud,
        Icon::Device,
        t("Authorize this device"),
        t("Enter this code in your browser to link this device."),
    );
    card.extra = Some(
        col()
            .w_full()
            .gap(8.0)
            .child(if ready { copy_on_click(cells) } else { cells })
            .child(
                styled(status, 12.0, 400.0, color)
                    .wrap()
                    .w_full()
                    .key("signin-status"),
            ),
    );
    if let Some(link) = step.link {
        card.notes.push(t(
            "Couldn't open your browser. Copy the link and open it yourself.",
        ));
        card.notes.push(link.to_string());
    }
    let mut open = Action::new("signin-open", t("Open browser"));
    open.enabled = ready;
    card.main = Some(open);
    let mut copy = Action::new(
        "signin-copy",
        if step.copied {
            t("Copied")
        } else {
            t("Copy code")
        },
    );
    copy.enabled = ready;
    card.others = vec![copy];
    card
}

/// Why it did not connect, with another go.
pub(crate) fn sign_in_failed(why: String) -> Card {
    let mut card = Card::new(Feature::Failure, Icon::Failed, t("Not connected"), why);
    card.main = Some(Action::new("signin-open", t("Try again")));
    card
}

/// Who it connected, and what happens now.
pub(crate) fn sign_in_connected(email: &str, next: String) -> Card {
    let title = if email.is_empty() {
        t("Connected")
    } else {
        tfmt("Connected as {email}", &[("email", email)])
    };
    Card::new(Feature::Success, Icon::Connected, title, next)
}
