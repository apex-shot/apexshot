//! The app's cards: a colour of their own fading down behind one white mark,
//! the words under it and one full-width action. A card is a small window of
//! its own, or a modal over an editor, Settings or History; a `compact` one has
//! a shorter stage, for the questions those windows ask. The white marks are
//! drawn by `scripts/render-card-icons.py`.

use std::f32::consts::PI;

use rune::{col, el, row, text, Color, Cursor, Direction, El, TextStyle};

use super::mark::{icon, Icon};
use super::{button, field_fill, glyph, styled, Glyph, RADIUS};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::t;

pub(crate) const WIDTH: f32 = 360.0;
/// The corners of a card drawn over a window.
const CORNERS: f32 = 14.0;
const STAGE: f32 = 176.0;
const COMPACT_STAGE: f32 = 108.0;

/// Which feature a card belongs to. Each has its own colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Feature {
    /// A question or a note of the app's own.
    App,
    Studio,
    Cloud,
    AiNames,
    Update,
    Success,
    Failure,
}

impl Feature {
    /// The colour at the top, the shade a dark card passes through on the way
    /// down, and the button under the pointer.
    fn colours(self) -> [u32; 3] {
        match self {
            // The app's own orange: its questions, paying for it and keeping
            // it current.
            Self::App | Self::Studio | Self::Update => [0xFF670D, 0x9C2C07, 0xFF7C2E],
            Self::Cloud => [0x2C74EE, 0x163E85, 0x4A89F1],
            Self::AiNames => [0xDB3F8C, 0x7C1F50, 0xE25A9D],
            Self::Success => [0x17A354, 0x0B5A30, 0x1FB862],
            Self::Failure => [0xDF3B36, 0x7E1C1C, 0xE65652],
        }
    }

    pub(crate) fn colour(self) -> Color {
        Color::srgb(self.colours()[0])
    }
}

/// A button: `id` is how its window knows it was pressed.
pub(crate) struct Action {
    pub id: &'static str,
    pub label: String,
    pub enabled: bool,
}

impl Action {
    pub(crate) fn new(id: &'static str, label: String) -> Self {
        Self {
            id,
            label,
            enabled: true,
        }
    }
}

pub(crate) struct Card {
    pub feature: Feature,
    pub icon: Icon,
    pub title: String,
    pub body: String,
    /// The code, the progress bar or the licence field, under the words.
    pub extra: Option<El>,
    pub notes: Vec<String>,
    pub main: Option<Action>,
    pub others: Vec<Action>,
    /// A long job can be put out of the way.
    pub minimizable: bool,
    /// Drawn over another window rather than being one: it does not drag the
    /// window, and one of its buttons takes the focus.
    pub over: bool,
    /// A shorter stage.
    pub compact: bool,
    /// The button that takes the focus over a window: the main one, unless
    /// pressing Enter straight away should not do that.
    pub focus: Option<&'static str>,
    /// The close button's id, where `close` and `modal-close` will not do.
    pub close: Option<&'static str>,
    /// Whether there is a close button: a running job has its own way out.
    pub closable: bool,
}

impl Card {
    pub(crate) fn new(feature: Feature, icon: Icon, title: String, body: String) -> Self {
        Self {
            feature,
            icon,
            title,
            body,
            extra: None,
            notes: Vec::new(),
            main: None,
            others: Vec::new(),
            minimizable: false,
            over: false,
            compact: false,
            focus: None,
            close: None,
            closable: true,
        }
    }
}

/// Text that wraps.
fn para(content: String, size: f32, weight: f32, line: f32, color: Color) -> El {
    let mut style = TextStyle::new(size, weight);
    style.line_height = line;
    text(content).font(style).color(color).wrap().w_full()
}

/// `card` as the whole of its window. `wire` gives each button its handler;
/// the close button's id is `close`.
pub(crate) fn view(th: &Theme, card: Card, wire: impl Fn(&'static str, El) -> El) -> El {
    let [top, deep, hover] = card.feature.colours();
    let colour = Color::srgb(top);
    // A light card passes through a tint of the colour, a dark one through a
    // deeper shade of it, which keeps the fade from turning muddy.
    let middle = if th.bg == Color::srgb(0xFFFFFF) {
        colour.alpha(0.5)
    } else {
        Color::srgb(deep)
    };
    let (height, size) = if card.compact {
        (COMPACT_STAGE, 52.0)
    } else {
        (STAGE, 88.0)
    };
    let mut stage = el()
        .key("stage")
        .w_full()
        .h(height)
        .linear_gradient(PI, [(0.0, colour), (0.55, middle), (1.0, th.panel)])
        .center()
        .child(icon(card.icon, size));
    if !card.over {
        stage = stage.window_drag();
    }

    // Keyed throughout, so a row that appears does not take over another's
    // state, such as the licence field's focus.
    let mut words = col()
        .key("words")
        .w_full()
        .px(22.0)
        .pt(4.0)
        .pb(if card.others.is_empty() { 22.0 } else { 14.0 })
        .gap(6.0)
        .child(para(card.title, 17.0, 600.0, 23.0, th.text).key("title"));
    if !card.body.is_empty() {
        words = words.child(para(card.body, 12.5, 400.0, 19.0, th.text_secondary).key("body"));
    }
    if let Some(extra) = card.extra {
        words = words.child(col().key("extra").w_full().child(extra));
    }
    for (index, note) in card.notes.into_iter().enumerate() {
        words =
            words.child(para(note, 12.0, 400.0, 17.0, th.text_muted).key(format!("note-{index}")));
    }
    let focus = card
        .focus
        .or_else(|| card.main.as_ref().map(|action| action.id));
    let over = card.over;
    let focused = move |id: &'static str, button: El| {
        if over && focus == Some(id) {
            button.autofocus()
        } else {
            button
        }
    };
    if let Some(action) = card.main {
        let main = button(action.id, &action.label, true, action.enabled, th)
            .w_full()
            .h(38.0)
            .radius(10.0)
            .fill(colour)
            .hover_fill(Color::srgb(hover));
        let main = focused(action.id, main);
        words = words
            .child(el().key("gap").h(8.0))
            .child(if action.enabled {
                wire(action.id, main)
            } else {
                main
            });
    }
    if !card.others.is_empty() {
        // Three or more do not fit side by side.
        let mut others = if card.others.len() > 2 {
            col().key("others").w_full().gap(2.0).items_center()
        } else {
            row().key("others").w_full().gap(4.0).justify_center()
        };
        for action in card.others {
            let other = button(action.id, &action.label, false, action.enabled, th)
                .fill(Color::TRANSPARENT)
                .hover_fill(th.hover);
            let other = focused(action.id, other);
            others = others.child(if action.enabled {
                wire(action.id, other)
            } else {
                other
            });
        }
        words = words.child(others);
    }

    // Round buttons over the stage, counted from its right edge.
    let corner = |id: &'static str, label: String, mark: Glyph, right: f32| {
        let button = el()
            .key(id)
            .role("button")
            .label(label)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .size(28.0, 28.0)
            .radius(14.0)
            .fill(Color::BLACK.alpha(0.26))
            .center()
            .pin(None, Some(12.0), Some(right), None)
            .child(glyph(mark, 14.0, Color::WHITE));
        wire(id, button)
    };

    // An editor has other things to close.
    let close = card
        .close
        .unwrap_or(if card.over { "modal-close" } else { "close" });
    let mut view = col()
        .key("card")
        .w_full()
        .fill(th.panel)
        .child(stage)
        .child(words);
    if card.closable {
        view = view.child(corner(close, t("Close"), Glyph::X, 12.0));
    }
    if card.minimizable {
        view = view.child(corner("minimize", t("Minimize"), Glyph::Minus, 46.0));
    }
    view
}

/// `card` over a window, with the edge and corners a card window has. The
/// host makes it modal; its close button's id is `modal-close`.
pub(crate) fn over(
    th: &Theme,
    key: &'static str,
    mut card: Card,
    wire: impl Fn(&'static str, El) -> El,
) -> El {
    card.over = true;
    el().key(key)
        .role("dialog")
        .label(card.title.clone())
        .w(WIDTH)
        .radius(CORNERS)
        .clip_rounded(CORNERS)
        .border(1.0, th.border_strong)
        .child(view(th, card, wire))
}

/// Names and their values in a quiet box; a name alone takes the whole line.
pub(crate) fn facts(th: &Theme, rows: &[(String, String)]) -> El {
    let mut block = col()
        .key("facts")
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .radius(RADIUS)
        .fill(field_fill(th));
    for (index, (name, value)) in rows.iter().enumerate() {
        let mut line = row()
            .key(format!("fact-{index}"))
            .w_full()
            .gap(12.0)
            .justify_between();
        if value.is_empty() {
            line = line.child(styled(name.clone(), 12.0, 500.0, th.text));
        } else {
            line = line
                .child(styled(name.clone(), 12.0, 400.0, th.text_muted))
                .child(
                    styled(value.clone(), 12.0, 600.0, th.text)
                        .min_w(0.0)
                        .truncate(),
                );
        }
        block = block.child(line);
    }
    block
}

/// A bar for work with no end in sight: a piece of it going to and fro.
pub(crate) fn pulse(th: &Theme, feature: Feature, seconds: f64, left: String) -> El {
    const PIECE: f32 = 0.3;
    // The track spans the card less its padding.
    const TRACK: f32 = WIDTH - 44.0;
    let turn = ((seconds / 1.2) % 2.0) as f32;
    let at = if turn <= 1.0 { turn } else { 2.0 - turn };
    col()
        .key("progress")
        .w_full()
        .pt(8.0)
        .gap(6.0)
        .child(
            el().w_full()
                .h(4.0)
                .radius(2.0)
                .fill(th.control_track)
                .child(
                    el().absolute(at * TRACK * (1.0 - PIECE), 0.0)
                        .w(TRACK * PIECE)
                        .h_full()
                        .radius(2.0)
                        .fill(feature.colour()),
                ),
        )
        .child(styled(left, 12.0, 400.0, th.text_muted))
}

/// A sign-in code, one cell a character, as Settings draws it.
pub(crate) fn code_cells(th: &Theme, code: &str) -> El {
    let mut cells = row()
        .key("signin-code")
        .w_full()
        .gap(4.0)
        .pt(8.0)
        .items_center()
        .dir(Direction::Ltr);
    for character in code.chars() {
        cells = cells.child(match character {
            '-' => el()
                .w(10.0)
                .center()
                .child(styled("–", 16.0, 600.0, th.text_muted)),
            other => el()
                .size(32.0, 42.0)
                .radius(RADIUS)
                .fill(field_fill(th))
                .center()
                .child(styled(other.to_string().trim(), 19.0, 600.0, th.text)),
        });
    }
    cells
}

/// A bar `done` of the way along, with what is under each end.
pub(crate) fn progress(th: &Theme, feature: Feature, done: f32, left: String, right: String) -> El {
    col()
        .key("progress")
        .w_full()
        .pt(8.0)
        .gap(6.0)
        .child(
            el().w_full()
                .h(4.0)
                .radius(2.0)
                .fill(th.control_track)
                .child(
                    el().absolute(0.0, 0.0)
                        .w_frac(done.clamp(0.0, 1.0))
                        .h_full()
                        .radius(2.0)
                        .fill(feature.colour()),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(styled(left, 12.0, 400.0, th.text_muted))
                .child(styled(right, 12.0, 600.0, th.text_secondary)),
        )
}
