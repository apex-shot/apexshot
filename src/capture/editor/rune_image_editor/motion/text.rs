//! The Text tool owns the left editor and selects the corresponding right gallery.

use super::{action, icons, widgets, Icon, Inspector, State, Theme};
use crate::i18n;
use crate::recording::editor::model::{
    MotionTextAlignment, MotionTextAnimation as Effect, MotionTextFormat, MotionTextScope,
    MotionTextSegment, TextDirection, TextScale, MAX_MOTION_TEXT_SIZE, MIN_MOTION_TEXT_SIZE,
    MIN_MOTION_TEXT_WIDTH,
};
use rune::{col, el, row, text_input, Cursor, El, TextEdit, TextStyle, Tx};

#[derive(Default)]
pub(super) struct Controls {
    animate: bool,
    phase: u8,
    pub(super) content: TextEdit,
}

/// A hover uses a copy of the line with the same scope and timing that a click
/// would assign. In particular Shimmer needs a continuous line or block.
pub(super) fn choose_effect(line: &mut MotionTextSegment, phase: u8, effect: Effect) {
    let scope = line.phase_scope(phase);
    match phase {
        1 => {
            let previous = line.format.emphasis_animation.emphasis_loop_period();
            if let Some(period) = effect.emphasis_loop_period() {
                if previous.is_none_or(|old| (old - line.format.emphasis_duration).abs() < 1e-6) {
                    line.format.emphasis_duration = period;
                }
            }
            line.format.emphasis_animation = effect;
        }
        2 => {
            line.format.mirror_enter_exit = false;
            line.format.exit_animation = effect;
        }
        _ => line.animation = effect,
    }
    if effect != Effect::None {
        line.set_phase_scope(
            phase,
            if effect.supports_scope_in_phase(phase, scope) {
                scope
            } else {
                effect.default_scope_for_phase(phase)
            },
        );
    }
}

fn shown_effect(line: &MotionTextSegment, phase: u8) -> Effect {
    if phase == 2 && line.format.mirror_enter_exit {
        line.animation.exit_counterpart()
    } else {
        line.phase_effect(phase)
    }
}

impl Inspector {
    pub(super) fn edit_placement(&mut self, edit: impl Fn(&mut MotionTextFormat)) {
        let indices: Vec<_> = self.model.text_group_indices().collect();
        for i in indices {
            edit(&mut self.model.text_segments[i].format);
        }
    }

    pub(super) fn select_text(&mut self, index: usize) {
        self.stop_playback();
        self.model.selected = None;
        self.model.selected_text = self.model.text_segments.get(index).map(|_| index);
        self.text.content = TextEdit::default();
        self.style.reset();
        if let Some(line) = self.model.selected_text_segment() {
            self.text.content.text.clone_from(&line.text);
            // The still shows the line settled whatever the time; the
            // playhead stands where the clip begins.
            self.model.playhead = line.start;
        }
    }

    fn movement(&mut self) -> &mut crate::recording::editor::model::TextMovement {
        let i = self
            .model
            .selected_text
            .expect("movement controls require a selected line");
        let format = &mut self.model.text_segments[i].format;
        let phase = if self.text.phase == 2 && format.mirror_enter_exit {
            0
        } else {
            self.text.phase
        };
        &mut format.movement[phase as usize]
    }

    fn set_effect(&mut self, effect: Effect) {
        let Some(index) = self.model.selected_text else {
            return;
        };
        choose_effect(
            &mut self.model.text_segments[index],
            self.text.phase,
            effect,
        );
    }

    fn set_duration(&mut self, seconds: f64) {
        let Some(i) = self.model.selected_text else {
            return;
        };
        let line = &mut self.model.text_segments[i];
        match self.text.phase {
            1 => line.format.emphasis_duration = seconds,
            2 if !line.format.mirror_enter_exit => line.format.exit_duration = seconds,
            _ if line.animation == Effect::Typewriter => {
                self.model.set_selected_text_typewriter_time(seconds)
            }
            _ => self.model.set_selected_text_transition_duration(seconds),
        }
    }
}

/// Sample text cut into the pieces that move, fading in the order they do.
fn scope_picture(scope: MotionTextScope, active: bool, t: &Theme) -> El {
    let chip = |step: usize, body: El| {
        let strength = [1.0, 0.55, 0.3, 0.16][step.min(3)];
        let fill = if active {
            t.text.alpha(strength * 0.9)
        } else {
            t.text.alpha(strength * 0.2)
        };
        body.center().radius(5.0).fill(fill)
    };
    let word = |value: &str, step: usize, size: f32| {
        let ink = if active && step == 0 { t.panel } else { t.text };
        widgets::label(value, size, 700.0, ink)
    };
    match scope {
        MotionTextScope::Character => row().gap(2.0).children(
            ["T", "y", "p", "e"]
                .into_iter()
                .enumerate()
                .map(|(i, c)| chip(i, el().size(18.0, 26.0)).child(word(c, i, 14.0))),
        ),
        MotionTextScope::Word => row().gap(3.0).children(
            [i18n::t("Go"), i18n::t("live"), i18n::t("now")]
                .into_iter()
                .enumerate()
                .map(|(i, w)| chip(i, el().h(26.0).px(6.0)).child(word(&w, i, 13.0))),
        ),
        MotionTextScope::Line => col().gap(3.0).items_center().children(
            [i18n::t("First line"), i18n::t("then next")]
                .into_iter()
                .enumerate()
                .map(|(i, l)| chip(i, el().h(19.0).px(8.0)).child(word(&l, i, 11.0))),
        ),
        MotionTextScope::Block => chip(
            0,
            col()
                .px(10.0)
                .py(5.0)
                .gap(1.0)
                .child(word(&i18n::t("All lines"), 0, 11.0))
                .child(word(&i18n::t("together"), 0, 11.0)),
        ),
    }
}

/// How the text is split, pictured on a filled cell that plays it on hover.
fn scope_tile(
    key: String,
    name: &str,
    selected: bool,
    sample: super::preview::Sample,
    picture: El,
    m: &Inspector,
    t: &Theme,
) -> El {
    let light = t.bg == rune::Color::WHITE;
    let body = match m.hover_frame(sample) {
        Some(frame) => el()
            .key("choice-hover-preview")
            .w_full()
            .h(44.0)
            .pixels_fit(frame, rune::SurfaceFit::Fit)
            .inert(),
        None => row().w_full().h(44.0).center().child(picture),
    };
    col()
        .key(key)
        .role("button")
        .label(name.to_owned())
        .checked(selected)
        .focusable(true)
        .w(0.0)
        .grow(1.0)
        .h(68.0)
        .radius(widgets::FIELD_RADIUS)
        .clip_rounded(widgets::FIELD_RADIUS)
        .items_center()
        .justify_center()
        .gap(2.0)
        .fill(widgets::field_fill(t))
        .hover(t.press)
        .border(1.0, t.text.alpha(if selected { 0.85 } else { 0.0 }))
        .cursor(Cursor::Pointer)
        .on_hover_change(move |s: &mut State, over, tx: &mut Tx| {
            s.hover_effect(sample, over, light, tx)
        })
        .child(body)
        .child(widgets::label(
            name,
            10.0,
            if selected { 600.0 } else { 400.0 },
            if selected { t.text } else { t.text_muted },
        ))
}

pub(super) fn empty(t: &Theme) -> El {
    widgets::panel_section("motion-text-empty", t)
        .pt(12.0)
        .pb(12.0)
        .gap(8.0)
        .child(
            widgets::label(
                &i18n::t("Select a text clip, or add one at the playhead."),
                12.0,
                400.0,
                t.text_muted,
            )
            .wrap(),
        )
        .child(
            action("motion-text-add", &i18n::t("+ Add Text"), t)
                .w_full()
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let m = &mut s.motion;
                    if let Some(i) = m.model.add_text_at(m.model.playhead) {
                        m.select_text(i);
                        s.reset_inspectors(tx);
                    }
                }),
        )
}

pub(super) fn editor(m: &Inspector, t: &Theme) -> El {
    let mut tabs = widgets::segment_tray("text-pages", t);
    for (animate, key, name) in [
        (false, "motion-style", "Style"),
        (true, "motion-animate", "Animate"),
    ] {
        tabs = tabs.child(
            widgets::segment_button(key, &i18n::t(name), m.text.animate == animate, t)
                .grow(1.0)
                .w_full()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.motion.text.animate = animate;
                    s.reset_inspectors(tx);
                }),
        );
    }
    let top = widgets::panel_section("text-top", t).py(8.0).child(tabs);
    let page = col().w_full().child(top);
    let line = m.model.selected_text_segment().unwrap();
    if m.text.animate {
        let phase = m.text.phase;
        let mut phases = row().w_full().gap(8.0);
        for (id, name) in [(0, "Enter"), (1, "Emphasis"), (2, "Exit")] {
            let effect = shown_effect(line, id);
            let glyph = if effect == Effect::None {
                icons::icon(
                    match id {
                        0 => Icon::TextEnter,
                        1 => Icon::Emphasis,
                        _ => Icon::TextExit,
                    },
                    18.0,
                    t.text_muted,
                )
            } else {
                icons::effect(effect, t).size(18.0, 18.0)
            };
            phases = phases.child(
                super::card(
                    format!("text-phase-{id}"),
                    &i18n::t(name),
                    glyph.key(format!("text-phase-icon-{id}-{effect:?}")),
                    &i18n::t(effect.label()),
                    id == phase,
                    t,
                )
                .help(format!("{}: {}", i18n::t(name), i18n::t(effect.label())))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.motion.hover = None;
                    s.motion.text.phase = id;
                    tx.scroll_to_instant("right-sidebar-scroll", 0.0, 0.0);
                }),
            );
        }
        let mut phase_section = widgets::panel_section("text-phase", t)
            .py(12.0)
            .gap(8.0)
            .child(phases);
        if phase == 2 {
            let mirrored = line.format.mirror_enter_exit;
            let mirror = widgets::segment_tray("text-mirror-tray", t).child(
                widgets::segment_button(
                    "text-mirror",
                    &if mirrored {
                        i18n::t("On")
                    } else {
                        i18n::t("Off")
                    },
                    mirrored,
                    t,
                )
                .grow(1.0)
                .w_full()
                .on_press(|s: &mut State, _: &mut Tx| {
                    let model = &mut s.motion.model;
                    if let Some(i) = model.selected_text {
                        let f = &mut model.text_segments[i].format;
                        f.mirror_enter_exit = !f.mirror_enter_exit;
                    }
                }),
            );
            phase_section =
                phase_section.child(widgets::property_row(&i18n::t("Mirror"), mirror, t));
        }
        let page = page.child(phase_section);
        let effect = line.phase_effect(phase);
        if effect == Effect::None {
            return page;
        }
        let duration = line.phase_duration(phase);
        let period = phase == 1;
        let mirrored = phase == 2 && line.format.mirror_enter_exit;
        let scopes: Vec<_> = MotionTextScope::ALL
            .into_iter()
            .filter(|&scope| effect.supports_scope_in_phase(phase, scope))
            .map(|scope| {
                let active = line.phase_scope(phase) == scope;
                scope_tile(
                    format!("scope-{scope:?}"),
                    &i18n::t(scope.label()),
                    active,
                    super::preview::Sample::Scope(effect, phase, scope),
                    scope_picture(scope, active, t),
                    m,
                    t,
                )
                .on_press(move |s: &mut State, _: &mut Tx| {
                    s.motion
                        .model
                        .set_selected_text_scope_in_phase(if mirrored { 0 } else { phase }, scope)
                })
            })
            .collect();
        let timing = widgets::panel_section("text-timing", t)
            .pb(12.0)
            .gap(8.0)
            .child(widgets::section_header(&i18n::t("Timing"), t).h(32.0))
            .child(widgets::field_slider(
                "text-duration",
                &if period {
                    i18n::t("Period")
                } else {
                    i18n::t("Duration")
                },
                duration as f32,
                if period { 0.5 } else { 0.05 },
                if period { 4.0 } else { line.duration() as f32 },
                format!("{duration:.2}s"),
                t,
                |s, v| s.motion.set_duration(v.into()),
                !mirrored && (!period || effect.emphasis_loop_period().is_some()),
                false,
            ));
        let split = widgets::panel_section("text-split", t)
            .pb(12.0)
            .child(widgets::section_header(&i18n::t("Animate by"), t))
            .child(super::pairs(scopes));
        return page.child(timing).child(split);
    }
    let mut header = widgets::section_header(&i18n::t("Content"), t).h(32.0);
    if m.model.text_group_indices().count() < 3 {
        header = header.child(
            el().key("text-new")
                .role("button")
                .label(i18n::t("New text"))
                .help(i18n::t("New text"))
                .focusable(true)
                .size(22.0, 22.0)
                .radius(widgets::FIELD_RADIUS)
                .center()
                .hover(t.hover)
                .press(t.press)
                .cursor(Cursor::Pointer)
                .child(icons::icon(Icon::Plus, 14.0, t.text_secondary))
                .on_press(|s: &mut State, _: &mut Tx| {
                    s.close_menu();
                    if let Some(i) = s.motion.model.add_text_line() {
                        s.motion.select_text(i);
                    }
                }),
        );
    }
    let mut content = widgets::panel_section("text-content", t)
        .pb(12.0)
        .gap(8.0)
        .child(header);
    if m.model.text_segments.len() > 1 {
        let mut lines = widgets::segment_tray("text-lines", t);
        for i in m.model.text_group_indices() {
            lines = lines.child(
                widgets::segment(
                    format!("text-line-{i}"),
                    &i18n::t("Line"),
                    Some(i) == m.model.selected_text,
                    t,
                )
                .grow(1.0)
                .w_full()
                .on_press(move |s: &mut State, _: &mut Tx| {
                    s.close_menu();
                    s.motion.select_text(i)
                })
                .child(widgets::label(
                    &i18n::tfmt("Line {number}", &[("number", &(i + 1).to_string())]),
                    12.0,
                    500.0,
                    if Some(i) == m.model.selected_text {
                        t.text
                    } else {
                        t.text_muted
                    },
                )),
            );
        }
        content = content.child(lines);
    }
    content = content
        .child(
            row()
                .w_full()
                .h(34.0)
                .px(9.0)
                .items_center()
                .radius(widgets::FIELD_RADIUS)
                .fill(widgets::field_fill(t))
                .child(
                    text_input(&m.text.content, TextStyle::new(12.0, 400.0))
                        .key("motion-content")
                        .grow(1.0)
                        .min_w(0.0)
                        .px(0.0)
                        .color(t.text)
                        .placeholder(i18n::t("Type your text"), t.text_muted)
                        .on_edit(|s: &mut State| &mut s.motion.text.content)
                        .on_input_change(|s: &mut State, _: &mut Tx| s.motion.sync_content()),
                ),
        )
        .child(widgets::field_slider(
            "text-group-size",
            &i18n::t("Size"),
            line.size as f32,
            MIN_MOTION_TEXT_SIZE as f32,
            MAX_MOTION_TEXT_SIZE as f32,
            format!("{:.0}%", line.size * 100.0),
            t,
            |s, v| {
                let model = &mut s.motion.model;
                let indices: Vec<_> = model.text_group_indices().collect();
                for i in indices {
                    model.text_segments[i].size = v.into();
                }
            },
            true,
            false,
        ));
    page.child(content).child(position(m, t))
}

/// A miniature of the frame: the title's lines on one side and the card moved
/// out of their way, running off the opposite edge as it does on the canvas.
fn layout_picture(anchor: u8, active: bool, t: &Theme) -> El {
    let ink = if active { t.text } else { t.text_muted };
    let (card, lines) = match anchor {
        0 => ([19., 6., 32., 20.], [[4., 11., 11., 3.], [4., 17., 8., 3.]]),
        1 => (
            [7., 15., 30., 22.],
            [[12., 4., 20., 3.], [16., 9., 12., 3.]],
        ),
        2 => (
            [-7., 6., 32., 20.],
            [[29., 11., 11., 3.], [32., 17., 8., 3.]],
        ),
        _ => (
            [7., -5., 30., 22.],
            [[12., 21., 20., 3.], [16., 26., 12., 3.]],
        ),
    };
    let block = |[x, y, w, h]: [f32; 4]| el().absolute(x, y).size(w, h);
    el().size(44., 32.)
        .radius(5.)
        .clip_rounded(5.)
        .fill(t.bg)
        .child(block(card).radius(3.).fill(t.text_secondary.alpha(0.35)))
        .children(lines.map(|line| block(line).radius(1.5).fill(ink)))
}

fn position(m: &Inspector, t: &Theme) -> El {
    let f = &m.model.text_segments[m.model.text_group_indices().next().unwrap()].format;
    let mut anchors = row().w_full().gap(6.0);
    for (anchor, name) in [(0, "Left"), (1, "Top"), (2, "Right"), (3, "Bottom")] {
        let active = f.outside_anchor == anchor;
        anchors = anchors.child(
            col()
                .w(0.)
                .grow(1.)
                .gap(4.)
                .center()
                .child(
                    el().key(format!("text-anchor-{anchor}"))
                        .role("button")
                        .label(i18n::t(name))
                        .checked(active)
                        .focusable(true)
                        .w_full()
                        .h(38.)
                        .radius(widgets::FIELD_RADIUS)
                        .center()
                        .fill(widgets::field_fill(t))
                        .hover(t.press)
                        .border(1.0, t.text.alpha(if active { 0.85 } else { 0.0 }))
                        .cursor(Cursor::Pointer)
                        .child(layout_picture(anchor, active, t))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            // Top and bottom titles only centre along their edge.
                            let along = if anchor % 2 == 1 {
                                1
                            } else {
                                s.motion.placement().1
                            };
                            s.motion.move_title((anchor, along), false);
                            tx.request_poll();
                        }),
                )
                .child(widgets::label(
                    name,
                    10.,
                    if active { 600. } else { 400. },
                    if active { t.text } else { t.text_muted },
                )),
        );
    }
    let toggle = |key: String, name: &str, icon: Icon, active: bool| {
        widgets::segment(key, "", active, t)
            .label(name.to_owned())
            .help(name.to_owned())
            .grow(1.)
            .w_full()
            .child(icons::icon(
                icon,
                16.,
                if active { t.text } else { t.text_muted },
            ))
    };
    let mut alignment = widgets::segment_tray("text-alignment", t);
    for (align, icon) in MotionTextAlignment::ALL.into_iter().zip([
        Icon::AlignLeft,
        Icon::AlignCenter,
        Icon::AlignRight,
    ]) {
        alignment = alignment.child(
            toggle(
                format!("align-{align:?}"),
                &i18n::t(align.label()),
                icon,
                f.alignment == align,
            )
            .on_press(move |s: &mut State, _: &mut Tx| {
                s.motion.edit_placement(|f| f.alignment = align)
            }),
        );
    }
    let mut page = widgets::panel_section("text-position", t)
        .pb(12.0)
        .gap(8.0)
        .child(widgets::section_header(&i18n::t("Position"), t).h(32.0))
        .child(anchors)
        .child(widgets::property_row(&i18n::t("Align"), alignment, t));
    if f.outside_anchor % 2 == 0 {
        let mut directions = widgets::segment_tray("text-directions", t);
        for (id, name, icon) in [
            (0, "Start", Icon::AlignStart),
            (1, "Horizontal", Icon::Horizontal),
            (2, "End", Icon::AlignEnd),
        ] {
            directions = directions.child(
                toggle(
                    format!("text-direction-{id}"),
                    &i18n::t(name),
                    icon,
                    f.outside_alignment == id,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let anchor = s.motion.placement().0;
                    s.motion.move_title((anchor, id), false);
                    tx.request_poll();
                }),
            );
        }
        let width = widgets::slider_field(
            "text-width",
            &i18n::t("Width"),
            f.wrap_width as f32,
            0.,
            0.6,
            if f.wrap_width <= 0. {
                i18n::t("Auto")
            } else {
                format!("{:.0}%", f.wrap_width * 100.)
            },
            t,
            |s, v| {
                s.motion.edit_placement(|f| {
                    f.wrap_width = if v <= 0. {
                        0.
                    } else {
                        f64::from(v).max(MIN_MOTION_TEXT_WIDTH)
                    }
                })
            },
            true,
            false,
        );
        let auto = widgets::text_button("text-width-auto", i18n::t("Auto"), t, false)
            .h(widgets::FIELD_HEIGHT)
            .px(8.0)
            .on_press(|s: &mut State, _: &mut Tx| s.motion.edit_placement(|f| f.wrap_width = 0.));
        let sized = row()
            .w_full()
            .gap(6.0)
            .child(col().w(0.).grow(1.).child(width))
            .child(auto);
        page = page
            .child(widgets::property_row(&i18n::t("Stack"), directions, t))
            .child(widgets::property_row(&i18n::t("Width"), sized, t));
    }
    page.child(widgets::field_slider(
        "text-gap",
        &i18n::t("Gap"),
        f.outside_gap as f32,
        0.,
        300.,
        format!("{:.0}%", f.outside_gap),
        t,
        |s, v| s.motion.edit_placement(|f| f.outside_gap = v.into()),
        true,
        false,
    ))
}

pub(super) fn gallery(m: &Inspector, t: &Theme) -> El {
    let line = m.model.selected_text_segment().unwrap();
    if m.text.animate {
        let phase = m.text.phase;
        let heading = &[
            i18n::t("Enter Animations"),
            i18n::t("Emphasis Animations"),
            i18n::t("Exit Animations"),
        ][phase as usize];
        let mut motion = widgets::panel_section("text-movement", t)
            .pb(12.0)
            .gap(8.0)
            .child(widgets::section_header(heading, t).h(32.0));
        if phase != 1 {
            let movement = line.format.movement[if phase == 2 && line.format.mirror_enter_exit {
                0
            } else {
                phase as usize
            }];
            let mut scale = widgets::segment_tray("text-scales", t);
            for (value, name) in [
                (TextScale::None, "⊘"),
                (TextScale::Up, "↗"),
                (TextScale::Down, "↙"),
            ] {
                scale = scale.child(
                    widgets::segment_button(
                        format!("text-scale-{value:?}"),
                        name,
                        value == movement.scale,
                        t,
                    )
                    .grow(1.0)
                    .w_full()
                    .on_press(move |s: &mut State, _: &mut Tx| s.motion.movement().scale = value),
                );
            }
            let mut direction = widgets::segment_tray("text-moves", t);
            for (value, name) in [
                (TextDirection::None, "–"),
                (TextDirection::Left, "←"),
                (TextDirection::Right, "→"),
                (TextDirection::Up, "↑"),
                (TextDirection::Down, "↓"),
            ] {
                direction = direction.child(
                    widgets::segment_button(
                        format!("text-direction-{value:?}"),
                        name,
                        value == movement.direction,
                        t,
                    )
                    .grow(1.0)
                    .w_full()
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        s.motion.movement().direction = value
                    }),
                );
            }
            motion = motion
                .child(widgets::property_row(&i18n::t("Scale"), scale, t))
                .child(widgets::property_row(&i18n::t("Direction"), direction, t))
                .child(widgets::field_slider(
                    "text-strength",
                    &i18n::t("Strength"),
                    movement.strength as f32,
                    0.0,
                    100.0,
                    format!("{}%", movement.strength),
                    t,
                    |s, v| s.motion.movement().strength = v.round() as u8,
                    movement.direction != TextDirection::None || movement.scale != TextScale::None,
                    false,
                ));
        }
        let mut effects = widgets::panel_section("text-effects", t)
            .pb(12.0)
            .gap(8.0)
            .child(widgets::section_header(&i18n::t("Effects"), t).h(32.0));
        let backdrop = super::preview::text_background(m, t);
        for &effect in Effect::phase_animations(phase) {
            effects = effects.child(
                super::effect_tile(
                    format!("text-effect-{effect:?}"),
                    &i18n::t(effect.label()),
                    effect,
                    effect == shown_effect(line, phase),
                    &backdrop,
                    super::preview::Sample::Text(effect, phase),
                    m,
                    t,
                )
                .on_press(move |s: &mut State, _: &mut Tx| s.motion.set_effect(effect)),
            );
        }
        // Emphasis has no movement, so its heading alone would say nothing.
        let page = col().key("motion-animations").w_full();
        let page = if phase == 1 { page } else { page.child(motion) };
        return page.child(effects);
    }
    super::style::panel(m, t)
}
