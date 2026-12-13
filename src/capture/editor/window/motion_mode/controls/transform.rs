use super::super::{MotionModeParts, MotionSession};
use super::{Redraw, RequestLivePreview, RequestTransitionPreview};
use crate::recording::editor::model::MotionEffectTransformTiming;
use gtk4::prelude::*;

pub(super) fn install(
    parts: &MotionModeParts,
    session: &MotionSession,
    redraw: Redraw,
    request_live_preview: RequestLivePreview,
    request_transition_preview: RequestTransitionPreview,
) {
    parts.transform.scale_slider.connect_value_changed({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let request_transition_preview = request_transition_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_end_scale(slider.value());
            }
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => redraw(),
            }
        }
    });

    parts.transform.intensity_slider.connect_value_changed({
        let session = session.runtime.clone();
        let intensity_value = parts.transform.intensity_value.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_intensity(value);
            }
            intensity_value.set_label(&format!("{:.0}%", value * 100.0));
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });

    parts.transform.anchor_pad.connect_value_changed({
        let session = session.runtime.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |x, y| {
            if syncing.get() {
                return;
            }
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_zoom_anchor(x, y);
            }
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });

    parts.transform.yaw_slider.connect_value_changed({
        let session = session.runtime.clone();
        let yaw_value = parts.transform.yaw_value.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_end_yaw(value);
            }
            yaw_value.set_label(&format!("{:.0}°", value));
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });
    parts.transform.pitch_slider.connect_value_changed({
        let session = session.runtime.clone();
        let pitch_value = parts.transform.pitch_value.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_end_pitch(value);
            }
            pitch_value.set_label(&format!("{:.0}°", value));
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });
    parts.transform.roll_slider.connect_value_changed({
        let session = session.runtime.clone();
        let roll_value = parts.transform.roll_value.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_end_roll(value);
            }
            roll_value.set_label(&format!("{:.0}°", value));
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });
    parts.transform.perspective_slider.connect_value_changed({
        let session = session.runtime.clone();
        let perspective_value = parts.transform.perspective_value.clone();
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
                runtime.motion.set_selected_perspective(value);
            }
            perspective_value.set_label(&format!("{:.0}%", value * 100.0));
            request_live_preview();
        }
    });
    parts.transform.pos_x_slider.connect_value_changed({
        let session = session.runtime.clone();
        let position_pad = parts.transform.position_pad.clone();
        let pos_x_value = parts.transform.pos_x_value.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            let (segment_start, pos_y) = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map_or((None, 0.0), |segment| {
                        (Some(segment.start), segment.to.pos_y)
                    })
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_end_pos_x(value);
            }
            position_pad.set_position(value, pos_y);
            pos_x_value.set_label(&format!("{:.0}", value * 1000.0));
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });
    parts.transform.pos_y_slider.connect_value_changed({
        let session = session.runtime.clone();
        let position_pad = parts.transform.position_pad.clone();
        let pos_y_value = parts.transform.pos_y_value.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let value = slider.value();
            let (segment_start, pos_x) = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map_or((None, 0.0), |segment| {
                        (Some(segment.start), segment.to.pos_x)
                    })
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_end_pos_y(value);
            }
            position_pad.set_position(pos_x, value);
            pos_y_value.set_label(&format!("{:.0}", value * 1000.0));
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });
    parts.transform.position_pad.connect_value_changed({
        let session = session.runtime.clone();
        let pos_x_slider = parts.transform.pos_x_slider.clone();
        let pos_x_value = parts.transform.pos_x_value.clone();
        let pos_y_slider = parts.transform.pos_y_slider.clone();
        let pos_y_value = parts.transform.pos_y_value.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |x, y| {
            if syncing.get() {
                return;
            }
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            let mut runtime = session.borrow_mut();
            runtime.begin_motion_edit();
            runtime.motion.set_selected_end_pos_x(x);
            runtime.motion.set_selected_end_pos_y(y);
            drop(runtime);

            syncing.set(true);
            pos_x_slider.set_value(x);
            pos_x_value.set_label(&format!("{:.0}", x * 1000.0));
            pos_y_slider.set_value(y);
            pos_y_value.set_label(&format!("{:.0}", y * 1000.0));
            syncing.set(false);

            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });
    parts.transform.ease_slider.connect_value_changed({
        let session = session.runtime.clone();
        let ease_value = parts.transform.ease_value.clone();
        let fit_duration = parts.transform.fit_duration.clone();
        let request_transition_preview = request_transition_preview.clone();
        let request_live_preview = request_live_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            let transition_ms = slider.value().round() as u32;
            let segment_start = {
                let runtime = session.borrow();
                runtime
                    .motion
                    .selected_segment()
                    .map(|segment| segment.start)
            };
            {
                let mut runtime = session.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.set_selected_transition_ms(transition_ms);
            }
            let fitted = {
                let runtime = session.borrow();
                runtime.motion.selected_segment().is_some_and(|segment| {
                    (segment.timing.transition_duration - segment.duration()).abs() < 1e-6
                })
            };
            fit_duration.set_active(fitted);
            ease_value.set_label(&format!("{transition_ms}ms"));
            match segment_start {
                Some(start) => request_transition_preview(start),
                None => request_live_preview(),
            }
        }
    });

    parts.transform.fit_duration.connect_clicked({
        let runtime = session.runtime.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        let redraw = redraw.clone();
        let request = request_transition_preview.clone();
        move |button| {
            if syncing.get() {
                return;
            }
            let mut runtime = runtime.borrow_mut();
            let Some(clip) = runtime.motion.selected_segment() else {
                return;
            };
            let start = clip.start;
            let duration = clip.duration();
            let timing = clip.timing;
            if timing.transition_duration == duration {
                drop(runtime);
                button.set_active(true);
                return;
            }
            // The slider rounds to milliseconds. Preserve the exact clip span.
            runtime.begin_motion_command();
            runtime
                .motion
                .set_transform_timing(MotionEffectTransformTiming {
                    transition_duration: duration,
                    ..timing
                });
            drop(runtime);
            redraw();
            request(start);
        }
    });
    for (preset, button) in &parts.transform.timing_kind_buttons {
        let preset = *preset;
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let request = request_transition_preview.clone();
        let syncing = parts.shared.inspector_syncing.clone();
        button.connect_clicked(move |_| {
            if syncing.get() {
                return;
            }
            let mut runtime = session.borrow_mut();
            let Some(segment) = runtime.motion.selected_segment() else {
                return;
            };
            let start = segment.start;
            let transition_duration = segment.timing.transition_duration;
            runtime.begin_motion_command();
            runtime
                .motion
                .set_transform_timing(MotionEffectTransformTiming {
                    transition_duration,
                    ..preset
                });
            drop(runtime);
            redraw();
            request(start);
        });
    }
}
