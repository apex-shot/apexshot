use gtk4::{glib, prelude::*};
use std::rc::Rc;

use crate::i18n::t;
use crate::recording::editor::model::{
    MotionState, MotionTextAnimation, MotionTimingKind, MAX_MOTION_DURATION_SECONDS,
    MAX_MOTION_TEXT_TRANSITION_SECONDS, MIN_MOTION_TEXT_TRANSITION_SECONDS,
    MIN_MOTION_TRANSITION_SECONDS,
};

use super::super::widgets::format_duration_label;
use super::super::{MotionModeChrome, MotionModeParts, MotionSession};
use super::{Redraw, RequestLivePreview};

pub(super) fn make_redraw(
    parts: &MotionModeParts,
    session: &MotionSession,
    chrome: Rc<MotionModeChrome>,
    camera: Rc<super::camera::Camera>,
) -> Redraw {
    let preview = parts.shell.preview.clone();
    let ruler = parts.timeline.ruler.clone();
    let source_track = parts.timeline.source_track.clone();
    let motion_track = parts.timeline.motion_track.clone();
    let playhead_overlay = parts.timeline.playhead_overlay.clone();
    let playhead_clock = parts.timeline.playhead_clock.clone();
    let duration_clock = parts.timeline.duration_clock.clone();
    let duration_slider = parts.shared.duration_slider.clone();
    let duration_value = parts.shared.duration_value.clone();
    let play_btn = parts.timeline.play_btn.clone();
    let undo_btn = parts.timeline.undo_btn.clone();
    let redo_btn = parts.timeline.redo_btn.clone();
    let session = session.runtime.clone();
    let text_track = parts.timeline.text_track.clone();
    let blur_slider = parts.shared.blur_slider.clone();
    let blur_value = parts.shared.blur_value.clone();
    let blur_shutter_slider = parts.shared.blur_shutter_slider.clone();
    let blur_shutter_value = parts.shared.blur_shutter_value.clone();
    let text_title = parts.text.text_title.clone();
    let text_empty_box = parts.text.text_empty_box.clone();
    let text_editor_box = parts.text.text_editor_box.clone();
    let text_views = parts.text.text_views.clone();
    let text_new_btn = parts.text.text_new_btn.clone();
    let text_pos_pad = parts.text.text_pos_pad.clone();
    let text_pos_readout = parts.text.text_pos_readout.clone();
    let text_attach_buttons = parts.text.text_attach_buttons.clone();
    let text_word_styler = parts.text.text_word_styler.clone();
    let text_font_picker = parts.text.text_font_picker.clone();
    let text_bold_btn = parts.text.text_bold_btn.clone();
    let text_italic_btn = parts.text.text_italic_btn.clone();
    let text_color_picker = parts.text.text_color_picker.clone();
    let text_color_custom_btn = parts.text.text_color_picker.trigger_button();
    let text_color_swatches = parts.text.text_color_swatches.clone();
    let text_opacity_slider = parts.text.text_opacity_slider.clone();
    let text_alignment_buttons = parts.text.text_alignment_buttons.clone();
    let text_width_slider = parts.text.text_width_slider.clone();
    // Live slider edits repaint the preview without a full inspector sync.
    text_width_slider.connect_value_changed({
        let auto = parts.text.text_width_auto_btn.downgrade();
        move |slider| {
            if let Some(auto) = auto.upgrade() {
                if slider.value() <= 0.0 {
                    auto.add_css_class("editor-auto-active");
                } else {
                    auto.remove_css_class("editor-auto-active");
                }
            }
        }
    });
    let gallery = parts.text.gallery.clone();
    let text_phase = parts.text.text_phase.clone();
    let text_mirror_row = parts.text.text_mirror_row.clone();
    let text_mirror_switch = parts.text.text_mirror_switch.clone();
    let text_gap_slider = parts.text.text_gap_slider.clone();
    let text_anchor_buttons = parts.text.text_anchor_buttons.clone();
    let text_direction_buttons = parts.text.text_direction_buttons.clone();
    let text_size_slider = parts.text.text_size_slider.clone();
    let text_size_all_slider = parts.text.text_size_all_slider.clone();
    let text_weight_buttons = parts.text.text_weight_buttons.clone();
    let text_size_value = parts.text.text_size_value.clone();
    let text_line_spacing_slider = parts.text.text_line_spacing_slider.clone();
    let text_letter_spacing_slider = parts.text.text_letter_spacing_slider.clone();
    let text_rotation_slider = parts.text.text_rotation_slider.clone();
    let text_outline_slider = parts.text.text_outline_slider.clone();
    let text_shadow_btn = parts.text.text_shadow_btn.clone();
    let text_anim_buttons = parts.text.text_anim_buttons.clone();
    let text_phase_buttons = parts.text.phase_buttons.clone();
    let text_scope_box = parts.text.text_scope_box.clone();
    let text_scope_buttons = parts.text.text_scope_buttons.clone();
    let text_transition_slider = parts.text.text_transition_slider.clone();
    let text_typewriter_box = parts.text.text_typewriter_box.clone();
    let text_typewriter_slider = parts.text.text_typewriter_slider.clone();
    let clip_hint = parts.shared.clip_hint.clone();
    let hierarchy = parts.transform.hierarchy.clone();
    let scale_slider = parts.transform.scale_slider.clone();
    let intensity_slider = parts.transform.intensity_slider.clone();
    let intensity_value = parts.transform.intensity_value.clone();
    let anchor_pad = parts.transform.anchor_pad.clone();
    let yaw_slider = parts.transform.yaw_slider.clone();
    let yaw_value = parts.transform.yaw_value.clone();
    let pitch_slider = parts.transform.pitch_slider.clone();
    let pitch_value = parts.transform.pitch_value.clone();
    let roll_slider = parts.transform.roll_slider.clone();
    let roll_value = parts.transform.roll_value.clone();
    let perspective_slider = parts.transform.perspective_slider.clone();
    let perspective_value = parts.transform.perspective_value.clone();
    let position_pad = parts.transform.position_pad.clone();
    let pos_x_slider = parts.transform.pos_x_slider.clone();
    let pos_x_value = parts.transform.pos_x_value.clone();
    let pos_y_slider = parts.transform.pos_y_slider.clone();
    let pos_y_value = parts.transform.pos_y_value.clone();
    let ease_slider = parts.transform.ease_slider.clone();
    let ease_value = parts.transform.ease_value.clone();
    let fit_duration = parts.transform.fit_duration.clone();
    let timing_kind_buttons = parts.transform.timing_kind_buttons.clone();
    let syncing = parts.shared.inspector_syncing.clone();
    let last_source = std::cell::Cell::new(None);
    let last_had_text = Rc::new(std::cell::Cell::new(false));
    let last_had_clip = Rc::new(std::cell::Cell::new(false));
    Rc::new(move || {
        let runtime = session.borrow();
        playhead_clock.set_text(&super::super::super::motion_timeline::format_clock(
            runtime.motion.playhead,
        ));
        duration_clock.set_text(&super::super::super::motion_timeline::format_clock(
            runtime.motion.duration,
        ));
        play_btn.set_tooltip_text(Some(&if runtime.playing {
            t("Pause")
        } else {
            t("Play")
        }));
        if let Some(image) = play_btn
            .child()
            .and_then(|child| child.downcast::<gtk4::Image>().ok())
        {
            image.set_icon_name(Some(if runtime.playing {
                "media-playback-pause-symbolic"
            } else {
                "media-playback-start-symbolic"
            }));
        }
        let source_key = (
            runtime.card_revision,
            runtime.card.is_some(),
            runtime.source_selected,
            runtime.motion.duration,
        );
        let selected = runtime.motion.selected_segment().cloned();
        let selected_text = runtime.motion.selected_text_segment().cloned();
        // With text anywhere in the timeline the Text page shows its editor
        // (bound to the first clip when none is selected), never the
        // Add Text empty state.
        let has_any_text = !runtime.motion.text_segments.is_empty();
        let display_text_index = runtime
            .motion
            .selected_text
            .filter(|&index| runtime.motion.text_segments.get(index).is_some())
            .or_else(|| (!runtime.motion.text_segments.is_empty()).then_some(0));
        let display_text =
            display_text_index.and_then(|index| runtime.motion.text_segments.get(index).cloned());
        let anchor_surface = runtime
            .card_preview
            .clone()
            .or_else(|| runtime.card.clone());
        let (can_undo, can_redo) = runtime.motion_history_availability();
        let blur = runtime.motion.motion_blur;
        let blur_settings = runtime.motion.motion_blur_settings.clamped();
        let perspective_intensity = runtime.motion.perspective_intensity;
        let duration = runtime.motion.duration;
        let selected_index = runtime.motion.selected;
        let segment_count = runtime.motion.segments.len();
        let enter_animation = (
            runtime.motion.enter_animation,
            runtime.motion.edge_seconds(false),
        );
        let exit_animation = (
            runtime.motion.exit_animation,
            runtime.motion.edge_seconds(true),
        );
        let transform_timing = runtime.motion.selected_transform_timing().clamped();
        let hierarchy_summary = super::hierarchy::summarize(&runtime.motion);
        let segments: Vec<_> = runtime
            .motion
            .text_group_indices()
            .map(|i| runtime.motion.text_segments[i].clone())
            .collect();
        let active_field = runtime
            .motion
            .text_group_indices()
            .position(|i| Some(i) == display_text_index);
        let inline = runtime.inline_text_edit;
        gallery.refresh(&segments, active_field.unwrap_or(0));
        drop(runtime);
        syncing.set(true);
        if let Some((index, segment)) = display_text_index.zip(display_text.as_ref()) {
            text_word_styler.sync(Some(index), &segment.text);
        } else {
            text_word_styler.sync(None, "");
        }
        let selected_words = text_word_styler.selected_words();
        duration_slider.set_value(duration);
        duration_value.set_label(&format_duration_label(duration));
        let transition_max_ms = selected
            .as_ref()
            .map(|segment| segment.duration().min(MAX_MOTION_DURATION_SECONDS) * 1000.0)
            .unwrap_or(MAX_MOTION_DURATION_SECONDS * 1000.0)
            .max(MIN_MOTION_TRANSITION_SECONDS * 1000.0);
        ease_slider.set_range(MIN_MOTION_TRANSITION_SECONDS * 1000.0, transition_max_ms);
        let effective_transition = selected
            .as_ref()
            .map(|segment| transform_timing.transition_duration.min(segment.duration()))
            .unwrap_or(transform_timing.transition_duration);
        ease_slider.set_value(effective_transition * 1000.0);
        ease_value.set_label(&format!("{:.0}ms", effective_transition * 1000.0));
        blur_slider.set_value(blur);
        blur_value.set_label(&format!("{:.0}%", blur * 100.0));
        blur_shutter_slider.set_value(blur_settings.shutter_angle);
        blur_shutter_value.set_label(&format!("{:.0}°", blur_settings.shutter_angle));
        for (preset, button) in &timing_kind_buttons {
            let active = preset.kind == transform_timing.kind
                && match preset.kind {
                    MotionTimingKind::Ease => {
                        [
                            preset.easing_x1,
                            preset.easing_y1,
                            preset.easing_x2,
                            preset.easing_y2,
                        ] == [
                            transform_timing.easing_x1,
                            transform_timing.easing_y1,
                            transform_timing.easing_x2,
                            transform_timing.easing_y2,
                        ]
                    }
                    MotionTimingKind::Spring => {
                        preset.spring_bounce == transform_timing.spring_bounce
                    }
                };
            button.set_active(active);
        }
        fit_duration.set_active(selected.as_ref().is_some_and(|segment| {
            (segment.timing.transition_duration - segment.duration()).abs() < 1e-6
        }));
        camera.sync(
            selected.as_ref(),
            selected_index,
            segment_count,
            perspective_intensity,
            enter_animation,
            exit_animation,
        );
        let has_clip = selected.is_some();
        let has_text = selected_text.is_some();
        // Selecting a clip reveals its page, so clicking a title or a motion
        // segment in the timeline lands on the matching controls instead of
        // leaving the user to find the Motion tab row. Only the transition is
        // acted on: the page is not re-asserted on every redraw, so a manual
        // tab click still wins while that clip stays selected. Deselecting deliberately
        // does not leave the page — the Text page's empty state offers the same
        // add action the timeline does.
        let was_text = last_had_text.replace(has_text);
        let was_clip = last_had_clip.replace(has_clip);
        if has_text && !was_text {
            super::super::show_motion_tool_page(&chrome, super::super::TEXT_PAGE);
        } else if has_clip && !was_clip {
            super::super::show_motion_tool_page(&chrome, super::super::MOTION_PAGE);
        }
        if !has_clip {
            hierarchy.close_detail();
        }
        hierarchy.sync(&hierarchy_summary);
        // Text is its own page now, so it shows its empty state instead of
        // hiding: the panel is reachable with nothing selected, and a text
        // clip selects it.
        text_title.set_visible(has_any_text);
        text_empty_box.set_visible(!has_any_text);
        text_editor_box.set_visible(has_any_text);
        clip_hint.set_visible(false);
        // Only show fields for the lines sharing this clip’s timing.
        for (index, view) in text_views.iter().enumerate() {
            let field_visible = index < segments.len();
            let field = view.parent();
            if let Some(parent) = &field {
                parent.set_visible(field_visible);
                if active_field == Some(index) && selected_text.is_some() {
                    parent.add_css_class("editing");
                } else {
                    parent.remove_css_class("editing");
                }
            }
            if let Some(segment) = segments.get(index) {
                let buffer = view.buffer();
                if buffer.text(&buffer.start_iter(), &buffer.end_iter(), false) != segment.text {
                    buffer.set_text(&segment.text);
                }
                if !view.has_focus() && active_field == Some(index) {
                    if let Some(edit) = inline.filter(|edit| Some(edit.index) == display_text_index)
                    {
                        if let Some(prefix) = segment.text.get(..edit.cursor) {
                            let offset = prefix.chars().count() as i32;
                            if buffer.cursor_position() != offset || buffer.has_selection() {
                                buffer.place_cursor(&buffer.iter_at_offset(offset));
                            }
                        }
                    }
                }
            }
            if field_visible {
                view.queue_resize();
                if let Some(parent) = &field {
                    parent.queue_resize();
                }
                let view = view.clone();
                glib::idle_add_local_once(move || {
                    view.queue_resize();
                    if let Some(parent) = view.parent() {
                        parent.queue_resize();
                    }
                });
            }
        }
        text_new_btn.set_visible(segments.len() < 3);
        if let Some(segment) = display_text {
            let canvas = segment.annotation_coordinate_space.is_canvas();
            text_pos_pad.set_attachment(canvas);
            text_pos_pad.set_text_pos(segment.pos_x, segment.pos_y);
            text_pos_readout.set_label(&super::super::build::motion_text_pos_readout(
                segment.pos_x,
                segment.pos_y,
            ));
            for (space, button) in &text_attach_buttons {
                button.set_active(space.is_canvas() == canvas);
            }
            let word_style = selected_words
                .first()
                .and_then(|&word| segment.format.word_styles.get(word));
            let font_family = word_style
                .and_then(|style| style.font_family.clone())
                .unwrap_or_else(|| segment.format.font_family.clone());
            let weight = word_style
                .and_then(|style| style.weight)
                .unwrap_or(segment.format.weight);
            let bold = word_style
                .and_then(|style| style.bold)
                .unwrap_or(segment.format.bold)
                || weight >= 700;
            let italic = word_style
                .and_then(|style| style.italic)
                .unwrap_or(segment.format.italic);
            let rgb = word_style.and_then(|style| style.color).unwrap_or([
                segment.format.color[0],
                segment.format.color[1],
                segment.format.color[2],
            ]);
            let color = [rgb[0], rgb[1], rgb[2], segment.format.color[3]];
            let size = segment.size * word_style.and_then(|style| style.size_scale).unwrap_or(1.0);
            let letter_spacing = word_style
                .and_then(|style| style.letter_spacing)
                .unwrap_or(segment.format.letter_spacing);
            let shadow = word_style
                .and_then(|style| style.shadow)
                .unwrap_or(segment.format.shadow);
            text_font_picker.set_family(&font_family);
            text_bold_btn.set_active(bold);
            text_italic_btn.set_active(italic);
            text_color_picker.set_color(color);
            super::super::typography::sync_text_color_selection(
                &text_color_swatches,
                &text_color_custom_btn,
                color,
            );
            text_opacity_slider.set_value(segment.format.color[3] * 100.0);
            let placement = &segments.first().unwrap_or(&segment).format;
            for (alignment, button) in &text_alignment_buttons {
                button.set_active(*alignment == placement.alignment);
            }
            text_width_slider.set_value(placement.wrap_width);
            text_gap_slider.set_value(placement.outside_gap);
            for (index, button) in text_anchor_buttons.iter().enumerate() {
                button.set_active(index == usize::from(placement.outside_anchor));
            }
            for (index, button) in text_direction_buttons.iter().enumerate() {
                button.set_active(index == usize::from(placement.outside_alignment));
            }
            text_size_slider.set_value(size);
            text_size_all_slider.set_value(segment.size);
            let active_weight = if bold {
                700
            } else {
                match weight {
                    0..=349 => 300,
                    350..=449 => 400,
                    _ => 500,
                }
            };
            for (weight, button) in &text_weight_buttons {
                if *weight != active_weight {
                    button.set_active(false);
                }
            }
            for (weight, button) in &text_weight_buttons {
                if *weight == active_weight {
                    button.set_active(true);
                }
            }
            text_size_value.set_label(&format!("{:.0}%", size * 100.0));
            text_line_spacing_slider.set_value(segment.format.line_spacing);
            text_letter_spacing_slider.set_value(letter_spacing);
            text_rotation_slider.set_value(segment.format.rotation);
            text_outline_slider.set_value(segment.format.outline_width);
            text_shadow_btn.set_active(shadow);
            for (_, button) in &text_phase_buttons {
                if let Some(icon) = button
                    .child()
                    .and_then(|child| child.downcast::<gtk4::Box>().ok())
                    .and_then(|content| content.first_child())
                {
                    icon.queue_draw();
                }
            }
            let phase = text_phase.get();
            let effect = segment.phase_effect(text_phase.get());
            let shown_effect = if phase == 2 && segment.format.mirror_enter_exit {
                segment.animation.exit_counterpart()
            } else {
                effect
            };
            for (button_phase, animation, button) in &text_anim_buttons {
                if *animation == MotionTextAnimation::None {
                    button.set_active(shown_effect == MotionTextAnimation::None);
                } else if *button_phase == phase {
                    button.set_active(*animation == shown_effect);
                }
            }
            text_mirror_row.set_visible(phase != 1);
            text_mirror_switch.set_active(segment.format.mirror_enter_exit);
            let animated = segment.phase_effect(text_phase.get())
                != crate::recording::editor::model::MotionTextAnimation::None;
            text_scope_box.set_visible(animated);
            text_typewriter_box.set_visible(false);
            let text_duration = segment.duration();
            let text_transition_max_ms = text_duration.clamp(
                MIN_MOTION_TEXT_TRANSITION_SECONDS,
                MAX_MOTION_TEXT_TRANSITION_SECONDS,
            ) * 1000.0;
            let period = phase == 1;
            let timing_label = if period { t("Period") } else { t("Duration") };
            text_transition_slider.set_label(&timing_label);
            text_transition_slider.set_range(
                if period {
                    500.0
                } else {
                    MIN_MOTION_TEXT_TRANSITION_SECONDS * 1000.0
                },
                if period {
                    4000.0
                } else {
                    text_transition_max_ms
                },
            );
            let mirrored = phase == 2 && segment.format.mirror_enter_exit;
            let timing_enabled =
                animated && !mirrored && !(period && effect.emphasis_loop_period().is_none());
            text_transition_slider.set_sensitive(timing_enabled);
            text_typewriter_slider.set_range(
                MIN_MOTION_TEXT_TRANSITION_SECONDS * 1000.0,
                text_transition_max_ms,
            );
            let effective_typewriter = segment
                .typewriter_time
                .clamp(
                    MIN_MOTION_TEXT_TRANSITION_SECONDS,
                    MAX_MOTION_TEXT_TRANSITION_SECONDS,
                )
                .min(text_duration);
            text_typewriter_slider.set_value(effective_typewriter * 1000.0);
            let movement = segment.format.movement[if mirrored { 0 } else { phase as usize }];
            gallery.sync(phase, movement);
            let duration = segment.phase_duration(phase);
            text_transition_slider.set_value(duration * 1000.0);
            let scope_phase = if mirrored { 0 } else { phase };
            let active_scope = if mirrored {
                segment.scope
            } else {
                segment.phase_scope(phase)
            };
            let scope_interactive = animated && !mirrored;
            for (scope, button) in &text_scope_buttons {
                let active = *scope == active_scope;
                let enabled =
                    scope_interactive && shown_effect.supports_scope_in_phase(scope_phase, *scope);
                button.set_active(active);
                button.set_sensitive(enabled);
                if active {
                    button.add_css_class("editor-text-scope-selected");
                } else {
                    button.remove_css_class("editor-text-scope-selected");
                }
                if enabled {
                    button.remove_css_class("editor-text-scope-disabled");
                } else {
                    button.add_css_class("editor-text-scope-disabled");
                }
            }
        } else {
            let phase = text_phase.get();
            text_mirror_row.set_visible(phase != 1);
            text_scope_box.set_visible(false);
            gallery.sync(phase, Default::default());
            for (button_phase, animation, button) in &text_anim_buttons {
                if *animation == MotionTextAnimation::None {
                    button.set_active(true);
                } else if *button_phase == phase {
                    button.set_active(false);
                }
            }
        }
        preview.set_tooltip_text(None);
        perspective_slider.set_value(perspective_intensity);
        perspective_value.set_label(&format!("{:.0}%", perspective_intensity * 100.0));
        if let Some(segment) = selected {
            intensity_slider.set_value(segment.intensity);
            intensity_value.set_label(&format!("{:.0}%", segment.intensity * 100.0));
            anchor_pad.set_anchor(segment.zoom_anchor_x, segment.zoom_anchor_y);
            yaw_slider.set_value(segment.to.rotation_y);
            yaw_value.set_label(&format!("{:.0}°", segment.to.rotation_y));
            pitch_slider.set_value(segment.to.rotation_x);
            pitch_value.set_label(&format!("{:.0}°", segment.to.rotation_x));
            roll_slider.set_value(segment.to.rotation_z);
            roll_value.set_label(&format!("{:.0}°", segment.to.rotation_z));
            position_pad.set_position(segment.to.pos_x, segment.to.pos_y);
            pos_x_slider.set_value(segment.to.pos_x);
            pos_x_value.set_label(&format!("{:.0}", segment.to.pos_x * 1000.0));
            pos_y_slider.set_value(segment.to.pos_y);
            pos_y_value.set_label(&format!("{:.0}", segment.to.pos_y * 1000.0));
            scale_slider.set_value(segment.to.scale);
        } else {
            anchor_pad.set_anchor(0.5, 0.5);
        }
        anchor_pad.set_surface(anchor_surface);
        undo_btn.set_sensitive(can_undo);
        redo_btn.set_sensitive(can_redo);
        syncing.set(false);
        preview.queue_draw();
        ruler.queue_draw();
        if last_source.replace(Some(source_key)) != Some(source_key) {
            source_track.queue_draw();
        }
        motion_track.queue_draw();
        text_track.queue_draw();
        playhead_overlay.queue_draw();
    })
}

pub(super) fn install_shared(
    parts: &MotionModeParts,
    session: &MotionSession,
    redraw: Redraw,
    request_live_preview: RequestLivePreview,
) {
    parts.shared.duration_slider.connect_value_changed({
        let session_runtime = session.runtime.clone();
        let duration_value = parts.shared.duration_value.clone();
        let redraw = redraw.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let duration = MotionState::clamp_duration(slider.value());
            let mut runtime = session_runtime.borrow_mut();
            runtime.begin_motion_edit();
            runtime.motion.set_duration(duration);
            drop(runtime);
            duration_value.set_label(&format_duration_label(duration));
            redraw();
        }
    });

    parts.shared.blur_slider.connect_value_changed({
        let session = session.runtime.clone();
        let blur_value = parts.shared.blur_value.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_motion_blur(value);
            }
            blur_value.set_label(&format!("{:.0}%", value * 100.0));
            request_live_preview();
        }
    });

    parts.shared.blur_shutter_slider.connect_value_changed({
        let session = session.runtime.clone();
        let value_label = parts.shared.blur_shutter_value.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let shutter = slider.value().clamp(0.0, 360.0);
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.motion_blur_settings.shutter_angle = shutter;
            }
            value_label.set_label(&format!("{shutter:.0}°"));
            request_live_preview();
        }
    });
}
