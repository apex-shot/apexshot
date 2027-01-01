//! How a camera move is timed: hold, an easing curve with draggable handles, or
//! a spring.

use crate::i18n;
use rune::{col, el, row, text_input, Cursor, El, LineCap, Phase, Shape, TextEdit, TextStyle, Tx};

use super::preview::Sample;
use super::{icons, widgets, Icon, Inspector, State, Theme};
use crate::recording::editor::model::{
    MotionEffectTransformTiming as Timing, MotionSegment, MotionTimingKind,
    DEFAULT_MOTION_TRANSITION_SECONDS, MAX_MOTION_DURATION_SECONDS,
};

const WIDTH: f32 = 232.0;
const HEIGHT: f32 = 188.0;
const PAD: f32 = 16.0;
/// Room above the target for a spring to overshoot.
const HEADROOM: f32 = 1.35;

const EASES: [(&str, [f64; 4]); 5] = [
    ("Linear", [0.0, 0.0, 1.0, 1.0]),
    ("Ease In", [0.42, 0.0, 1.0, 1.0]),
    ("Ease Out", [0.0, 0.0, 0.58, 1.0]),
    ("Ease In & Out", [0.42, 0.0, 0.58, 1.0]),
    ("Glide", [0.25, 1.0, 0.5, 1.0]),
];
const SPRINGS: [(&str, f64); 3] = [("Gentle", 0.05), ("Snappy", 0.18), ("Bouncy", 0.35)];

#[derive(Default)]
pub(super) struct Controls {
    open: bool,
    bezier: TextEdit,
    /// The timing the Bezier field was last filled from.
    synced: Option<Timing>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Hold,
    Ease,
    Spring,
}

fn mode(timing: Timing) -> Mode {
    if timing.transition_duration <= 0.0 {
        Mode::Hold
    } else if timing.kind == MotionTimingKind::Spring {
        Mode::Spring
    } else {
        Mode::Ease
    }
}

fn points(timing: Timing) -> [f64; 4] {
    [
        timing.easing_x1,
        timing.easing_y1,
        timing.easing_x2,
        timing.easing_y2,
    ]
}

fn with_points(mut timing: Timing, [x1, y1, x2, y2]: [f64; 4]) -> Timing {
    (
        timing.easing_x1,
        timing.easing_y1,
        timing.easing_x2,
        timing.easing_y2,
    ) = (x1, y1, x2, y2);
    timing
}

fn format_points(points: [f64; 4]) -> String {
    points
        .map(|v| format!("{v:.2}").trim_start_matches('0').to_owned())
        .join(", ")
}

impl Inspector {
    /// Keeps the Bezier field showing the selected clip's curve.
    pub(in crate::capture::editor::rune_image_editor) fn sync_easing(&mut self) {
        let timing = self.model.selected_segment().map(|clip| clip.timing);
        if timing != self.easing.synced {
            self.easing.synced = timing;
            self.easing.bezier = TextEdit::default();
            if let Some(timing) = timing {
                self.easing.bezier.text = format_points(points(timing));
            }
        }
    }

    fn set_timing(&mut self, timing: Timing) {
        self.model.set_transform_timing(timing);
        self.sync_easing();
    }

    fn submit_bezier(&mut self) {
        let Some(timing) = self.model.selected_segment().map(|clip| clip.timing) else {
            return;
        };
        let values: Vec<f64> = self
            .easing
            .bezier
            .text
            .split([',', ' '])
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect();
        // A field that does not read as four numbers goes back to the curve.
        self.easing.synced = None;
        if let Ok(values) = <[f64; 4]>::try_from(values) {
            self.set_timing(with_points(timing, values));
        } else {
            self.sync_easing();
        }
    }
}

fn tabs(timing: Timing, t: &Theme) -> El {
    let current = mode(timing);
    let mut tabs = widgets::segment_tray("timing-modes", t);
    for (value, key, name) in [
        (Mode::Hold, "timing-hold", "Hold"),
        (Mode::Ease, "timing-ease", "Ease"),
        (Mode::Spring, "timing-spring", "Spring"),
    ] {
        let active = value == current;
        let mut next = timing;
        match value {
            Mode::Hold => next.transition_duration = 0.0,
            Mode::Ease => next.kind = MotionTimingKind::Ease,
            Mode::Spring => next.kind = MotionTimingKind::Spring,
        }
        if value != Mode::Hold && next.transition_duration <= 0.0 {
            next.transition_duration = DEFAULT_MOTION_TRANSITION_SECONDS;
        }
        tabs = tabs.child(
            widgets::segment_button(key, &i18n::t(name), active, t)
                .grow(1.0)
                .w_full()
                .on_press(move |s: &mut State, _: &mut Tx| s.motion.set_timing(next)),
        );
    }
    tabs
}

fn place(x: f64, value: f64, top: f32) -> (f32, f32) {
    (
        PAD + x as f32 * (WIDTH - 2.0 * PAD),
        HEIGHT - PAD - value as f32 / top * (HEIGHT - 2.0 * PAD),
    )
}

/// The curve of the move; an easing curve's two handles can be dragged.
fn graph(timing: Timing, t: &Theme) -> El {
    let current = mode(timing);
    let top = if current == Mode::Spring {
        HEADROOM
    } else {
        1.0
    };
    let (start, end) = (place(0.0, 0.0, top), place(1.0, 1.0, top));
    let mut shape = Shape::new();
    for value in [0.0, 1.0] {
        let y = place(0.0, value, top).1;
        shape = shape.stroke_svg(
            &format!("M0 {y}H{WIDTH}"),
            1.0,
            LineCap::Round,
            t.text.alpha(0.08),
        );
    }
    let [x1, y1, x2, y2] = points(timing);
    let (first, second) = (place(x1, y1, top), place(x2, y2, top));
    let path = match current {
        Mode::Hold => format!("M{} {}H{}V{}", start.0, start.1, end.0, end.1),
        Mode::Ease => format!(
            "M{} {}C{} {} {} {} {} {}",
            start.0, start.1, first.0, first.1, second.0, second.1, end.0, end.1
        ),
        Mode::Spring => {
            let mut path = format!("M{} {}", start.0, start.1);
            for step in 1..=96 {
                let p = f64::from(step) / 96.0;
                let (x, y) = place(p, timing.apply(p), top);
                path += &format!("L{x:.2} {y:.2}");
            }
            path
        }
    };
    shape = shape.stroke_svg(&path, 2.0, LineCap::Round, t.accent);
    if current == Mode::Ease {
        shape = shape
            .stroke_svg(
                &format!("M{} {}L{} {}", start.0, start.1, first.0, first.1),
                1.5,
                LineCap::Round,
                t.accent.alpha(0.75),
            )
            .stroke_svg(
                &format!("M{} {}L{} {}", end.0, end.1, second.0, second.1),
                1.5,
                LineCap::Round,
                t.accent.alpha(0.75),
            );
    }
    let dot = |(x, y): (f32, f32), size: f32| {
        el().absolute(x - size * 0.5, y - size * 0.5)
            .size(size, size)
            .radius(size * 0.5)
            .fill(t.accent)
            .inert()
    };
    let mut graph = el()
        .key("timing-graph")
        .size(WIDTH, HEIGHT)
        .radius(10.0)
        .fill(t.hover)
        .child(
            rune::canvas(shape.view_box(WIDTH, HEIGHT))
                .absolute(0.0, 0.0)
                .size(WIDTH, HEIGHT)
                .inert(),
        )
        .child(dot(start, 8.0))
        .child(dot(end, 8.0));
    if current != Mode::Ease {
        return graph;
    }
    graph = graph
        .child(dot(first, 11.0).key("timing-handle-1"))
        .child(dot(second, 11.0).key("timing-handle-2"));
    graph
        .cursor(Cursor::Pointer)
        .on_drag(move |s: &mut State, d, _: &mut Tx| {
            let Some(timing) = s.motion.model.selected_segment().map(|clip| clip.timing) else {
                return;
            };
            let x = f64::from((d.x - PAD) / (WIDTH - 2.0 * PAD)).clamp(0.0, 1.0);
            let y = f64::from((HEIGHT - PAD - d.y) / (HEIGHT - 2.0 * PAD)).clamp(0.0, 1.0);
            let mut values = points(timing);
            if d.phase == Phase::Down {
                // Take whichever handle is nearer the press.
                let away = |i: usize| (values[i] - x).hypot(values[i + 1] - y);
                d.data = if away(0) <= away(2) { 1.0 } else { 2.0 };
            }
            let at = if d.data == 1.0 { 0 } else { 2 };
            (values[at], values[at + 1]) = (x, y);
            s.motion.set_timing(with_points(timing, values));
        })
}

fn timing_field(name: &str, value: El, t: &Theme) -> El {
    widgets::property_row(name, value, t)
}

fn well(t: &Theme) -> El {
    row()
        .w_full()
        .h(widgets::FIELD_HEIGHT)
        .px(9.0)
        .radius(widgets::FIELD_RADIUS)
        .items_center()
        .fill(widgets::field_fill(t))
}

/// The named curves or springs, opening under their row.
fn presets(m: &Inspector, timing: Timing, t: &Theme) -> El {
    let spring = mode(timing) == Mode::Spring;
    let choices: Vec<(&str, Timing)> = if spring {
        SPRINGS
            .iter()
            .map(|&(name, bounce)| {
                let mut next = timing;
                next.spring_bounce = bounce;
                (name, next)
            })
            .collect()
    } else {
        EASES
            .iter()
            .map(|&(name, values)| (name, with_points(timing, values)))
            .collect()
    };
    let close = |a: Timing, b: Timing| {
        (a.spring_bounce - b.spring_bounce).abs() < 1e-3
            && points(a)
                .iter()
                .zip(points(b))
                .all(|(a, b)| (a - b).abs() < 1e-3)
    };
    let name = choices
        .iter()
        .find(|(_, next)| close(*next, timing))
        .map_or("Custom", |(name, _)| name);
    let name = i18n::t(name);
    let button = well(t)
        .key("timing-preset")
        .role("button")
        .label(i18n::t("Curve preset"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .justify_between()
        .child(widgets::label(&name, 12.0, 500.0, t.text))
        .child(icons::icon(Icon::ChevronDown, 13.0, t.text_secondary))
        .on_press(|s: &mut State, _: &mut Tx| s.motion.easing.open = !s.motion.easing.open);
    let mut block = col().w_full().gap(4.0).child(timing_field(
        &if spring {
            i18n::t("Spring")
        } else {
            i18n::t("Ease")
        },
        button,
        t,
    ));
    if m.easing.open {
        let mut list = col()
            .w_full()
            .px(4.0)
            .py(4.0)
            .radius(9.0)
            .fill(t.card)
            .border(1.0, t.border);
        for (index, (name, next)) in choices.into_iter().enumerate() {
            let active = close(next, timing);
            let name = i18n::t(name);
            list = list.child(
                row()
                    .key(format!("timing-preset-{index}"))
                    .role("button")
                    .label(name.clone())
                    .checked(active)
                    .focusable(true)
                    .w_full()
                    .h(30.0)
                    .px(8.0)
                    .radius(6.0)
                    .items_center()
                    .justify_between()
                    .hover(t.hover)
                    .cursor(Cursor::Pointer)
                    .child(widgets::label(&name, 13.0, 500.0, t.text))
                    .children(active.then(|| icons::icon(Icon::Check, 13.0, t.accent)))
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        s.motion.easing.open = false;
                        s.motion.set_timing(next);
                    }),
            );
        }
        block = block.child(list);
    }
    block
}

/// A dot that travels as the camera would, while the pointer is over it.
fn preview(m: &Inspector, timing: Timing, t: &Theme) -> El {
    let progress = m.timing_progress(timing.transition_duration);
    let travel = progress.map_or(0.0, |p| timing.apply(p) as f32);
    let room = (WIDTH - 72.0 - 18.0 - 10.0) / HEADROOM;
    let light = t.bg == rune::Color::WHITE;
    let lane = el().w_full().h(widgets::FIELD_HEIGHT).child(
        el().key(if progress.is_some() {
            "timing-playing"
        } else {
            "timing-still"
        })
        .absolute(travel * room, 9.0)
        .size(10.0, 10.0)
        .radius(5.0)
        .fill(t.text_secondary)
        .inert(),
    );
    timing_field(
        &i18n::t("Preview"),
        well(t).key("timing-preview").child(lane).on_hover_change(
            move |s: &mut State, over, tx: &mut Tx| s.hover_effect(Sample::Timing, over, light, tx),
        ),
        t,
    )
}

pub(super) fn panel(m: &Inspector, clip: &MotionSegment, t: &Theme) -> El {
    let timing = clip.timing;
    let current = mode(timing);
    let seconds = timing.transition_duration;
    let mut panel = widgets::panel_section("timing-panel", t)
        .pb(12.0)
        .gap(8.0)
        .child(widgets::section_header(&i18n::t("Interpolation"), t).h(32.0))
        .child(tabs(timing, t))
        .child(graph(timing, t));
    if current == Mode::Hold {
        return panel.child(widgets::label(
            &i18n::t("The camera jumps to its target."),
            12.0,
            400.0,
            t.text_secondary,
        ));
    }
    panel = panel.child(presets(m, timing, t));
    panel = if current == Mode::Ease {
        let input = well(t).child(
            text_input(&m.easing.bezier, TextStyle::new(12.0, 400.0))
                .key("timing-bezier")
                .label(i18n::t("Bezier points"))
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .color(t.text)
                .on_edit(|s: &mut State| &mut s.motion.easing.bezier)
                .on_submit(|s: &mut State, _: &mut Tx| s.motion.submit_bezier()),
        );
        panel.child(timing_field(&i18n::t("Bezier"), input, t))
    } else {
        let bounce = timing.spring_bounce;
        panel.child(widgets::field_slider(
            "timing-bounce",
            &i18n::t("Bounce"),
            bounce as f32,
            0.0,
            0.5,
            format!("{:.0}%", bounce * 100.0),
            t,
            |s, v| {
                if let Some(mut next) = s.motion.model.selected_segment().map(|clip| clip.timing) {
                    next.spring_bounce = v.into();
                    s.motion.set_timing(next);
                }
            },
            true,
            false,
        ))
    };
    panel
        .child(preview(m, timing, t))
        .child(widgets::field_slider(
            "motion-move-duration",
            &i18n::t("Duration"),
            seconds as f32,
            0.05,
            MAX_MOTION_DURATION_SECONDS as f32,
            format!("{seconds:.2}s"),
            t,
            |s, v| {
                s.motion
                    .model
                    .set_selected_transition_ms((v * 1000.0) as u32)
            },
            true,
            false,
        ))
}
