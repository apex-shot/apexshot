use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::recording::editor::model::{
    sanitize_motion_text_free_center, MotionState, MotionTextSegment, TextDirection, TextScale,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;

use super::super::{MotionModeParts, MotionRuntime, MotionSession};
use super::{Redraw, RequestLivePreview, RequestTextTransitionPreview};

const TEXT_LAYOUT_EASE_SECONDS: f64 = 0.18;

/// Commit any in-flight placement ease at its destination so a new gesture
/// starts from the geometry the user already sees stored.
fn settle_text_layout_animation(runtime: &mut MotionRuntime) {
    let mut settled = false;
    for text in &mut runtime.motion.text_segments {
        if text.format.outside_from_anchor.is_none()
            && text.format.outside_from_free_center.is_none()
        {
            continue;
        }
        text.format.outside_from_anchor = None;
        text.format.outside_from_alignment = None;
        text.format.outside_from_free_center = None;
        text.format.outside_drag_offset = (0.0, 0.0);
        text.format.outside_mix = 1.0;
        settled = true;
    }
    if settled {
        runtime.preview_content_gen = runtime.preview_content_gen.wrapping_add(1);
    }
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
    let click = gtk4::GestureClick::new();
    click.set_button(1);
    click.connect_pressed({
        let session = session.runtime.clone();
        let preview = parts.shell.preview.downgrade();
        let fields = parts.text.text_views.clone();
        let redraw = redraw.clone();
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
            let mut runtime = session.borrow_mut();
            let time = super::super::preview::preview_time(&runtime);
            let Some((index, _)) = super::super::super::motion_render::hovered_text(
                &cr,
                placement.layout,
                &runtime.motion,
                time,
                (x, y),
            ) else {
                return;
            };
            runtime.motion.selected_text = Some(index);
            runtime.motion.selected = None;
            let field = runtime.motion.text_group_indices().position(|i| i == index);
            drop(runtime);
            super::super::show_motion_tool_page(&chrome, super::super::TEXT_PAGE);
            redraw();
            if let Some(view) = field.and_then(|i| fields.get(i)) {
                if view.is_mapped() {
                    view.grab_focus();
                }
            }
        }
    });
    parts.shell.preview.add_controller(click);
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
    for (preset, button) in &parts.text.gallery.presets {
        let preset = *preset;
        let runtime = session.runtime.clone();
        let redraw = redraw.clone();
        button.connect_clicked(move |_| {
            let mut runtime = runtime.borrow_mut();
            let index = runtime.motion.selected_text.unwrap_or(0);
            let segments = &runtime.motion.text_segments;
            let Some(text) = segments.get(index) else {
                return;
            };
            let (start, end) = (text.start, text.end);
            let group = |s: &MotionTextSegment| s.start == start && s.end == end;
            let source: Vec<_> = segments.iter().filter(|s| group(s)).cloned().collect();
            let lines = preset.lines(&source);
            let first = segments.iter().position(group).unwrap_or(index);
            runtime.begin_motion_command();
            runtime.motion.text_segments.retain(|s| !group(s));
            runtime.motion.text_segments.splice(first..first, lines);
            runtime.motion.selected_text = Some(first);
            if runtime.motion.playhead <= start || runtime.motion.playhead >= end {
                runtime.motion.playhead = (start + end) * 0.5;
            }
            runtime.motion.selected = None;
            runtime.preview_frame = None;
            drop(runtime);
            redraw();
        });
    }
    let edit_phase = {
        let runtime = session.runtime.clone();
        let phase = parts.text.text_phase.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let redraw = redraw.clone();
        let request = request_text_transition_preview.clone();
        Rc::new(move |change: &dyn Fn(&mut MotionTextSegment, u8)| {
            if syncing.get() {
                return;
            }
            let mut runtime = runtime.borrow_mut();
            let index = runtime.motion.selected_text.unwrap_or(0);
            let Some(text) = runtime.motion.text_segments.get(index) else {
                return;
            };
            let (start, end) = (text.start, text.end);
            runtime.begin_motion_edit();
            runtime.motion.selected_text = Some(index);
            runtime.motion.selected = None;
            let phase = phase.get();
            for line in &mut runtime.motion.text_segments {
                if line.start == start && line.end == end {
                    let target = if phase == 2 && line.format.mirror_enter_exit {
                        0
                    } else {
                        phase
                    };
                    change(line, target);
                }
            }
            let duration = runtime.motion.text_segments[index].phase_duration(phase);
            let from = match phase {
                1 => (start + end - duration) * 0.5,
                2 => end - duration,
                _ => start,
            };
            runtime.preview_frame = None;
            drop(runtime);
            redraw();
            request(from, duration);
        })
    };
    parts.text.text_mirror_switch.connect_active_notify({
        let edit = edit_phase.clone();
        move |switch| edit(&|line, _| line.format.mirror_enter_exit = switch.is_active())
    });
    let gallery = &parts.text.gallery;
    for (scale, button) in &gallery.scale {
        let scale = *scale;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, phase| {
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
                edit(&|line, phase| {
                    let movement = &mut line.format.movement[phase as usize];
                    movement.direction = direction;
                    if direction != TextDirection::None && movement.strength == 0 {
                        movement.strength = 50;
                    }
                });
            }
        });
    }
    for (order, button) in &gallery.order {
        let order = *order;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, phase| line.format.movement[phase as usize].order = order);
            }
        });
    }
    gallery.strength.connect_value_changed({
        let edit = edit_phase.clone();
        move |slider| {
            edit(&|line, phase| {
                line.format.movement[phase as usize].strength = slider.value().round() as u8
            })
        }
    });
    gallery.stagger.connect_value_changed({
        let edit = edit_phase.clone();
        move |slider| {
            edit(&|line, phase| {
                line.format.movement[phase as usize].stagger_ms = slider.value().round() as u16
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
        move || {
            generation.set(generation.get().wrapping_add(1));
            let expected = generation.get();
            let generation = generation.clone();
            let session = session.clone();
            let preview = preview.clone();
            let request = request.clone();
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
                let eased = 1.0 - (1.0 - progress).powi(3);
                let mut runtime = session.borrow_mut();
                let mut animated = false;
                for text in &mut runtime.motion.text_segments {
                    if text.format.outside_from_anchor.is_none()
                        && text.format.outside_from_free_center.is_none()
                    {
                        continue;
                    }
                    animated = true;
                    text.format.outside_mix = eased;
                    if progress >= 1.0 {
                        text.format.outside_from_anchor = None;
                        text.format.outside_from_alignment = None;
                        text.format.outside_from_free_center = None;
                        text.format.outside_drag_offset = (0.0, 0.0);
                        text.format.outside_mix = 1.0;
                    }
                }
                if animated {
                    runtime.preview_content_gen = runtime.preview_content_gen.wrapping_add(1);
                }
                drop(runtime);
                if !animated {
                    return gtk4::glib::ControlFlow::Break;
                }
                request();
                widget.queue_draw();
                if progress >= 1.0 {
                    gtk4::glib::ControlFlow::Break
                } else {
                    gtk4::glib::ControlFlow::Continue
                }
            });
        }
    };
    // Ease the floating title toward the pointer on the display clock.
    // Hit testing still uses the exact pointer, even on a fast release.
    parts.shell.preview.add_tick_callback({
        let active = parts.text.text_drag.clone();
        let last = Cell::new(0i64);
        move |widget, clock| {
            let now = clock.frame_time();
            let elapsed = now - last.replace(now);
            if let Some(mut drag) = active.get() {
                let dx = drag.point.0 - drag.displayed.0;
                let dy = drag.point.1 - drag.displayed.1;
                if dx != 0.0 || dy != 0.0 {
                    let mix = if dx.hypot(dy) < 0.3 {
                        1.0
                    } else {
                        1.0 - (-(elapsed as f64) / 30000.0).exp()
                    };
                    drag.displayed.0 += dx * mix;
                    drag.displayed.1 += dy * mix;
                    active.set(Some(drag));
                    widget.queue_draw();
                }
            }
            gtk4::glib::ControlFlow::Continue
        }
    });
    let drag = gtk4::GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let runtime = session.runtime.clone();
        let preview = parts.shell.preview.downgrade();
        let active = parts.text.text_drag.clone();
        move |gesture, x, y| {
            active.set(None);
            let Some(preview) = preview.upgrade() else {
                return;
            };
            {
                // A new grab starts from the committed pose, never from a
                // mid-flight ease.
                let mut runtime = runtime.borrow_mut();
                settle_text_layout_animation(&mut runtime);
            }
            let Some(placement) = preview_placement_context(&runtime, &preview) else {
                return;
            };
            let Ok(cr) = gtk4::cairo::Context::new(&placement.card) else {
                return;
            };
            let runtime = runtime.borrow();
            let time = super::super::preview::preview_time(&runtime);
            if super::super::super::motion_render::hovered_text(
                &cr,
                placement.layout,
                &runtime.motion,
                time,
                (x, y),
            )
            .is_none()
            {
                gesture.set_state(gtk4::EventSequenceState::Denied);
                return;
            }
            active.set(Some(super::super::super::motion_render::TextDrag {
                origin: (x, y),
                point: (x, y),
                displayed: (x, y),
            }));
            preview.set_cursor_from_name(Some("grabbing"));
        }
    });
    drag.connect_drag_update({
        let active = parts.text.text_drag.clone();
        move |gesture, dx, dy| {
            let Some(mut current) = active.get() else {
                return;
            };
            current.point = (current.origin.0 + dx, current.origin.1 + dy);
            active.set(Some(current));
            if let Some(widget) = gesture.widget() {
                widget.queue_draw();
            }
        }
    });
    drag.connect_drag_end({
        let active = parts.text.text_drag.clone();
        let runtime = session.runtime.clone();
        let preview = parts.shell.preview.downgrade();
        let redraw = redraw.clone();
        let animate_layout = animate_layout.clone();
        move |_, dx, dy| {
            let Some(mut current) = active.take() else {
                return;
            };
            let Some(preview) = preview.upgrade() else {
                return;
            };
            preview.set_cursor_from_name(None);
            preview.queue_draw();
            if dx.hypot(dy) < 4.0 {
                return;
            }
            let Some(placement) = preview_placement_context(&runtime, &preview) else {
                return;
            };
            current.point = (current.origin.0 + dx, current.origin.1 + dy);
            let target = current.destination(placement.layout);
            let offset = current.offset(placement.layout);
            let Ok(cr) = gtk4::cairo::Context::new(&placement.card) else {
                return;
            };
            let (time, free_center) = {
                let runtime = runtime.borrow();
                let time = super::super::preview::preview_time(&runtime);
                (
                    time,
                    current.free_center(&cr, placement.layout, &runtime.motion, time),
                )
            };
            if target.is_none() && free_center.is_none() {
                return;
            }
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_command();
            runtime.motion.playhead = time;
            for line in &mut runtime.motion.text_segments {
                if line.is_disabled
                    || line.text.trim().is_empty()
                    || time < line.start
                    || time > line.end
                {
                    continue;
                }
                let from_free = sanitize_motion_text_free_center(line.format.outside_free_center);
                if from_free.is_some() {
                    line.format.outside_from_free_center = from_free;
                    // Keep the source anchor so the free block is measured at
                    // its previous width while a snap eases in.
                    line.format.outside_from_anchor = Some(line.format.outside_anchor);
                } else {
                    line.format.outside_from_free_center = None;
                    line.format.outside_from_anchor = Some(line.format.outside_anchor);
                }
                line.format.outside_from_alignment =
                    from_free.is_none().then_some(line.format.outside_alignment);
                line.format.outside_drag_offset = offset;
                line.format.outside_mix = 0.0;
                match target {
                    Some((anchor, align)) => {
                        line.format.outside_anchor = anchor;
                        line.format.outside_alignment = align;
                        line.format.outside_free_center = None;
                    }
                    None => line.format.outside_free_center = free_center,
                }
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
            let from = runtime
                .motion
                .text_segments
                .first()
                .map_or(0, |s| s.format.outside_anchor);
            runtime.begin_motion_edit();
            runtime.hover_time = None;
            runtime.hover_track = None;
            for text in &mut runtime.motion.text_segments {
                let from_free = sanitize_motion_text_free_center(text.format.outside_free_center);
                text.format.outside_from_free_center = from_free;
                // An anchored source and a free source both keep the anchor
                // their block width was measured with.
                text.format.outside_from_anchor = Some(from);
                text.format.outside_from_alignment = None;
                text.format.outside_drag_offset = (0.0, 0.0);
                text.format.outside_mix = 0.0;
                text.format.outside_anchor = anchor as u8;
                // Choosing an edge leaves free placement behind.
                text.format.outside_free_center = None;
            }
            // Inspector edits preview the settled text pose within its clip.
            if !runtime.playing {
                if let Some(text) = runtime.motion.text_segments.first() {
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
        button.connect_toggled(move |button| {
            if syncing.get() || !button.is_active() {
                return;
            }
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_edit();
            for text in &mut runtime.motion.text_segments {
                text.format.outside_alignment = alignment as u8;
            }
            drop(runtime);
            request();
        });
    }
    connect_text_value(
        &parts.text.text_gap_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| {
            for text in &mut motion.text_segments {
                text.format.outside_gap = value;
            }
        },
    );
    parts.text.text_add_btn.connect_clicked({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let request_text_transition_preview = request_text_transition_preview.clone();
        move |_| {
            let new_text = {
                let mut runtime = session.borrow_mut();
                let playhead = runtime.motion.playhead;
                runtime.begin_motion_edit();
                runtime.motion.add_text_at(playhead).and_then(|index| {
                    runtime
                        .motion
                        .text_segments
                        .get(index)
                        .map(|s| (s.start, s.entrance_seconds()))
                })
            };
            redraw();
            if let Some((start, entrance_seconds)) = new_text {
                request_text_transition_preview(start, entrance_seconds);
            }
        }
    });
    for (index, view) in parts.text.text_views.iter().enumerate() {
        view.buffer().connect_changed({
            let gallery = parts.text.gallery.clone();
            let session = session.runtime.clone();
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
                    runtime.motion.set_selected_text_value(text);
                    gallery.refresh(&runtime.motion.text_segments, index);
                }
                request_live_preview();
            }
        });
    }
    parts.text.text_new_btn.connect_clicked({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let request_text_transition_preview = request_text_transition_preview.clone();
        move |_| {
            let new_text = {
                let mut runtime = session.borrow_mut();
                if runtime.motion.text_group_indices().count() >= 3 {
                    return;
                }

                runtime.begin_motion_edit();
                runtime.motion.add_text_line().and_then(|index| {
                    runtime
                        .motion
                        .text_segments
                        .get(index)
                        .map(|s| (s.start, s.entrance_seconds()))
                })
            };
            redraw();
            if let Some((start, entrance_seconds)) = new_text {
                request_text_transition_preview(start, entrance_seconds);
            }
        }
    });

    parts.text.text_font_picker.connect_changed({
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |family| {
            if syncing.get() {
                return;
            }
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_text_font_family(family);
            }
            request_live_preview();
        }
    });

    connect_text_toggle(
        &parts.text.text_bold_btn,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, active| motion.set_selected_text_bold(active),
    );
    connect_text_toggle(
        &parts.text.text_italic_btn,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, active| motion.set_selected_text_italic(active),
    );
    connect_text_toggle(
        &parts.text.text_shadow_btn,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, active| motion.set_selected_text_shadow(active),
    );

    parts.text.text_color_picker.connect_changed({
        let session = session.runtime.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |(red, green, blue)| {
            if syncing.get() {
                return;
            }
            let mut runtime = session.borrow_mut();
            let alpha = runtime
                .motion
                .selected_text_segment()
                .map(|segment| segment.format.color[3])
                .unwrap_or(1.0);
            runtime.begin_motion_edit();
            runtime.motion.set_selected_text_color([
                f64::from(red) / 255.0,
                f64::from(green) / 255.0,
                f64::from(blue) / 255.0,
                alpha,
            ]);
            drop(runtime);
            request_live_preview();
        }
    });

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
            for text in &mut motion.text_segments {
                text.format.wrap_width = value;
            }
        },
    );
    connect_text_value(
        &parts.text.text_size_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| motion.set_selected_text_size(value),
    );
    connect_text_value(
        &parts.text.text_line_spacing_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| motion.set_selected_text_line_spacing(value),
    );
    connect_text_value(
        &parts.text.text_letter_spacing_slider,
        &parts.shared.inspector_syncing,
        &session.runtime,
        &request_live_preview,
        |motion, value| motion.set_selected_text_letter_spacing(value),
    );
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
                    runtime.motion.set_selected_text_alignment(alignment);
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
            edit(&|line, phase| match phase {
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

    for (animation, button) in &parts.text.text_anim_buttons {
        let animation = *animation;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, phase| match phase {
                    1 => line.format.emphasis_animation = animation,
                    2 => line.format.exit_animation = animation,
                    _ => line.animation = animation,
                });
            }
        });
    }
    for (scope, button) in &parts.text.text_scope_buttons {
        let scope = *scope;
        let edit = edit_phase.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                edit(&|line, _| line.scope = scope);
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
        &runtime.motion,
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
