//! The card a cloud export shows when the account is out of space.

use rune::{Cx, El, Tx};

use super::window::{self, Appearance};
use crate::cloud::upgrade::{BILLING_URL, DASHBOARD_URL};
use crate::cloud::upload::CloudLimit;
use crate::i18n::t;
use crate::rune_ui::card::{self, WIDTH};
use crate::rune_ui::cloud;

/// What the card asks of the rest of the app.
#[derive(Clone, Copy)]
pub(super) struct Services {
    pub upgrade: fn(),
    pub manage: fn(),
}

impl Services {
    pub(super) fn system() -> Self {
        Self {
            upgrade: || {
                crate::usage_telemetry::record_upgrade_clicked();
                open(BILLING_URL, t("Could not open billing"));
            },
            manage: || open(DASHBOARD_URL, t("Could not open the dashboard")),
        }
    }
}

pub(crate) struct State {
    pub(super) appearance: Appearance,
    pub(super) services: Services,
    pub(super) limit: CloudLimit,
    /// Close to the limit, not at it.
    pub(super) almost: bool,
}

pub(super) fn content(s: &State) -> card::Card {
    cloud::limit(&s.limit, s.almost)
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let th = s.appearance.theme(cx);
    card::view(&th, content(s), |id, button| {
        button.on_press(move |s: &mut State, tx: &mut Tx| press(s, id, tx))
    })
}

fn press(s: &mut State, id: &str, tx: &mut Tx) {
    match id {
        "limit-go-pro" => (s.services.upgrade)(),
        "limit-manage" => (s.services.manage)(),
        _ => {}
    }
    tx.close_window();
}

fn open(url: &str, failure: String) {
    if let Err(error) = crate::utils::open::open_url(url) {
        eprintln!("[cloud] could not open {url}: {error}");
        crate::utils::notify::desktop_notification(&failure, url);
    }
}

pub(crate) fn run(limit: CloudLimit, almost: bool) {
    crate::usage_telemetry::record_upgrade_card_shown();
    let state = State {
        appearance: Appearance::load(),
        services: Services::system(),
        limit,
        almost,
    };
    window::run(
        window::Card {
            title: crate::app_identity::app_name().to_string(),
            width: WIDTH,
            view,
            poll: None,
            setup: None,
        },
        state,
    );
}
