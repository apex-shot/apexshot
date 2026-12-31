//! The window: the step's page in a centred column that also drags the window,
//! with Back and the window controls floating over it and the progress rail at
//! its foot.

use rune::{col, el, row, text, Anim, Color, Curve, Cx, Direction, Easing, El, Transition, Tx};

use super::pages::{self, fade, Page};
use super::theme::{theme, Theme, Tones};
use super::widgets::font;
use super::{art, State, PANE_WIDTH};
use crate::capture::editor::window::icon_names::custom;
use crate::i18n::t;
use crate::onboarding::{step_caption, OnboardingStep};

/// Delay between the blocks of a page, and how long each takes to appear.
const STAGGER_MS: f64 = 70.0;
const APPEAR_MS: f64 = 420.0;
/// How long the page being replaced takes to fade out.
const CROSSFADE_SECONDS: f32 = 0.32;

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let theme = theme(s.forced_dark.unwrap_or_else(|| cx.system_dark()));
    cx.foreground(theme.text);
    cx.press_on_return();
    let elapsed = if cx.system_reduced_motion() {
        f64::INFINITY
    } else {
        s.elapsed_ms()
    };
    let scale = cx.env().scale;

    let mut root = col()
        .key("onboarding")
        .w_full()
        .h_full()
        .items_center()
        .fill(theme.bg)
        .child(pane(s, &theme, elapsed, scale))
        .child(window_controls(&theme));
    if s.step.prev().is_some() {
        root = root.child(back_button(&theme, scale));
    }
    if s.rtl {
        root = root.dir(Direction::Rtl);
    }
    root
}

fn pane(s: &State, theme: &Theme, elapsed: f64, scale: f32) -> El {
    let mut footer = col().w_full().items_center().gap(10.0).pt(16.0).pb(24.0);
    if s.save_failed {
        footer = footer.child(
            text(crate::onboarding::save_failed_message())
                .key("save-error")
                .font(font(13.0, 400.0, 20.0))
                .color(theme.error)
                .align(rune::Align::Center)
                .wrap()
                .max_w(320.0),
        );
    }
    let rail = progress(s.step, theme, scale);
    footer = footer.child(if s.step == OnboardingStep::Welcome {
        rail.opacity(fade(elapsed, 1550.0, 400.0))
    } else {
        rail
    });

    col()
        .key("pane")
        .w(PANE_WIDTH)
        .h_full()
        .window_drag_only()
        .child(page(s, theme, elapsed, scale))
        .child(footer)
}

/// The step's page. Each navigation keys a new one, so the old page fades out
/// while the new one's blocks arrive in turn.
fn page(s: &State, theme: &Theme, elapsed: f64, scale: f32) -> El {
    let Page {
        mut body,
        primary,
        secondary,
        notes,
    } = pages::page(s, theme, elapsed, scale);
    let width = s.content_width();
    let welcome = s.step == OnboardingStep::Welcome;
    let mut mark = col().key("mark").items_center().mb(20.0).child(art::mark(
        s.step,
        theme.dark,
        theme.text_ink,
        scale,
    ));
    let mut actions = actions(primary, secondary, notes, theme).w(width).mt(28.0);
    // Welcome times its own blocks.
    if welcome {
        mark = mark.opacity(fade(elapsed, 80.0, 480.0));
    } else {
        let appear = |index: usize| fade(elapsed, index as f64 * STAGGER_MS, APPEAR_MS);
        mark = mark.opacity(appear(0));
        let blocks = body.len();
        body = body
            .into_iter()
            .enumerate()
            .map(|(index, block)| block.opacity(appear(index + 1)))
            .collect();
        actions = actions.opacity(appear(blocks + 1));
    }

    col()
        .key(format!("page-{}", s.page))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .transition(Transition::asymmetric(
            Transition::none(),
            Transition::opacity(),
        ))
        .transition_motion(
            Anim::INSTANT,
            Curve::tween(CROSSFADE_SECONDS, Easing::EASE_OUT),
        )
        .child(
            // Only the crossfade moves; within a page, changes land at once.
            col()
                .w_full()
                .h_full()
                .instant_changes()
                .items_center()
                .justify_center()
                .pt(48.0)
                .pb(24.0)
                .child(mark)
                .child(col().w(width).children(body))
                .child(actions),
        )
}

/// Primary actions filling the column, then the secondary ones side by side on
/// one centred row, then any notes.
fn actions(primary: Vec<El>, secondary: Vec<El>, notes: Vec<El>, theme: &Theme) -> El {
    let mut column = col().gap(10.0).children(primary);
    if !secondary.is_empty() {
        let mut line = row().justify_center().items_center().gap(6.0);
        for (index, button) in secondary.into_iter().enumerate() {
            if index > 0 {
                line = line.child(text("·").font(font(13.0, 400.0, 16.0)).color(theme.note));
            }
            line = line.child(button);
        }
        column = column.child(line);
    }
    for note in notes {
        column = column.child(row().justify_center().child(note));
    }
    column
}

fn progress(step: OnboardingStep, theme: &Theme, scale: f32) -> El {
    let current = step.position();
    let steps = OnboardingStep::all();
    let mut rail = row()
        .key("progress")
        .role("group")
        .label(step_caption(step))
        .description(t(step.label()))
        .items_center();
    for (index, item) in steps.iter().enumerate() {
        let done = index < current;
        let active = index == current;
        let (ink, ring) = if active {
            (theme.text_ink, theme.ring_active)
        } else if done {
            (theme.node_done, theme.ring_done)
        } else {
            (theme.node_pending, theme.ring_pending)
        };
        let name = t(item.label());
        let mut node = el()
            .key(format!("progress-{}", index + 1))
            .size(22.0, 22.0)
            .radius(11.0)
            .border(1.0, ring)
            .center()
            .label(name.clone())
            .help(name);
        if active {
            node = node.fill(theme.ring_active_fill);
        }
        node = node.child(if done {
            art::icon(custom::CHECK_SYMBOLIC, 12.0, ink, scale)
        } else {
            let weight = if active { 600.0 } else { 500.0 };
            text((index + 1).to_string())
                .font(font(11.0, weight, 14.0))
                .color(Color::srgb(ink))
        });
        rail = rail.child(node);
        if index + 1 < steps.len() {
            let fill = if done {
                theme.connector_done
            } else {
                theme.connector
            };
            rail = rail.child(el().size(18.0, 1.0).fill(fill));
        }
    }
    rail
}

/// A square button whose glyph changes ink with its hover.
fn icon_control(
    key: &'static str,
    label: String,
    size: f32,
    tones: Tones,
    rest: El,
    hover: El,
    inset: f32,
) -> El {
    el().key(key)
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(false)
        .size(size, size)
        .radius(size / 2.0)
        .hover_group()
        .hover_fill(tones.hover)
        .press_fill(tones.press)
        .child(
            rest.pin(Some(inset), Some(inset), None, None)
                .group_opacity(1.0, 0.0),
        )
        .child(
            hover
                .pin(Some(inset), Some(inset), None, None)
                .group_opacity(0.0, 1.0),
        )
}

/// Minimize and Close in the window's trailing corner.
fn window_controls(theme: &Theme) -> El {
    let minimize = icon_control(
        "window-minimize",
        t("Minimize"),
        28.0,
        theme.control,
        art::minimize_glyph(theme.control.ink),
        art::minimize_glyph(theme.control.hover_ink),
        6.0,
    )
    .on_press(|_: &mut State, tx: &mut Tx| tx.minimize());
    let close = icon_control(
        "window-close",
        t("Close"),
        28.0,
        theme.close,
        art::close_glyph(theme.close.ink),
        art::close_glyph(theme.close.hover_ink),
        6.0,
    )
    .on_press(|_: &mut State, tx: &mut Tx| tx.close_window());
    row()
        .key("window-controls")
        .pin(None, Some(6.0), Some(8.0), None)
        .gap(6.0)
        .child(minimize)
        .child(close)
}

fn back_button(theme: &Theme, scale: f32) -> El {
    let chevron = |ink| art::icon(custom::CHEVRON_LEFT_SYMBOLIC, 14.0, ink, scale);
    let ink = if theme.dark { 0xb9b4ad } else { 0x45413b };
    let glyph = el()
        .size(14.0, 14.0)
        .child(
            chevron(ink)
                .pin(Some(0.0), Some(0.0), None, None)
                .group_opacity(1.0, 0.0),
        )
        .child(
            chevron(theme.text_ink)
                .pin(Some(0.0), Some(0.0), None, None)
                .group_opacity(0.0, 1.0),
        );
    row()
        .key("back")
        .role("button")
        .label(t("Back"))
        .focusable(true)
        .h(34.0)
        .px(10.0)
        .gap(4.0)
        .radius(6.0)
        .items_center()
        .hover_group()
        .hover_fill(theme.quiet.hover)
        .press_fill(theme.quiet.press)
        .child(glyph)
        .child(
            text(t("Back"))
                .font(font(13.0, 500.0, 16.0))
                .color(theme.quiet.ink)
                .group_color(theme.quiet.hover_ink),
        )
        .on_press(|s: &mut State, tx: &mut Tx| {
            if let Some(previous) = s.step.prev() {
                s.go(previous, tx);
            }
        })
        .pin(Some(12.0), Some(8.0), None, None)
}
