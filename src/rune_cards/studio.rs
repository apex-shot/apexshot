//! The Studio offer as a window of its own.

use rune::{col, row, text_input, Cx, Direction, El, TextEdit, TextStyle, Tx};

use super::window::{self, Appearance};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::t;
use crate::rune_ui::card::{self, Action, Feature, WIDTH};
use crate::rune_ui::Icon;
use crate::rune_ui::{button, field_fill, styled, RADIUS};
use crate::studio_entitlement::StudioEntitlementError;

/// What the offer asks of the rest of the app.
#[derive(Clone, Copy)]
pub(super) struct Services {
    /// Open the page Studio is bought on.
    pub buy: fn(),
    pub activate: fn(&str) -> Result<(), StudioEntitlementError>,
}

impl Services {
    pub(super) fn system() -> Self {
        Self {
            buy: || {
                crate::usage_telemetry::record_studio_buy_clicked();
                let url = crate::studio_entitlement::studio_page_url();
                if let Err(error) = crate::utils::open::open_url(&url) {
                    eprintln!("[studio-window] Could not open the Studio page: {error}");
                }
            },
            activate: |token| {
                crate::studio_entitlement::activate_token(token)?;
                crate::studio_entitlement::ensure_export_allowed(Default::default()).map(|_| ())
            },
        }
    }
}

pub(crate) struct State {
    pub(super) appearance: Appearance,
    pub(super) services: Services,
    pub(super) title: String,
    pub(super) body: String,
    /// The licence field is showing.
    pub(super) pasting: bool,
    pub(super) token: TextEdit,
    /// Why the last licence was not accepted.
    pub(super) refused: Option<String>,
}

fn license_form(s: &State, th: &Theme) -> El {
    let entry = row()
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .px(10.0)
        .items_center()
        .radius(RADIUS)
        .fill(field_fill(th))
        .child(
            text_input(&s.token, TextStyle::new(12.5, 400.0))
                .key("license-input")
                .label(t("Paste your license"))
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .color(th.text)
                .placeholder(t("Paste your license"), th.text_muted)
                .dir(Direction::Ltr)
                .on_edit(|s: &mut State| &mut s.token)
                .on_input_change(|s: &mut State, _: &mut Tx| s.refused = None)
                .on_submit(|s: &mut State, tx: &mut Tx| activate(s, tx)),
        );
    let mut form = col().w_full().pt(8.0).gap(6.0).child(
        row().w_full().gap(8.0).child(entry).child(
            button("activate", &t("Activate"), false, true, th)
                .on_press(|s: &mut State, tx: &mut Tx| activate(s, tx)),
        ),
    );
    if let Some(why) = &s.refused {
        form = form.child(
            styled(why.clone(), 12.0, 500.0, th.danger)
                .wrap()
                .w_full()
                .key("license-refused"),
        );
    }
    form
}

pub(super) fn content(s: &State, th: &Theme) -> card::Card {
    let mut content = card::Card::new(
        Feature::Studio,
        Icon::ApexShot,
        s.title.clone(),
        s.body.clone(),
    );
    content.extra = s.pasting.then(|| license_form(s, th));
    content.notes = vec![
        format!(
            "{} · {}",
            t("12 months of updates"),
            t("Versions you get keep working forever.")
        ),
        t("Capture, annotation, recording and clean exports stay free."),
    ];
    content.main = Some(Action::new(
        "upgrade",
        format!(
            "{} · {}",
            t("Upgrade to Studio"),
            crate::studio_offer::price_label()
        ),
    ));
    content.others = vec![Action::new("license", t("I have a license"))];
    content
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let th = s.appearance.theme(cx);
    card::view(&th, content(s, &th), |id, button| {
        button.on_press(move |s: &mut State, tx: &mut Tx| press(s, id, tx))
    })
}

fn press(s: &mut State, id: &str, tx: &mut Tx) {
    match id {
        "upgrade" => {
            (s.services.buy)();
            tx.close_window();
        }
        "license" => {
            s.pasting = !s.pasting;
            if s.pasting {
                tx.focus_when_shown("license-input", false);
            }
        }
        _ => tx.close_window(),
    }
}

fn activate(s: &mut State, tx: &mut Tx) {
    if s.token.text.trim().is_empty() {
        return;
    }
    s.refused = Some(match (s.services.activate)(&s.token.text) {
        Ok(()) => return tx.close_window(),
        Err(StudioEntitlementError::InvalidEntitlement) => {
            t("That license couldn't be verified. Make sure you pasted all of it.")
        }
        Err(StudioEntitlementError::UpdateAccessEnded) => {
            t("License saved, but this version is newer than the updates it includes.")
        }
        Err(error) => error.localized_message(),
    });
}

impl State {
    pub(super) fn new(
        title: String,
        body: String,
        services: Services,
        appearance: Appearance,
    ) -> Self {
        Self {
            appearance,
            services,
            title,
            body,
            pasting: false,
            token: TextEdit::new(String::new()),
            refused: None,
        }
    }
}

/// Show the offer under `title` and `body`.
pub(crate) fn run(title: String, body: String) {
    let state = State::new(title, body, Services::system(), Appearance::load());
    window::run(
        window::Card {
            title: t("Unlock ApexShot Studio"),
            width: WIDTH,
            view,
            poll: None,
            setup: None,
        },
        state,
    );
}
