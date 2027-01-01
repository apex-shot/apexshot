//! The windows the cards live in: as wide as a card and as tall as what it
//! says, with no title bar of their own.

use rune::{App, AppSpec, Cx, El, Key, KeyEvent, Titlebar, Tx, Waker};

use crate::capture::editor::rune_image_editor::theme::{theme, Theme};
use crate::config::load_config;

const BACKEND_ENV: &str = "APEXSHOT_CARDS_BACKEND";

/// Rune draws the small windows unless this process was asked for GTK ones.
pub(crate) fn selected() -> bool {
    !std::env::var(BACKEND_ENV).is_ok_and(|backend| backend.eq_ignore_ascii_case("gtk"))
}

/// Light or dark, as the settings say or else the desktop.
#[derive(Clone, Copy)]
pub(crate) struct Appearance {
    forced_dark: Option<bool>,
}

impl Appearance {
    pub(crate) fn load() -> Self {
        Self {
            forced_dark: load_config().sanitized().forced_dark_theme(),
        }
    }

    /// A fixed look, so tests do not read the user's settings.
    #[cfg(test)]
    pub(super) fn fixed(dark: bool) -> Self {
        Self {
            forced_dark: Some(dark),
        }
    }

    /// The theme to draw this frame with.
    pub(crate) fn theme<S>(self, cx: &mut Cx<S>) -> Theme {
        let th = theme(self.forced_dark.unwrap_or_else(|| cx.system_dark()));
        cx.foreground(th.text);
        cx.press_on_return();
        th
    }
}

/// What a card window runs.
pub(crate) struct Card<S> {
    pub title: String,
    pub width: f32,
    pub view: fn(&S, &mut Cx<S>) -> El,
    pub poll: Option<fn(&mut S, f64, &mut Tx) -> bool>,
    pub setup: Option<fn(&mut S, Waker)>,
}

pub(super) fn escape_closes<S>(_: &mut S, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        tx.close_window();
        return true;
    }
    false
}

pub(crate) fn spec<S: 'static>(card: Card<S>) -> AppSpec<S> {
    AppSpec {
        min_size: Some((card.width, 160.0)),
        poll: card.poll,
        setup: card.setup,
        on_key: Some(escape_closes::<S>),
        ..AppSpec::without_init(card.title, (card.width, 420.0), card.view)
    }
}

/// Open the window and return when it closes.
pub(crate) fn run<S: 'static>(card: Card<S>, state: S) {
    // Rune would otherwise end the process as the window closes, and callers
    // read what the card did afterwards.
    rune::orderly_exit();
    App::new(spec(card))
        .with_state(state)
        .fit_content_height()
        .centered()
        .app_id(crate::app_identity::app_id())
        .titlebar(Titlebar::new(44.0).own_frame(true).controls(false))
        .run();
}
