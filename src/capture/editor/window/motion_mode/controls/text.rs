use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::recording::editor::model::{
    MotionState, MotionTextAnimation, MotionTextSegment, TextDirection, TextScale,
    MAX_MOTION_TEXT_LETTER_SPACING, MAX_MOTION_TEXT_SIZE, MIN_MOTION_TEXT_LETTER_SPACING,
    MIN_MOTION_TEXT_SIZE,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;

use super::super::{
    confirm_clear_word_styles, InlineTextEdit, MotionModeParts, MotionRuntime, MotionSession,
};
use super::{Redraw, RequestLivePreview, RequestTextTransitionPreview};

const TEXT_LAYOUT_EASE_SECONDS: f64 = 0.32;

// Placement belongs to the clip. Typography still targets the active line.
fn clip_lines(motion: &mut MotionState) -> impl Iterator<Item = &mut MotionTextSegment> {
    let range = motion.text_group_indices().next().map(|index| {
        let line = &motion.text_segments[index];
        (line.start, line.end)
    });
    motion
        .text_segments
        .iter_mut()
        .filter(move |line| Some((line.start, line.end)) == range)
}

fn buffer_cursor_bytes(buffer: &gtk4::TextBuffer) -> usize {
    let cursor = buffer.iter_at_offset(buffer.cursor_position());
    buffer.text(&buffer.start_iter(), &cursor, true).len()
}

/// Commit any in-flight placement ease at its destination so a new gesture
/// starts from the geometry the user already sees stored.
fn settle_text_layout_animation(runtime: &mut MotionRuntime) {
    let mut settled = false;
    for text in &mut runtime.motion.text_segments {
        if text.format.outside_from_anchor.is_none() {
            continue;
        }
        text.format.outside_from_anchor = None;
        text.format.outside_from_alignment = None;
        text.format.outside_card_start = None;
        text.format.outside_drag_offset = (0.0, 0.0);
        text.format.outside_mix = 1.0;
        settled = true;
    }
    if settled {
        runtime.preview_content_gen = runtime.preview_content_gen.wrapping_add(1);
    }
}

fn text_phase_preview_span(line: &MotionTextSegment, phase: u8, duration: f64) -> (f64, f64) {
    match phase {
        1 => {
            let (start, end) = line.emphasis_window();
            (start, duration.min(end - start))
        }
        2 => (line.end - duration, duration),
        _ => (line.start, duration),
    }
}

fn positioned_text_preview_span(line: &MotionTextSegment, phase: u8) -> Option<(f64, f64)> {
    if line.is_disabled || line.text.trim().is_empty() {
        return None;
    }
    [phase, 0, 1, 2].into_iter().find_map(|phase| {
        let span = text_phase_preview_span(line, phase, line.active_transition(phase));
        (span.1 > f64::EPSILON).then_some(span)
    })
}

#[cfg(test)]
#[test]
fn repositioned_title_replays_its_authored_phase() {
    let mut motion = MotionState::default();
    let index = motion.add_text_at(1.0).unwrap();
    let line = &mut motion.text_segments[index];
    line.text = "Title".into();
    line.start = 1.0;
    line.end = 5.0;
    line.format.mirror_enter_exit = false;
    assert_eq!(positioned_text_preview_span(line, 0), None);
    line.animation = MotionTextAnimation::Fade;
    line.transition_duration = 0.5;
    line.format.emphasis_animation = MotionTextAnimation::Grow;
    line.format.exit_animation = MotionTextAnimation::Fade;
    line.format.exit_duration = 0.75;
    for edge in 0..4 {
        line.format.outside_anchor = edge;
        assert_eq!(positioned_text_preview_span(line, 0), Some((1.0, 0.5)));
        assert_eq!(positioned_text_preview_span(line, 1), Some((1.0, 4.0)));
        assert_eq!(positioned_text_preview_span(line, 2), Some((4.25, 0.75)));
    }
    line.animation = MotionTextAnimation::None;
    line.format.emphasis_animation = MotionTextAnimation::None;
    assert_eq!(positioned_text_preview_span(line, 0), Some((4.25, 0.75)));
}

/// Everything needed to map between preview view coordinates and a title's
/// own reference rectangle.
struct TextPlacementContext {
    card: gtk4::cairo::ImageSurface,
    layout: super::super::super::motion_render::CardLayout,
}

impl TextPlacementContext {
    fn placement(
        &self,
        segment: &MotionTextSegment,
        time: f64,
    ) -> Option<super::super::super::motion_render::MotionTextPlacement> {
        let context = gtk4::cairo::Context::new(&self.card).ok()?;
        super::super::super::motion_render::motion_text_placement(
            &context,
            self.layout,
            segment,
            time,
        )
    }

    fn anchor_view_point(&self, segment: &MotionTextSegment) -> Option<(f64, f64)> {
        Some(self.placement(segment, segment.start)?.anchor_view_point())
    }

    /// The normalized position that puts the title's anchor at `(x, y)` in
    /// preview coordinates.
    fn position_at(&self, segment: &MotionTextSegment, x: f64, y: f64) -> Option<(f64, f64)> {
        self.placement(segment, segment.start)?.position_at(x, y)
    }
}

pub(super) fn install(
    parts: &MotionModeParts,
    chrome: Rc<super::super::MotionModeChrome>,
    session: &MotionSession,
    redraw: Redraw,
    request_live_preview: RequestLivePreview,
    request_text_transition_preview: RequestTextTransitionPreview,
) {
    parts.text.pages.connect_visible_child_name_notify({
        let gallery = parts.text.gallery.clone();
        let runtime = session.runtime.clone();
        move |_| {
            let runtime = runtime.borrow();
            gallery.refresh(
                &runtime.motion.text_segments,
                runtime.motion.selected_text.unwrap_or(0),
            );
        }
    });
    let caret_blink = Rc::new(Cell::new(0i64));
    let word_selection = parts.text.text_word_styler.selection();
    parts.text.text_word_styler.connect_changed({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        move |segment| {
            if let Some(index) = segment {
                let mut runtime = session.borrow_mut();
                if runtime.motion.selected_text != Some(index) {
                    runtime.motion.selected_text = Some(index);
                    runtime.motion.selected = None;
                }
            }
            redraw();
        }
    });
    parts.text.text_word_styler.clear_button().connect_clicked({
        let selection = parts.text.text_word_styler.selection();
        let styler = parts.text.text_word_styler.clone();
        let runtime = session.runtime.clone();
        let overlay = parts.shell.confirm_overlay.clone();
        let redraw = redraw.clone();
        let request_live_preview = request_live_preview.clone();
        move |_| {
            let words = selection.borrow().clone();
            if words.is_empty() {
                return;
            }
            let runtime = runtime.clone();
            let styler = styler.clone();
            let redraw = redraw.clone();
            let request_live_preview = request_live_preview.clone();
            confirm_clear_word_styles(
                &overlay,
                Rc::new(move || {
                    {
                        let mut runtime = runtime.borrow_mut();
                        runtime.begin_motion_command();
                        if let Some(index) = runtime.motion.selected_text {
                            if let Some(segment) = runtime.motion.text_segments.get_mut(index) {
                                for &word in &words {
                                    if let Some(style) = segment.format.word_styles.get_mut(word) {
                                        *style = Default::default();
                                    }
                                }
                                while segment
                                    .format
                                    .word_styles
                                    .last()
                                    .is_some_and(|style| *style == Default::default())
                                {
                                    segment.format.word_styles.pop();
                                }
                            }
                        }
                    }
                    styler.clear_selection();
                    request_live_preview();
                    redraw();
                }),
            );
        }
    });
    let click = gtk4::GestureClick::new();
    click.set_button(1);
    click.connect_released({
        let session = session.runtime.clone();
        let preview = parts.shell.preview.downgrade();
        let redraw = redraw.clone();
        let caret_blink = caret_blink.clone();
        move |_, _, x, y| {
            let Some(preview) = preview.upgrade() else {
                return;
            };
            let Some(placement) = preview_placement_context(&session, &preview) else {
                return;
            };
            let Ok(cr) = gtk4::cairo::Context::new(&placement.card) else {
                return;
            };
            let (hit, cursor) = {
                let runtime = session.borrow();
                let time = super::super::preview::preview_time(&runtime);
                let motion = super::super::preview::preview_motion(&runtime);
                let hit = super::super::super::motion_render::hovered_text(
                    &cr,
                    placement.layout,
                    &motion,
                    time,
                    (x, y),
                );
                let cursor = hit.and_then(|(index, _)| {
                    if runtime.motion.text_segments[index].text.trim().is_empty() {
                        return Some(0);
                    }
                    super::super::super::motion_render::text_caret_index(
                        &cr,
                        placement.layout,
                        &motion,
                        time,
                        index,
                        (x, y),
                    )
                });
                (hit, cursor)
            };
            let Some((index, _)) = hit else {
                let mut runtime = session.borrow_mut();
                if runtime.inline_text_edit.take().is_some() {
                    drop(runtime);
                    redraw();
                }
                return;
            };
            let cursor = cursor.unwrap_or_else(|| {
                session
                    .borrow()
                    .motion
                    .text_segments
                    .get(index)
                    .map_or(0, |segment| segment.text.len())
            });
            preview.set_focusable(true);
            preview.grab_focus();
            let mut runtime = session.borrow_mut();
            runtime.cancel_auto_preview();
            runtime.playing = false;
            runtime.last_tick = None;
            runtime.hover_time = None;
            runtime.hover_track = None;
            runtime.motion.selected_text = Some(index);
            runtime.motion.selected = None;
            runtime.inline_text_edit = Some(InlineTextEdit { index, cursor });
            runtime.inline_text_caret_visible = true;
            caret_blink.set(0);
            drop(runtime);
            super::super::show_motion_tool_page(&chrome, super::super::TEXT_PAGE);
            redraw();
        }
    });
    parts.shell.preview.add_controller(click);

    // Inline text editing keys are handled directly by the preview while a
    // title is being edited there. Escape or leaving focus commits the text.
    let key = gtk4::EventControllerKey::new();
    key.set_propagation_phase(gtk4::PropagationPhase::Capture);
    key.connect_key_pressed({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let request_live_preview = request_live_preview.clone();
        let caret_blink = caret_blink.clone();
        move |_, keyval, _, state| {
            use gtk4::gdk::{Key, ModifierType};
            use gtk4::glib::Propagation;
            let mut runtime = session.borrow_mut();
            let Some(edit) = runtime.inline_text_edit else {
                return Propagation::Proceed;
            };
            let Some(segment) = runtime.motion.text_segments.get(edit.index) else {
                runtime.inline_text_edit = None;
                drop(runtime);
                redraw();
                return Propagation::Stop;
            };
            let mut text = segment.text.clone();
            runtime.inline_text_caret_visible = true;
            caret_blink.set(0);
            let mut cursor = edit.cursor.min(text.len());
            while cursor > 0 && !text.is_char_boundary(cursor) {
                cursor -= 1;
            }
            let control = state.contains(ModifierType::CONTROL_MASK);
            let alt = state.contains(ModifierType::ALT_MASK);
            if control && matches!(keyval, Key::z | Key::Z | Key::y | Key::Y) {
                return Propagation::Proceed;
            }
            let mut changed = false;
            match keyval {
                Key::Escape => {
                    runtime.inline_text_edit = None;
                    drop(runtime);
                    redraw();
                    return Propagation::Stop;
                }
                Key::Tab => {
                    runtime.inline_text_edit = None;
                    drop(runtime);
                    redraw();
                    return Propagation::Proceed;
                }
                Key::Return | Key::KP_Enter => {
                    text.insert(cursor, '\n');
                    cursor += 1;
                    changed = true;
                }
                Key::BackSpace => {
                    if cursor > 0 {
                        let previous = text[..cursor]
                            .char_indices()
                            .next_back()
                            .map_or(0, |(index, _)| index);
                        text.replace_range(previous..cursor, "");
                        cursor = previous;
                        changed = true;
                    }
                }
                Key::Delete => {
                    if cursor < text.len() {
                        let next = text[cursor..]
                            .char_indices()
                            .nth(1)
                            .map_or(text.len(), |(index, _)| cursor + index);
                        text.replace_range(cursor..next, "");
                        changed = true;
                    }
                }
                Key::Left => {
                    if cursor > 0 {
                        cursor = text[..cursor]
                            .char_indices()
                            .next_back()
                            .map_or(0, |(index, _)| index);
                    }
                }
                Key::Right => {
                    if cursor < text.len() {
                        cursor = text[cursor..]
                            .char_indices()
                            .nth(1)
                            .map_or(text.len(), |(index, _)| cursor + index);
                    }
                }
                Key::Home => cursor = 0,
                Key::End => cursor = text.len(),
                Key::Up | Key::Down => {}
                _ => {
                    if !control && !alt {
                        if let Some(character) = keyval.to_unicode() {
                            if !character.is_control() {
                                text.insert(cursor, character);
                                cursor += character.len_utf8();
                                changed = true;
                            }
                        }
                    }
                }
            }
            if changed {
                runtime.begin_motion_edit();
                runtime.motion.selected_text = Some(edit.index);
                runtime.motion.set_selected_text_value(text);
            }
            runtime.inline_text_edit = Some(InlineTextEdit {
                index: edit.index,
                cursor,
            });
            drop(runtime);
            redraw();
            if changed {
                request_live_preview();
            }
            Propagation::Stop
        }
    });
    parts.shell.preview.add_controller(key);

    let focus = gtk4::EventControllerFocus::new();
    focus.connect_leave({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        move |_| {
            let mut runtime = session.borrow_mut();
            if runtime.inline_text_edit.take().is_some() {
                drop(runtime);
                redraw();
            }
        }
    });
    parts.shell.preview.add_controller(focus);
    parts.shell.preview.add_tick_callback({
        let session = session.runtime.clone();
        let caret_blink = caret_blink.clone();
        move |widget, clock| {
            let now = clock.frame_time();
            let Ok(mut runtime) = session.try_borrow_mut() else {
                return gtk4::glib::ControlFlow::Continue;
            };
            if runtime.inline_text_edit.is_none() {
                runtime.inline_text_caret_visible = true;
                caret_blink.set(0);
                return gtk4::glib::ControlFlow::Continue;
            }
            let last = caret_blink.get();
            if last == 0 {
                caret_blink.set(now);
            } else if now.saturating_sub(last) >= 530_000 {
                caret_blink.set(now);
                runtime.inline_text_caret_visible = !runtime.inline_text_caret_visible;
                drop(runtime);
                widget.queue_draw();
            }
            gtk4::glib::ControlFlow::Continue
        }
    });
    for (phase, button) in &parts.text.phase_buttons {
        let phase = *phase;
        let selected = parts.text.text_phase.clone();
        let redraw = redraw.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                selected.set(phase);
                redraw();
            }
        });
    }
    let edit_phase = {
        let runtime = session.runtime.clone();
        let phase = parts.text.text_phase.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let redraw = redraw.clone();
        let request = request_text_transition_preview.clone();
        Rc::new(move |change: &dyn Fn(&mut MotionTextSegment, u8, u8)| {
            if syncing.get() {
                return;
            }
            let mut runtime = runtime.borrow_mut();
            let index = runtime.motion.selected_text.unwrap_or(0);
            if runtime.motion.text_segments.get(index).is_none() {
                return;
            }
            runtime.begin_motion_edit();
            runtime.motion.selected_text = Some(index);
            runtime.motion.selected = None;
            let phase = phase.get();
            let line = &mut runtime.motion.text_segments[index];
            let target = if phase == 2 && line.format.mirror_enter_exit {
                0
            } else {
                phase
            };
            change(line, target, phase);
            let line = &runtime.motion.text_segments[index];
            let (from, duration) = text_phase_preview_span(line, phase, line.phase_duration(phase));
            runtime.preview_frame = None;
            drop(runtime);
            redraw();
            request(from, duration);
        })
    };
    let request_positioned_text_preview = {
        let runtime = session.runtime.clone();
        let phase = parts.text.text_phase.clone();
        let request = request_text_transition_preview.clone();
        Rc::new(move || {
            let span = runtime
                .borrow()
                .motion
                .selected_text_segment()
                .and_then(|line| positioned_text_preview_span(line, phase.get()));
            if let Some((start, duration)) = span {
                request(start, duration);
            }
        })
    };
    parts.text.text_mirror_switch.connect_toggled({
        let edit = edit_phase.clone();
        move |toggle| edit(&|line, _, _| line.format.mirror_enter_exit = toggle.is_active())
    });
    let gallery = &parts.text.gallery;
    for (scale, button) in &gallery.scale {
        let scale = *scale;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, phase, _| {
                    let movement = &mut line.format.movement[phase as usize];
                    movement.scale = scale;
                    if scale != TextScale::None && movement.strength == 0 {
                        movement.strength = 50;
                    }
                });
            }
        });
    }
    for (direction, button) in &gallery.direction {
        let direction = *direction;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, phase, _| {
                    let movement = &mut line.format.movement[phase as usize];
                    movement.direction = direction;
                    if direction != TextDirection::None && movement.strength == 0 {
                        movement.strength = 50;
                    }
                });
            }
        });
    }
    gallery.strength.connect_value_changed({
        let edit = edit_phase.clone();
        move |slider| {
            edit(&|line, phase, _| {
                line.format.movement[phase as usize].strength = slider.value().round() as u8
            })
        }
    });
    // Short ease-out on the GTK frame clock: the dragged group starts at the
    // position it was displayed at and every line settles into its committed
    // placement while the card reflow moves with it.
    let layout_ease_generation = Rc::new(Cell::new(0u64));
    let animate_layout = {
        let generation = layout_ease_generation.clone();
        let session = session.runtime.clone();
        let preview = parts.shell.preview.clone();
        let request = request_live_preview.clone();
        let replay = request_positioned_text_preview.clone();
        let active_drag = parts.text.text_drag.clone();
        move || {
            generation.set(generation.get().wrapping_add(1));
            let expected = generation.get();
            let generation = generation.clone();
            let session = session.clone();
            let preview = preview.clone();
            let request = request.clone();
            let replay = replay.clone();
            let active_drag = active_drag.clone();
            let (selected, playhead) = {
                let runtime = session.borrow();
                (runtime.motion.selected_text, runtime.motion.playhead)
            };
            let started = Cell::new(None);
            preview.add_tick_callback(move |widget, clock| {
                if generation.get() != expected {
                    return gtk4::glib::ControlFlow::Break;
                }
                let now = clock.frame_time();
                let start = started.get().unwrap_or_else(|| {
                    started.set(Some(now));
                    now
                });
                let elapsed = ((now - start).max(0) as f64) / 1_000_000.0;
                let progress = (elapsed / TEXT_LAYOUT_EASE_SECONDS).clamp(0.0, 1.0);
                let eased = progress * progress * (3.0 - 2.0 * progress);
                let mut runtime = session.borrow_mut();
                let mut animated = false;
                for text in &mut runtime.motion.text_segments {
                    if text.format.outside_from_anchor.is_none() {
                        continue;
                    }
                    animated = true;
                    text.format.outside_mix = eased;
                    if progress >= 1.0 {
                        text.format.outside_from_anchor = None;
                        text.format.outside_from_alignment = None;
                        text.format.outside_card_start = None;
                        text.format.outside_drag_offset = (0.0, 0.0);
                        text.format.outside_mix = 1.0;
                    }
                }
                if animated {
                    runtime.preview_content_gen = runtime.preview_content_gen.wrapping_add(1);
                }
                let replay_at_rest = progress >= 1.0
                    && active_drag.get().is_none()
                    && !runtime.playing
                    && runtime.motion.selected_text == selected
                    && runtime.motion.playhead == playhead;
                drop(runtime);
                if !animated {
                    return gtk4::glib::ControlFlow::Break;
                }
                request();
                widget.queue_draw();
                if progress >= 1.0 {
                    if replay_at_rest {
                        replay();
                    }
                    gtk4::glib::ControlFlow::Break
                } else {
                    gtk4::glib::ControlFlow::Continue
                }
            });
        }
    };
    // Hit-test only the newest pointer position per frame. The release
    // handler still resolves its exact coordinates before committing.
    let pending_point = Rc::new(Cell::new(None::<(f64, f64)>));
    parts.shell.preview.add_tick_callback({
        let active = parts.text.text_drag.clone();
        let session = session.runtime.clone();
        let pending_point = pending_point.clone();
        let last = Cell::new(0i64);
        move |widget, clock| {
            let now = clock.frame_time();
            let elapsed = (now - last.replace(now)).clamp(0, 50000) as f64 / 1_000_000.0;
            if let Some(mut drag) = active.get() {
                let previous = drag.target;
                if let Some((dx, dy)) = pending_point.take() {
                    if let Some(placement) = preview_placement_context(&session, widget) {
                        if let Ok(cr) = gtk4::cairo::Context::new(&placement.card) {
                            let runtime = session.borrow();
                            let time = super::super::preview::preview_time(&runtime);
                            drag.update(&cr, placement.layout, &runtime.motion, time, dx, dy);
                        }
                    }
                }
                let moving = drag.advance(elapsed);
                active.set(Some(drag));
                if moving || drag.target != previous {
                    widget.queue_draw();
                }
            }
            gtk4::glib::ControlFlow::Continue
        }
    });
    let pending = Rc::new(Cell::new(None));
    let drag = gtk4::GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let session = session.runtime.clone();
        let preview = parts.shell.preview.downgrade();
        let pending = pending.clone();
        let active = parts.text.text_drag.clone();
        let pending_point = pending_point.clone();
        move |gesture, x, y| {
            pending_point.set(None);
            pending.set(None);
            let Some(preview) = preview.upgrade() else {
                return;
            };
            let Some(placement) = preview_placement_context(&session, &preview) else {
                return;
            };
            let Ok(cr) = gtk4::cairo::Context::new(&placement.card) else {
                return;
            };
            let runtime = session.borrow();
            let time = super::super::preview::preview_time(&runtime);
            let hit = super::super::super::motion_render::TextDrag::begin(
                &cr,
                placement.layout,
                &runtime.motion,
                time,
                (x, y),
            );
            drop(runtime);
            if let Some(drag) = hit {
                // Show the stops on press, but leave a click available to the inspector.
                active.set(Some(drag));
                pending.set(Some(time));
                preview.queue_draw();
            } else {
                gesture.set_state(gtk4::EventSequenceState::Denied);
            }
        }
    });
    drag.connect_drag_update({
        let session = session.runtime.clone();
        let preview = parts.shell.preview.downgrade();
        let active = parts.text.text_drag.clone();
        let pending = pending.clone();
        move |gesture, dx, dy| {
            if active.get().is_none() || (pending.get().is_some() && dx.hypot(dy) < 4.0) {
                return;
            }
            let Some(preview) = preview.upgrade() else {
                return;
            };
            if let Some(time) = pending.take() {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                preview.set_focusable(true);
                preview.grab_focus();
                preview.set_cursor_from_name(Some("grabbing"));
                // Freeze the grabbed frame for the whole gesture, even if a
                // transition preview was still running when the press landed.
                let mut runtime = session.borrow_mut();
                runtime.cancel_auto_preview();
                runtime.playing = false;
                runtime.last_tick = None;
                runtime.preview_end = None;
                runtime.inline_text_edit = None;
                runtime.hover_time = None;
                runtime.hover_track = None;
                runtime.motion.playhead = time;
                preview.queue_draw();
            }
            pending_point.set(Some((dx, dy)));
        }
    });
    drag.connect_drag_end({
        let active = parts.text.text_drag.clone();
        let runtime = session.runtime.clone();
        let preview = parts.shell.preview.downgrade();
        let redraw = redraw.clone();
        let animate_layout = animate_layout.clone();
        move |_, dx, dy| {
            let click = pending.take().is_some();
            let Some(preview) = preview.upgrade() else {
                return;
            };
            let Some(mut current) = active.take() else {
                return;
            };
            preview.set_cursor_from_name(None);
            preview.queue_draw();
            if click {
                return;
            }
            let Some(placement) = preview_placement_context(&runtime, &preview) else {
                return;
            };
            let Ok(cr) = gtk4::cairo::Context::new(&placement.card) else {
                return;
            };
            let mut runtime = runtime.borrow_mut();
            let time = super::super::preview::preview_time(&runtime);
            current.update(&cr, placement.layout, &runtime.motion, time, dx, dy);
            settle_text_layout_animation(&mut runtime);
            runtime.begin_motion_command();
            runtime.preview_frame = None;
            runtime.motion.playhead = time;
            runtime.motion.selected_text = Some(current.index);
            runtime.motion.selected = None;
            runtime.inline_text_edit = None;
            for line in clip_lines(&mut runtime.motion) {
                let format = &mut line.format;
                // The title is already at its destination. Continue only the
                // card's remaining travel, without replaying the pointer delta.
                format.outside_from_anchor = Some(current.target.0);
                format.outside_from_alignment = Some(current.target.1);
                format.outside_drag_offset = (0.0, 0.0);
                format.outside_card_start = Some(current.card_offset);
                format.outside_mix = 0.0;
                (format.outside_anchor, format.outside_alignment) = current.target;
            }
            drop(runtime);
            animate_layout();
            redraw();
        }
    });
    drag.connect_cancel({
        let active = parts.text.text_drag.clone();
        move |gesture, _| {
            active.set(None);
            if let Some(widget) = gesture.widget() {
                widget.set_cursor_from_name(None);
                widget.queue_draw();
            }
        }
    });
    parts.shell.preview.add_controller(drag);
    for (anchor, button) in parts.text.text_anchor_buttons.iter().enumerate() {
        let session = session.runtime.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let animate_layout = animate_layout.clone();
        button.connect_toggled(move |button| {
            if syncing.get() || !button.is_active() {
                return;
            }
            let mut runtime = session.borrow_mut();
            settle_text_layout_animation(&mut runtime);
            let index = runtime.motion.selected_text.unwrap_or(0);
            runtime.begin_motion_edit();
            runtime.hover_time = None;
            runtime.hover_track = None;
            for text in clip_lines(&mut runtime.motion) {
                text.format.free_position = false;
                text.format.outside_from_anchor = Some(text.format.outside_anchor);
                text.format.outside_from_alignment = Some(text.format.outside_alignment);
                text.format.outside_drag_offset = (0.0, 0.0);
                text.format.outside_mix = 0.0;
                text.format.outside_anchor = anchor as u8;
                // Top and bottom anchors only centre along the edge; their
                // Start/Horizontal/End row stays hidden.
                if anchor % 2 == 1 {
                    text.format.outside_alignment = 1;
                }
            }
            // Inspector edits preview the settled text pose within its clip.
            if !runtime.playing {
                if let Some(text) = runtime.motion.text_segments.get(index) {
                    let pose = (text.start + 0.5).min((text.start + text.end) * 0.5);
                    runtime.motion.playhead = pose;
                }
            }
            drop(runtime);
            animate_layout();
        });
    }
    for (alignment, button) in parts.text.text_direction_buttons.iter().enumerate() {
        let runtime = session.runtime.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let request = request_live_preview.clone();
        let request_positioned_text_preview = request_positioned_text_preview.clone();
        button.connect_toggled(move |button| {
            if syncing.get() || !button.is_active() {
                return;
            }
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_edit();
            for text in clip_lines(&mut runtime.motion) {
                text.format.outside_alignment = alignment as u8;
            }
            drop(runtime);
            request();
            request_positioned_text_preview();
        });
    }
    connect_text_value(
        &parts.text.text_gap_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| {
            for text in clip_lines(motion) {
                text.format.outside_gap = value;
            }
        },
    );
    parts.text.text_add_btn.connect_clicked({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        move |_| {
            {
                let mut runtime = session.borrow_mut();
                let playhead = runtime.motion.playhead;
                runtime.begin_motion_edit();
                runtime.motion.add_text_at(playhead);
            }
            redraw();
        }
    });
    for (index, view) in parts.text.text_views.iter().enumerate() {
        // Both surfaces use the same segment and UTF-8 byte cursor. GTK
        // reports character offsets, so measure the prefix in bytes.
        let focus = gtk4::EventControllerFocus::new();
        focus.connect_enter({
            let session = session.runtime.clone();
            let redraw = redraw.clone();
            let buffer = view.buffer();
            let syncing = parts.shared.inspector_syncing.clone();
            let caret_blink = caret_blink.clone();
            move |_| {
                if syncing.get() {
                    return;
                }
                let mut runtime = session.borrow_mut();
                let Some(index) = runtime.motion.text_group_indices().nth(index) else {
                    return;
                };
                runtime.cancel_auto_preview();
                runtime.playing = false;
                runtime.last_tick = None;
                runtime.hover_time = None;
                runtime.hover_track = None;
                runtime.motion.selected_text = Some(index);
                runtime.motion.selected = None;
                let line = &runtime.motion.text_segments[index];
                let pose =
                    (line.start + line.entrance_seconds()).min((line.start + line.end) * 0.5);
                if runtime.motion.playhead < pose || runtime.motion.playhead >= line.end {
                    runtime.motion.playhead = pose;
                }
                runtime.inline_text_edit = Some(InlineTextEdit {
                    index,
                    cursor: buffer_cursor_bytes(&buffer),
                });
                runtime.inline_text_caret_visible = true;
                caret_blink.set(0);
                drop(runtime);
                redraw();
            }
        });
        focus.connect_leave({
            let session = session.runtime.clone();
            let preview = parts.shell.preview.downgrade();
            move |_| {
                if let Ok(mut runtime) = session.try_borrow_mut() {
                    runtime.inline_text_edit = None;
                    if let Some(preview) = preview.upgrade() {
                        preview.queue_draw();
                    }
                }
            }
        });
        view.add_controller(focus);
        view.buffer().connect_cursor_position_notify({
            let session = session.runtime.clone();
            let syncing = parts.shared.inspector_syncing.clone();
            let view = view.downgrade();
            let preview = parts.shell.preview.downgrade();
            let caret_blink = caret_blink.clone();
            move |buffer| {
                if syncing.get() || !view.upgrade().is_some_and(|view| view.has_focus()) {
                    return;
                }
                let mut runtime = session.borrow_mut();
                if let Some(edit) = runtime.inline_text_edit.as_mut() {
                    edit.cursor = buffer_cursor_bytes(buffer);
                    runtime.inline_text_caret_visible = true;
                    caret_blink.set(0);
                    if let Some(preview) = preview.upgrade() {
                        preview.queue_draw();
                    }
                }
            }
        });
        view.buffer().connect_changed({
            let session = session.runtime.clone();
            let redraw = redraw.clone();
            let request_live_preview = request_live_preview.clone();
            let syncing = parts.shared.inspector_syncing.clone();
            move |buffer| {
                if syncing.get() {
                    return;
                }
                let text = buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .to_string();
                {
                    let mut runtime = session.borrow_mut();
                    runtime.begin_motion_edit();
                    let Some(index) = runtime.motion.text_group_indices().nth(index) else {
                        return;
                    };
                    runtime.motion.selected_text = Some(index);
                    runtime.motion.selected = None;
                    runtime.motion.set_selected_text_value(text);
                    runtime.inline_text_edit = Some(InlineTextEdit {
                        index,
                        cursor: buffer_cursor_bytes(buffer),
                    });
                }
                redraw();
                request_live_preview();
            }
        });
    }
    parts.text.text_new_btn.connect_clicked({
        let picker = parts.text.text_font_picker.clone();
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        move |_| {
            {
                let mut runtime = session.borrow_mut();
                if runtime.motion.text_group_indices().count() >= 3 {
                    return;
                }

                let used: Vec<_> = runtime
                    .motion
                    .text_group_indices()
                    .map(|i| runtime.motion.text_segments[i].format.font_family.as_str())
                    .collect();
                let family = picker.contrasting_family(&used);
                runtime.begin_motion_edit();
                if runtime.motion.add_text_line().is_some() {
                    runtime.motion.set_selected_text_font_family(family);
                }
            }
            redraw();
        }
    });

    parts.text.text_font_picker.connect_changed({
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let word_selection = word_selection.clone();
        move |family| {
            if syncing.get() {
                return;
            }
            let words = word_selection.borrow().clone();
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                if words.is_empty() {
                    runtime.motion.set_selected_text_font_family(family);
                } else {
                    runtime.motion.edit_selected_text_words(&words, |style| {
                        style.font_family = Some(family.clone());
                    });
                }
            }
            request_live_preview();
        }
    });

    connect_text_toggle(
        &parts.text.text_bold_btn,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        {
            let word_selection = word_selection.clone();
            move |motion, active| {
                let words = word_selection.borrow().clone();
                if words.is_empty() {
                    motion.set_selected_text_bold(active);
                } else {
                    motion.edit_selected_text_words(&words, |style| {
                        style.bold = Some(active);
                        style.weight = Some(if active { 700 } else { 400 });
                    });
                }
            }
        },
    );
    connect_text_toggle(
        &parts.text.text_italic_btn,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        {
            let word_selection = word_selection.clone();
            move |motion, active| {
                let words = word_selection.borrow().clone();
                if words.is_empty() {
                    motion.set_selected_text_italic(active);
                } else {
                    motion.edit_selected_text_words(&words, |style| style.italic = Some(active));
                }
            }
        },
    );
    connect_text_toggle(
        &parts.text.text_shadow_btn,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        {
            let word_selection = word_selection.clone();
            move |motion, active| {
                let words = word_selection.borrow().clone();
                if words.is_empty() {
                    motion.set_selected_text_shadow(active);
                } else {
                    motion.edit_selected_text_words(&words, |style| style.shadow = Some(active));
                }
            }
        },
    );

    parts.text.text_color_picker.connect_changed({
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let redraw = redraw.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let word_selection = word_selection.clone();
        move |(red, green, blue)| {
            if syncing.get() {
                return;
            }
            let words = word_selection.borrow().clone();
            let rgb = [
                f64::from(red) / 255.0,
                f64::from(green) / 255.0,
                f64::from(blue) / 255.0,
            ];
            let mut runtime = session.borrow_mut();
            if words.is_empty() {
                let alpha = runtime
                    .motion
                    .selected_text_segment()
                    .map(|segment| segment.format.color[3])
                    .unwrap_or(1.0);
                runtime.begin_motion_edit();
                runtime
                    .motion
                    .set_selected_text_color([rgb[0], rgb[1], rgb[2], alpha]);
            } else {
                runtime.begin_motion_edit();
                runtime
                    .motion
                    .edit_selected_text_words(&words, |style| style.color = Some(rgb));
            }
            drop(runtime);
            request_live_preview();
            redraw();
        }
    });
    parts.text.text_bold_btn.connect_toggled({
        let redraw = redraw.clone();
        move |_| redraw()
    });
    for (weight, button) in &parts.text.text_weight_buttons {
        let weight = *weight;
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let redraw = redraw.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let word_selection = word_selection.clone();
        button.connect_toggled(move |button| {
            if syncing.get() || !button.is_active() {
                return;
            }
            let words = word_selection.borrow().clone();
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                if words.is_empty() {
                    runtime.motion.set_selected_text_weight(weight);
                } else {
                    runtime.motion.edit_selected_text_words(&words, |style| {
                        style.weight = Some(weight);
                        style.bold = Some(weight >= 700);
                    });
                }
            }
            request_live_preview();
            redraw();
        });
    }

    connect_text_value(
        &parts.text.text_opacity_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| motion.set_selected_text_opacity(value / 100.0),
    );
    connect_text_value(
        &parts.text.text_width_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| {
            let wrap_width = if value <= 0.0 {
                0.0
            } else {
                value.max(crate::recording::editor::model::MIN_MOTION_TEXT_WIDTH)
            };
            for text in clip_lines(motion) {
                text.format.wrap_width = wrap_width;
            }
        },
    );
    for (rgb, button) in &parts.text.text_color_swatches {
        let rgb = *rgb;
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let redraw = redraw.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let word_selection = word_selection.clone();
        button.connect_clicked(move |_| {
            if syncing.get() {
                return;
            }
            let words = word_selection.borrow().clone();
            let mut runtime = session.borrow_mut();
            if words.is_empty() {
                let alpha = runtime
                    .motion
                    .selected_text_segment()
                    .map(|segment| segment.format.color[3])
                    .unwrap_or(1.0);
                runtime.begin_motion_edit();
                runtime
                    .motion
                    .set_selected_text_color([rgb[0], rgb[1], rgb[2], alpha]);
            } else {
                runtime.begin_motion_edit();
                runtime
                    .motion
                    .edit_selected_text_words(&words, |style| style.color = Some(rgb));
            }
            drop(runtime);
            request_live_preview();
            redraw();
        });
    }
    parts.text.text_size_slider.connect_value_changed({
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let redraw = redraw.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let word_selection = word_selection.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            let words = word_selection.borrow().clone();
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                if words.is_empty() {
                    runtime.motion.set_selected_text_size(value);
                } else {
                    runtime.motion.set_selected_text_words_size(&words, value);
                }
            }
            request_live_preview();
            redraw();
        }
    });
    parts.text.text_size_all_slider.connect_value_changed({
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let redraw = redraw.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider
                .value()
                .clamp(MIN_MOTION_TEXT_SIZE, MAX_MOTION_TEXT_SIZE);
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                for text in clip_lines(&mut runtime.motion) {
                    text.size = value;
                }
            }
            request_live_preview();
            redraw();
        }
    });
    connect_text_value(
        &parts.text.text_line_spacing_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| motion.set_selected_text_line_spacing(value),
    );
    parts
        .text
        .text_letter_spacing_slider
        .connect_value_changed({
            let session = session.runtime.clone();
            let request_live_preview = request_live_preview.clone();
            let syncing = parts.shared.inspector_syncing.clone();
            let word_selection = word_selection.clone();
            move |slider| {
                if syncing.get() {
                    return;
                }
                let value = slider.value().clamp(
                    MIN_MOTION_TEXT_LETTER_SPACING,
                    MAX_MOTION_TEXT_LETTER_SPACING,
                );
                let words = word_selection.borrow().clone();
                {
                    let mut runtime = session.borrow_mut();
                    runtime.begin_motion_edit();
                    if words.is_empty() {
                        runtime.motion.set_selected_text_letter_spacing(value);
                    } else {
                        runtime.motion.edit_selected_text_words(&words, |style| {
                            style.letter_spacing = Some(value)
                        });
                    }
                }
                request_live_preview();
            }
        });
    connect_text_value(
        &parts.text.text_rotation_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| motion.set_selected_text_rotation(value),
    );
    connect_text_value(
        &parts.text.text_outline_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| motion.set_selected_text_outline_width(value),
    );

    for (alignment, button) in &parts.text.text_alignment_buttons {
        let alignment = *alignment;
        button.connect_toggled({
            let session = session.runtime.clone();
            let request_live_preview = request_live_preview.clone();
            let syncing = parts.shared.inspector_syncing.clone();
            move |button| {
                if syncing.get() || !button.is_active() {
                    return;
                }
                {
                    let mut runtime = session.borrow_mut();
                    runtime.begin_motion_edit();
                    for text in clip_lines(&mut runtime.motion) {
                        text.format.alignment = alignment;
                    }
                }
                request_live_preview();
            }
        });
    }

    for (space, button) in &parts.text.text_attach_buttons {
        let space = *space;
        button.connect_toggled({
            let session = session.runtime.clone();
            let preview = parts.shell.preview.clone();
            let text_pos_pad = parts.text.text_pos_pad.clone();
            let text_pos_readout = parts.text.text_pos_readout.clone();
            let request_live_preview = request_live_preview.clone();
            let syncing = parts.shared.inspector_syncing.clone();
            move |button| {
                if syncing.get() || !button.is_active() {
                    return;
                }
                let Some(context) = preview_placement_context(&session, &preview) else {
                    return;
                };
                let (pos_x, pos_y) = {
                    let runtime = session.borrow();
                    let Some(segment) = runtime.motion.selected_text_segment() else {
                        return;
                    };
                    let Some((anchor_x, anchor_y)) = context.anchor_view_point(segment) else {
                        return;
                    };
                    let mut target = segment.clone();
                    target.annotation_coordinate_space = space;
                    let Some(position) = context.position_at(&target, anchor_x, anchor_y) else {
                        return;
                    };
                    position
                };
                {
                    let mut runtime = session.borrow_mut();
                    runtime.begin_motion_edit();
                    runtime
                        .motion
                        .set_selected_text_attachment(space, pos_x, pos_y);
                }
                syncing.set(true);
                text_pos_pad.set_attachment(space.is_canvas());
                text_pos_pad.set_text_pos(pos_x, pos_y);
                text_pos_readout
                    .set_label(&super::super::build::motion_text_pos_readout(pos_x, pos_y));
                syncing.set(false);
                request_live_preview();
            }
        });
    }

    parts.text.text_transition_slider.connect_value_changed({
        let edit = edit_phase.clone();
        move |slider| {
            let seconds = slider.value() / 1000.0;
            edit(&|line, phase, _| match phase {
                1 => line.format.emphasis_duration = seconds,
                2 => line.format.exit_duration = seconds,
                _ => {
                    line.transition_duration = seconds;
                    line.typewriter_time = seconds;
                }
            });
        }
    });
    parts.text.text_typewriter_slider.connect_value_changed({
        let session = session.runtime.clone();
        let request_text_transition_preview = request_text_transition_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = (slider.value() / 1000.0).max(0.0);
            let entrance = {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_text_typewriter_time(value);
                runtime
                    .motion
                    .selected_text_segment()
                    .map(|segment| (segment.start, segment.entrance_seconds()))
            };
            if let Some((start, entrance_seconds)) = entrance {
                request_text_transition_preview(start, entrance_seconds);
            }
        }
    });

    for (animation, button) in parts
        .text
        .text_anim_buttons
        .iter()
        .map(|(_, animation, button)| (animation, button))
    {
        let animation = *animation;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, _, phase| {
                    let was_mirrored = line.format.mirror_enter_exit;
                    let previous_emphasis = line.format.emphasis_animation;
                    if phase == 2 {
                        line.format.mirror_enter_exit = false;
                    }
                    match phase {
                        1 => line.format.emphasis_animation = animation,
                        2 => line.format.exit_animation = animation,
                        _ => line.animation = animation,
                    }
                    if animation != MotionTextAnimation::None {
                        let existing = match phase {
                            1 => line.phase_scope(1),
                            2 if was_mirrored => line.scope,
                            2 => line.phase_scope(2),
                            _ => line.scope,
                        };
                        let scope = if animation.supports_scope_in_phase(phase, existing) {
                            existing
                        } else {
                            animation.default_scope_for_phase(phase)
                        };
                        match phase {
                            1 => line.format.emphasis_scope = Some(scope),
                            2 => line.format.exit_scope = Some(scope),
                            _ => line.scope = scope,
                        }
                        if phase == 1 {
                            if let Some(period) = animation.emphasis_loop_period() {
                                let previous_default = previous_emphasis.emphasis_loop_period();
                                if previous_default.is_none()
                                    || (line.format.emphasis_duration
                                        - previous_default.unwrap_or_default())
                                    .abs()
                                        < 1e-6
                                {
                                    line.format.emphasis_duration = period;
                                }
                            }
                        }
                    }
                });
            }
        });
    }
    for (scope, button) in &parts.text.text_scope_buttons {
        let scope = *scope;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, target, _| line.set_phase_scope(target, scope));
            }
        });
    }

    parts.text.text_pos_pad.connect_value_changed({
        let session = session.runtime.clone();
        let text_pos_readout = parts.text.text_pos_readout.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |pos_x, pos_y| {
            if syncing.get() {
                return;
            }
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_text_pos(pos_x, pos_y);
            }
            text_pos_readout.set_label(&super::super::build::motion_text_pos_readout(pos_x, pos_y));
            request_live_preview();
        }
    });
}

/// The preview's render geometry for the selected title, or `None` while the
/// card or a selection is missing.
fn preview_placement_context(
    session: &Rc<RefCell<MotionRuntime>>,
    preview: &gtk4::DrawingArea,
) -> Option<TextPlacementContext> {
    let width = f64::from(preview.allocated_width().max(1));
    let height = f64::from(preview.allocated_height().max(1));
    let runtime = session.borrow();
    let card = runtime.card.clone()?;
    let time = super::super::preview::preview_time(&runtime);
    let layout = super::super::super::motion_render::motion_preview_card_layout(
        &card,
        width,
        height,
        &super::super::preview::preview_motion(&runtime),
        time,
    );
    let context = TextPlacementContext { card, layout };
    Some(context)
}

fn connect_text_value(
    slider: &FillSlider,
    syncing: &Rc<Cell<bool>>,
    session: &Rc<RefCell<MotionRuntime>>,
    request_live_preview: &RequestLivePreview,
    apply: impl Fn(&mut MotionState, f64) + 'static,
) {
    slider.connect_value_changed({
        let session = session.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                apply(&mut runtime.motion, value);
            }
            request_live_preview();
        }
    });
}

fn connect_text_toggle(
    button: &gtk4::ToggleButton,
    syncing: &Rc<Cell<bool>>,
    session: &Rc<RefCell<MotionRuntime>>,
    request_live_preview: &RequestLivePreview,
    apply: impl Fn(&mut MotionState, bool) + 'static,
) {
    button.connect_toggled({
        let session = session.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = syncing.clone();
        move |button| {
            if syncing.get() {
                return;
            }
            let active = button.is_active();
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                apply(&mut runtime.motion, active);
            }
            request_live_preview();
        }
    });
}
