//! Right-click menus for the editors' timelines, matching the other editor's
//! clip menus: a small card of icon rows, opened above the pointer.

use std::rc::Rc;

use rune::{col, el, row, Align, Color, Cursor, El, Side, Tx};

use super::icons::{self, Icon};
use super::theme::Theme;
use super::widgets;

/// The point the card hangs from.
const ANCHOR: &str = "context-anchor";

pub(crate) struct Item<S> {
    key: &'static str,
    icon: Icon,
    label: String,
    enabled: bool,
    danger: bool,
    run: Rc<dyn Fn(&mut S, &mut Tx)>,
}

impl<S> Item<S> {
    pub(crate) fn new(
        key: &'static str,
        icon: Icon,
        label: String,
        run: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        Self {
            key,
            icon,
            label,
            enabled: true,
            danger: false,
            run: Rc::new(run),
        }
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// A destructive row: red, under a separator.
    pub(crate) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// The menu at window point `at`. `close` runs ahead of a row's action, and
/// alone when a press lands outside the card.
pub(crate) fn view<S: 'static>(
    at: (f32, f32),
    items: Vec<Item<S>>,
    t: &Theme,
    close: fn(&mut S),
) -> Vec<El> {
    let light = t.is_light();
    let ink = if light {
        Color::srgb(0x1D2129).alpha(0.90)
    } else {
        Color::WHITE.alpha(0.90)
    };
    let edge = if light {
        Color::srgb(0x111827).alpha(0.14)
    } else {
        Color::WHITE.alpha(0.10)
    };
    let mut card = col()
        .key("context-menu")
        .role("menu")
        .min_w(160.0)
        .padding(4.0)
        .gap(2.0)
        .radius(10.0)
        .fill(Color::srgb(if light { 0xF2F3F4 } else { 0x252526 }))
        .border(1.0, edge)
        .shadow(
            8.0,
            24.0,
            Color::BLACK.alpha(if light { 0.16 } else { 0.40 }),
        )
        .anchored_fit(ANCHOR, Side::Top, Align::Center, 4.0);
    for (position, item) in items.into_iter().enumerate() {
        if item.danger && position > 0 {
            card = card.child(
                col()
                    .w_full()
                    .px(6.0)
                    .py(3.0)
                    .child(el().w_full().h(1.0).fill(edge)),
            );
        }
        let color = if item.danger {
            Color::srgb(if light { 0xDC2626 } else { 0xF87171 })
        } else {
            ink
        };
        let mut line = row()
            .key(item.key)
            .role("menuitem")
            .label(item.label.clone())
            .w_full()
            .h(32.0)
            .px(8.0)
            .gap(10.0)
            .radius(6.0)
            .items_center()
            .child(icons::icon(item.icon, 15.0, color))
            .child(widgets::label(&item.label, 14.0, 500.0, color));
        if item.enabled {
            let run = item.run;
            line = line
                .focusable(true)
                .cursor(Cursor::Pointer)
                .hover(if item.danger {
                    color.alpha(0.14)
                } else if light {
                    Color::srgb(0x111827).alpha(0.05)
                } else {
                    Color::WHITE.alpha(0.07)
                })
                .press(if light {
                    Color::srgb(0x111827).alpha(0.08)
                } else {
                    Color::WHITE.alpha(0.10)
                })
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    close(s);
                    run(s, tx);
                });
        } else {
            line = line.disabled(true).opacity(0.39);
        }
        card = card.child(line);
    }
    vec![
        el().key("context-dismiss")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .on_press(move |s: &mut S, _: &mut Tx| close(s))
            .on_secondary_press(move |s: &mut S, _, _: &mut Tx| close(s)),
        el().key(ANCHOR).absolute(at.0, at.1).size(1.0, 1.0).inert(),
        card,
    ]
}
