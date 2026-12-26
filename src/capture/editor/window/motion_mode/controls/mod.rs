use gtk4::{gdk, glib, prelude::*, ApplicationWindow, EventControllerKey};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use crate::capture::editor::ui_support::text_input_has_focus;
use crate::i18n::t;
use crate::recording::editor::model::MotionState;

use super::session::AutoPreviewLane;
use super::{MotionModeChrome, MotionModeParts, MotionRuntime, MotionSession};

mod camera;
mod clip_menu;
pub(in crate::capture::editor::window) mod hierarchy;
mod playback;
mod sync;
mod text;
mod timeline;
mod transform;

pub(super) type Redraw = Rc<dyn Fn()>;
pub(super) type RequestLivePreview = Rc<dyn Fn()>;
pub(super) type RequestTransitionPreview = Rc<dyn Fn(f64)>;
pub(super) type RequestTextTransitionPreview = Rc<dyn Fn(f64, f64)>;

pub(in crate::capture::editor::window) fn wire_motion_controls(
    window: &ApplicationWindow,
    parts: &MotionModeParts,
    session: &MotionSession,
    chrome: Rc<MotionModeChrome>,
    _last_inspector: Rc<RefCell<String>>,
    in_motion: Rc<Cell<bool>>,
    refresh_history_inspectors: Rc<dyn Fn(&MotionState)>,
) -> Rc<dyn Fn(&str)> {
    let camera = Rc::new(camera::Camera::new(parts, session));
    let redraw = sync::make_redraw(parts, session, chrome.clone(), camera.clone());
    // Playhead changes do not alter the inspector or track geometry. Updating
    // only the moving pieces avoids running every slider sync and a full
    // timeline repaint for each scrub event or animation frame.
    // Fast path: this runs per pointer event during a scrub, so it must not
    // allocate, hit i18n, or invalidate layout unless something visible
    // actually changed. `queue_draw` coalesces to one frame; label/icon and
    // ruler work are guarded to ~1Hz.
    let redraw_playhead: Redraw = {
        let session = session.runtime.clone();
        let preview = parts.shell.preview.clone();
        let ruler = parts.timeline.ruler.clone();
        let playhead_overlay = parts.timeline.playhead_overlay.clone();
        let playhead_clock = parts.timeline.playhead_clock.clone();
        let play_btn = parts.timeline.play_btn.clone();
        let pause_text = t("Pause");
        let play_text = t("Play");
        let last_clock = Rc::new(RefCell::new(String::new()));
        let last_playing = Rc::new(Cell::new(None::<bool>));
        Rc::new(move || {
            let (playhead, playing) = {
                let runtime = session.borrow();
                (runtime.motion.playhead, runtime.playing)
            };
            // Clock + ruler tick at 1Hz; the playhead line itself moves every
            // event via the overlay draw below.
            let clock = super::super::motion_timeline::format_clock(playhead);
            if *last_clock.borrow() != clock {
                *last_clock.borrow_mut() = clock.clone();
                playhead_clock.set_text(&clock);
                ruler.queue_draw();
            }
            if last_playing.get() != Some(playing) {
                last_playing.set(Some(playing));
                play_btn.set_tooltip_text(Some(if playing { &pause_text } else { &play_text }));
                if let Some(image) = play_btn
                    .child()
                    .and_then(|child| child.downcast::<gtk4::Image>().ok())
                {
                    image.set_icon_name(Some(if playing {
                        "media-playback-pause-symbolic"
                    } else {
                        "media-playback-start-symbolic"
                    }));
                }
            }
            // Draw-only path: the playhead is a static overlay painted from
            // model state, so nothing here moves a widget or runs layout.
            // The preview paint itself is cheap (it blits the latest
            // background-thread composite), so it can follow every event
            // without holding up the playhead line.
            preview.queue_draw();
            playhead_overlay.queue_draw();
        })
    };

    // Segment trimming and movement can generate far more pointer updates than
    // the expensive perspective preview can render. Keep the direct-manipulation
    // path limited to the lane being dragged; the full preview and inspector
    // catch up once the pointer is released.
    let redraw_motion_track = {
        let motion_track = parts.timeline.motion_track.clone();
        Rc::new(move || motion_track.queue_draw())
    };
    let redraw_text_track = {
        let text_track = parts.timeline.text_track.clone();
        Rc::new(move || text_track.queue_draw())
    };

    let request_live_preview = {
        let session = session.runtime.clone();
        let preview = parts.shell.preview.clone();
        let gallery = Rc::new(parts.text.gallery.clone());
        // Pointer bursts share one frame-clock callback. Only the latest
        // text state reaches a visible gallery, and one quiet deadline
        // restores the settled preview regardless of input frequency.
        let last_input = Rc::new(Cell::new(None::<Instant>));
        Rc::new(move || {
            session.borrow_mut().live_preview = true;
            preview.queue_draw();
            if last_input.replace(Some(Instant::now())).is_some() {
                return;
            }
            let session = session.clone();
            let last_input = last_input.clone();
            let gallery = gallery.clone();
            let refreshed = Cell::new(None);
            preview.add_tick_callback(move |widget, _| {
                let Some(last) = last_input.get() else {
                    return glib::ControlFlow::Break;
                };
                if refreshed.get() != Some(last) && gallery.animations.is_mapped() {
                    let runtime = session.borrow();
                    gallery.refresh(
                        &runtime.motion.text_segments,
                        runtime.motion.selected_text.unwrap_or(0),
                    );
                    refreshed.set(Some(last));
                }
                if last.elapsed() < std::time::Duration::from_millis(90) {
                    return glib::ControlFlow::Continue;
                }
                last_input.set(None);
                session.borrow_mut().live_preview = false;
                widget.queue_draw();
                glib::ControlFlow::Break
            });
        })
    };

    let request_transition_preview = {
        let session = session.runtime.clone();
        let redraw_playhead = redraw_playhead.clone();
        Rc::new(move |segment_start: f64| {
            let mut runtime = session.borrow_mut();
            if let Some((start, end, pose_time)) =
                motion_auto_preview_range(&runtime.motion, segment_start)
            {
                runtime.queue_auto_preview(
                    AutoPreviewLane::Motion,
                    start,
                    end,
                    pose_time,
                    Instant::now(),
                );
            } else {
                runtime.cancel_auto_preview();
            }
            drop(runtime);
            redraw_playhead();
        })
    };

    let request_text_transition_preview = {
        let session = session.runtime.clone();
        let redraw_playhead = redraw_playhead.clone();
        Rc::new(move |text_start: f64, entrance_seconds: f64| {
            let mut runtime = session.borrow_mut();
            let preview = runtime.motion.selected_text_segment().map(|segment| {
                let start = text_start.clamp(segment.start, segment.end);
                let entrance = entrance_seconds.max((segment.duration() * 0.35).min(0.5));
                let pose_time = if entrance <= f64::EPSILON {
                    (start + segment.duration().min(0.001)).min(segment.end)
                } else {
                    (start + entrance).min(segment.end)
                }
                .min(runtime.motion.duration);
                let end = motion_text_preview_range(&runtime.motion, text_start, entrance).1;
                (start, end, pose_time)
            });
            if let Some((start, end, pose_time)) = preview {
                runtime.queue_auto_preview(
                    AutoPreviewLane::Text,
                    start,
                    end,
                    pose_time,
                    Instant::now(),
                );
            } else {
                runtime.cancel_auto_preview();
            }
            drop(runtime);
            redraw_playhead();
        })
    };

    sync::install_shared(parts, session, redraw.clone(), request_live_preview.clone());

    timeline::install(
        parts,
        session,
        redraw.clone(),
        redraw_playhead,
        redraw_motion_track,
        redraw_text_track,
        request_transition_preview.clone(),
        request_text_transition_preview.clone(),
    );

    text::install(
        parts,
        chrome,
        session,
        redraw.clone(),
        request_live_preview.clone(),
        request_text_transition_preview.clone(),
    );

    camera.install(
        session,
        &parts.timeline.motion_track,
        redraw.clone(),
        request_live_preview.clone(),
        request_transition_preview.clone(),
    );
    hierarchy::install(parts, session, redraw.clone(), camera.clone());
    transform::install(
        parts,
        session,
        redraw.clone(),
        request_live_preview.clone(),
        request_transition_preview.clone(),
    );

    // Timeline history: the same stacks power the dock buttons and the
    // Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y) shortcuts.
    parts.timeline.undo_btn.connect_clicked({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let refresh_history_inspectors = refresh_history_inspectors.clone();
        move |_| {
            let before = session.borrow().motion.clone();
            if session.borrow_mut().undo_motion() {
                refresh_history_inspectors(&before);
                redraw();
            }
        }
    });
    parts.timeline.redo_btn.connect_clicked({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let refresh_history_inspectors = refresh_history_inspectors.clone();
        move |_| {
            let before = session.borrow().motion.clone();
            if session.borrow_mut().redo_motion() {
                refresh_history_inspectors(&before);
                redraw();
            }
        }
    });

    let delete_keys = EventControllerKey::new();
    delete_keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    delete_keys.connect_key_pressed({
        let session = session.runtime.clone();
        let redraw = redraw.clone();
        let in_motion = in_motion.clone();
        let refresh_history_inspectors = refresh_history_inspectors.clone();
        move |controller, key, _, state| {
            if !in_motion.get() {
                return glib::Propagation::Proceed;
            }
            if controller
                .widget()
                .is_some_and(|widget| text_input_has_focus(&widget))
            {
                return glib::Propagation::Proceed;
            }
            let history_shortcut = state.contains(gdk::ModifierType::CONTROL_MASK)
                && matches!(key, gdk::Key::z | gdk::Key::Z | gdk::Key::y | gdk::Key::Y);
            if !history_shortcut && session.borrow().inline_text_edit.is_some() {
                return glib::Propagation::Proceed;
            }
            if matches!(key, gdk::Key::z | gdk::Key::Z)
                && state.contains(gdk::ModifierType::CONTROL_MASK)
            {
                let before = session.borrow().motion.clone();
                let changed = if state.contains(gdk::ModifierType::SHIFT_MASK) {
                    session.borrow_mut().redo_motion()
                } else {
                    session.borrow_mut().undo_motion()
                };
                if changed {
                    refresh_history_inspectors(&before);
                    redraw();
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Stop;
            }
            if matches!(key, gdk::Key::y | gdk::Key::Y)
                && state.contains(gdk::ModifierType::CONTROL_MASK)
            {
                let before = session.borrow().motion.clone();
                let changed = session.borrow_mut().redo_motion();
                if changed {
                    refresh_history_inspectors(&before);
                    redraw();
                }
                return glib::Propagation::Stop;
            }
            if key != gdk::Key::Delete && key != gdk::Key::BackSpace {
                return glib::Propagation::Proceed;
            }
            let mut runtime = session.borrow_mut();
            let mut candidate = runtime.motion.clone();
            let changed = candidate.remove_selected();
            if changed {
                runtime.begin_motion_command();
                runtime.motion = candidate;
            }
            drop(runtime);
            if changed {
                redraw();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Stop
        }
    });
    window.add_controller(delete_keys);

    playback::install(parts, session, redraw.clone(), in_motion);

    // Tab clicks need the same complete inspector sync as timeline clicks.
    // Only explicit navigation selects the first clip, never a background redraw.
    let runtime = session.runtime.clone();
    let hierarchy = parts.transform.hierarchy.clone();
    Rc::new(move |page| {
        if page == super::MOTION_PAGE {
            hierarchy.close_detail();
        }
        if matches!(page, super::MOTION_PAGE | super::TEXT_PAGE) {
            select_first_clip(&mut runtime.borrow_mut(), page == super::TEXT_PAGE);
            redraw();
        }
    })
}

fn select_first_clip(runtime: &mut MotionRuntime, text_track: bool) {
    runtime.source_selected = false;
    runtime.hover_time = None;
    runtime.hover_track = None;
    runtime.preview_frame = None;
    runtime.motion.selected = None;
    runtime.motion.selected_text = None;
    if text_track {
        if let Some(text) = runtime.motion.text_segments.first() {
            let pose =
                (text.start + text.entrance_seconds().max(0.5)).min((text.start + text.end) * 0.5);
            runtime.stop_auto_preview();
            runtime.playing = false;
            runtime.last_tick = None;
            runtime.motion.selected_text = Some(0);
            runtime.motion.playhead = pose;
        }
    } else {
        camera::select_clip(runtime, 0);
    }
}

fn start_motion_transition_preview(runtime: &mut MotionRuntime, segment_start: f64) {
    let (start, end) = motion_transition_preview_range(&runtime.motion, segment_start);
    let inside = runtime.motion.playhead >= start && runtime.motion.playhead < end;
    if !inside {
        runtime.motion.playhead = start;
    }
    if !runtime.playing || !inside || runtime.last_tick.is_none() {
        runtime.last_tick = Some(Instant::now());
    }
    runtime.playing = true;
    runtime.preview_end = Some(end);
}

/// The playhead span a text entrance replays: from the clip's own start to the
/// earlier of the clip's end, the entrance plus a short settle, and the track's
/// end, so a long entrance setting can never run past its title.
fn motion_text_preview_range(
    motion: &MotionState,
    text_start: f64,
    entrance_seconds: f64,
) -> (f64, f64) {
    let start = text_start.clamp(0.0, motion.duration);
    let clip_end = motion
        .selected_text_segment()
        .map(|segment| segment.end)
        .unwrap_or(start + entrance_seconds);
    let end = clip_end
        .min(start + entrance_seconds + 0.25)
        .min(motion.duration)
        .max(start);
    (start, end)
}

fn motion_transition_preview_range(motion: &MotionState, segment_start: f64) -> (f64, f64) {
    let start = segment_start.clamp(0.0, motion.duration.max(0.0));
    let end = motion
        .segments
        .iter()
        .find(|segment| (segment.start - start).abs() < 1e-6)
        .map(|segment| segment.end)
        .unwrap_or(start)
        .clamp(start, motion.duration.max(start));
    (start, end)
}

fn motion_auto_preview_range(motion: &MotionState, segment_start: f64) -> Option<(f64, f64, f64)> {
    let segment = motion
        .selected_segment()
        .filter(|segment| !segment.is_disabled && (segment.start - segment_start).abs() <= 1e-6)?;
    let transition = segment
        .timing
        .clamped()
        .transition_duration
        .clamp(0.0, segment.duration());
    let pose_time = if transition <= f64::EPSILON {
        (segment.start + segment.duration().min(0.001)).min(segment.end)
    } else {
        (segment.start + transition).min(segment.end)
    };
    let end = if transition <= f64::EPSILON {
        segment.start
    } else {
        (pose_time + 0.12).min(segment.end)
    };
    Some((segment.start, end, pose_time))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_tools_selects_only_the_first_clip_of_the_requested_track() {
        let session = MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        runtime.motion.add_segment_at(1.0).unwrap();
        runtime.motion.add_text_at(2.0).unwrap();
        runtime.motion.add_text_at(4.0).unwrap();
        select_first_clip(&mut runtime, false);
        assert_eq!(runtime.motion.selected, Some(0));
        assert_eq!(runtime.motion.selected_text, None);
        select_first_clip(&mut runtime, true);
        assert_eq!(runtime.motion.selected_text, Some(0));
        assert_eq!(runtime.motion.selected, None);
        assert!(runtime.motion.playhead > 2.0 && runtime.motion.playhead < 4.0);
        runtime.motion.segments.clear();
        select_first_clip(&mut runtime, false);
        assert_eq!(runtime.motion.selected, None);
        assert_eq!(runtime.motion.selected_text, None);
        assert!(runtime.motion.segments.is_empty());
    }

    #[test]
    fn auto_preview_restarts_after_the_previous_pass_ended() {
        let session = MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        let index = runtime.motion.add_segment_at(1.0).unwrap();
        runtime.motion.playhead = runtime.motion.segments[index].end;
        runtime.playing = false;
        runtime.last_tick = None;

        start_motion_transition_preview(&mut runtime, 1.0);

        assert_eq!(runtime.motion.playhead, 1.0);
        assert!(runtime.playing);
        assert_eq!(runtime.preview_end, Some(2.0));
        assert!(runtime.last_tick.is_some());
    }

    #[test]
    fn continuous_transform_edits_do_not_reset_the_playback_clock() {
        let session = MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        runtime.motion.add_segment_at(1.0).unwrap();
        runtime.motion.playhead = 1.5;
        runtime.playing = true;
        let last_tick = Instant::now() - std::time::Duration::from_millis(16);
        runtime.last_tick = Some(last_tick);

        start_motion_transition_preview(&mut runtime, 1.0);

        assert_eq!(runtime.motion.playhead, 1.5);
        assert_eq!(runtime.last_tick, Some(last_tick));
        assert_eq!(runtime.preview_end, Some(2.0));
    }

    #[test]
    fn typing_in_a_text_field_does_not_delete_or_undo_motion_clips() {
        let source = include_str!("mod.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        let handler = production
            .split("delete_keys.connect_key_pressed")
            .nth(1)
            .unwrap();
        assert!(
            handler.find("text_input_has_focus(&widget)").unwrap()
                < handler.find("undo_motion()").unwrap()
        );
        assert!(
            handler.find("text_input_has_focus(&widget)").unwrap()
                < handler.find("remove_selected()").unwrap()
        );
    }

    #[test]
    fn text_preview_replays_from_the_clip_start_and_stops_at_its_end() {
        let mut motion = MotionState::default();
        let index = motion.add_text_at(0.0).expect("text clip");
        assert_eq!(motion.text_segments[index].end, 2.0);
        motion.set_text_range(index, 0.0, 1.0);

        let (start, end) = motion_text_preview_range(&motion, 0.0, 3.0);
        assert!((start - 0.0).abs() < f64::EPSILON);
        assert!(
            (end - 1.0).abs() < 1e-9,
            "a three second entrance cannot outlast its one second clip: {end}"
        );

        let (start, end) = motion_text_preview_range(&motion, 0.0, 0.4);
        assert!(
            (start - 0.0).abs() < f64::EPSILON,
            "every replay starts at the clip's own start: {start}"
        );
        assert!(end <= 1.0);
    }

    #[test]
    fn text_phase_preview_uses_selected_clip_when_another_clip_starts_at_phase() {
        let mut motion = MotionState::default();
        let selected = motion.add_text_at(0.0).unwrap();
        motion.set_text_range(selected, 0.0, 2.0);
        let mut other = motion.text_segments[selected].clone();
        other.start = 1.0;
        other.end = 1.1;
        motion.text_segments.push(other);
        motion.selected_text = Some(selected);
        let (start, end) = motion_text_preview_range(&motion, 1.0, 0.5);
        assert_eq!(start, 1.0);
        assert!((end - 1.75).abs() < 1e-9);
    }

    #[test]
    fn automatic_preview_uses_the_complete_motion_clip() {
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).expect("motion clip");
        motion.set_selected_transition_ms(300);

        let (start, end) = motion_transition_preview_range(&motion, 0.0);
        assert!((start - motion.segments[0].start).abs() < f64::EPSILON);
        assert!((end - motion.segments[0].end).abs() < f64::EPSILON);
        assert!(end > motion.segments[0].timing.transition_duration);
    }

    #[test]
    fn queued_motion_preview_holds_briefly_after_the_transition() {
        let mut motion = MotionState::default();
        let index = motion.add_segment_at(1.0).expect("motion clip");
        motion.set_segment_range(index, 1.0, 5.0);
        motion.set_selected_transition_ms(300);

        let (start, end, pose_time) = motion_auto_preview_range(&motion, 1.0).unwrap();

        assert_eq!(start, 1.0);
        assert!((pose_time - 1.3).abs() < 1e-9);
        assert!((end - 1.42).abs() < 1e-9);
        assert!(end < motion.segments[index].end);
    }

    #[test]
    fn disabled_motion_clips_do_not_request_auto_playback() {
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).unwrap();
        motion.set_selected_disabled(true);
        assert!(motion_auto_preview_range(&motion, 0.0).is_none());
    }

    #[test]
    fn zero_motion_transition_keeps_the_authored_pose_without_playback() {
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).expect("preceding motion clip");
        let index = motion.add_segment_at(1.0).expect("motion clip");
        motion.set_segment_range(index, 1.0, 5.0);
        motion
            .selected_segment_mut()
            .unwrap()
            .timing
            .transition_duration = 0.0;

        let (start, end, pose_time) = motion_auto_preview_range(&motion, 1.0).unwrap();

        assert_eq!((start, end), (1.0, 1.0));
        assert!((pose_time - 1.001).abs() < 1e-9);
    }
}
