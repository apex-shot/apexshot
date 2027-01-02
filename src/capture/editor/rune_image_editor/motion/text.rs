//! The Text tool owns the left editor and selects the corresponding right gallery.

use super::{action, icons, widgets, Icon, Inspector, State, Theme, Tool};
use crate::i18n;
use crate::recording::editor::model::{
    MotionTextAlignment, MotionTextAnimation as Effect, MotionTextFormat, MotionTextScope,
    MotionTextSegment, TextDirection, TextMovement, TextScale, MAX_MOTION_TEXT_SIZE,
    MAX_MOTION_TEXT_TRANSITION_SECONDS, MIN_MOTION_TEXT_SIZE, MIN_MOTION_TEXT_TRANSITION_SECONDS,
    MIN_MOTION_TEXT_WIDTH,
};
use rune::{col, el, row, text_input, Color, Cursor, El, TextEdit, TextStyle, Tx};

#[derive(Default)]
pub(super) struct Controls {
    animate: bool,
    /// Which piece of the Animate-by samples is lit.
    sample_step: u64,
    phase: u8,
    pub(super) content: TextEdit,
}

/// An edit made under Exit belongs to Exit alone: a mirrored one first takes
/// what it was showing as its own, and Enter stays as it is.
fn own_exit(line: &mut MotionTextSegment, phase: u8) {
    if phase != 2 || !line.format.mirror_enter_exit {
        return;
    }
    line.format.exit_animation = line.animation.exit_counterpart();
    line.format.exit_scope = Some(line.scope);
    line.format.movement[2] = line.shown_movement(2);
    line.format.exit_duration = line.phase_duration(0);
    line.format.mirror_enter_exit = false;
}

/// Groups one stage. A stage with no grouping of its own follows Enter's, so it
/// keeps the current one before Enter's changes.
fn set_stage_scope(line: &mut MotionTextSegment, phase: u8, scope: MotionTextScope) {
    if phase == 0 {
        line.format.emphasis_scope.get_or_insert(line.scope);
        if !line.format.mirror_enter_exit {
            line.format.exit_scope.get_or_insert(line.scope);
        }
    }
    line.set_phase_scope(phase, scope);
}

/// A hover uses a copy of the line with the same scope and timing that a click
/// would assign. In particular Shimmer needs a continuous line or block.
pub(super) fn choose_effect(line: &mut MotionTextSegment, phase: u8, effect: Effect) {
    own_exit(line, phase);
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
        2 => line.format.exit_animation = effect,
        _ => line.animation = effect,
    }
    if effect != Effect::None {
        set_stage_scope(
            line,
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
        // Typing carries on from the end of the line.
        let end = self.text.content.text.len();
        self.text.content.set_caret(end);
    }

    /// Puts the keyboard in the selected line's field, so typing shows on the
    /// canvas.
    pub(super) fn edit_content(&mut self, tx: &mut Tx) {
        self.text.animate = false;
        self.stop_playback();
        tx.focus_and_reveal("motion-content", false);
    }

    /// The line being typed and the caret's byte in it, for the canvas. Only
    /// while its field has the keyboard and the canvas shows the still.
    pub(super) fn title_caret(&self) -> Option<(usize, usize)> {
        let typing = self.tool == Some(Tool::Text)
            && !self.text.animate
            && !self.live()
            && self.text.content.focused;
        let index = self.model.selected_text.filter(|_| typing)?;
        (index < self.model.text_segments.len()).then_some((index, self.text.content.focus))
    }

    /// Moves the Animate-by samples on while they are shown; true when they
    /// changed. The editor holds the toolkit's own loops still, so they step
    /// on its clock.
    pub(in crate::capture::editor::rune_image_editor) fn step_samples(
        &mut self,
        now: f64,
        tx: &mut Tx,
    ) -> bool {
        let shown = self.tool == Some(Tool::Text)
            && self.text.animate
            && self.model.selected_text_segment().is_some();
        if !shown {
            return false;
        }
        tx.request_poll();
        let step = (now / SAMPLE_STEP_SECONDS) as u64;
        std::mem::replace(&mut self.text.sample_step, step) != step
    }

    /// Applies `edit` to every line of the clip, so its lines animate alike.
    fn edit_lines(&mut self, edit: impl Fn(&mut MotionTextSegment)) {
        let indices: Vec<_> = self.model.text_group_indices().collect();
        for i in indices {
            edit(&mut self.model.text_segments[i]);
        }
    }

    fn edit_movement(&mut self, edit: impl Fn(&mut TextMovement)) {
        let phase = self.text.phase;
        self.edit_lines(|line| {
            own_exit(line, phase);
            edit(&mut line.format.movement[phase as usize]);
        });
    }

    fn set_effect(&mut self, effect: Effect) {
        let phase = self.text.phase;
        self.edit_lines(|line| choose_effect(line, phase, effect));
    }

    fn set_scope(&mut self, scope: MotionTextScope) {
        let phase = self.text.phase;
        self.edit_lines(|line| {
            own_exit(line, phase);
            set_stage_scope(line, phase, scope);
        });
    }

    fn toggle_mirror(&mut self) {
        let Some(line) = self.model.selected_text_segment() else {
            return;
        };
        let mirrored = !line.format.mirror_enter_exit;
        self.edit_lines(|line| line.format.mirror_enter_exit = mirrored);
    }

    fn set_duration(&mut self, seconds: f64) {
        let phase = self.text.phase;
        self.edit_lines(|line| match phase {
            1 => line.format.emphasis_duration = seconds,
            2 if !line.format.mirror_enter_exit => line.format.exit_duration = seconds,
            _ if line.animation == Effect::Typewriter => {
                line.typewriter_time = seconds.clamp(0.0, MAX_MOTION_TEXT_TRANSITION_SECONDS)
            }
            _ => {
                line.transition_duration = seconds.clamp(
                    MIN_MOTION_TEXT_TRANSITION_SECONDS,
                    MAX_MOTION_TEXT_TRANSITION_SECONDS,
                )
            }
        });
    }
}

const SAMPLE_STEP_SECONDS: f64 = 0.6;

/// Whether the `unit`th of `count` pieces of a sample is lit at `step`: they
/// take turns, and a sample in one piece goes on and off. Each grouping reads
/// at a glance, moving or not.
fn lit(unit: usize, count: usize, step: u64) -> bool {
    match count as u64 {
        0 | 1 => step % 3 != 2,
        count => step % count == unit as u64,
    }
}

/// Sample text whose pieces light the way the grouping moves them.
fn scope_picture(scope: MotionTextScope, step: Option<u64>, ink: Color) -> El {
    let size = if scope == MotionTextScope::Character {
        17.0
    } else {
        11.0
    };
    let piece = |value: &str, unit: usize, count: usize| {
        let on = step.is_none_or(|step| lit(unit, count, step));
        widgets::label(value, size, 700.0, ink).opacity(if on { 1.0 } else { 0.22 })
    };
    let lines = [i18n::t("Frame the shot"), i18n::t("Then share it")];
    match scope {
        MotionTextScope::Character => row().gap(3.0).children(
            ["S", "H", "O", "T"]
                .into_iter()
                .enumerate()
                .map(|(i, letter)| piece(letter, i, 4)),
        ),
        MotionTextScope::Word => {
            let words = i18n::t("Snap mark send");
            let words: Vec<_> = words.split_whitespace().collect();
            row().gap(4.0).children(
                words
                    .iter()
                    .enumerate()
                    .map(|(i, word)| piece(word, i, words.len())),
            )
        }
        MotionTextScope::Line => col()
            .gap(1.0)
            .items_center()
            .children(lines.iter().enumerate().map(|(i, line)| piece(line, i, 2))),
        MotionTextScope::Block => col()
            .gap(1.0)
            .items_center()
            .children(lines.iter().map(|line| piece(line, 0, 1))),
    }
}

/// How the text is split: a sample that moves that way, over its name. The
/// chosen one is told by its accent colour.
fn scope_tile(scope: MotionTextScope, step: u64, selected: bool, supported: bool, t: &Theme) -> El {
    let name = i18n::t(match scope {
        MotionTextScope::Block => "Together",
        MotionTextScope::Line => "Lines",
        MotionTextScope::Word => "Words",
        MotionTextScope::Character => "Letters",
    });
    col()
        .key(format!("scope-{scope:?}"))
        .role("button")
        .label(name.clone())
        .checked(selected)
        .focusable(true)
        .disabled(!supported)
        .opacity(if supported { 1.0 } else { 0.35 })
        .w(0.0)
        .grow(1.0)
        .gap(5.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .child(
            col()
                .key(format!("scope-sample-{scope:?}"))
                .w_full()
                .h(46.0)
                .center()
                .radius(widgets::FIELD_RADIUS + 2.0)
                .clip_rounded(widgets::FIELD_RADIUS + 2.0)
                .fill(widgets::field_fill(t))
                .hover(t.press)
                .child(scope_picture(
                    scope,
                    supported.then_some(step),
                    if selected { t.accent } else { t.text },
                )),
        )
        .child(widgets::label(
            &name,
            10.0,
            if selected { 600.0 } else { 400.0 },
            if selected { t.accent } else { t.text_muted },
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
                        if !tx.by_keys() {
                            s.motion.edit_content(tx);
                        }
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
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.motion.toggle_mirror();
                    s.preview_title(2, tx);
                }),
            );
            phase_section =
                phase_section.child(widgets::property_row(&i18n::t("Mirror"), mirror, t));
        }
        let page = page.child(phase_section);
        let effect = shown_effect(line, phase);
        let mirrored = phase == 2 && line.format.mirror_enter_exit;
        let movement = line.shown_movement(phase);
        // Movement on its own is a transition too, with a length and a grouping.
        let moves = phase != 1
            && (movement.direction != TextDirection::None || movement.scale != TextScale::None);
        if effect == Effect::None && !moves {
            return page;
        }
        let duration = line.phase_duration(phase);
        let period = phase == 1;
        let shown = line.phase_scope(phase);
        let scopes: Vec<_> = [
            MotionTextScope::Block,
            MotionTextScope::Line,
            MotionTextScope::Word,
            MotionTextScope::Character,
        ]
        .into_iter()
        .map(|scope| {
            let supported = effect.supports_scope_in_phase(phase, scope);
            let tile = scope_tile(scope, m.text.sample_step, shown == scope, supported, t);
            if supported {
                tile.on_press(move |s: &mut State, tx: &mut Tx| {
                    s.motion.set_scope(scope);
                    s.preview_title(phase, tx);
                })
            } else {
                tile
            }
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
        let mut split = widgets::panel_section("text-split", t)
            .pb(12.0)
            .gap(8.0)
            .child(widgets::section_header(&i18n::t("Animate by"), t))
            .child(super::pairs(scopes));
        if MotionTextScope::ALL
            .into_iter()
            .any(|scope| !effect.supports_scope_in_phase(phase, scope))
        {
            split = split.child(
                widgets::label(
                    &i18n::tfmt(
                        "{effect} can't animate by the greyed options.",
                        &[("effect", &i18n::t(effect.label()))],
                    ),
                    11.0,
                    400.0,
                    t.text_muted,
                )
                .key("text-scope-note")
                .wrap(),
            );
        }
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
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.close_menu();
                    if let Some(i) = s.motion.model.add_text_line() {
                        s.motion.select_text(i);
                        if !tx.by_keys() {
                            s.motion.edit_content(tx);
                        }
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
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.close_menu();
                    s.motion.select_text(i);
                    // A keyboard pick stays on the tabs.
                    if !tx.by_keys() {
                        s.motion.edit_content(tx);
                    }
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
                        .on_input_change(|s: &mut State, _: &mut Tx| s.motion.sync_content())
                        .on_focus_change(|s: &mut State, focused, tx: &mut Tx| {
                            // The poll starts and stops the caret's blink.
                            tx.request_poll();
                            // A scrubbed frame gives way to the still, where
                            // the caret is.
                            if focused && s.motion.live() {
                                s.motion.stop_playback();
                                s.preview_dirty = true;
                            }
                        }),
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
            let movement = line.shown_movement(phase);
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
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.motion.edit_movement(|m| {
                            m.scale = value;
                            // A move of no strength would show nothing.
                            if value != TextScale::None && m.strength == 0 {
                                m.strength = 50;
                            }
                        });
                        s.preview_title(phase, tx);
                    }),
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
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.motion.edit_movement(|m| {
                            m.direction = value;
                            if value != TextDirection::None && m.strength == 0 {
                                m.strength = 50;
                            }
                        });
                        s.preview_title(phase, tx);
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
                    |s, v| {
                        s.motion.edit_movement(|m| m.strength = v.round() as u8);
                        // Shows the new distance, then plays it on release.
                        s.motion.preview_title(s.motion.text.phase);
                        s.preview_dirty = true;
                    },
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
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.motion.set_effect(effect);
                    s.preview_title(phase, tx);
                }),
            );
        }
        // Emphasis has no movement, so its heading alone would say nothing.
        let page = col().key("motion-animations").w_full();
        let page = if phase == 1 { page } else { page.child(motion) };
        return page.child(effects);
    }
    super::style::panel(m, t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::rune_image_editor::{view, DEFAULT_WIDTH};
    use rune::{Env, Runtime};
    use MotionTextScope::{Block, Character, Line, Word};

    fn settle(rt: &mut Runtime<State>) {
        // Time moves on, so a tile's outline finishes fading in or out.
        thread_local!(static NOW: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) });
        for _ in 0..4 {
            rt.invalidate();
            rt.frame(NOW.with(|now| {
                now.set(now.get() + 0.5);
                now.get()
            }));
        }
    }

    fn press(rt: &mut Runtime<State>, key: &str) {
        rt.click(key);
        settle(rt);
    }

    /// The Animate page of a title with two lines.
    fn runtime(name: &str) -> Runtime<State> {
        let path = std::env::temp_dir().join(format!(
            "apexshot-rune-animate-{name}-{}.png",
            std::process::id()
        ));
        image::RgbaImage::from_pixel(400, 300, image::Rgba([40, 90, 160, 255]))
            .save(&path)
            .unwrap();
        let state = State::load(Some(path)).unwrap();
        let mut rt = Runtime::new(state, view, (DEFAULT_WIDTH, 1100.0), Env::new(true, 1.0));
        rt.frame(0.0);
        for key in [
            "switch-motion",
            "motion-text-tab",
            "motion-text-add",
            "text-new",
            "motion-animate",
        ] {
            press(&mut rt, key);
        }
        assert_eq!(rt.state.motion.model.text_segments.len(), 2);
        rt
    }

    /// What every line of the clip groups Enter, Emphasis and Exit by.
    fn scopes(rt: &Runtime<State>) -> Vec<[MotionTextScope; 3]> {
        let lines = rt.state.motion.model.text_segments.iter();
        lines
            .map(|line| [0, 1, 2].map(|phase| line.phase_scope(phase)))
            .collect()
    }

    /// The grouping tiles whose name and sample are in the accent colour.
    fn chosen(rt: &Runtime<State>) -> Vec<String> {
        let orange: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|element| {
                element
                    .text_color
                    .is_some_and(|color| color.r > color.b + 0.3)
            })
            .collect();
        ["Block", "Line", "Word", "Character"]
            .into_iter()
            .filter(|scope| {
                let tile = format!("scope-{scope}");
                orange.iter().any(|element| element.path.contains(&tile))
            })
            .map(str::to_owned)
            .collect()
    }

    fn disabled(rt: &Runtime<State>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some(key) && element.disabled)
    }

    #[test]
    fn each_stage_takes_its_own_effect_and_grouping_on_every_line() {
        let mut rt = runtime("stages");
        press(&mut rt, "text-effect-Fade");
        press(&mut rt, "scope-Line");
        assert_eq!(scopes(&rt), [[Line, Character, Character]; 2]);
        assert_eq!(chosen(&rt), ["Line"]);

        press(&mut rt, "text-phase-1");
        press(&mut rt, "text-effect-Wave");
        assert_eq!(chosen(&rt), ["Character"]);
        // Wave moves letters or words, and the panel says so.
        assert!(disabled(&rt, "scope-Block") && disabled(&rt, "scope-Line"));
        assert!(!disabled(&rt, "scope-Word"));
        assert!(rt.find("text-scope-note").is_some());
        press(&mut rt, "scope-Word");
        assert_eq!(scopes(&rt), [[Line, Word, Character]; 2]);

        press(&mut rt, "text-phase-2");
        press(&mut rt, "text-effect-Fade");
        press(&mut rt, "scope-Block");
        assert_eq!(scopes(&rt), [[Line, Word, Block]; 2]);
        for line in &rt.state.motion.model.text_segments {
            assert_eq!(
                [0, 1, 2].map(|phase| line.phase_effect(phase)),
                [Effect::Fade, Effect::Wave, Effect::Fade]
            );
        }

        let enter = rt.state.motion.model.text_segments[0].transition_duration;
        press(&mut rt, "text-duration");
        let lines = &rt.state.motion.model.text_segments;
        assert!(lines[0].format.exit_duration > 0.5);
        assert_eq!(lines[0].format.exit_duration, lines[1].format.exit_duration);
        assert!(lines.iter().all(|line| line.transition_duration == enter));

        for (phase, scope) in [
            ("text-phase-0", "Line"),
            ("text-phase-1", "Word"),
            ("text-phase-2", "Block"),
        ] {
            press(&mut rt, phase);
            assert_eq!(chosen(&rt), [scope]);
        }
    }

    #[test]
    fn a_choice_under_a_mirrored_exit_leaves_enter_alone() {
        let mut rt = runtime("mirror");
        // Movement alone is a transition, so it can be grouped.
        press(&mut rt, "text-direction-Up");
        assert!(rt.find("scope-Word").is_some());
        press(&mut rt, "text-effect-Fade");
        press(&mut rt, "text-phase-2");
        press(&mut rt, "text-mirror");
        let lines = &rt.state.motion.model.text_segments;
        assert!(lines.iter().all(|line| line.format.mirror_enter_exit));
        assert_eq!(chosen(&rt), ["Character"]);

        press(&mut rt, "scope-Word");
        assert_eq!(chosen(&rt), ["Word"]);
        for line in &rt.state.motion.model.text_segments {
            assert!(!line.format.mirror_enter_exit);
            assert_eq!(line.format.exit_animation, Effect::Fade);
            assert_eq!(line.format.movement[2].direction, TextDirection::Down);
            assert_eq!(line.phase_scope(0), Character);
            assert_eq!(line.phase_scope(2), Word);
        }

        press(&mut rt, "text-mirror");
        press(&mut rt, "text-direction-Left");
        for line in &rt.state.motion.model.text_segments {
            assert!(!line.format.mirror_enter_exit);
            assert_eq!(line.format.movement[0].direction, TextDirection::Up);
            assert_eq!(line.format.movement[2].direction, TextDirection::Left);
        }
    }

    #[test]
    fn grouping_samples_each_light_their_own_pieces_in_turn() {
        let mut rt = runtime("samples");
        press(&mut rt, "text-effect-Fade");
        // Which pieces of a sample are lit after polling at `now`.
        let lit_at = |rt: &mut Runtime<State>, now: f64, scope: MotionTextScope| {
            rt.update(|s, tx| {
                crate::capture::editor::rune_image_editor::poll(s, now, tx);
            });
            // Twice over, so a fading piece has arrived.
            for later in [10.0, 20.0] {
                rt.invalidate();
                rt.frame(now + later);
            }
            let sample = format!("scope-sample-{scope:?}");
            rt.elements()
                .into_iter()
                .filter(|element| element.text.is_some() && element.path.contains(&sample))
                .map(|element| element.opacity > 0.6)
                .collect::<Vec<_>>()
        };
        for (scope, pieces) in [(Block, 2), (Line, 2), (Word, 3), (Character, 4)] {
            let frames: Vec<_> = (0..12)
                .map(|step| lit_at(&mut rt, 0.6 * f64::from(step) + 0.3, scope))
                .collect();
            assert!(frames.iter().all(|frame| frame.len() == pieces));
            assert!(
                frames.windows(2).any(|pair| pair[0] != pair[1]),
                "{scope:?} does not move: {frames:?}"
            );
            for frame in &frames {
                let on = frame.iter().filter(|on| **on).count();
                if scope == Block {
                    assert!(on == 0 || on == pieces, "{frame:?}");
                } else {
                    assert_eq!(on, 1, "{scope:?} {frame:?}");
                }
            }
        }
    }
}
