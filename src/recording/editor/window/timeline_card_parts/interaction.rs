use crate::recording::editor::redaction::RedactionGroup;

pub fn toggle_playback(
    state: &Arc<Mutex<VideoEditState>>,
    media: &Rc<RefCell<Option<MediaStream>>>,
    sound: &Rc<SoundSync>,
    playing: &Rc<Cell<bool>>,
    play_button: &Button,
    redraw: &Rc<dyn Fn()>,
) {
    if playing.get() {
        pause_playback(media, sound, playing, play_button, redraw);
        return;
    }

    let resolved = {
        let mut guard = state.lock().unwrap();
        let end = guard.content_end_seconds();
        let replay = playhead_for_replay(guard.playhead_seconds, end);
        guard.playback_position(replay).map(|(timeline, source)| {
            guard.playhead_seconds = timeline;
            (
                source,
                guard.speed_for_source(source),
                guard.muted_for_source(source),
            )
        })
    };
    let Some((seek_to, speed, muted)) = resolved else {
        if let Some(media_file) = media.borrow().as_ref() {
            media_file.pause();
        }
        playing.set(false);
        sound.stop();
        set_play_icon(play_button, "media-playback-start-symbolic");
        redraw();
        return;
    };
    if let Some(media_file) = media.borrow().as_ref() {
        media_file.pause();
        media_file.seek((seek_to * 1_000_000.0) as i64);
        set_video_muted(media_file, sound, muted);
        if (speed - 1.0).abs() <= 1e-6 {
            media_file.play();
        }
    }
    playing.set(true);
    drive_sound(state, sound, true);
    set_play_icon(play_button, "media-playback-pause-symbolic");
    redraw();
}

pub fn pause_playback(
    media: &Rc<RefCell<Option<MediaStream>>>,
    sound: &Rc<SoundSync>,
    playing: &Rc<Cell<bool>>,
    play_button: &Button,
    refresh: &Rc<dyn Fn()>,
) {
    if !playing.get()
        && !media
            .borrow()
            .as_ref()
            .is_some_and(|media| media.is_playing())
    {
        return;
    }
    if let Some(media_file) = media.borrow().as_ref() {
        media_file.pause();
    }
    sound.stop();
    playing.set(false);
    set_play_icon(play_button, "media-playback-start-symbolic");
    refresh();
}

/// Keep the composition's sound in step with the preview: start it, restart it
/// after a seek or an edit, and let it go when the preview stops. The plan is
/// built only when the player actually needs one.
fn drive_sound(state: &Arc<Mutex<VideoEditState>>, sound: &Rc<SoundSync>, playing: bool) {
    let (time, key) = {
        let guard = state.lock().unwrap();
        (
            guard.playhead_seconds,
            crate::recording::editor::sound::change_key(&guard),
        )
    };
    let planned = state.clone();
    sound.update(playing, time, key, move || {
        let guard = planned.lock().unwrap();
        SoundPlan::from_state(&guard)
    });
}

/// Mute the video stream, which carries no sound of its own while the sound
/// player runs: the composition's sound has every clip's mute, the music and
/// the clicks in it, none of which the video stream knows about.
fn set_video_muted(media_file: &MediaStream, sound: &Rc<SoundSync>, muted: bool) {
    if sound.available() {
        media_file.set_muted(true);
        return;
    }
    // Without a sound player the video keeps its own track. Toggling first is
    // what reaches the sink: GTK skips a set that matches the current value,
    // and the audio server may have restored a stale mute on this stream.
    media_file.set_muted(true);
    media_file.set_muted(muted);
}

pub fn set_play_icon(button: &Button, icon_name: &str) {
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(14);
    button.set_child(Some(&icon));
}

pub fn nudge_playhead(
    state: &Arc<Mutex<VideoEditState>>,
    media: &Rc<RefCell<Option<MediaStream>>>,
    delta: f64,
    redraw: &Rc<dyn Fn()>,
) {
    let seek_to = {
        let mut guard = state.lock().unwrap();
        let max_t = guard.content_end_seconds().max(guard.source_duration());
        let next = (guard.playhead_seconds + delta).clamp(0.0, max_t);
        guard.playhead_seconds = next;
        guard.source_playhead()
    };
    if let Some(media_file) = media.borrow().as_ref() {
        media_file.seek((seek_to * 1_000_000.0) as i64);
    }
    redraw();
}

pub fn tick_playback(
    state: &Arc<Mutex<VideoEditState>>,
    media: &Rc<RefCell<Option<MediaStream>>>,
    sound: &Rc<SoundSync>,
    playing: &Rc<Cell<bool>>,
    play_button: &Button,
    redraw: &Rc<dyn Fn()>,
) {
    if !playing.get() {
        return;
    }
    drive_sound(state, sound, true);

    let resolved = {
        let guard = state.lock().unwrap();
        guard
            .playback_position(guard.playhead_seconds)
            .map(|(base_timeline, source_t)| {
                (
                    base_timeline,
                    source_t,
                    guard.content_end_seconds(),
                    guard.speed_for_source(source_t),
                )
            })
    };
    let Some((base_timeline, source_t, end, speed)) = resolved else {
        stop_playback_at_end(state, media, sound, playing, play_button, redraw);
        return;
    };

    // A freeze hold runs past the source, where the media has no frames left.
    // Keep the last frame on screen and walk the playhead to the real end,
    // instead of rewinding the moment the source runs out.
    //
    // Decided before the seek guard: the hold advances the playhead from the
    // timeline, not from the media, so pinning the last frame (a seek) must not
    // park the playhead for the length of that seek. A one-frame lead starts
    // the hold without waiting for the media to report end, which would
    // otherwise leave the playhead sitting on the final frame for a beat.
    let freeze_tail = {
        let guard = state.lock().unwrap();
        let freeze_position = guard.freeze_tail_playback_position();
        let lead = freeze_hold_lead(guard.metadata.frame_rate);
        let media_done = media
            .borrow()
            .as_ref()
            .is_some_and(|media| media.is_ended());
        freeze_position.and_then(|(footage_end, freeze_frame)| {
            freeze_hold_active(
                guard.freeze_tail_seconds(),
                media_done,
                guard.playhead_seconds,
                footage_end,
                lead,
            )
            .then(|| {
                (
                    freeze_frame,
                    guard.content_end_seconds(),
                    // Resume from where the playhead is rather than snapping it
                    // forward to the last frame — that snap is itself a visible
                    // jump. The floor keeps a lagging media-end report from
                    // starting the hold more than a lead behind the last frame.
                    guard.playhead_seconds.max(footage_end - lead),
                )
            })
        })
    };
    if let Some((freeze_frame, end, playhead)) = freeze_tail {
        if let Some(media_file) = media.borrow().as_ref() {
            if media_file.is_playing() {
                media_file.pause();
            }
            // Pin the source to the held frame once; `timestamp` then matches,
            // so the seek does not repeat every tick. Skip while an earlier
            // seek is still settling — its timestamp is stale and would make
            // this fire again every tick.
            if !media_file.is_seeking() {
                let at = media_file.timestamp() as f64 / 1_000_000.0;
                if at < 0.0 || (at - freeze_frame).abs() > 0.05 {
                    media_file.seek((freeze_frame * 1_000_000.0) as i64);
                }
            }
        }
        let mut guard = state.lock().unwrap();
        guard.playhead_seconds = (playhead + 0.05).min(end);
        guard.follow_playhead_on_timeline();
        let reached = guard.playhead_seconds >= end - 1e-3;
        drop(guard);
        if reached {
            stop_playback_at_end(state, media, sound, playing, play_button, redraw);
        } else {
            redraw();
        }
        return;
    }

    if let Some(media_file) = media.borrow().as_ref() {
        if media_file.is_seeking() {
            redraw();
            return;
        }
    }

    let drive_seek = (speed - 1.0).abs() > 1e-6;
    let (actual, is_playing, is_ended) = match media.borrow().as_ref() {
        Some(media_file) => (
            usable_media_timestamp_seconds(media_file.timestamp(), media_file.is_seeking()),
            media_file.is_playing(),
            media_file.is_ended(),
        ),
        None => (None, false, false),
    };

    let mut next = base_timeline;
    if drive_seek || is_ended || actual.is_none() {
        next += 0.05;
    } else if is_playing {
        next += (actual.unwrap_or(source_t) - source_t).max(0.0);
    }
    let mut reached_end = next >= end;
    if reached_end {
        next = end;
    }

    let (logical, seek_to, muted) = {
        let mut guard = state.lock().unwrap();
        match guard.playback_position(next) {
            Some((timeline, source)) => {
                guard.playhead_seconds = timeline;
                (timeline, source, guard.muted_for_source(source))
            }
            None => {
                reached_end = true;
                (next, source_t, guard.muted_for_source(source_t))
            }
        }
    };
    if logical >= end {
        reached_end = true;
    }

    if reached_end {
        if let Some(media_file) = media.borrow().as_ref() {
            if media_file.is_playing() {
                media_file.pause();
            }
            set_video_muted(media_file, sound, muted);
            if actual.is_some_and(|seconds| (seconds - seek_to).abs() > 1e-4) {
                media_file.seek((seek_to * 1_000_000.0) as i64);
            }
        }
        stop_playback_at_end(state, media, sound, playing, play_button, redraw);
        return;
    }
    if let Some(media_file) = media.borrow().as_ref() {
        if drive_seek {
            if media_file.is_playing() {
                media_file.pause();
            }
            if (seek_to - source_t).abs() > 1e-4 {
                media_file.seek((seek_to * 1_000_000.0) as i64);
            }
        } else {
            let off_source = actual.is_none_or(|seconds| (seconds - seek_to).abs() > 0.05);
            if is_ended || off_source {
                media_file.seek((seek_to * 1_000_000.0) as i64);
            }
            if !is_playing || is_ended {
                media_file.play();
            }
        }
        set_video_muted(media_file, sound, muted);
    }
    redraw();
}

fn stop_playback_at_end(
    state: &Arc<Mutex<VideoEditState>>,
    media: &Rc<RefCell<Option<MediaStream>>>,
    sound: &Rc<SoundSync>,
    playing: &Rc<Cell<bool>>,
    play_button: &Button,
    redraw: &Rc<dyn Fn()>,
) {
    playing.set(false);
    sound.stop();
    let first_source = {
        let mut guard = state.lock().unwrap();
        let first = guard.first_playable_position();
        if let Some((timeline, _)) = first {
            guard.playhead_seconds = timeline;
            guard.set_timeline_scroll(timeline);
        } else {
            guard.playhead_seconds = 0.0;
            guard.set_timeline_scroll(0.0);
        }
        first.map(|(_, source)| source)
    };
    if let Some(media_file) = media.borrow().as_ref() {
        media_file.pause();
        if let Some(source) = first_source {
            media_file.seek((source * 1_000_000.0) as i64);
        }
    }
    set_play_icon(play_button, "media-playback-start-symbolic");
    redraw();
}

fn seek_to_reconciled_playhead(
    state: &Arc<Mutex<VideoEditState>>,
    media: &Rc<RefCell<Option<MediaStream>>>,
) {
    let source = {
        let mut guard = state.lock().unwrap();
        if guard.video_locked {
            return;
        }
        guard.reconcile_playhead_after_edit()
    };
    if let (Some(source), Some(media_file)) = (source, media.borrow().as_ref()) {
        media_file.seek((source * 1_000_000.0) as i64);
    }
}

pub fn bind_board_hover(
    tracks: &GtkBox,
    state: Arc<Mutex<VideoEditState>>,
    hover_time: Rc<Cell<Option<f64>>>,
    playhead: DrawingArea,
) {
    let motion = EventControllerMotion::new();
    motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
    motion.connect_motion({
        let state = state.clone();
        let hover_time = hover_time.clone();
        let playhead = playhead.clone();
        move |controller, x, _| {
            let width = controller
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let time = {
                let guard = state.lock().unwrap();
                guard.x_to_time(x.clamp(0.0, width), width).max(0.0)
            };
            hover_time.set(Some(time));
            playhead.queue_draw();
        }
    });
    motion.connect_leave({
        let hover_time = hover_time.clone();
        let playhead = playhead.clone();
        move |_| {
            hover_time.set(None);
            playhead.queue_draw();
        }
    });
    tracks.add_controller(motion);
}

pub fn bind_playhead_drag(
    area: &DrawingArea,
    state: Arc<Mutex<VideoEditState>>,
    media: Rc<RefCell<Option<MediaStream>>>,
    redraw: Rc<dyn Fn()>,
) {
    let drag = GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let state = state.clone();
        let media = media.clone();
        let redraw = redraw.clone();
        move |gesture, x, _| {
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            // The whole ruler is a scrub target. A thin playhead is difficult
            // to grab precisely, especially on a zoomed-out timeline.
            seek_to_x(&state, &media, width, x);
            redraw();
        }
    });
    drag.connect_drag_update({
        let state = state.clone();
        let media = media.clone();
        let redraw = redraw.clone();
        move |gesture, offset_x, _| {
            let Some((start_x, _)) = gesture.start_point() else {
                return;
            };
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            seek_to_x(&state, &media, width, start_x + offset_x);
            redraw();
        }
    });
    area.add_controller(drag);
}

pub fn bind_video_clip(
    area: &DrawingArea,
    state: Arc<Mutex<VideoEditState>>,
    media: Rc<RefCell<Option<MediaStream>>>,
    hover: Rc<Cell<Option<usize>>>,
    set_band_hover: Rc<dyn Fn(bool)>,
    dragging: Rc<Cell<Option<usize>>>,
    pause: Rc<dyn Fn()>,
    redraw: Rc<dyn Fn()>,
) {
    let click = GestureClick::new();
    click.set_button(1);
    click.connect_pressed({
        let state = state.clone();
        let redraw = redraw.clone();
        move |gesture, _, x, _| {
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let mut guard = state.lock().unwrap();
            let hit = video_hit(&guard, width, x);
            if near_playhead(&guard, width, x) && !is_video_resize_hit(&guard, &hit) {
                return;
            }
            select_video(&mut guard, hit.segment);
            drop(guard);
            redraw();
        }
    });
    area.add_controller(click);

    let drag_kind = Rc::new(Cell::new(None::<ClipDrag>));
    let resize_anchor = Rc::new(Cell::new(None::<ClipResizeAnchor>));
    let drag = GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let state = state.clone();
        let drag_kind = drag_kind.clone();
        let resize_anchor = resize_anchor.clone();
        let dragging = dragging.clone();
        let pause = pause.clone();
        let redraw = redraw.clone();
        move |gesture, x, _| {
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let mut guard = state.lock().unwrap();
            let hit = video_hit(&guard, width, x);
            if near_playhead(&guard, width, x) && !is_video_resize_hit(&guard, &hit) {
                dragging.set(None);
                drag_kind.set(Some(ClipDrag::Seek));
                return;
            }
            if let Some(seg) = hit.segment {
                select_video(&mut guard, Some(seg));
            }
            resize_anchor.set(match (hit.segment, hit.drag) {
                (Some(segment), Some(drag)) => {
                    ClipResizeAnchor::for_video(&guard, width, segment, drag)
                }
                _ => None,
            });
            let lift = matches!(
                hit.drag,
                Some(ClipDrag::Move { .. }) | Some(ClipDrag::Segment { .. })
            );
            dragging.set(if lift { hit.segment } else { None });
            drag_kind.set(hit.drag);
            let should_pause = !guard.video_locked
                && matches!(
                    hit.drag,
                    Some(
                        ClipDrag::Start
                            | ClipDrag::End
                            | ClipDrag::Cut(_)
                            | ClipDrag::Move { .. }
                            | ClipDrag::Segment { .. }
                    )
                );
            drop(guard);
            if should_pause {
                pause();
            }
            redraw();
        }
    });
    drag.connect_drag_update({
        let state = state.clone();
        let media = media.clone();
        let drag_kind = drag_kind.clone();
        let resize_anchor = resize_anchor.clone();
        let redraw = redraw.clone();
        move |gesture, offset_x, _| {
            let Some((start_x, _)) = gesture.start_point() else {
                return;
            };
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let x = start_x + offset_x;
            match drag_kind.get() {
                Some(ClipDrag::Start | ClipDrag::End | ClipDrag::Cut(_)) => {
                    if let Some(anchor) = resize_anchor.get() {
                        let mut guard = state.lock().unwrap();
                        apply_clip_resize(&mut guard, width, &anchor, offset_x);
                    }
                }
                Some(ClipDrag::Move {
                    origin_offset,
                    pixels_per_second,
                }) => {
                    let mut guard = state.lock().unwrap();
                    let delta = (x - start_x) / pixels_per_second.max(1e-6);
                    let start = snap_range_start_to_playhead(
                        &guard,
                        width,
                        origin_offset + delta,
                        guard.trim_duration(),
                    );
                    guard.set_timeline_offset(start);
                }
                Some(ClipDrag::Segment {
                    index,
                    origin_start,
                    pixels_per_second,
                }) => {
                    let mut guard = state.lock().unwrap();
                    let delta = (x - start_x) / pixels_per_second.max(1e-6);
                    let duration = guard.segment_timeline_duration(index);
                    let start =
                        snap_range_start_to_playhead(&guard, width, origin_start + delta, duration);
                    guard.set_segment_start(index, start);
                }
                Some(ClipDrag::Seek) => seek_to_x(&state, &media, width, x),
                None => {}
            }
            if matches!(
                drag_kind.get(),
                Some(
                    ClipDrag::Start
                        | ClipDrag::End
                        | ClipDrag::Cut(_)
                        | ClipDrag::Move { .. }
                        | ClipDrag::Segment { .. }
                )
            ) {
                seek_to_reconciled_playhead(&state, &media);
            }
            redraw();
        }
    });
    drag.connect_drag_end({
        let state = state.clone();
        let media = media.clone();
        let drag_kind = drag_kind.clone();
        let dragging = dragging.clone();
        let redraw = redraw.clone();
        move |_, _, _| {
            if let Some(ClipDrag::Segment { index, .. }) = drag_kind.get() {
                state.lock().unwrap().settle_segment_start(index);
                seek_to_reconciled_playhead(&state, &media);
            }
            dragging.set(None);
            redraw();
        }
    });
    area.add_controller(drag);
    bind_track_cursor(
        area,
        {
            let state = state.clone();
            let set_band_hover = set_band_hover.clone();
            Rc::new(move |width, x, _| {
                let guard = state.lock().unwrap();
                let hit = video_hit(&guard, width, x);
                if near_playhead(&guard, width, x) && !is_video_resize_hit(&guard, &hit) {
                    set_band_hover(false);
                    return (TrackCursor::Playhead, None, None);
                }
                set_band_hover(in_extend_band(&guard, width, x));
                (hit.cursor, hit.segment, None)
            })
        },
        hover,
        Rc::new(Cell::new(None)),
        set_band_hover,
    );

    let menu = GestureClick::new();
    menu.set_button(3);
    menu.connect_pressed({
        let state = state.clone();
        let media = media.clone();
        let redraw = redraw.clone();
        move |gesture, _, x, y| {
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let index = {
                let mut guard = state.lock().unwrap();
                if guard.video_locked {
                    return;
                }
                let hit = video_layout(&guard, width)
                    .into_iter()
                    .find(|&(_, _, x0, x1)| x >= x0 && x <= x1)
                    .map(|(_, seg_idx, _, _)| seg_idx);
                let Some(index) = hit else {
                    return;
                };
                select_video(&mut guard, Some(index));
                index
            };
            redraw();
            let Some(area) = gesture
                .widget()
                .and_then(|widget| widget.downcast::<DrawingArea>().ok())
            else {
                return;
            };
            show_clip_menu(
                &area,
                ClipMenuTarget::Video(index),
                x,
                y,
                state.clone(),
                Rc::new({
                    let state = state.clone();
                    let media = media.clone();
                    let redraw = redraw.clone();
                    move || {
                        let position = {
                            let guard = state.lock().unwrap();
                            guard.playback_position(guard.playhead_seconds)
                        };
                        if let Some(media_file) = media.borrow().as_ref() {
                            match position {
                                Some((_, source)) => {
                                    media_file.seek((source * 1_000_000.0) as i64);
                                }
                                None => media_file.pause(),
                            }
                        }
                        redraw();
                    }
                }),
            );
        }
    });
    area.add_controller(menu);
}

pub fn bind_zoom_track(
    area: &DrawingArea,
    state: Arc<Mutex<VideoEditState>>,
    media: Rc<RefCell<Option<MediaStream>>>,
    hover: Rc<Cell<Option<usize>>>,
    hover_time: Rc<Cell<Option<f64>>>,
    set_band_hover: Rc<dyn Fn(bool)>,
    dragging: Rc<Cell<Option<usize>>>,
    pause: Rc<dyn Fn()>,
    redraw: Rc<dyn Fn()>,
    lanes: LaneControls,
) {
    let click = GestureClick::new();
    click.set_button(1);
    // A press on a resting lane opens it, so the drag that may follow must not
    // trim, move or extend anything: the thin strip only summarises its clips.
    let resting_press = Rc::new(Cell::new(false));
    click.connect_pressed({
        let state = state.clone();
        let redraw = redraw.clone();
        let lanes = lanes.clone();
        let resting_press = resting_press.clone();
        move |gesture, _, x, _| {
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let resting = !lanes.is_open(TimelineLane::Zoom);
            resting_press.set(resting);
            let mut guard = state.lock().unwrap();
            if resting {
                if let Some(index) = zoom_clip_at(&guard, width, x) {
                    select_zoom(&mut guard, Some(index));
                }
                drop(guard);
                lanes.open(TimelineLane::Zoom);
                redraw();
                return;
            }
            if near_playhead(&guard, width, x) {
                return;
            }
            if let Some(index) = zoom_clip_at(&guard, width, x) {
                select_zoom(&mut guard, Some(index));
            } else if !in_extend_band(&guard, width, x) {
                // The band is the video's extend affordance, not the zoom
                // lane: a click there must not add a zoom or clear selection.
                let at = snap_timeline_to_playhead(&guard, width, x_to_timeline(&guard, width, x));
                // A copied clip takes the click; otherwise the click adds a
                // clip the way it always has. Place first, so a click that
                // lands the ghost never leaves an extra clip behind.
                if guard.paste_clipboard_at(at).is_none() && guard.add_zoom_at(at).is_none() {
                    select_zoom(&mut guard, None);
                }
            }
            drop(guard);
            redraw();
        }
    });
    area.add_controller(click);

    let drag_kind = Rc::new(Cell::new(None::<ZoomDrag>));
    let resize_anchor = Rc::new(Cell::new(None::<ClipResizeAnchor>));
    let drag = GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let state = state.clone();
        let drag_kind = drag_kind.clone();
        let resize_anchor = resize_anchor.clone();
        let dragging = dragging.clone();
        let pause = pause.clone();
        let resting_press = resting_press.clone();
        move |gesture, x, _| {
            if resting_press.replace(false) {
                dragging.set(None);
                drag_kind.set(None);
                return;
            }
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let mut guard = state.lock().unwrap();
            if near_playhead(&guard, width, x) {
                dragging.set(None);
                drag_kind.set(Some(ZoomDrag::Seek));
                return;
            }
            let kind = if let Some((index, is_start)) = zoom_edge_at(&guard, width, x) {
                select_zoom(&mut guard, Some(index));
                Some(ZoomDrag::Edge { index, is_start })
            } else if let Some(index) = zoom_clip_at(&guard, width, x) {
                select_zoom(&mut guard, Some(index));
                let clip = &guard.zoom_clips[index];
                Some(ZoomDrag::Move {
                    index,
                    origin_start: clip.start,
                    pixels_per_second: pixels_per_second(&guard, width),
                })
            } else if in_extend_band(&guard, width, x) {
                // The band owns the space past the clip, so a drag there
                // extends the video even though it is over the zoom lane.
                Some(ZoomDrag::Extend)
            } else {
                None
            };
            if matches!(kind, Some(ZoomDrag::Extend)) {
                resize_anchor.set(ClipResizeAnchor::for_extend(&guard, width));
            }
            dragging.set(match kind {
                Some(ZoomDrag::Move { index, .. }) => Some(index),
                _ => None,
            });
            drag_kind.set(kind);
            let should_pause = !guard.video_locked && matches!(kind, Some(ZoomDrag::Extend));
            drop(guard);
            if should_pause {
                pause();
            }
        }
    });
    drag.connect_drag_update({
        let state = state.clone();
        let media = media.clone();
        let drag_kind = drag_kind.clone();
        let resize_anchor = resize_anchor.clone();
        let redraw = redraw.clone();
        move |gesture, offset_x, _| {
            let Some((start_x, _)) = gesture.start_point() else {
                return;
            };
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            match drag_kind.get() {
                Some(ZoomDrag::Edge { index, is_start }) => {
                    let mut guard = state.lock().unwrap();
                    let seconds = snap_timeline_to_playhead(
                        &guard,
                        width,
                        x_to_timeline(&guard, width, start_x + offset_x),
                    );
                    if let Some(clip) = guard.zoom_clips.get(index).cloned() {
                        if is_start {
                            guard.set_zoom_range(index, seconds, clip.end);
                        } else {
                            guard.set_zoom_range(index, clip.start, seconds);
                        }
                    }
                }
                Some(ZoomDrag::Move {
                    index,
                    origin_start,
                    pixels_per_second,
                }) => {
                    let mut guard = state.lock().unwrap();
                    let duration = guard
                        .zoom_clips
                        .get(index)
                        .map(|clip| clip.duration())
                        .unwrap_or(0.0);
                    let delta = offset_x / pixels_per_second.max(1e-6);
                    let start =
                        snap_range_start_to_playhead(&guard, width, origin_start + delta, duration);
                    guard.move_zoom_clip(index, start);
                }
                Some(ZoomDrag::Seek) => {
                    seek_to_x(&state, &media, width, start_x + offset_x);
                }
                Some(ZoomDrag::Extend) => {
                    if let Some(anchor) = resize_anchor.get() {
                        let mut guard = state.lock().unwrap();
                        apply_clip_resize(&mut guard, width, &anchor, offset_x);
                    }
                }
                None => {}
            }
            if matches!(drag_kind.get(), Some(ZoomDrag::Extend)) {
                seek_to_reconciled_playhead(&state, &media);
            }
            redraw();
        }
    });
    drag.connect_drag_end({
        let dragging = dragging.clone();
        let redraw = redraw.clone();
        move |_, _, _| {
            dragging.set(None);
            redraw();
        }
    });
    area.add_controller(drag);
    bind_track_cursor(
        area,
        {
            let state = state.clone();
            let set_band_hover = set_band_hover.clone();
            let lanes = lanes.clone();
            Rc::new(move |width, x, _| {
                // A resting lane shows no grips and offers no resize cursor.
                if !lanes.is_open(TimelineLane::Zoom) {
                    return (TrackCursor::None, None, None);
                }
                let guard = state.lock().unwrap();
                if near_playhead(&guard, width, x) {
                    set_band_hover(false);
                    return (TrackCursor::Playhead, None, None);
                }
                set_band_hover(in_extend_band(&guard, width, x));
                match zoom_edge_at(&guard, width, x) {
                    Some((index, true)) => (TrackCursor::ResizeStart, Some(index), None),
                    Some((index, false)) => (TrackCursor::ResizeEnd, Some(index), None),
                    None => match zoom_clip_at(&guard, width, x) {
                        Some(index) => (TrackCursor::Grab, Some(index), None),
                        None if in_extend_band(&guard, width, x) => {
                            (TrackCursor::ResizeEnd, None, None)
                        }
                        None => (
                            TrackCursor::None,
                            None,
                            Some(x_to_timeline(&guard, width, x)),
                        ),
                    },
                }
            })
        },
        hover,
        hover_time,
        set_band_hover,
    );

    // Right-click a clip to act on it in place. This is the only way to delete
    // a clip now, so a click that misses every clip opens nothing rather than
    // silently acting on whatever happened to be selected.
    let menu = GestureClick::new();
    menu.set_button(3);
    menu.connect_pressed({
        let state = state.clone();
        let redraw = redraw.clone();
        let lanes = lanes.clone();
        move |gesture, _, x, y| {
            if !lanes.is_open(TimelineLane::Zoom) {
                return;
            }
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let index = {
                let guard = state.lock().unwrap();
                zoom_clip_at(&guard, width, x)
            };
            let Some(index) = index else {
                return;
            };
            {
                let mut guard = state.lock().unwrap();
                select_zoom(&mut guard, Some(index));
            }
            redraw();
            let Some(area) = gesture
                .widget()
                .and_then(|widget| widget.downcast::<DrawingArea>().ok())
            else {
                return;
            };
            show_clip_menu(
                &area,
                ClipMenuTarget::Zoom(index),
                x,
                y,
                state.clone(),
                redraw.clone(),
            );
        }
    });
    area.add_controller(menu);
}

/// Pressing the sound lane opens it and picks the piece under the pointer, so
/// the Clip panel edits the sound of the piece that was clicked. The lane has
/// no clips of its own: it draws the composition's pieces and their waveform.
pub fn bind_sound_lane(
    area: &DrawingArea,
    state: Arc<Mutex<VideoEditState>>,
    lanes: LaneControls,
    redraw: Rc<dyn Fn()>,
) {
    let click = GestureClick::new();
    click.set_button(1);
    click.connect_pressed({
        let state = state.clone();
        let redraw = redraw.clone();
        let lanes = lanes.clone();
        move |gesture, _, x, _| {
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            {
                let mut guard = state.lock().unwrap();
                // The piece under the pointer is the one the video lane draws
                // there, so the click selects it exactly as a click on the
                // video clip would.
                let segment = video_layout(&guard, width)
                    .into_iter()
                    .find(|&(_, _, x0, x1)| x >= x0 && x <= x1)
                    .map(|(_, segment, _, _)| segment);
                if let Some(index) = segment {
                    select_video(&mut guard, Some(index));
                }
            }
            lanes.open(TimelineLane::Sound);
            redraw();
        }
    });
    area.add_controller(click);
}

/// A redaction-lane drag: seeking, or trimming one edge of a time group.
#[derive(Clone)]
enum RedactionDrag {
    Edge {
        /// The masks as they were when the drag began. Every update rebuilds
        /// from this snapshot, so a mask removed by an earlier update cannot
        /// shift the indices the rest of the drag uses.
        base: Rc<Vec<RedactionMask>>,
        masks: Vec<usize>,
        is_start: bool,
    },
    Seek,
}

/// What a press on the open Redact lane found under the pointer.
enum RedactionHit {
    Mask(usize),
    Group(RedactionGroup),
}

fn redaction_scan_running(state: &VideoEditState) -> bool {
    state.redact.scan.is_some() || state.redact.scan_targets.is_some()
}

/// A press on the thin Redact lane opens it and selects the mask under the
/// pointer; on the open lane it selects the time group under it, opens the
/// Redact panel and seeks to the group's start. Dragging a group's edge trims
/// every mask in it, and Delete or BackSpace removes the group. Selection stays
/// available while a scan runs; trimming and deleting do not.
pub fn bind_redaction_lane(
    area: &DrawingArea,
    state: Arc<Mutex<VideoEditState>>,
    media: Rc<RefCell<Option<MediaStream>>>,
    pause: Rc<dyn Fn()>,
    redraw: Rc<dyn Fn()>,
    lanes: LaneControls,
    hover: Rc<Cell<Option<usize>>>,
) {
    let click = GestureClick::new();
    click.set_button(1);
    // A press on a resting lane only opens it: the drag that may follow must
    // not trim a mask the thin strip never showed.
    let resting_press = Rc::new(Cell::new(false));
    click.connect_pressed({
        let state = state.clone();
        let media = media.clone();
        let pause = pause.clone();
        let redraw = redraw.clone();
        let lanes = lanes.clone();
        let resting_press = resting_press.clone();
        move |gesture, _, x, y| {
            let Some(widget) = gesture.widget() else {
                return;
            };
            widget.grab_focus();
            let width = widget.allocated_width().max(1) as f64;
            let height = widget.allocated_height().max(1) as f64;
            let resting = !lanes.is_open(TimelineLane::Redact);
            resting_press.set(resting);
            let hit = {
                let guard = state.lock().unwrap();
                if resting {
                    redaction_mask_at(&guard, width, x).map(RedactionHit::Mask)
                } else {
                    redaction_group_at(&guard, width, height, x, y)
                        .map(RedactionHit::Group)
                }
            };
            if resting {
                lanes.open(TimelineLane::Redact);
            }
            match hit {
                Some(RedactionHit::Mask(index)) => {
                    // A mask picked from the resting strip is not one of a
                    // filtered group, so the sidebar goes back to every mask.
                    state.lock().unwrap().redact.selected_group = None;
                    crate::recording::editor::window::redaction_panel::select_redaction(
                        state.clone(),
                        media.clone(),
                        index,
                        redraw.clone(),
                        pause.clone(),
                    );
                }
                Some(RedactionHit::Group(group)) => {
                    crate::recording::editor::window::redaction_panel::select_redaction_group(
                        state.clone(),
                        media.clone(),
                        group,
                        redraw.clone(),
                        pause.clone(),
                    );
                }
                None => redraw(),
            }
        }
    });
    area.add_controller(click);

    let drag_kind = Rc::new(RefCell::new(None::<RedactionDrag>));
    let drag = GestureDrag::new();
    drag.set_button(1);
    drag.connect_drag_begin({
        let state = state.clone();
        let drag_kind = drag_kind.clone();
        let resting_press = resting_press.clone();
        let lanes = lanes.clone();
        move |gesture, x, y| {
            let kind = if resting_press.replace(false) {
                None
            } else if let Some(widget) = gesture.widget() {
                let width = widget.allocated_width().max(1) as f64;
                let height = widget.allocated_height().max(1) as f64;
                let mut guard = state.lock().unwrap();
                if !lanes.is_open(TimelineLane::Redact) || redaction_scan_running(&guard) {
                    None
                } else if near_playhead(&guard, width, x) {
                    Some(RedactionDrag::Seek)
                } else if let Some((group, is_start)) =
                    redaction_group_edge_at(&guard, width, height, x, y)
                {
                    // One undo step for the whole drag, taken before the first
                    // boundary moves. The base snapshot lets every update
                    // rebuild the group without shifted indices.
                    guard.record_redaction_edit();
                    guard.redact.selected_group = Some((group.start, group.end));
                    guard.redact.selected = group.masks.iter().copied().min();
                    guard.redact.notice = None;
                    let base = Rc::new(guard.redactions.clone());
                    Some(RedactionDrag::Edge {
                        base,
                        masks: group.masks,
                        is_start,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            *drag_kind.borrow_mut() = kind;
        }
    });
    drag.connect_drag_update({
        let state = state.clone();
        let media = media.clone();
        let drag_kind = drag_kind.clone();
        let redraw = redraw.clone();
        move |gesture, offset_x, _| {
            let Some((start_x, _)) = gesture.start_point() else {
                return;
            };
            let Some(widget) = gesture.widget() else {
                return;
            };
            let width = widget.allocated_width().max(1) as f64;
            let kind = drag_kind.borrow();
            match kind.as_ref() {
                Some(RedactionDrag::Seek) => {
                    seek_to_x(&state, &media, width, start_x + offset_x);
                }
                Some(RedactionDrag::Edge {
                    base,
                    masks,
                    is_start,
                }) => {
                    let mut guard = state.lock().unwrap();
                    if !redaction_scan_running(&guard) {
                        let composition = snap_timeline_to_playhead(
                            &guard,
                            width,
                            x_to_timeline(&guard, width, start_x + offset_x),
                        );
                        if let Some(source) = composition_time_to_source(&guard, composition) {
                            guard.redactions = (**base).clone();
                            let edge = if *is_start {
                                crate::recording::editor::redaction::MaskEdge::Start
                            } else {
                                crate::recording::editor::redaction::MaskEdge::End
                            };
                            let min_length = 1.0 / guard.metadata.export_frame_rate();
                            guard.trim_redaction_group(masks, edge, source, min_length);
                            select_trimmed_group(&mut guard, composition, *is_start);
                        }
                    }
                }
                None => {}
            }
            redraw();
        }
    });
    drag.connect_drag_end({
        let redraw = redraw.clone();
        move |_, _, _| redraw()
    });
    area.add_controller(drag);

    let area_for_hit = area.clone();
    let no_band_hover: Rc<dyn Fn(bool)> = Rc::new(|_| {});
    bind_track_cursor(
        area,
        {
            let state = state.clone();
            let lanes = lanes.clone();
            Rc::new(move |width, x, y| {
                // A resting lane shows no grips and offers no resize cursor.
                if !lanes.is_open(TimelineLane::Redact) {
                    return (TrackCursor::None, None, None);
                }
                let guard = state.lock().unwrap();
                // Editing is off while a scan runs, so a pointer there is not
                // over a handle.
                if redaction_scan_running(&guard) {
                    return (TrackCursor::None, None, None);
                }
                if near_playhead(&guard, width, x) {
                    return (TrackCursor::Playhead, None, None);
                }
                let height = area_for_hit.allocated_height().max(1) as f64;
                match redaction_group_hit_at(&guard, width, height, x, y) {
                    Some((ordinal, _, pill)) => {
                        let kind = match clip_edge_at(x, pill.x0, pill.x0 + pill.draw_width()) {
                            Some(true) => TrackCursor::ResizeStart,
                            Some(false) => TrackCursor::ResizeEnd,
                            None => TrackCursor::Grab,
                        };
                        (kind, Some(ordinal), None)
                    }
                    None => (TrackCursor::None, None, None),
                }
            })
        },
        hover,
        Rc::new(Cell::new(None)),
        no_band_hover,
    );

    // Delete and BackSpace remove the selected group while the lane is open,
    // or the selected mask when no group is selected. The lane takes focus on
    // press, so the keys do not fire while a text entry or the sidebar has it.
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed({
        let state = state.clone();
        let lanes = lanes.clone();
        let redraw = redraw.clone();
        move |_, key, _, _| {
            if !matches!(key, gdk::Key::Delete | gdk::Key::BackSpace)
                || !lanes.is_open(TimelineLane::Redact)
            {
                return glib::Propagation::Proceed;
            }
            let changed = {
                let mut guard = state.lock().unwrap();
                if redaction_scan_running(&guard) {
                    false
                } else {
                    let group = guard.redact.selected_group.and_then(|(start, end)| {
                        redaction_mask_groups(&guard)
                            .into_iter()
                            .find(|group| group.matches(start, end))
                    });
                    if let Some(group) = group {
                        guard.record_redaction_edit();
                        let removed = guard.delete_redaction_group(&group.masks);
                        guard.redact.selected = None;
                        guard.redact.selected_group = None;
                        guard.redact.notice = None;
                        removed
                    } else if let Some(index) = guard
                        .redact
                        .selected
                        .filter(|&index| index < guard.redactions.len())
                    {
                        guard.record_redaction_edit();
                        guard.redactions.remove(index);
                        guard.redact.selected = None;
                        guard.redact.notice = None;
                        true
                    } else {
                        false
                    }
                }
            };
            if changed {
                redraw();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    area.add_controller(keys);
    area.set_focusable(true);

    // Right-clicking the lane acts on what it hit: a group trims or deletes
    // every mask it holds, a mask on the resting strip on its own, and the
    // empty lane offers the tools that make a mask. Selection follows the hit
    // before the menu opens, so the menu acts on what the lane shows selected.
    let menu = GestureClick::new();
    menu.set_button(3);
    menu.connect_pressed({
        let state = state.clone();
        let media = media.clone();
        let pause = pause.clone();
        let redraw = redraw.clone();
        let lanes = lanes.clone();
        move |gesture, _, x, y| {
            let Some(widget) = gesture.widget() else {
                return;
            };
            let width = widget.allocated_width().max(1) as f64;
            let height = widget.allocated_height().max(1) as f64;
            let hit = {
                let guard = state.lock().unwrap();
                if lanes.is_open(TimelineLane::Redact) {
                    redaction_group_at(&guard, width, height, x, y).map(RedactMenuTarget::Group)
                } else {
                    redaction_mask_at(&guard, width, x).map(RedactMenuTarget::Mask)
                }
            };
            let target = match hit {
                Some(RedactMenuTarget::Group(group)) => {
                    {
                        let mut guard = state.lock().unwrap();
                        guard.redact.selected_group = Some((group.start, group.end));
                        guard.redact.selected = group.masks.iter().copied().min();
                    }
                    RedactMenuTarget::Group(group)
                }
                Some(RedactMenuTarget::Mask(index)) => {
                    crate::recording::editor::window::redaction_panel::select_redaction(
                        state.clone(),
                        media.clone(),
                        index,
                        redraw.clone(),
                        pause.clone(),
                    );
                    RedactMenuTarget::Mask(index)
                }
                Some(RedactMenuTarget::Lane) | None => RedactMenuTarget::Lane,
            };
            // The menu and the lane agree: a menu opened from the resting strip
            // leaves the lane it edited in view.
            lanes.open(TimelineLane::Redact);
            redraw();
            let Some(area) = widget.downcast::<DrawingArea>().ok() else {
                return;
            };
            show_redaction_menu(
                &area,
                target,
                x,
                y,
                state.clone(),
                redraw.clone(),
                pause.clone(),
            );
        }
    });
    area.add_controller(menu);
}

/// Keep the lane selection on the group the trimmed boundary left behind, or
/// clear it when the drag removed every mask in the group.
fn select_trimmed_group(state: &mut VideoEditState, boundary: f64, is_start: bool) {
    let groups = redaction_mask_groups(state);
    let group = if is_start {
        groups.iter().find(|group| group.end > boundary + 1e-6)
    } else {
        groups.iter().rev().find(|group| group.start < boundary - 1e-6)
    };
    match group {
        Some(group) => {
            state.redact.selected_group = Some((group.start, group.end));
            state.redact.selected = group.masks.iter().copied().min();
        }
        None => {
            state.redact.selected_group = None;
            state.redact.selected = None;
        }
    }
}

/// The topmost group under a point, with its ordinal and pill. The ordinal is
/// the hover token the painter compares against its own group order.
fn redaction_group_hit_at(
    state: &VideoEditState,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
) -> Option<(usize, RedactionGroup, RedactionPill)> {
    let groups = redaction_mask_groups(state);
    let pills = redaction_group_pills(&groups, state, width, height);
    groups
        .into_iter()
        .zip(pills)
        .enumerate()
        .rev()
        .find(|(_, (_, pill))| {
            let right = pill.x0 + pill.draw_width();
            x >= pill.x0 && x <= right && y >= pill.y && y <= pill.y + pill.h
        })
        .map(|(ordinal, (group, pill))| (ordinal, group, pill))
}

/// The group under a point in the open lane. Groups replaced by a running scan
/// are not drawn, so a click cannot land on one.
fn redaction_group_at(
    state: &VideoEditState,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
) -> Option<RedactionGroup> {
    redaction_group_hit_at(state, width, height, x, y).map(|(_, group, _)| group)
}

fn redaction_group_edge_at(
    state: &VideoEditState,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
) -> Option<(RedactionGroup, bool)> {
    let groups = redaction_mask_groups(state);
    let pills = redaction_group_pills(&groups, state, width, height);
    groups
        .into_iter()
        .zip(pills)
        .rev()
        .find_map(|(group, pill)| {
            if y < pill.y || y > pill.y + pill.h {
                return None;
            }
            clip_edge_at(x, pill.x0, pill.x0 + pill.draw_width())
                .map(|is_start| (group, is_start))
        })
}

fn redaction_mask_at(state: &VideoEditState, width: f64, x: f64) -> Option<usize> {
    state
        .redactions
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, mask)| {
            redaction_intervals(state, mask)
                .into_iter()
                .any(|(start, end)| {
                    let start_x = state.time_to_x(start, width);
                    let end_x = state.time_to_x(end, width).max(start_x + 4.0);
                    x >= start_x && x <= end_x
                })
                .then_some(index)
        })
}

pub fn bind_track_cursor(
    area: &DrawingArea,
    hit: Rc<dyn Fn(f64, f64, f64) -> (TrackCursor, Option<usize>, Option<f64>)>,
    hover: Rc<Cell<Option<usize>>>,
    hover_time: Rc<Cell<Option<f64>>>,
    set_band_hover: Rc<dyn Fn(bool)>,
) {
    let motion = EventControllerMotion::new();
    motion.connect_motion({
        let hover = hover.clone();
        let hover_time = hover_time.clone();
        let area = area.clone();
        move |controller, x, y| {
            let Some(widget) = controller.widget() else {
                return;
            };
            let width = widget.allocated_width().max(1) as f64;
            let (kind, index, time) = hit(width, x, y);
            hover.set(index);
            hover_time.set(time);
            area.queue_draw();
            let cursor = match kind {
                TrackCursor::ResizeStart => gdk::Cursor::from_name("w-resize", None),
                TrackCursor::ResizeEnd => gdk::Cursor::from_name("e-resize", None),
                TrackCursor::Grab => gdk::Cursor::from_name("grab", None),
                TrackCursor::Playhead => gdk::Cursor::from_name("ew-resize", None),
                TrackCursor::None => None,
            };
            widget.set_cursor(cursor.as_ref());
        }
    });
    motion.connect_leave({
        let hover = hover.clone();
        let hover_time = hover_time.clone();
        let area = area.clone();
        let set_band_hover = set_band_hover.clone();
        move |controller| {
            hover.set(None);
            hover_time.set(None);
            set_band_hover(false);
            area.queue_draw();
            if let Some(widget) = controller.widget() {
                widget.set_cursor(None);
            }
        }
    });
    area.add_controller(motion);
}
