use gtk4::{glib, prelude::*, DrawingArea, GestureDrag};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use super::super::session::{AutoPreviewLane, MotionRuntime};
use super::super::{MotionModeParts, MotionSession};
use super::Redraw;

#[derive(Clone, Copy)]
struct TextReplayCue {
    index: usize,
    at: f64,
    content_gen: u64,
}

impl TextReplayCue {
    fn new(runtime: &MotionRuntime, at: f64) -> Option<Self> {
        Some(Self {
            index: runtime.motion.selected_text?,
            at,
            content_gen: runtime.preview_content_gen,
        })
    }

    fn start(self, runtime: &MotionRuntime) -> Option<f64> {
        if runtime.motion.selected_text != Some(self.index)
            || runtime.motion.playhead != self.at
            || runtime.preview_content_gen != self.content_gen
        {
            return None;
        }
        runtime
            .motion
            .selected_text_segment()
            .filter(|text| !text.is_disabled)
            .map(|text| text.start)
    }
}

pub(super) fn install(
    parts: &MotionModeParts,
    session: &MotionSession,
    redraw: Redraw,
    in_motion: Rc<Cell<bool>>,
) {
    let text_replay = Rc::new(Cell::new(None::<TextReplayCue>));
    parts.timeline.play_btn.connect_clicked({
        let session = session.runtime.clone();
        let text_replay = text_replay.clone();
        let hover_playhead = parts.timeline.hover_playhead.clone();
        let motion_track = parts.timeline.motion_track.clone();
        let text_track = parts.timeline.text_track.clone();
        let redraw = redraw.clone();
        move |_| {
            {
                let mut runtime = session.borrow_mut();
                let completed = text_replay.take();
                let pending = (|| {
                    let pending = runtime.pending_auto_preview?;
                    if pending.lane != AutoPreviewLane::Text {
                        return None;
                    }
                    TextReplayCue::new(&runtime, pending.pose_time)
                })();
                runtime.cancel_auto_preview();
                runtime.playing = !runtime.playing;
                runtime.last_tick = if runtime.playing {
                    Some(Instant::now())
                } else {
                    None
                };
                // Playback must win over a parked hover scrub; otherwise a
                // pointer resting over a lane could keep the preview on its
                // frozen hover frame while the playhead advances alone.
                if runtime.playing {
                    runtime.preview_end = None;
                    if let Some(start) = pending
                        .and_then(|cue| cue.start(&runtime))
                        .or_else(|| completed.and_then(|cue| cue.start(&runtime)))
                    {
                        runtime.motion.playhead = start;
                    }
                }
                runtime.hover_time = None;
                runtime.hover_track = None;
                if runtime.playing && runtime.motion.playhead >= runtime.motion.duration {
                    runtime.motion.playhead = 0.0;
                }
            }
            hover_playhead.queue_draw();
            motion_track.queue_draw();
            text_track.queue_draw();
            redraw();
        }
    });
    parts.timeline.skip_back.connect_clicked({
        let session = session.runtime.clone();
        let text_replay = text_replay.clone();
        let redraw = redraw.clone();
        move |_| {
            text_replay.set(None);
            let mut runtime = session.borrow_mut();
            runtime.cancel_auto_preview();
            runtime.motion.playhead = (runtime.motion.playhead - 1.0).max(0.0);
            drop(runtime);
            redraw();
        }
    });
    parts.timeline.skip_forward.connect_clicked({
        let session = session.runtime.clone();
        let text_replay = text_replay.clone();
        let redraw = redraw.clone();
        move |_| {
            text_replay.set(None);
            let mut runtime = session.borrow_mut();
            runtime.cancel_auto_preview();
            let duration = runtime.motion.duration;
            runtime.motion.playhead = (runtime.motion.playhead + 1.0).min(duration);
            drop(runtime);
            redraw();
        }
    });

    parts.shell.preview.add_tick_callback({
        let session_runtime = session.runtime.clone();
        let redraw = redraw.clone();
        let playhead_overlay = parts.timeline.playhead_overlay.clone();
        let playhead_clock = parts.timeline.playhead_clock.clone();
        let undo_btn = parts.timeline.undo_btn.clone();
        let redo_btn = parts.timeline.redo_btn.clone();
        let drag_widgets = vec![
            parts.transform.scale_slider.widget(),
            parts.transform.intensity_slider.widget(),
            parts.transform.anchor_pad.widget(),
            parts.transform.yaw_slider.widget(),
            parts.transform.pitch_slider.widget(),
            parts.transform.roll_slider.widget(),
            parts.transform.perspective_slider.widget(),
            parts.transform.position_pad.widget(),
            parts.transform.pos_x_slider.widget(),
            parts.transform.pos_y_slider.widget(),
            parts.transform.ease_slider.widget(),
            parts.text.text_opacity_slider.widget(),
            parts.text.text_width_slider.widget(),
            parts.text.text_size_slider.widget(),
            parts.text.text_line_spacing_slider.widget(),
            parts.text.text_letter_spacing_slider.widget(),
            parts.text.text_rotation_slider.widget(),
            parts.text.text_outline_slider.widget(),
            parts.text.text_transition_slider.widget(),
            parts.text.text_typewriter_slider.widget(),
            parts.text.text_pos_pad.widget(),
            parts.shell.preview.clone(),
            parts.timeline.ruler.clone(),
            parts.timeline.motion_track.clone(),
            parts.timeline.text_track.clone(),
        ];
        let last_second = std::cell::Cell::new(None);
        let in_motion = in_motion.clone();
        let prefers_dark = session.prefers_dark;
        move |preview, _| {
            if !in_motion.get() {
                session_runtime.borrow_mut().cancel_auto_preview();
                text_replay.set(None);
                return glib::ControlFlow::Continue;
            }
            let (can_undo, can_redo) = session_runtime.borrow().motion_history_availability();
            if undo_btn.is_sensitive() != can_undo {
                undo_btn.set_sensitive(can_undo);
            }
            if redo_btn.is_sensitive() != can_redo {
                redo_btn.set_sensitive(can_redo);
            }
            // Finished background composites land here (hover, scrub, and
            // playback all schedule through the same slot).
            super::super::preview::poll_preview_results(&session_runtime, preview, prefers_dark);
            let now = Instant::now();
            let pending_ready = session_runtime
                .borrow()
                .pending_auto_preview
                .is_some_and(|pending| now >= pending.ready_at);
            let pending = if pending_ready {
                let drag_active = drag_widgets.iter().any(gesture_drag_is_active);
                session_runtime
                    .borrow_mut()
                    .take_ready_auto_preview(now, drag_active)
            } else {
                session_runtime.borrow_mut().cancel_stale_auto_preview();
                None
            };
            if let Some(pending) = pending {
                let mut runtime = session_runtime.borrow_mut();
                match pending.lane {
                    AutoPreviewLane::Motion => {
                        text_replay.set(None);
                        let clip_end = runtime
                            .motion
                            .selected_segment()
                            .map(|segment| segment.end)
                            .unwrap_or(pending.start);
                        runtime.motion.playhead = pending.start;
                        super::start_motion_transition_preview(&mut runtime, pending.start);
                        let full_clip_end = runtime.preview_end.unwrap_or(pending.end);
                        runtime.preview_end = Some(pending.end.min(full_clip_end).min(clip_end));
                    }
                    AutoPreviewLane::Text => {
                        let clip_end = runtime
                            .motion
                            .selected_text_segment()
                            .map(|segment| segment.end)
                            .unwrap_or(pending.start);
                        runtime.motion.playhead = pending.start;
                        runtime.playing = true;
                        runtime.last_tick = Some(Instant::now());
                        let end = pending.end.min(clip_end);
                        runtime.preview_end = Some(end);
                        text_replay.set(TextReplayCue::new(&runtime, end));
                    }
                }
                drop(runtime);
                redraw();
            }
            let playing = session_runtime.borrow().playing;
            if playing {
                let mut runtime = session_runtime.borrow_mut();
                if runtime.playing {
                    let now = Instant::now();
                    let dt = runtime
                        .last_tick
                        .map(|last| now.duration_since(last).as_secs_f64())
                        .unwrap_or(0.0);
                    runtime.last_tick = Some(now);
                    runtime.motion.playhead += dt;
                    let preview_done = runtime
                        .preview_end
                        .is_some_and(|end| runtime.motion.playhead >= end);
                    if preview_done {
                        runtime.motion.playhead = runtime.preview_end.take().unwrap_or(0.0);
                        runtime.playing = false;
                        runtime.last_tick = None;
                    } else if runtime.motion.playhead >= runtime.motion.duration {
                        runtime.motion.playhead = 0.0;
                        runtime.playing = false;
                        runtime.last_tick = None;
                        runtime.preview_end = None;
                    }
                }
                let playhead = runtime.motion.playhead;
                let stopped = !runtime.playing;
                let held = runtime.preview_frame.as_ref().is_some_and(|frame| {
                    frame.live_preview
                        && frame.content_gen == runtime.preview_content_gen
                        && super::super::super::motion_render::same_held_pose(
                            &runtime.motion,
                            frame.time,
                            playhead,
                        )
                });
                drop(runtime);
                if stopped {
                    last_second.set(None);
                    redraw();
                } else {
                    let second = Some(playhead.round() as i64);
                    if last_second.replace(second) != second {
                        playhead_clock.set_text(
                            &super::super::super::motion_timeline::format_clock(playhead),
                        );
                    }
                    if !held {
                        preview.queue_draw();
                    }
                    playhead_overlay.queue_draw();
                }
            } else {
                last_second.set(None);
            }
            glib::ControlFlow::Continue
        }
    });
}

fn gesture_drag_is_active(widget: &DrawingArea) -> bool {
    let controllers = widget.observe_controllers();
    (0..controllers.n_items()).any(|index| {
        controllers
            .item(index)
            .and_then(|controller| controller.downcast::<GestureDrag>().ok())
            .is_some_and(|gesture| gesture.is_active())
    })
}

#[cfg(test)]
#[test]
fn play_restarts_the_title_only_at_the_automatic_preview_cue() {
    let session = MotionSession::new(true, 0.0);
    let mut runtime = session.runtime.borrow_mut();
    let index = runtime.motion.add_text_at(1.0).unwrap();
    runtime.motion.selected_text = Some(index);
    runtime.motion.playhead = 1.8;
    let cue = TextReplayCue::new(&runtime, 1.8).unwrap();
    assert_eq!(cue.start(&runtime), Some(1.0));
    runtime.motion.playhead = 2.0;
    assert_eq!(cue.start(&runtime), None);
    runtime.motion.playhead = 1.8;
    runtime.motion.selected_text = None;
    assert_eq!(cue.start(&runtime), None);
    runtime.motion.selected_text = Some(index);
    runtime.preview_content_gen += 1;
    assert_eq!(cue.start(&runtime), None);
}
