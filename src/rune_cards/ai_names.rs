//! The two AI names cards: the trial ran out, or AI names is worth a try.

use std::process::{Command, Stdio};

use rune::{Cx, El, Tx};

use super::window::{self, Appearance};
use crate::ai_names::{CardKind, TRIAL_NAMES};
use crate::i18n::t;
use crate::rune_ui::card::{self, Action, Feature, WIDTH};
use crate::rune_ui::Icon;

/// What the cards ask of the rest of the app.
#[derive(Clone, Copy)]
pub(super) struct Services {
    /// Open the page Studio is bought on.
    pub buy: fn(),
    /// Open Settings where AI names is set up.
    pub set_up: fn(),
}

impl Services {
    pub(super) fn system() -> Self {
        Self {
            buy: || {
                let url = crate::studio_entitlement::studio_page_url();
                if let Err(error) = crate::utils::open::open_url(&url) {
                    eprintln!("[ai-names] Could not open the Studio page: {error}");
                }
            },
            set_up: open_studio_settings,
        }
    }
}

pub(crate) struct State {
    pub(super) appearance: Appearance,
    pub(super) services: Services,
    pub(super) kind: CardKind,
    /// How many captures the model has named.
    pub(super) named: usize,
    pub(super) studio: bool,
}

pub(super) fn content(s: &State) -> card::Card {
    let (title, body) = match s.kind {
        CardKind::TrialEnded => (
            if s.named > 0 {
                t("AI named {} of your screenshots").replacen("{}", &s.named.to_string(), 1)
            } else {
                t("Your free AI names are used up")
            },
            t("That was the free trial. New screenshots go back to window-title names."),
        ),
        CardKind::TryAiNames => (
            t("Want clearer screenshot names?"),
            t("Your screenshots are named from their window titles. AI names also reads what is on screen, using a small model on this PC."),
        ),
    };
    let mut content = card::Card::new(Feature::AiNames, Icon::AiNames, title, body);
    match s.kind {
        CardKind::TrialEnded => content
            .notes
            .push(crate::studio_offer::ai_names_price_note()),
        CardKind::TryAiNames if !s.studio => {
            content
                .notes
                .push(t("{} free names, then part of Studio").replacen(
                    "{}",
                    &TRIAL_NAMES.to_string(),
                    1,
                ))
        }
        CardKind::TryAiNames => {}
    }
    let label = match s.kind {
        CardKind::TrialEnded => t("Keep AI names"),
        CardKind::TryAiNames if s.studio => t("Set up AI names"),
        CardKind::TryAiNames => t("Try AI names"),
    };
    content.main = Some(Action::new("primary", label));
    content.others = vec![Action::new("not-now", t("Not now"))];
    content
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let th = s.appearance.theme(cx);
    card::view(&th, content(s), |id, button| {
        button.on_press(move |s: &mut State, tx: &mut Tx| press(s, id, tx))
    })
}

fn press(s: &mut State, id: &str, tx: &mut Tx) {
    if id == "primary" {
        match s.kind {
            CardKind::TrialEnded => (s.services.buy)(),
            CardKind::TryAiNames => (s.services.set_up)(),
        }
    }
    tx.close_window();
}

fn open_studio_settings() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = Command::new(exe)
        .args(["settings", "--studio"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Show the `kind` card; `named` is how many captures the model has named.
pub(crate) fn run(kind: CardKind, named: usize) {
    let state = State {
        appearance: Appearance::load(),
        services: Services::system(),
        kind,
        named,
        studio: crate::studio_entitlement::studio_unlocked(),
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
