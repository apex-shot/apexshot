//! "Choose a display" as a layer-shell overlay in a process of its own, so no
//! GTK process ever runs a second UI toolkit. It prints the chosen screen's
//! place in the list it was given.

use std::cell::Cell;
use std::rc::Rc;

use rune::{
    col, el, row, App, AppSpec, Availability, Cursor, Cx, El, Key, KeyEvent, KeyPolicy,
    OverlayOptions, OverlayPlacement, OverlaySpec, RunOptions, ScreenEdge, Tx, WindowSpec,
};
use serde::{Deserialize, Serialize};

use super::window::Appearance;
use crate::i18n::{t, tfmt};
use crate::rune_ui::{field_fill, icon_button, styled, Glyph, RADIUS};

/// What starts the line naming the choice.
pub(crate) const CHOSEN_LINE: &str = "apexshot-display: ";
/// How the picker's process exits.
pub(crate) const EXIT_CHOSEN: i32 = 0;
pub(crate) const EXIT_CANCELLED: i32 = 1;
/// The overlay could not be shown.
pub(crate) const EXIT_UNAVAILABLE: i32 = 70;

const PANEL: f32 = 460.0;
const INSET: f32 = 22.0;
/// A column is at least this wide, for the size under its screen.
const COLUMN: f32 = 88.0;
const GAP: f32 = 14.0;
/// About how tall the panel is, to centre it before it is laid out.
const HEIGHT: f32 = 250.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Screen {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
}

/// What the picker was given: the screens left to right, and the size of the
/// one it opens on.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub on: (f32, f32),
    pub screens: Vec<Screen>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Chosen(usize),
    Cancelled,
    Unavailable,
}

pub(crate) struct State {
    pub(super) appearance: Appearance,
    pub(super) screens: Vec<Screen>,
    /// The screen Enter would take.
    pub(super) highlight: usize,
    pub(super) outcome: Rc<Cell<Option<Outcome>>>,
}

impl State {
    pub(super) fn new(screens: Vec<Screen>, appearance: Appearance) -> Self {
        Self {
            appearance,
            screens,
            highlight: 0,
            outcome: Rc::default(),
        }
    }

    fn finish(&mut self, outcome: Outcome, tx: &mut Tx) {
        self.outcome.set(Some(outcome));
        tx.quit();
    }
}

fn panel_width(screens: usize) -> f32 {
    let columns = screens as f32 * COLUMN + screens.saturating_sub(1) as f32 * GAP;
    PANEL.max(columns + 2.0 * INSET)
}

/// Points per screen pixel that keeps every screen in the panel.
fn scale(screens: &[Screen]) -> f32 {
    let width: i32 = screens.iter().map(|screen| screen.width.max(1)).sum();
    let tallest = screens
        .iter()
        .map(|screen| screen.height.max(1))
        .max()
        .unwrap_or(1);
    let room =
        panel_width(screens.len()) - 2.0 * INSET - screens.len().saturating_sub(1) as f32 * GAP;
    0.078_f32
        .min(room / width.max(1) as f32)
        .min(130.0 / tallest as f32)
}

/// A screen as a rectangle of its own shape, with its number on it.
fn screen(s: &State, index: usize, scale: f32, cx: &mut Cx<State>) -> El {
    let th = s.appearance.theme(cx);
    let screen = &s.screens[index];
    let number = (index + 1).to_string();
    let (fill, edge, line) = if s.highlight == index {
        (th.accent.alpha(0.12), th.accent, 1.5)
    } else {
        (field_fill(&th), th.border_strong, 1.0)
    };
    let mut size = format!("{} × {}", screen.width, screen.height);
    if screen.primary {
        size = format!("{size} · {}", t("Primary"));
    }
    col()
        .key(format!("display-{number}"))
        .role("button")
        .label(tfmt("Display {number}", &[("number", &number)]))
        .cursor(Cursor::Pointer)
        .min_w(COLUMN)
        .gap(3.0)
        .items_center()
        .child(
            el().size(
                screen.width.max(1) as f32 * scale,
                screen.height.max(1) as f32 * scale,
            )
            .radius(RADIUS)
            .fill(fill)
            .border(line, edge)
            .center()
            .child(styled(number, 24.0, 600.0, th.text)),
        )
        .child(el().h(5.0))
        .child(styled(screen.name.clone(), 12.5, 600.0, th.text))
        .child(styled(size, 12.0, 400.0, th.text_muted))
        .on_hover_change(move |s: &mut State, over: bool, _: &mut Tx| {
            if over {
                s.highlight = index;
            }
        })
        .on_press(move |s: &mut State, tx: &mut Tx| s.finish(Outcome::Chosen(index), tx))
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let th = s.appearance.theme(cx);
    let scale = scale(&s.screens);
    let mut screens = row()
        .key("screens")
        .w_full()
        .px(INSET)
        .pt(20.0)
        .pb(22.0)
        .gap(GAP)
        .justify_center()
        .items_end();
    for index in 0..s.screens.len() {
        screens = screens.child(screen(s, index, scale, cx));
    }
    col()
        .key("picker")
        .role("dialog")
        .label(t("Choose a display"))
        .w(panel_width(s.screens.len()))
        .fill(th.panel)
        .radius(14.0)
        .border(1.0, th.border_strong)
        .child(
            col()
                .w_full()
                .px(INSET)
                .pt(20.0)
                .gap(4.0)
                .child(styled(t("Choose a display"), 15.0, 600.0, th.text))
                .child(styled(
                    t("Pick the screen to capture."),
                    12.5,
                    400.0,
                    th.text_secondary,
                )),
        )
        .child(screens)
        .child(
            icon_button("close", &t("Close"), Glyph::X, true, &th)
                .pin(None, Some(12.0), Some(12.0), None)
                .on_press(|s: &mut State, tx: &mut Tx| s.finish(Outcome::Cancelled, tx)),
        )
}

/// Numbers pick a screen, the arrows move the highlight, Enter or Space takes
/// it and Escape leaves.
pub(super) fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let count = s.screens.len();
    match &event.key {
        Key::Escape => s.finish(Outcome::Cancelled, tx),
        Key::Enter => s.finish(Outcome::Chosen(s.highlight), tx),
        Key::Left => s.highlight = s.highlight.saturating_sub(1),
        Key::Right => s.highlight = (s.highlight + 1).min(count.saturating_sub(1)),
        Key::Text(text) if text == " " => s.finish(Outcome::Chosen(s.highlight), tx),
        Key::Text(text) => match text.parse::<usize>() {
            Ok(number @ 1..=9) if number <= count => s.finish(Outcome::Chosen(number - 1), tx),
            _ => return false,
        },
        _ => return false,
    }
    true
}

/// Show the picker and return the process's exit code.
pub(crate) fn run(request: Request) -> i32 {
    let state = State::new(request.screens, Appearance::load());
    let outcome = Rc::clone(&state.outcome);
    let width = panel_width(state.screens.len());
    let (_, screen_height) = request.on;

    let mut spec = OverlaySpec::new("apexshot-monitor-picker", (width, HEIGHT), view)
        .interactive(true)
        .fit_content_height()
        .options(OverlayOptions {
            placement: Some(OverlayPlacement::Edge {
                edge: ScreenEdge::Top,
                margin: ((screen_height - HEIGHT) / 2.0).max(0.0),
                align: rune::Align::Center,
                inset: 0.0,
            }),
            keys: KeyPolicy::Exclusive,
            ..OverlayOptions::default()
        });
    spec.on_key = Some(on_key);
    spec.on_availability = Some(|s: &mut State, availability, tx: &mut Tx| {
        if availability == Availability::Unavailable {
            s.finish(Outcome::Unavailable, tx);
        }
    });

    // The choice is printed once the loop is over, so it has to return.
    rune::orderly_exit();
    rune::run_windows_with(RunOptions { accessory: true }, move |_| {
        let host = AppSpec::new("ApexShot Display Picker", (1.0, 1.0), || (), |_, _| el());
        let mut app = App::new(host).windowless();
        let picker = app.overlay(spec, state);
        picker.show();
        picker.request_keys();
        vec![WindowSpec::from_app("main", app)]
    });

    match outcome.get() {
        Some(Outcome::Chosen(index)) => {
            println!("{CHOSEN_LINE}{index}");
            EXIT_CHOSEN
        }
        Some(Outcome::Cancelled) => EXIT_CANCELLED,
        Some(Outcome::Unavailable) | None => EXIT_UNAVAILABLE,
    }
}
