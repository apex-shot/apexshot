use super::redaction_layer::{PreviewRedactionFrame, RedactionLayer};
use super::squircle_clip::{relative_camera_transform, SquircleClip};
use super::{crop_dialog, footer};
use crate::recording::editor::click_effect::ease_out_cubic;
use crate::recording::editor::model::background_render::render_gradient;
use crate::recording::editor::model::{
    float_crop_rect, format_timecode, source_to_zoomed_point, view_to_source,
    zoom_camera_transform, ClickEffect, CursorSettings, EditorTool, VideoBackground,
    VideoEditState, VideoGradient, ZoomMode, FRAME_ASPECT_RATIOS,
};
use crate::recording::editor::redaction::{
    match_scan_boxes, scan_found_label, scan_readout_time, MaskHover, RedactionKind, RedactionMask,
    RedactionRect, RedactionSpan, ScanFrame, ScanTargets, SCAN_DONE_FADE_SECONDS,
    SCAN_DONE_HOLD_SECONDS,
};
use crate::recording::editor::ripple_preview::{PreviewRipple, PreviewRippleClick};
use crate::recording::editor::sidecar::CursorMotion;
use crate::settings::ui_support::align_popover_to_trigger;
use gtk4::{
    gdk, glib, prelude::*, Align, ApplicationWindow, AspectFrame, Box as GtkBox, Button,
    CssProvider, DrawingArea, EventControllerMotion, GestureClick, GestureDrag, Image, Label,
    MediaStream, Orientation, Overlay, Picture, Popover, Separator,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::capture::editor::window::icon_names;
use crate::i18n::t;

/// One corner of the selected hand-drawn mask, dragged to resize it.
#[derive(Clone, Copy, Debug)]
struct RedactionResize {
    index: usize,
    /// The corner that stays put, in normalized source coordinates.
    opposite: (f64, f64),
}

/// A live drag inside the selected hand-drawn mask, moving it whole.
#[derive(Clone, Copy, Debug)]
struct RedactionMove {
    index: usize,
    /// The mask's rectangle when the drag began.
    origin: RedactionRect,
    /// The normalized source point under the press.
    grab: (f64, f64),
}

/// How far from a handle's centre a press still grabs it, in layer pixels.
const REDACTION_HANDLE_HIT_RADIUS: f64 = 10.0;
/// The side of a drawn resize handle, in layer pixels.
const REDACTION_HANDLE_SIZE: f64 = 7.0;

pub(super) fn build_preview(
    state: Arc<Mutex<VideoEditState>>,
    estimate_label: Label,
) -> (GtkBox, MediaStream, Button) {
    build_preview_inner(state, estimate_label, None, true, Rc::new(|| {}))
}

pub(super) fn build_preview_with_media(
    state: Arc<Mutex<VideoEditState>>,
    estimate_label: Label,
    media: Option<MediaStream>,
    on_change: Rc<dyn Fn()>,
) -> (GtkBox, MediaStream, Button) {
    build_preview_inner(state, estimate_label, media, false, on_change)
}

fn build_preview_inner(
    state: Arc<Mutex<VideoEditState>>,
    estimate_label: Label,
    media: Option<MediaStream>,
    show_player_bar: bool,
    on_change: Rc<dyn Fn()>,
) -> (GtkBox, MediaStream, Button) {
    let (path, has_video) = {
        let state = state.lock().unwrap();
        (
            state.metadata.path.clone(),
            state.metadata.duration_seconds > 0.0,
        )
    };

    let root = GtkBox::new(Orientation::Vertical, 0);
    root.add_css_class("recording-editor-preview-frame");
    root.set_hexpand(true);
    root.set_vexpand(true);

    let workspace = GtkBox::new(Orientation::Vertical, 0);
    workspace.add_css_class("recording-editor-preview-workspace");
    workspace.set_hexpand(true);
    workspace.set_vexpand(true);
    workspace.set_halign(Align::Fill);
    workspace.set_valign(Align::Fill);

    let media =
        media.unwrap_or_else(|| super::frame_stream::open_preview_stream(Some(path.as_path())));
    media.set_loop(false);

    let picture = Picture::for_paintable(&media);
    picture.add_css_class("recording-editor-video");
    picture.set_hexpand(true);
    picture.set_vexpand(true);
    picture.set_halign(Align::Fill);
    picture.set_valign(Align::Fill);
    picture.set_content_fit(gtk4::ContentFit::Contain);
    picture.set_can_shrink(true);
    picture.add_css_class("recording-editor-video-zoom-live");
    picture.set_visible(has_video);
    let zoom_css = CssProvider::new();
    if let Some(display) = gtk4::gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &zoom_css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 3,
        );
    }

    // The card's corner radius follows the Background panel's slider. It is
    // drawn with the image editor's squircle path via a mask, because CSS
    // `border-radius` can only draw circular corners.
    let squircle = SquircleClip::new();
    squircle.set_hexpand(true);
    squircle.set_vexpand(true);
    squircle.set_halign(Align::Fill);
    squircle.set_valign(Align::Fill);
    squircle.append(&picture);

    let clip = Overlay::new();
    clip.add_css_class("recording-editor-preview-clip");
    clip.set_overflow(gtk4::Overflow::Hidden);
    clip.set_hexpand(true);
    clip.set_vexpand(true);
    clip.set_halign(Align::Fill);
    clip.set_valign(Align::Fill);
    let bounds = GtkBox::new(Orientation::Vertical, 0);
    bounds.set_hexpand(true);
    bounds.set_vexpand(true);
    clip.set_child(Some(&bounds));
    clip.add_overlay(&squircle);

    let overlay = Overlay::new();
    overlay.add_css_class("recording-editor-preview-canvas");
    overlay.set_hexpand(true);
    overlay.set_vexpand(true);
    overlay.set_halign(Align::Fill);
    overlay.set_valign(Align::Fill);
    overlay.set_overflow(gtk4::Overflow::Hidden);

    // Background sits behind the video so wallpaper/color surrounds the
    // padded canvas instead of painting over the footage. `clip` (the video)
    // becomes an overlay with an 18px inset when a background is active,
    // leaving the fill visible around it.
    let bg_box = GtkBox::new(Orientation::Vertical, 0);
    bg_box.add_css_class("recording-editor-preview-bg");
    bg_box.set_hexpand(true);
    bg_box.set_vexpand(true);
    bg_box.set_halign(Align::Fill);
    bg_box.set_valign(Align::Fill);
    let bg_picture = Picture::new();
    bg_picture.add_css_class("recording-editor-preview-bg-image");
    bg_picture.set_hexpand(true);
    bg_picture.set_vexpand(true);
    bg_picture.set_halign(Align::Fill);
    bg_picture.set_valign(Align::Fill);
    bg_picture.set_content_fit(gtk4::ContentFit::Cover);
    bg_picture.set_can_shrink(true);
    bg_picture.set_visible(false);
    let bg_css = CssProvider::new();
    if let Some(display) = gtk4::gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &bg_css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
        );
    }
    let bg_stack = Overlay::new();
    bg_stack.set_hexpand(true);
    bg_stack.set_vexpand(true);
    bg_stack.set_halign(Align::Fill);
    bg_stack.set_valign(Align::Fill);
    bg_stack.set_child(Some(&bg_box));
    bg_stack.add_overlay(&bg_picture);
    overlay.set_child(Some(&bg_stack));
    overlay.add_overlay(&clip);

    let initial_ratio = {
        let state = state.lock().unwrap();
        let (w, h) = state.output_dimensions();
        canvas_ratio(w, h)
    };
    let stage = AspectFrame::new(0.5, 0.5, initial_ratio, false);
    stage.add_css_class("recording-editor-preview-stage");
    stage.set_hexpand(true);
    stage.set_vexpand(true);
    stage.set_halign(Align::Fill);
    stage.set_valign(Align::Fill);
    stage.set_child(Some(&overlay));

    let cursor_layer = DrawingArea::new();
    cursor_layer.add_css_class("recording-editor-cursor-layer");
    cursor_layer.set_hexpand(true);
    cursor_layer.set_vexpand(true);
    cursor_layer.set_can_target(true);
    let placing_focus = Rc::new(Cell::new(false));
    // Source pixel under the pointer while the Add zoom tool is armed; the
    // outline of the zoom it would place is drawn there.
    let add_zoom_hover: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
    // Draft manual redaction rectangle in cursor-layer pixels while its drag
    // is active. Session-only, like the zoom hover outline.
    let redact_draft: Rc<Cell<Option<(f64, f64, f64, f64)>>> = Rc::new(Cell::new(None));
    let redact_drag_start: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
    // The selected mask's live geometry while one of its corner handles is
    // dragged, in normalized source coordinates.
    let redact_resize: Rc<Cell<Option<RedactionResize>>> = Rc::new(Cell::new(None));
    let redact_resize_draft: Rc<Cell<Option<RedactionRect>>> = Rc::new(Cell::new(None));
    // A drag inside the selected mask moves it; it shares the resize draft.
    let redact_move: Rc<Cell<Option<RedactionMove>>> = Rc::new(Cell::new(None));
    // The selected mask's handle or body under the pointer.
    let redact_hover: Rc<Cell<Option<MaskHover>>> = Rc::new(Cell::new(None));
    // The redaction pass sits inside the squircle, over the picture and under
    // the cursor chrome, so camera samples blur it with the footage.
    let redaction_layer = RedactionLayer::new();
    redaction_layer.set_hexpand(true);
    redaction_layer.set_vexpand(true);
    redaction_layer.set_halign(Align::Fill);
    redaction_layer.set_valign(Align::Fill);
    redaction_layer.set_can_target(false);
    redaction_layer.attach_picture(&picture);
    squircle.add_camera_overlay(&redaction_layer);
    // Display state for the scan preview: the current frame's texture, the
    // boxes gliding between frames, and the readout chip's cached layout.
    let scan_overlay: Rc<RefCell<ScanOverlay>> = Rc::new(RefCell::new(ScanOverlay::default()));
    let preview_playing = Rc::new(Cell::new(false));
    let camera_cursor = DrawingArea::new();
    camera_cursor.set_hexpand(true);
    camera_cursor.set_vexpand(true);
    camera_cursor.set_can_target(false);
    camera_cursor.set_draw_func({
        let state = state.clone();
        let placing_focus = placing_focus.clone();
        move |_, cr, width, height| {
            draw_preview_overlays(
                &state,
                cr,
                width,
                height,
                placing_focus.get(),
                None,
                None,
                None,
                None,
                true,
                false,
                None,
            );
        }
    });
    squircle.add_camera_overlay(&camera_cursor);
    cursor_layer.set_draw_func({
        let state = state.clone();
        let placing_focus = placing_focus.clone();
        let add_zoom_hover = add_zoom_hover.clone();
        let redact_draft = redact_draft.clone();
        let redact_resize_draft = redact_resize_draft.clone();
        let redact_hover = redact_hover.clone();
        let scan_overlay = scan_overlay.clone();
        let preview_playing = preview_playing.clone();
        move |_, cr, width, height| {
            draw_preview_overlays(
                &state,
                cr,
                width,
                height,
                placing_focus.get(),
                add_zoom_hover.get(),
                redact_draft.get(),
                redact_resize_draft.get(),
                redact_hover.get(),
                false,
                !preview_playing.get(),
                Some(&scan_overlay),
            );
        }
    });
    overlay.add_overlay(&cursor_layer);

    let empty_hint = Label::new(Some(&t("Click to open a video, or drop one here")));
    empty_hint.add_css_class("recording-editor-empty-preview-hint");
    empty_hint.set_halign(Align::Center);
    empty_hint.set_valign(Align::Center);
    empty_hint.set_wrap(true);
    empty_hint.set_can_target(false);
    empty_hint.set_visible(!has_video);
    overlay.add_overlay(&empty_hint);

    let zoom_badge = Label::new(None);
    zoom_badge.add_css_class("recording-editor-dim-badge");
    zoom_badge.set_halign(Align::End);
    zoom_badge.set_valign(Align::End);
    zoom_badge.set_margin_end(12);
    zoom_badge.set_margin_bottom(12);
    zoom_badge.set_can_target(false);
    overlay.add_overlay(&zoom_badge);

    // The armed Add zoom tool's prompt, along the bottom of the preview. The
    // Automatic button only appears when the recording carries pointer data,
    // because that is the only case where a generated zoom can follow it.
    let add_zoom_bar = GtkBox::new(Orientation::Horizontal, 8);
    add_zoom_bar.add_css_class("recording-editor-add-zoom-bar");
    add_zoom_bar.set_halign(Align::Center);
    add_zoom_bar.set_valign(Align::End);
    add_zoom_bar.set_margin_bottom(16);
    add_zoom_bar.set_visible(false);
    let add_zoom_hint_plain = t("Click where to zoom in");
    let add_zoom_hint_automatic = t("Click where to zoom in, or use Automatic zoom");
    let add_zoom_hint = Label::new(Some(&add_zoom_hint_plain));
    add_zoom_hint.add_css_class("recording-editor-add-zoom-hint");
    add_zoom_hint.set_can_target(false);
    let add_zoom_auto = Button::with_label(&t("Automatic zoom"));
    add_zoom_auto.add_css_class("recording-editor-add-zoom-auto");
    add_zoom_auto.set_tooltip_text(Some(&t(
        "Adds a zoom that automatically follows the mouse activity",
    )));
    add_zoom_auto.set_visible(false);
    add_zoom_bar.append(&add_zoom_hint);
    add_zoom_bar.append(&add_zoom_auto);
    overlay.add_overlay(&add_zoom_bar);

    let player = build_player_bar(true);
    wire_aspect_menu(
        &player.list,
        &player.popover,
        &player.aspect_label,
        &player.aspect_icon,
        state.clone(),
        estimate_label,
    );
    let play_button = player.play_button.clone();
    let clock = player.clock.clone();
    let aspect_label = player.aspect_label.clone();
    let aspect_icon = player.aspect_icon.clone();
    let player_bar = player.bar;

    {
        let state = state.clone();
        let zoom_badge = zoom_badge.clone();
        let cursor_layer = cursor_layer.clone();
        let picture = picture.clone();
        let clip = clip.clone();
        let zoom_css = zoom_css.clone();
        let squircle = squircle.clone();
        let bg_css = bg_css.clone();
        let bg_picture = bg_picture.clone();
        let overlay_tick = overlay.clone();
        let stage = stage.clone();
        let clock = clock.clone();
        let aspect_label = aspect_label.clone();
        let aspect_icon = aspect_icon.clone();
        let media_tick = media.clone();
        let placing_focus = placing_focus.clone();
        let cursor_layer_tick = cursor_layer.clone();
        let camera_cursor = camera_cursor.clone();
        let empty_hint = empty_hint.clone();
        let add_zoom_bar_tick = add_zoom_bar.clone();
        let add_zoom_hint_tick = add_zoom_hint.clone();
        let add_zoom_auto_tick = add_zoom_auto.clone();
        let add_zoom_hover_tick = add_zoom_hover.clone();
        let redact_draft_tick = redact_draft.clone();
        let redact_drag_start_tick = redact_drag_start.clone();
        let redact_resize_tick = redact_resize.clone();
        let redact_resize_draft_tick = redact_resize_draft.clone();
        let redact_move_tick = redact_move.clone();
        let redact_hover_tick = redact_hover.clone();
        let redaction_layer_tick = redaction_layer.clone();
        let preview_playing_tick = preview_playing.clone();
        let add_zoom_hint_plain = add_zoom_hint_plain.clone();
        let add_zoom_hint_automatic = add_zoom_hint_automatic.clone();
        let last_zoom_css = Rc::new(RefCell::new(String::new()));
        let last_bg_css = Rc::new(RefCell::new(String::new()));
        let last_wallpaper = Rc::new(RefCell::new(String::new()));
        let last_gradient = Rc::new(RefCell::new(String::new()));
        let last_margins = Rc::new(RefCell::new((i32::MIN, 0, 0, 0)));
        let mask_state = state.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            let playing = media_tick.is_playing();
            // The stream presents a frame every 1/60 s while the transport
            // samples the playhead 20 times a second, so the media's own
            // timestamp is the frame the picture is showing.
            let seeking = media_tick.is_seeking();
            let media_timestamp_us = media_tick.timestamp();
            let (
                dims,
                video,
                zoom,
                playhead,
                duration,
                clock_now,
                clock_end,
                hidden,
                label,
                placing,
                armed,
                automatic,
                radius,
                background,
                retained,
                redact_armed,
            ) = {
                let s = state.lock().unwrap();
                let source_t = s.source_playhead();
                // Zoom clips are placed in composition seconds, so match them
                // on the playhead's timeline position: during a freeze hold the
                // source playhead is pinned and would freeze them.
                let timeline_t = s.playhead_seconds;
                let (scale, _) = s.eval_zoom_at(timeline_t, source_t);
                (
                    s.output_dimensions(),
                    s.video_rect_dimensions(),
                    scale,
                    source_t,
                    s.metadata.duration_seconds,
                    timeline_t,
                    s.content_end_seconds(),
                    s.video_hidden,
                    s.canvas_label(),
                    placing_manual(&s, playing),
                    // Playing puts the tool away without putting it out: the
                    // picture is moving, so there is nothing to aim at.
                    s.add_zoom_tool && !playing && s.has_source_video(),
                    s.supports_auto_zoom(),
                    s.background_corner_radius_px(),
                    s.background.clone(),
                    s.last_segment_end() > f64::EPSILON,
                    s.selected_tool == EditorTool::Redact
                        && s.redact.drawing
                        && !playing
                        && s.has_source_video(),
                )
            };
            // Mask rects follow the frame the picture shows, not the transport
            // tick's playhead sample. Paused and scrubbing frames keep the
            // playhead path (`None`).
            let displayed_source_t = mask_lookup_time(playing, seeking, media_timestamp_us);
            preview_playing_tick.set(playing);
            if !redact_armed || playing {
                redact_drag_start_tick.take();
                if redact_draft_tick.take().is_some() {
                    cursor_layer_tick.queue_draw();
                }
            }
            if playing {
                redact_resize_tick.take();
                redact_move_tick.take();
                if redact_resize_draft_tick.take().is_some() {
                    cursor_layer_tick.queue_draw();
                }
            }
            if (playing || redact_armed) && redact_hover_tick.take().is_some() {
                cursor_layer_tick.queue_draw();
            }
            placing_focus.set(placing);
            let cursor_name = if placing || armed || redact_armed {
                Some("crosshair")
            } else {
                redact_hover_tick.get().map(MaskHover::cursor_name)
            };
            let cursor = cursor_name.and_then(|name| gtk4::gdk::Cursor::from_name(name, None));
            cursor_layer_tick.set_cursor(cursor.as_ref());
            if !armed && add_zoom_hover_tick.take().is_some() {
                cursor_layer_tick.queue_draw();
            }
            let hint = if automatic {
                &add_zoom_hint_automatic
            } else {
                &add_zoom_hint_plain
            };
            if add_zoom_hint_tick.text() != hint.as_str() {
                add_zoom_hint_tick.set_text(hint);
            }
            add_zoom_auto_tick.set_visible(armed && automatic);
            add_zoom_bar_tick.set_visible(armed);
            picture.set_visible(duration > 0.0 && retained);
            cursor_layer_tick.set_visible(retained);
            empty_hint.set_visible(duration <= 0.0);
            picture.set_opacity(if hidden { 0.0 } else { 1.0 });
            clock.set_text(&format!(
                "{} / {}",
                format_timecode(clock_now),
                format_timecode(clock_end)
            ));
            aspect_label.set_text(label);
            aspect_icon.set_icon_name(Some(aspect_ratio_icon(label)));
            if zoom > 1.01 && !hidden && !placing {
                zoom_badge.set_text(&format!("{:.0}%", zoom * 100.0));
                zoom_badge.set_visible(true);
            } else {
                zoom_badge.set_visible(false);
            }
            let next_ratio = canvas_ratio(dims.0, dims.1);
            if (stage.ratio() - next_ratio).abs() > 0.001 {
                stage.set_ratio(next_ratio);
            }
            // Video rect first so the zoom transform below measures the
            // footage: the background fill surrounds the video with no black
            // letterbox bars. Covers the unpadded case too (zero margins),
            // and keeps cursor math mapped to the video.
            apply_preview_clip(
                &clip,
                &cursor_layer,
                &overlay_tick,
                video,
                dims,
                &last_margins,
            );
            apply_preview_radius(&squircle, video, radius);
            apply_preview_view(
                &state,
                &picture,
                &clip,
                &squircle,
                &redaction_layer_tick,
                &zoom_css,
                &last_zoom_css,
                clock_now,
                playhead,
                displayed_source_t,
                placing,
            );
            apply_preview_background(
                &bg_css,
                &bg_picture,
                &last_bg_css,
                &last_wallpaper,
                &last_gradient,
                &background,
                duration > 0.0,
                dims,
            );
            cursor_layer.queue_draw();
            camera_cursor.queue_draw();
            redaction_layer_tick.queue_draw();
            glib::ControlFlow::Continue
        });
        media.connect_notify_local(Some("timestamp"), {
            let state = mask_state;
            let redaction_layer = redaction_layer.clone();
            let media = media.clone();
            move |_, _| {
                if !media.is_playing() || media.is_seeking() {
                    return;
                }
                let timestamp_us = media.timestamp();
                if timestamp_us < 0 {
                    return;
                }
                refresh_redaction_frame(
                    &state,
                    &redaction_layer,
                    timestamp_us as f64 / 1_000_000.0,
                );
            }
        });
    }

    let drag = GestureDrag::new();
    drag.set_button(1);
    let dragging_focus = Rc::new(RefCell::new(None::<(f64, f64, f64, f64)>));
    drag.connect_drag_begin({
        let state = state.clone();
        let dragging_focus = dragging_focus.clone();
        let media = media.clone();
        let cursor_layer = cursor_layer.clone();
        move |gesture, x, y| {
            if media.is_playing() {
                return;
            }
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let height = gesture
                .widget()
                .map(|widget| widget.allocated_height().max(1) as f64)
                .unwrap_or(1.0);
            let view = {
                let mut state = state.lock().unwrap();
                if redaction_input_active(&state)
                    || !placing_manual(&state, false)
                    || state.zoom_locked
                {
                    return;
                }
                let view = state.crop_or_full();
                state.set_selected_zoom_center(view_to_source(view, x, y, width, height));
                view
            };
            *dragging_focus.borrow_mut() = Some(view);
            cursor_layer.queue_draw();
        }
    });
    drag.connect_drag_update({
        let state = state.clone();
        let dragging_focus = dragging_focus.clone();
        let cursor_layer = cursor_layer.clone();
        move |gesture, offset_x, offset_y| {
            let Some(view) = *dragging_focus.borrow() else {
                return;
            };
            let Some((start_x, start_y)) = gesture.start_point() else {
                return;
            };
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let height = gesture
                .widget()
                .map(|widget| widget.allocated_height().max(1) as f64)
                .unwrap_or(1.0);
            let mut state = state.lock().unwrap();
            if redaction_input_active(&state) {
                return;
            }
            state.set_selected_zoom_center(view_to_source(
                view,
                start_x + offset_x,
                start_y + offset_y,
                width,
                height,
            ));
            drop(state);
            cursor_layer.queue_draw();
        }
    });
    drag.connect_drag_end({
        let dragging_focus = dragging_focus.clone();
        move |_, _, _| {
            *dragging_focus.borrow_mut() = None;
        }
    });
    cursor_layer.add_controller(drag);

    // Manual redaction shares the preview's video-layer geometry: a drag with
    // the tool armed draws a new mask, while a drag on the selected mask's
    // corner handles resizes it and a drag inside it moves it.
    let redact_drag = GestureDrag::new();
    redact_drag.set_button(1);
    redact_drag.connect_drag_begin({
        let state = state.clone();
        let media = media.clone();
        let redact_drag_start = redact_drag_start.clone();
        let redact_draft = redact_draft.clone();
        let redact_resize = redact_resize.clone();
        let redact_move = redact_move.clone();
        let redact_resize_draft = redact_resize_draft.clone();
        let cursor_layer = cursor_layer.clone();
        move |gesture, x, y| {
            let playing = media.is_playing();
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let height = gesture
                .widget()
                .map(|widget| widget.allocated_height().max(1) as f64)
                .unwrap_or(1.0);
            let (resize_hit, move_hit) = if playing {
                (None, None)
            } else {
                let guard = state.lock().unwrap();
                let view = visible_source_view(
                    &guard,
                    guard.playhead_seconds,
                    guard.source_playhead(),
                    false,
                );
                match selected_manual_redaction(&guard, view, width, height) {
                    Some((index, rect, box_)) => {
                        let resize = redaction_handle_at(box_, rect, x, y)
                            .map(|opposite| (index, rect, opposite));
                        let inside = redaction_hover_at(box_, x, y) == Some(MaskHover::Body);
                        let moving = (resize.is_none() && inside).then(|| {
                            let source_width = guard.metadata.width.max(1) as f64;
                            let source_height = guard.metadata.height.max(1) as f64;
                            let grab = view_to_source(view, x, y, width, height);
                            RedactionMove {
                                index,
                                origin: rect,
                                grab: (grab.0 / source_width, grab.1 / source_height),
                            }
                        });
                        (resize, moving)
                    }
                    None => (None, None),
                }
            };
            if let Some((index, rect, opposite)) = resize_hit {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                redact_drag_start.set(Some((x, y)));
                redact_resize.set(Some(RedactionResize { index, opposite }));
                redact_resize_draft.set(Some(rect));
                cursor_layer.queue_draw();
                return;
            }
            if let Some(moving) = move_hit {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                redact_drag_start.set(Some((x, y)));
                redact_move.set(Some(moving));
                redact_resize_draft.set(Some(moving.origin));
                cursor_layer.queue_draw();
                return;
            }
            let armed = {
                let guard = state.lock().unwrap();
                !playing
                    && guard.selected_tool == EditorTool::Redact
                    && guard.redact.drawing
                    && !guard.video_hidden
                    && guard.active_redaction_segment().is_some()
            };
            if !armed {
                gesture.set_state(gtk4::EventSequenceState::Denied);
                return;
            }
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            redact_drag_start.set(Some((x, y)));
            redact_draft.set(Some((x, y, x, y)));
            cursor_layer.queue_draw();
        }
    });
    redact_drag.connect_drag_update({
        let state = state.clone();
        let media = media.clone();
        let redact_drag_start = redact_drag_start.clone();
        let redact_draft = redact_draft.clone();
        let redact_resize = redact_resize.clone();
        let redact_move = redact_move.clone();
        let redact_resize_draft = redact_resize_draft.clone();
        let cursor_layer = cursor_layer.clone();
        move |gesture, offset_x, offset_y| {
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let height = gesture
                .widget()
                .map(|widget| widget.allocated_height().max(1) as f64)
                .unwrap_or(1.0);
            if let Some(moving) = redact_move.get() {
                let Some((start_x, start_y)) = redact_drag_start.get() else {
                    redact_move.take();
                    redact_resize_draft.take();
                    return;
                };
                let next = {
                    let guard = state.lock().unwrap();
                    if media.is_playing()
                        || guard.selected_tool != EditorTool::Redact
                        || guard.redact.drawing
                        || guard.redact.selected != Some(moving.index)
                    {
                        None
                    } else {
                        let view = visible_source_view(
                            &guard,
                            guard.playhead_seconds,
                            guard.source_playhead(),
                            false,
                        );
                        let source_width = guard.metadata.width.max(1) as f64;
                        let source_height = guard.metadata.height.max(1) as f64;
                        let point = view_to_source(
                            view,
                            (start_x + offset_x).clamp(0.0, width),
                            (start_y + offset_y).clamp(0.0, height),
                            width,
                            height,
                        );
                        Some(moving.origin.translated(
                            point.0 / source_width - moving.grab.0,
                            point.1 / source_height - moving.grab.1,
                        ))
                    }
                };
                match next {
                    Some(rect) => redact_resize_draft.set(Some(rect)),
                    None => {
                        redact_move.take();
                        redact_drag_start.take();
                        redact_resize_draft.take();
                    }
                }
                cursor_layer.queue_draw();
                return;
            }
            if let Some(resize) = redact_resize.get() {
                let Some((start_x, start_y)) = redact_drag_start.get() else {
                    redact_resize.take();
                    redact_resize_draft.take();
                    return;
                };
                let next = {
                    let guard = state.lock().unwrap();
                    if media.is_playing()
                        || guard.selected_tool != EditorTool::Redact
                        || guard.redact.drawing
                        || guard.redact.selected != Some(resize.index)
                    {
                        None
                    } else {
                        let view = visible_source_view(
                            &guard,
                            guard.playhead_seconds,
                            guard.source_playhead(),
                            false,
                        );
                        let source_width = guard.metadata.width.max(1) as f64;
                        let source_height = guard.metadata.height.max(1) as f64;
                        let moving = view_to_source(
                            view,
                            (start_x + offset_x).clamp(0.0, width),
                            (start_y + offset_y).clamp(0.0, height),
                            width,
                            height,
                        );
                        RedactionRect::from_corners(
                            (moving.0 / source_width, moving.1 / source_height),
                            resize.opposite,
                        )
                        .filter(|rect| {
                            redaction_widget_rect(&guard, *rect, view, width, height)
                                .is_some_and(|(_, _, width, height)| width >= 4.0 && height >= 4.0)
                        })
                    }
                };
                match next {
                    Some(rect) => redact_resize_draft.set(Some(rect)),
                    None => {
                        redact_resize.take();
                        redact_drag_start.take();
                        redact_resize_draft.take();
                    }
                }
                cursor_layer.queue_draw();
                return;
            }
            let playing = media.is_playing();
            let armed = {
                let guard = state.lock().unwrap();
                !playing && guard.selected_tool == EditorTool::Redact && guard.redact.drawing
            };
            if !armed {
                redact_drag_start.take();
                if redact_draft.take().is_some() {
                    cursor_layer.queue_draw();
                }
                return;
            }
            let Some((start_x, start_y)) = redact_drag_start.get() else {
                return;
            };
            let x0 = start_x.clamp(0.0, width);
            let y0 = start_y.clamp(0.0, height);
            let x1 = (start_x + offset_x).clamp(0.0, width);
            let y1 = (start_y + offset_y).clamp(0.0, height);
            redact_draft.set(Some((x0, y0, x1, y1)));
            cursor_layer.queue_draw();
        }
    });
    redact_drag.connect_drag_end({
        let state = state.clone();
        let media = media.clone();
        let redact_drag_start = redact_drag_start.clone();
        let redact_draft = redact_draft.clone();
        let redact_resize = redact_resize.clone();
        let redact_move = redact_move.clone();
        let redact_resize_draft = redact_resize_draft.clone();
        let cursor_layer = cursor_layer.clone();
        let on_change = on_change.clone();
        move |gesture, offset_x, offset_y| {
            if let Some(moving) = redact_move.take() {
                redact_drag_start.take();
                let rect = redact_resize_draft.take();
                cursor_layer.queue_draw();
                let committed = rect
                    .filter(|rect| *rect != moving.origin)
                    .is_some_and(|rect| {
                        let mut guard = state.lock().unwrap();
                        !media.is_playing()
                            && guard.selected_tool == EditorTool::Redact
                            && guard.redact.selected == Some(moving.index)
                            && guard.resize_manual_redaction(moving.index, rect)
                    });
                let _ = committed;
                on_change();
                return;
            }
            if let Some(resize) = redact_resize.take() {
                redact_drag_start.take();
                let rect = redact_resize_draft.take();
                cursor_layer.queue_draw();
                let committed = rect.is_some_and(|rect| {
                    let mut guard = state.lock().unwrap();
                    !media.is_playing()
                        && guard.selected_tool == EditorTool::Redact
                        && guard.redact.selected == Some(resize.index)
                        && guard.resize_manual_redaction(resize.index, rect)
                });
                let _ = committed;
                on_change();
                return;
            }
            let Some((start_x, start_y)) = redact_drag_start.take() else {
                return;
            };
            let width = gesture
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let height = gesture
                .widget()
                .map(|widget| widget.allocated_height().max(1) as f64)
                .unwrap_or(1.0);
            let x0 = start_x.clamp(0.0, width);
            let y0 = start_y.clamp(0.0, height);
            let x1 = (start_x + offset_x).clamp(0.0, width);
            let y1 = (start_y + offset_y).clamp(0.0, height);
            let playing = media.is_playing();
            let committed = {
                let mut guard = state.lock().unwrap();
                if playing || guard.selected_tool != EditorTool::Redact || !guard.redact.drawing {
                    false
                } else {
                    guard.redact.drawing = false;
                    let mut committed = false;
                    if (x1 - x0).abs() >= 4.0 && (y1 - y0).abs() >= 4.0 {
                        if let Some((segment_start, segment_end)) = guard.active_redaction_segment()
                        {
                            let view = visible_source_view(
                                &guard,
                                guard.playhead_seconds,
                                guard.source_playhead(),
                                false,
                            );
                            let source_width = guard.metadata.width.max(1) as f64;
                            let source_height = guard.metadata.height.max(1) as f64;
                            let a = view_to_source(view, x0, y0, width, height);
                            let b = view_to_source(view, x1, y1, width, height);
                            if let Some(rect) = RedactionRect::from_corners(
                                (a.0 / source_width, a.1 / source_height),
                                (b.0 / source_width, b.1 / source_height),
                            ) {
                                guard.record_redaction_edit();
                                guard.redactions.push(RedactionMask {
                                    kind: RedactionKind::Manual,
                                    spans: vec![RedactionSpan {
                                        start: segment_start,
                                        end: segment_end,
                                        rect,
                                    }],
                                });
                                guard.redact.selected = Some(guard.redactions.len() - 1);
                                guard.redact.notice = None;
                                committed = true;
                            }
                        }
                    }
                    committed
                }
            };
            redact_draft.set(None);
            cursor_layer.queue_draw();
            let _ = committed;
            on_change();
        }
    });
    // Over the selected hand-drawn mask the pointer names what a press does:
    // a resize arrow on a corner handle, a move cursor inside.
    let redact_motion = EventControllerMotion::new();
    redact_motion.connect_motion({
        let state = state.clone();
        let media = media.clone();
        let redact_resize = redact_resize.clone();
        let redact_move = redact_move.clone();
        let redact_hover = redact_hover.clone();
        let cursor_layer = cursor_layer.clone();
        move |controller, x, y| {
            if redact_resize.get().is_some() || redact_move.get().is_some() {
                return;
            }
            let width = controller
                .widget()
                .map(|widget| widget.allocated_width().max(1) as f64)
                .unwrap_or(1.0);
            let height = controller
                .widget()
                .map(|widget| widget.allocated_height().max(1) as f64)
                .unwrap_or(1.0);
            let hover = if media.is_playing() {
                None
            } else {
                let guard = state.lock().unwrap();
                let view = visible_source_view(
                    &guard,
                    guard.playhead_seconds,
                    guard.source_playhead(),
                    false,
                );
                selected_manual_redaction(&guard, view, width, height)
                    .and_then(|(_, _, box_)| redaction_hover_at(box_, x, y))
            };
            if redact_hover.get() != hover {
                redact_hover.set(hover);
                cursor_layer.queue_draw();
            }
        }
    });
    redact_motion.connect_leave({
        let redact_resize = redact_resize.clone();
        let redact_move = redact_move.clone();
        let redact_hover = redact_hover.clone();
        let cursor_layer = cursor_layer.clone();
        move |_| {
            if redact_resize.get().is_some() || redact_move.get().is_some() {
                return;
            }
            if redact_hover.take().is_some() {
                cursor_layer.queue_draw();
            }
        }
    });
    cursor_layer.add_controller(redact_motion);

    cursor_layer.add_controller(redact_drag);

    // While the Add zoom tool is armed the outline follows the pointer, so a
    // click already shows the framing it will place. The controllers sit on
    // the stage rather than the cursor layer so a click that lands on the
    // prompt still places, exactly as it does on the video.
    let motion = EventControllerMotion::new();
    motion.connect_motion({
        let state = state.clone();
        let media = media.clone();
        let cursor_layer = cursor_layer.clone();
        let add_zoom_hover = add_zoom_hover.clone();
        move |_, x, y| {
            if media.is_playing() {
                return;
            }
            let Some((px, py)) = video_layer_point(&cursor_layer, x, y) else {
                if add_zoom_hover.take().is_some() {
                    cursor_layer.queue_draw();
                }
                return;
            };
            let point = {
                let state = state.lock().unwrap();
                if !state.add_zoom_tool
                    || !state.has_source_video()
                    || redaction_input_active(&state)
                {
                    return;
                }
                let view = visible_source_view(
                    &state,
                    state.playhead_seconds,
                    state.source_playhead(),
                    false,
                );
                view_to_source(
                    view,
                    px,
                    py,
                    cursor_layer.allocated_width().max(1) as f64,
                    cursor_layer.allocated_height().max(1) as f64,
                )
            };
            if add_zoom_hover.replace(Some(point)) != Some(point) {
                cursor_layer.queue_draw();
            }
        }
    });
    motion.connect_leave({
        let cursor_layer = cursor_layer.clone();
        let add_zoom_hover = add_zoom_hover.clone();
        move |_| {
            if add_zoom_hover.take().is_some() {
                cursor_layer.queue_draw();
            }
        }
    });
    overlay.add_controller(motion);

    // A click on the video places the zoom at the playhead, aimed at the point
    // clicked, and puts the tool away so the sidebar can show the new clip.
    let place = GestureClick::new();
    place.set_button(1);
    place.connect_released({
        let state = state.clone();
        let media = media.clone();
        let cursor_layer = cursor_layer.clone();
        let overlay = overlay.clone();
        let add_zoom_auto = add_zoom_auto.clone();
        let add_zoom_hover = add_zoom_hover.clone();
        let on_change = on_change.clone();
        move |_, _, x, y| {
            if media.is_playing() {
                return;
            }
            // A press on the prompt's button is that button's, not a
            // placement.
            if let Some(picked) = overlay.pick(x, y, gtk4::PickFlags::DEFAULT) {
                let button = add_zoom_auto.upcast_ref::<gtk4::Widget>();
                if &picked == button || picked.is_ancestor(button) {
                    return;
                }
            }
            let Some((px, py)) = video_layer_point(&cursor_layer, x, y) else {
                return;
            };
            let placed = {
                let mut state = state.lock().unwrap();
                if !state.add_zoom_tool || state.redact.drawing {
                    return;
                }
                let view = visible_source_view(
                    &state,
                    state.playhead_seconds,
                    state.source_playhead(),
                    false,
                );
                let point = view_to_source(
                    view,
                    px,
                    py,
                    cursor_layer.allocated_width().max(1) as f64,
                    cursor_layer.allocated_height().max(1) as f64,
                );
                let placed = state.place_manual_zoom_at_playhead(point);
                if placed.is_some() {
                    state.set_add_zoom_tool(false);
                }
                placed
            };
            if placed.is_none() {
                return;
            }
            add_zoom_hover.set(None);
            cursor_layer.queue_draw();
            on_change();
        }
    });
    overlay.add_controller(place);

    // The prompt's Automatic button runs the same pass as Detect, which is
    // what the recording's pointer data is for.
    add_zoom_auto.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        move |_| {
            {
                let mut state = state.lock().unwrap();
                if !state.add_zoom_tool {
                    return;
                }
                if state.supports_auto_zoom() {
                    state.redetect_zoom_clips();
                }
                state.set_add_zoom_tool(false);
            }
            on_change();
        }
    });

    workspace.append(&stage);
    root.append(&workspace);
    if show_player_bar {
        root.append(&player_bar);
    }
    (root, media, play_button)
}

pub(super) fn build_stage_tools(
    window: &ApplicationWindow,
    state: Arc<Mutex<VideoEditState>>,
    estimate_label: Label,
    on_change: Rc<dyn Fn()>,
) -> GtkBox {
    let bar = GtkBox::new(Orientation::Horizontal, 10);
    bar.add_css_class("recording-editor-stage-tools");
    bar.set_halign(Align::Center);
    bar.set_valign(Align::End);
    bar.set_hexpand(true);

    let initial = {
        let guard = state.lock().unwrap();
        guard.canvas_label()
    };
    let aspect = Button::new();
    aspect.set_has_frame(false);
    aspect.add_css_class("recording-editor-stage-chip");
    aspect.set_tooltip_text(Some(&t("Change aspect ratio")));
    let aspect_label = Label::new(Some(initial));
    aspect_label.add_css_class("recording-editor-stage-chip-label");
    aspect.set_child(Some(&aspect_label));

    let popover = Popover::new();
    popover.set_has_arrow(false);
    popover.set_position(gtk4::PositionType::Top);
    popover.add_css_class("recording-editor-stage-aspect");
    let list = GtkBox::new(Orientation::Vertical, 2);
    list.add_css_class("recording-editor-stage-aspect-list");
    popover.set_child(Some(&list));
    popover.set_parent(&aspect);
    aspect.connect_clicked({
        let popover = popover.clone();
        let trigger = aspect.clone();
        move |_| {
            align_popover_to_trigger(&popover, &trigger, true);
            popover.popup()
        }
    });

    append_stage_aspect_item(
        &list,
        &popover,
        &aspect_label,
        "Original",
        None,
        state.clone(),
        on_change.clone(),
    );
    for &(label, width, height) in &FRAME_ASPECT_RATIOS {
        append_stage_aspect_item(
            &list,
            &popover,
            &aspect_label,
            label,
            Some((width, height)),
            state.clone(),
            on_change.clone(),
        );
    }

    let rule = Separator::new(Orientation::Vertical);
    rule.add_css_class("recording-editor-stage-rule");
    rule.set_valign(Align::Center);

    let crop = Button::new();
    crop.set_has_frame(false);
    crop.add_css_class("recording-editor-stage-chip");
    crop.set_tooltip_text(Some(&t("Crop video")));
    let crop_row = GtkBox::new(Orientation::Horizontal, 6);
    let crop_icon = Image::from_icon_name(icon_names::custom::CROP_SYMBOLIC);
    crop_icon.set_pixel_size(13);
    let crop_label = Label::new(Some(&t("Crop video")));
    crop_label.add_css_class("recording-editor-stage-chip-label");
    crop_row.append(&crop_icon);
    crop_row.append(&crop_label);
    crop.set_child(Some(&crop_row));
    {
        let window = window.clone();
        let state = state.clone();
        let on_change = on_change.clone();
        crop.connect_clicked(move |_| crop_dialog::show_crop(&window, &state, on_change.clone()));
    }

    let estimate_rule = Separator::new(Orientation::Vertical);
    estimate_rule.add_css_class("recording-editor-stage-rule");
    estimate_rule.set_valign(Align::Center);
    // Paint once at build: afterwards every edit refreshes it through the
    // same helper, so the footer never shows a stale value.
    footer::update_estimate(&estimate_label, &state, false);

    bar.append(&aspect);
    bar.append(&rule);
    bar.append(&crop);
    bar.append(&estimate_rule);
    bar.append(&estimate_label);
    bar
}

fn append_stage_aspect_item(
    list: &GtkBox,
    popover: &Popover,
    aspect_label: &Label,
    label: &'static str,
    size: Option<(u32, u32)>,
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
) {
    let item = Button::new();
    item.set_has_frame(false);
    item.add_css_class("recording-editor-stage-aspect-item");
    item.set_hexpand(true);
    item.set_child(Some(&Label::new(Some(label))));
    item.connect_clicked({
        let aspect_label = aspect_label.clone();
        let popover = popover.clone();
        move |_| {
            {
                let mut guard = state.lock().unwrap();
                match size {
                    Some((width, height)) => guard.apply_aspect_ratio(width, height),
                    None => guard.reset_aspect_ratio(),
                }
                aspect_label.set_text(guard.canvas_label());
            }
            popover.popdown();
            on_change();
        }
    });
    list.append(&item);
}

pub(super) fn build_empty_player_bar() -> GtkBox {
    let player = build_player_bar(false);
    player.clock.set_text("00:00:00.000 / 00:00:00.000");
    player.aspect_label.set_text(&t("Original"));
    player.bar
}

struct PlayerBar {
    bar: GtkBox,
    play_button: Button,
    clock: Label,
    aspect_label: Label,
    aspect_icon: Image,
    list: GtkBox,
    popover: Popover,
}

fn build_player_bar(enabled: bool) -> PlayerBar {
    let bar = GtkBox::new(Orientation::Horizontal, 0);
    bar.add_css_class("recording-editor-player-bar");
    bar.set_hexpand(true);
    bar.set_vexpand(false);

    let left = GtkBox::new(Orientation::Horizontal, 0);
    left.set_halign(Align::Start);
    left.set_hexpand(true);
    left.set_valign(Align::Center);
    let clock = Label::new(Some("00:00:00.000 / 00:00:00.000"));
    clock.add_css_class("recording-editor-player-clock");
    clock.set_xalign(0.0);
    left.append(&clock);

    let play_button = Button::new();
    play_button.add_css_class("recording-editor-play-button");
    play_button.add_css_class("recording-editor-player-play");
    let play_icon = Image::from_icon_name("media-playback-start-symbolic");
    play_icon.set_pixel_size(18);
    play_button.set_child(Some(&play_icon));
    play_button.set_valign(Align::Center);
    play_button.set_halign(Align::Center);
    play_button.set_tooltip_text(Some(&t("Play")));
    play_button.set_sensitive(enabled);

    let right = GtkBox::new(Orientation::Horizontal, 0);
    right.set_halign(Align::End);
    right.set_hexpand(true);
    right.set_valign(Align::Center);

    let aspect_button = Button::new();
    aspect_button.set_has_frame(false);
    aspect_button.add_css_class("recording-editor-aspect-button");
    aspect_button.set_sensitive(enabled);
    aspect_button.set_tooltip_text(Some(&t("Change video size")));

    let aspect_row = GtkBox::new(Orientation::Horizontal, 4);
    let aspect_icon = Image::from_icon_name(aspect_ratio_icon("Original"));
    aspect_icon.set_pixel_size(14);
    aspect_icon.add_css_class("recording-editor-aspect-item-icon");
    let aspect_label = Label::new(Some(&t("Original")));
    aspect_label.add_css_class("recording-editor-aspect-label");
    aspect_row.append(&aspect_icon);
    aspect_row.append(&aspect_label);
    aspect_button.set_child(Some(&aspect_row));

    let popover = Popover::new();
    popover.set_has_arrow(false);
    popover.set_position(gtk4::PositionType::Top);
    popover.add_css_class("recording-editor-dropdown-popover");
    popover.add_css_class("recording-editor-aspect-popover");
    let list = GtkBox::new(Orientation::Vertical, 0);
    list.add_css_class("recording-editor-dropdown-list");
    list.add_css_class("recording-editor-aspect-list");
    popover.set_child(Some(&list));
    popover.set_parent(&aspect_button);
    aspect_button.connect_clicked({
        let popover = popover.clone();
        let trigger = aspect_button.clone();
        move |_| {
            align_popover_to_trigger(&popover, &trigger, true);
            popover.popup();
        }
    });
    right.append(&aspect_button);

    bar.append(&left);
    bar.append(&play_button);
    bar.append(&right);
    PlayerBar {
        bar,
        play_button,
        clock,
        aspect_label,
        aspect_icon,
        list,
        popover,
    }
}

fn aspect_ratio_icon(label: &str) -> &'static str {
    match label {
        "Original" => "video-x-generic-symbolic",
        "21:9" => "tv-symbolic",
        "16:9" => "video-display-symbolic",
        "4:3" => "tablet-symbolic",
        "9:16" => "phone-symbolic",
        "3:4" => "computer-apple-ipad-symbolic",
        "1:1" => "view-grid-symbolic",
        _ => "video-display-symbolic",
    }
}

fn wire_aspect_menu(
    list: &GtkBox,
    popover: &Popover,
    aspect_label: &Label,
    aspect_icon: &Image,
    state: Arc<Mutex<VideoEditState>>,
    estimate_label: Label,
) {
    append_aspect_item(
        list,
        popover,
        aspect_label,
        aspect_icon,
        "Original",
        state.clone(),
        estimate_label.clone(),
        None,
    );
    for &(label, width, height) in &FRAME_ASPECT_RATIOS {
        append_aspect_item(
            list,
            popover,
            aspect_label,
            aspect_icon,
            label,
            state.clone(),
            estimate_label.clone(),
            Some((width, height)),
        );
    }
}

fn append_aspect_item(
    list: &GtkBox,
    popover: &Popover,
    aspect_label: &Label,
    aspect_icon: &Image,
    label: &'static str,
    state: Arc<Mutex<VideoEditState>>,
    estimate_label: Label,
    size: Option<(u32, u32)>,
) {
    let item = Button::new();
    item.set_has_frame(false);
    item.add_css_class("recording-editor-dropdown-item");
    item.add_css_class("recording-editor-aspect-item");
    item.set_hexpand(true);

    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_halign(Align::Start);
    let icon = Image::from_icon_name(aspect_ratio_icon(label));
    icon.set_pixel_size(14);
    icon.add_css_class("recording-editor-aspect-item-icon");
    let text = Label::new(Some(label));
    text.set_xalign(0.0);
    row.append(&icon);
    row.append(&text);
    item.set_child(Some(&row));

    let aspect_label = aspect_label.clone();
    let aspect_icon = aspect_icon.clone();
    let popover = popover.clone();
    item.connect_clicked(move |_| {
        {
            let mut guard = state.lock().unwrap();
            match size {
                Some((width, height)) => guard.apply_aspect_ratio(width, height),
                None => guard.reset_aspect_ratio(),
            }
        }
        aspect_label.set_text(label);
        aspect_icon.set_icon_name(Some(aspect_ratio_icon(label)));
        popover.popdown();
        footer::update_estimate(&estimate_label, &state, false);
    });
    list.append(&item);
}

fn canvas_ratio(width: u32, height: u32) -> f32 {
    width.max(1) as f32 / height.max(1) as f32
}

// Center the video rect inside the stage for both the video and the cursor
// layer. The stage carries the output canvas aspect, and the rect is the
// fitted footage inside that canvas: a fixed Frame insets the video (padding
// plus any letterbox), so the background fill shows around it exactly like
// export instead of black bars. Keeping the cursor layer on the same rect
// keeps cursor math mapped to the video.
fn apply_preview_clip(
    clip: &Overlay,
    cursor_layer: &DrawingArea,
    overlay: &Overlay,
    video: (u32, u32),
    out: (u32, u32),
    last_margins: &RefCell<(i32, i32, i32, i32)>,
) {
    let fx = 1.0 - video.0.max(1) as f64 / out.0.max(1) as f64;
    let fy = 1.0 - video.1.max(1) as f64 / out.1.max(1) as f64;
    let margins = if fx <= 0.0005 && fy <= 0.0005 {
        (0, 0, 0, 0)
    } else {
        let ow = overlay.allocated_width().max(0) as f64;
        let oh = overlay.allocated_height().max(0) as f64;
        if ow < 2.0 || oh < 2.0 {
            // Allocation not ready yet; fixed inset until the next frame
            // measures the stage.
            (18, 18, 18, 18)
        } else {
            let mx = ((fx / 2.0 * ow).round().max(0.0)) as i32;
            let my = ((fy / 2.0 * oh).round().max(0.0)) as i32;
            (mx, mx, my, my)
        }
    };
    if *last_margins.borrow() == margins {
        return;
    }
    last_margins.replace(margins);
    let (ms, me, mt, mb) = margins;
    clip.set_margin_start(ms);
    clip.set_margin_end(me);
    clip.set_margin_top(mt);
    clip.set_margin_bottom(mb);
    cursor_layer.set_margin_start(ms);
    cursor_layer.set_margin_end(me);
    cursor_layer.set_margin_top(mt);
    cursor_layer.set_margin_bottom(mb);
}

// Round the video card's corners. The state stores the radius against the
// output canvas, so it is rescaled to the preview's allocated width; without
// that the corner would look tighter or rounder than the export. The mask is
// the image editor's squircle path, so preview and export agree.
fn apply_preview_radius(squircle: &SquircleClip, video: (u32, u32), radius_px: f64) {
    let clip_w = squircle.allocated_width().max(0) as f64;
    let video_w = video.0.max(1) as f64;
    let radius = if radius_px > 0.5 && clip_w > 1.0 {
        (radius_px * clip_w / video_w).round().max(0.0)
    } else {
        0.0
    };
    squircle.set_radius(radius);
}

fn visible_source_view(
    state: &VideoEditState,
    timeline_t: f64,
    source_t: f64,
    placing: bool,
) -> (f64, f64, f64, f64) {
    let (cx, cy, cw, ch) = state.crop_or_full();
    if placing {
        return (cx, cy, cw, ch);
    }
    preview_zoom_blur_view(state, timeline_t, source_t, 0)
}

fn preview_zoom_blur_view(
    state: &VideoEditState,
    timeline_t: f64,
    source_t: f64,
    sample_index: usize,
) -> (f64, f64, f64, f64) {
    preview_view_at(
        state,
        state.eval_zoom_blur_sample_at(timeline_t, source_t, sample_index),
    )
}

/// The preview's frame for one camera sample. It keeps the camera's fractional
/// source coordinates, unlike the exporter's even-pixel crop, but it reads the
/// same sample from the model.
fn preview_view_at(state: &VideoEditState, camera: (f64, (f64, f64))) -> (f64, f64, f64, f64) {
    let (cx, cy, cw, ch) = state.crop_or_full();
    let (scale, center) = camera;
    let (x, y, w, h) = float_crop_rect(
        scale,
        (center.0 - cx, center.1 - cy),
        cw.max(2.0) as u32,
        ch.max(2.0) as u32,
    );
    (cx + x, cy + y, w, h)
}

/// The current view followed by the extra motion-blur samples, newest first.
/// Both come from the model's one composited sample list, which already
/// collapses a still camera to a single view. Placing a manual zoom shows the
/// unzoomed source with no blur.
fn preview_blur_views(
    state: &VideoEditState,
    timeline_t: f64,
    source_t: f64,
    placing: bool,
) -> Vec<(f64, f64, f64, f64)> {
    if placing {
        return vec![state.crop_or_full()];
    }
    state
        .zoom_blur_composited_samples_at(timeline_t, source_t)
        .into_iter()
        .map(|camera| preview_view_at(state, camera))
        .collect()
}

fn placing_manual(state: &VideoEditState, playing: bool) -> bool {
    !playing
        && state.selected_tool != EditorTool::Redact
        && state
            .selected_zoom_clip()
            .is_some_and(|clip| clip.mode == ZoomMode::Manual)
}

fn redaction_input_active(state: &VideoEditState) -> bool {
    state.selected_tool == EditorTool::Redact
        && (state.redact.drawing || state.redact.selected.is_some())
}

fn apply_preview_view(
    state: &Arc<Mutex<VideoEditState>>,
    picture: &Picture,
    clip: &Overlay,
    squircle: &SquircleClip,
    redaction_layer: &RedactionLayer,
    provider: &CssProvider,
    last_css: &RefCell<String>,
    timeline_t: f64,
    source_t: f64,
    displayed_source_t: Option<f64>,
    placing: bool,
) {
    picture.set_hexpand(true);
    picture.set_vexpand(true);
    picture.set_halign(Align::Fill);
    picture.set_valign(Align::Fill);
    picture.set_size_request(-1, -1);
    picture.set_margin_start(0);
    picture.set_margin_top(0);
    picture.set_margin_end(0);
    picture.set_margin_bottom(0);
    let clip_w = clip.allocated_width().max(0) as f64;
    let clip_h = clip.allocated_height().max(0) as f64;
    if clip_w < 2.0 || clip_h < 2.0 {
        return;
    }
    let (view, src_w, src_h, samples, ripple, redaction_frame) = {
        let state = state.lock().unwrap();
        let views = preview_blur_views(&state, timeline_t, source_t, placing);
        let view = views[0];
        let redaction_frame = build_redaction_frame(&state, view, source_t, displayed_source_t);
        let ripple = if redaction_frame.is_none() {
            preview_ripple_frame(&state, view, source_t)
        } else {
            None
        };
        (
            view,
            state.metadata.width.max(1) as f64,
            state.metadata.height.max(1) as f64,
            views.into_iter().skip(1).collect::<Vec<_>>(),
            ripple,
            redaction_frame,
        )
    };
    squircle.set_ripple_frame(ripple);
    redaction_layer.set_frame(redaction_frame);
    let (tx, ty, sx, sy) = zoom_camera_transform(view, src_w, src_h, clip_w, clip_h);
    let relative_samples: Vec<_> = samples
        .into_iter()
        .map(|sample| {
            relative_camera_transform(
                (tx, ty, sx, sy),
                zoom_camera_transform(sample, src_w, src_h, clip_w, clip_h),
            )
        })
        .collect();
    // The model already decided whether the camera moved across the shutter, so
    // an empty tail means a still frame and the picture is drawn once.
    let moving = !relative_samples.is_empty();
    squircle.set_camera_samples(if moving { relative_samples } else { Vec::new() });
    let video_css = if (sx - 1.0).abs() < 0.002
        && (sy - 1.0).abs() < 0.002
        && tx.abs() < 0.5
        && ty.abs() < 0.5
    {
        ".recording-editor-video-zoom-live { transform: none; }".to_string()
    } else {
        format!(
            ".recording-editor-video-zoom-live {{ transform-origin: 0px 0px; transform: translate({tx:.2}px, {ty:.2}px) scale({sx:.4}, {sy:.4}); }}"
        )
    };
    if *last_css.borrow() != video_css {
        provider.load_from_data(&video_css);
        last_css.replace(video_css);
    }
}

/// The masks for one frame, in the same camera space as the picture.
///
/// `displayed_source_t` is the stream's own frame timestamp while the preview
/// plays; `None` means the playhead is the visible frame (paused or
/// scrubbing). The stream time only replaces the playhead while it still lands
/// inside the segment the playhead is playing — a settling seek can leave the
/// timestamp in the segment it is leaving.
fn build_redaction_frame(
    state: &VideoEditState,
    view: (f64, f64, f64, f64),
    source_t: f64,
    displayed_source_t: Option<f64>,
) -> Option<PreviewRedactionFrame> {
    let stream_t = displayed_source_t.filter(|t| {
        state
            .active_redaction_segment()
            .is_some_and(|(start, end)| *t >= start - 1e-6 && *t <= end + 1e-6)
    });
    let mask_source_t = stream_t.unwrap_or(source_t);
    let mask_time = redaction_mask_time(state, mask_source_t);
    // Masks are frame-grid spans, but the stream's timestamp is quantized to
    // whole microseconds, so a frame can sit up to 1 µs before its span
    // boundary. Nudge the lookup by that microsecond: a smaller amount would
    // still land in the frame before it, and a broader step (a quarter frame)
    // could step past the arbitrary end of a hand-drawn span. At an exact
    // boundary `rect_at` deliberately covers the spans on both sides; the
    // nudge also moves off that boundary so the span starting there wins.
    let lookup_time = match (stream_t, mask_time) {
        (Some(_), Some(time)) if time >= mask_source_t => Some(time + 1e-6),
        (_, time) => time,
    };
    let rects: Vec<RedactionRect> = if state.video_hidden || reveal_is_pending(state) {
        Vec::new()
    } else {
        lookup_time
            .map(|time| {
                state
                    .redactions
                    .iter()
                    .filter(|mask| !kind_replaced_by_scan(state.redact.scan_targets, mask.kind))
                    .filter_map(|mask| mask.rect_at(time))
                    .collect()
            })
            .unwrap_or_default()
    };
    if rects.is_empty() {
        return None;
    }
    Some(PreviewRedactionFrame {
        rects,
        look: state.redaction_look,
        view,
        src_w: state.metadata.width.max(1) as f64,
        src_h: state.metadata.height.max(1) as f64,
        revealed_at: state.redact.revealed_at,
    })
}

/// Redraw the redaction layer for the frame the stream just presented.
///
/// The stream updates its timestamp, invalidates the picture, and notifies in
/// one main-loop step, so the mask is set before GTK draws that frame: the
/// picture and its mask reach the screen together instead of the mask trailing
/// scrolling content by the stream's report interval.
fn refresh_redaction_frame(
    state: &Arc<Mutex<VideoEditState>>,
    layer: &RedactionLayer,
    displayed_source_t: f64,
) {
    let frame = {
        let state = state.lock().unwrap();
        let views = preview_blur_views(
            &state,
            state.playhead_seconds,
            state.source_playhead(),
            false,
        );
        build_redaction_frame(
            &state,
            views[0],
            state.source_playhead(),
            Some(displayed_source_t),
        )
    };
    layer.set_frame(frame);
    layer.queue_draw();
}

fn preview_ripple_frame(
    state: &VideoEditState,
    view: (f64, f64, f64, f64),
    source_t: f64,
) -> Option<PreviewRipple> {
    if state.cursor.click_effect != ClickEffect::Ripple
        || state.video_hidden
        || !source_t.is_finite()
    {
        return None;
    }
    let sidecar = state
        .sidecar
        .as_ref()
        .filter(|sidecar| sidecar.can_render_cursor_overlay())?;
    let width = state.metadata.width as f64;
    let height = state.metadata.height as f64;
    let mut clicks: Vec<_> = sidecar
        .clicks
        .iter()
        .filter_map(|click| {
            let age_ms = (source_t - click.t) * 1000.0;
            if !(0.0..crate::recording::editor::click_effect::RIPPLE_VISIBLE_DURATION_MS)
                .contains(&age_ms)
            {
                return None;
            }
            let (x, y) = sidecar.map_to_video(click.x, click.y, width, height);
            Some(PreviewRippleClick { x, y, age_ms })
        })
        .collect();
    clicks.sort_by(|a, b| a.age_ms.total_cmp(&b.age_ms));
    clicks.truncate(3);
    clicks.reverse();
    clicks
        .iter()
        .any(|click| {
            crate::recording::editor::click_effect::ripple_bounce_at_ms(click.age_ms).abs() > 1e-9
        })
        .then_some(PreviewRipple {
            view,
            source_width: width,
            source_height: height,
            clicks,
        })
}

/// What the preview's image layer is showing. Wallpapers load from disk;
/// gradients are rasterized through the same renderer the export will use, so
/// the live preview cannot drift from the final still.
enum PreviewFill<'a> {
    Wallpaper(&'a std::path::PathBuf),
    Gradient(&'a VideoGradient),
}

fn apply_preview_background(
    provider: &CssProvider,
    picture: &Picture,
    last_css: &RefCell<String>,
    last_wallpaper: &RefCell<String>,
    last_gradient: &RefCell<String>,
    background: &VideoBackground,
    has_video: bool,
    dims: (u32, u32),
) {
    // Solid fills go through CSS on the stage box; wallpapers use a Cover-fit
    // Picture so bundled JPGs render without a Cairo decode on this path.
    // Gradients stay under a black backdrop: their dots can carry alpha, so
    // the CSS layer is what a faded stop composites onto.
    // With no fill the canvas stays black, matching the export's unset-fill
    // scene (and the image editor's black export backdrop); the empty editor
    // keeps a transparent stage so the drop hint sits on the workspace.
    let (css, fill) = match background {
        VideoBackground::None if !has_video => (
            ".recording-editor-preview-bg { background: transparent; }".to_string(),
            None,
        ),
        VideoBackground::None => (
            ".recording-editor-preview-bg { background: @recording-editor-video-surface; }"
                .to_string(),
            None,
        ),
        VideoBackground::Plain { r, g, b } => (
            format!(".recording-editor-preview-bg {{ background: rgb({r},{g},{b}); }}"),
            None,
        ),
        VideoBackground::Gradient(gradient) => (
            ".recording-editor-preview-bg { background: @recording-editor-video-surface; }"
                .to_string(),
            Some(PreviewFill::Gradient(gradient)),
        ),
        VideoBackground::Wallpaper(path) => (
            ".recording-editor-preview-bg { background: #111111; }".to_string(),
            Some(PreviewFill::Wallpaper(path)),
        ),
    };
    if *last_css.borrow() != css {
        provider.load_from_data(&css);
        last_css.replace(css);
    }
    match fill {
        Some(PreviewFill::Wallpaper(path)) => {
            last_gradient.borrow_mut().clear();
            let path = path.to_string_lossy().into_owned();
            if path != *last_wallpaper.borrow() {
                if std::path::Path::new(&path).is_file() {
                    picture.set_filename(Some(std::path::Path::new(&path)));
                }
                picture.set_visible(std::path::Path::new(&path).is_file());
                last_wallpaper.replace(path);
            } else {
                picture.set_visible(true);
            }
        }
        Some(PreviewFill::Gradient(gradient)) => {
            last_wallpaper.replace(String::new());
            let gradient = gradient.normalized();
            let key = format!("{gradient:?}");
            if key != *last_gradient.borrow() {
                let texture = gradient_texture(&gradient, dims);
                picture.set_filename(None::<&std::path::Path>);
                picture.set_paintable(Some(&texture));
                last_gradient.replace(key);
            }
            picture.set_visible(true);
        }
        None => {
            picture.set_visible(false);
            last_wallpaper.replace(String::new());
            last_gradient.borrow_mut().clear();
        }
    }
}

/// Rasterize a gradient for the preview's image layer.
///
/// The texture is deliberately small — the canvas aspect at ~480px wide — and
/// scaled up by the Cover-fit picture; a drag repaints it every frame, so
/// rendering at canvas resolution would buy nothing.
fn gradient_texture(gradient: &VideoGradient, dims: (u32, u32)) -> gdk::MemoryTexture {
    let width = 480u32;
    let aspect = dims.1 as f64 / dims.0.max(1) as f64;
    let height = ((width as f64 * aspect).round() as u32).clamp(1, 960);
    let bitmap = render_gradient(gradient, width, height);
    let bytes = glib::Bytes::from_owned(bitmap.pixels);
    gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::R8g8b8,
        &bytes,
        (width * 3) as usize,
    )
}

/// Whether a scan in flight is about to replace this kind, in which case the
/// preview keeps it hidden until the results land. The masks stay in the
/// model, so cancelling the scan brings them straight back.
fn kind_replaced_by_scan(targets: Option<ScanTargets>, kind: RedactionKind) -> bool {
    targets.is_some_and(|targets| match kind {
        RedactionKind::Face => targets.faces,
        RedactionKind::Text => targets.text,
        RedactionKind::Manual => false,
    })
}

/// The done moment holds the last scan frame before the reveal starts, so the
/// result's masks are hidden until `revealed_at` arrives.
fn reveal_is_pending(state: &VideoEditState) -> bool {
    state
        .redact
        .revealed_at
        .is_some_and(|revealed| Instant::now() < revealed)
}

/// The stream frame's source time, when it is the frame on screen.
///
/// The transport advances the playhead 20 times a second, but this stream
/// updates its timestamp for every presented frame. During playback that
/// timestamp is the frame on screen, so masks follow scrolling content exactly
/// instead of trailing it. Paused frames, a settling seek, and a stream that
/// has not reported a timestamp keep the playhead (`None`).
fn mask_lookup_time(playing: bool, seeking: bool, media_timestamp_us: i64) -> Option<f64> {
    if !playing || seeking || media_timestamp_us < 0 {
        return None;
    }
    Some(media_timestamp_us as f64 / 1_000_000.0)
}

fn redaction_mask_time(state: &VideoEditState, source_t: f64) -> Option<f64> {
    if state.redactions.is_empty() {
        return None;
    }
    if !state.has_source_video() || state.video_hidden || !source_t.is_finite() {
        return None;
    }
    let in_segment = state.active_redaction_segment().is_some();
    let mut at_visible_segment_end = false;
    for (index, composition, start, end) in state.placed_segment_slots() {
        let composition_end = composition + (end - start) / state.segment_speed(index);
        if (state.playhead_seconds - composition_end).abs() <= 1e-6
            && (source_t - end).abs() <= 1e-6
        {
            at_visible_segment_end = true;
            break;
        }
    }
    let footage_end = state.source_to_timeline(state.trim_end_seconds);
    let freeze_pinned = state.freeze_tail > f64::EPSILON
        && state.playhead_seconds > footage_end + 1e-9
        && (source_t - state.trim_end_seconds).abs() <= 1e-6;
    if in_segment {
        if at_visible_segment_end {
            Some(source_t.next_down())
        } else {
            Some(source_t)
        }
    } else if freeze_pinned || at_visible_segment_end {
        Some(source_t.next_down())
    } else {
        None
    }
}

/// A mask's rectangle in cursor-layer pixels, through the visible zoom view.
fn redaction_widget_rect(
    state: &VideoEditState,
    rect: RedactionRect,
    view: (f64, f64, f64, f64),
    widget_w: f64,
    widget_h: f64,
) -> Option<(f64, f64, f64, f64)> {
    let source_w = state.metadata.width.max(1) as f64;
    let source_h = state.metadata.height.max(1) as f64;
    let (x0, y0) = source_to_zoomed_point(
        rect.left * source_w,
        rect.top * source_h,
        view,
        widget_w,
        widget_h,
    );
    let (x1, y1) = source_to_zoomed_point(
        rect.right * source_w,
        rect.bottom * source_h,
        view,
        widget_w,
        widget_h,
    );
    let x = x0.min(x1);
    let y = y0.min(y1);
    let width = (x1 - x0).abs();
    let height = (y1 - y0).abs();
    (width >= 0.5 && height >= 0.5).then_some((x, y, width, height))
}

/// The selected hand-drawn mask at the playhead, with its on-screen box, while
/// the Redact tool is idle. Scanned masks track moving content span by span and
/// are not resized through their outline.
fn selected_manual_redaction(
    state: &VideoEditState,
    view: (f64, f64, f64, f64),
    widget_w: f64,
    widget_h: f64,
) -> Option<(usize, RedactionRect, (f64, f64, f64, f64))> {
    if state.selected_tool != EditorTool::Redact || state.redact.drawing || state.video_hidden {
        return None;
    }
    let index = state.redact.selected?;
    let mask = state.redactions.get(index)?;
    if mask.kind != RedactionKind::Manual {
        return None;
    }
    let mask_time = redaction_mask_time(state, state.source_playhead())?;
    let rect = mask.rect_at(mask_time)?;
    let box_ = redaction_widget_rect(state, rect, view, widget_w, widget_h)?;
    Some((index, rect, box_))
}

/// Which corner's handle is under a press, returned as the opposite corner in
/// normalized source coordinates.
fn redaction_handle_at(
    box_: (f64, f64, f64, f64),
    rect: RedactionRect,
    x: f64,
    y: f64,
) -> Option<(f64, f64)> {
    let (left, top, width, height) = box_;
    let right = left + width;
    let bottom = top + height;
    let handles = [
        ((left, top), (rect.right, rect.bottom)),
        ((right, top), (rect.left, rect.bottom)),
        ((left, bottom), (rect.right, rect.top)),
        ((right, bottom), (rect.left, rect.top)),
    ];
    handles
        .into_iter()
        .find(|((cx, cy), _)| {
            (x - cx).abs() <= REDACTION_HANDLE_HIT_RADIUS
                && (y - cy).abs() <= REDACTION_HANDLE_HIT_RADIUS
        })
        .map(|(_, opposite)| opposite)
}

/// What the pointer is over on the selected hand-drawn mask: a corner handle
/// or the inside, where a drag moves it.
fn redaction_hover_at(box_: (f64, f64, f64, f64), x: f64, y: f64) -> Option<MaskHover> {
    let (left, top, width, height) = box_;
    let corners = [
        (left, top),
        (left + width, top),
        (left, top + height),
        (left + width, top + height),
    ];
    if let Some(corner) = corners.iter().position(|(cx, cy)| {
        (x - cx).abs() <= REDACTION_HANDLE_HIT_RADIUS
            && (y - cy).abs() <= REDACTION_HANDLE_HIT_RADIUS
    }) {
        return Some(MaskHover::Corner(corner));
    }
    (x >= left && x <= left + width && y >= top && y <= top + height).then_some(MaskHover::Body)
}

fn draw_redaction_rect(
    state: &VideoEditState,
    rect: RedactionRect,
    view: (f64, f64, f64, f64),
    widget_w: f64,
    widget_h: f64,
    cr: &gtk4::cairo::Context,
    outline_only: bool,
) {
    let source_w = state.metadata.width.max(1) as f64;
    let source_h = state.metadata.height.max(1) as f64;
    let (x0, y0) = source_to_zoomed_point(
        rect.left * source_w,
        rect.top * source_h,
        view,
        widget_w,
        widget_h,
    );
    let (x1, y1) = source_to_zoomed_point(
        rect.right * source_w,
        rect.bottom * source_h,
        view,
        widget_w,
        widget_h,
    );
    let x = x0.min(x1);
    let y = y0.min(y1);
    let width = (x1 - x0).abs();
    let height = (y1 - y0).abs();
    if width < 0.5 || height < 0.5 {
        return;
    }
    if outline_only {
        cr.set_source_rgba(1.0, 0.62, 0.20, 0.95);
        cr.set_line_width(2.0);
        cr.rectangle(x, y, width, height);
        let _ = cr.stroke();
    } else {
        cr.set_source_rgb(0.0, 0.0, 0.0);
        cr.rectangle(x, y, width, height);
        let _ = cr.fill();
    }
}

fn draw_redaction_brackets(
    state: &VideoEditState,
    rect: RedactionRect,
    view: (f64, f64, f64, f64),
    widget_w: f64,
    widget_h: f64,
    cr: &gtk4::cairo::Context,
    scale: f64,
    alpha: f64,
    color: (f64, f64, f64),
) {
    let source_w = state.metadata.width.max(1) as f64;
    let source_h = state.metadata.height.max(1) as f64;
    let (x0, y0) = source_to_zoomed_point(
        rect.left * source_w,
        rect.top * source_h,
        view,
        widget_w,
        widget_h,
    );
    let (x1, y1) = source_to_zoomed_point(
        rect.right * source_w,
        rect.bottom * source_h,
        view,
        widget_w,
        widget_h,
    );
    let x = x0.min(x1);
    let y = y0.min(y1);
    let rect_w = (x1 - x0).abs();
    let rect_h = (y1 - y0).abs();
    if rect_w < 2.0 || rect_h < 2.0 {
        return;
    }
    let cx = x + rect_w / 2.0;
    let cy = y + rect_h / 2.0;
    let arm = (rect_w.min(rect_h) * 0.22).max(4.0);
    let right = x + rect_w;
    let bottom = y + rect_h;
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.scale(scale, scale);
    cr.translate(-cx, -cy);
    cr.set_source_rgba(color.0, color.1, color.2, alpha);
    cr.set_line_width(2.0);
    cr.move_to(x, y + arm);
    cr.line_to(x, y);
    cr.line_to(x + arm, y);
    cr.move_to(right - arm, y);
    cr.line_to(right, y);
    cr.line_to(right, y + arm);
    cr.move_to(right, bottom - arm);
    cr.line_to(right, bottom);
    cr.line_to(right - arm, bottom);
    cr.move_to(x + arm, bottom);
    cr.line_to(x, bottom);
    cr.line_to(x, bottom - arm);
    let _ = cr.stroke();
    let _ = cr.restore();
}

/// The live box while a selected mask's corner is dragged: the accent wash and
/// outline, matching the box a fresh draw leaves behind.
fn draw_redaction_resize_draft(
    state: &VideoEditState,
    rect: RedactionRect,
    view: (f64, f64, f64, f64),
    widget_w: f64,
    widget_h: f64,
    cr: &gtk4::cairo::Context,
) {
    let Some((x, y, width, height)) = redaction_widget_rect(state, rect, view, widget_w, widget_h)
    else {
        return;
    };
    cr.set_source_rgba(1.0, 0.404, 0.051, 0.16);
    cr.rectangle(x, y, width, height);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 0.62, 0.20, 0.95);
    cr.set_line_width(2.0);
    let _ = cr.stroke();
}

/// The four corner handles of the selected hand-drawn mask: white fill under an
/// accent stroke, as the Redact mode card draws them. The handle under the
/// pointer fills with the accent.
fn draw_redaction_handles(
    box_: (f64, f64, f64, f64),
    cr: &gtk4::cairo::Context,
    hovered: Option<MaskHover>,
) {
    let (left, top, width, height) = box_;
    let half = REDACTION_HANDLE_SIZE / 2.0;
    for (corner, (cx, cy)) in [
        (left, top),
        (left + width, top),
        (left, top + height),
        (left + width, top + height),
    ]
    .into_iter()
    .enumerate()
    {
        if hovered == Some(MaskHover::Corner(corner)) {
            cr.set_source_rgba(1.0, 0.62, 0.20, 1.0);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        }
        cr.rectangle(
            cx - half,
            cy - half,
            REDACTION_HANDLE_SIZE,
            REDACTION_HANDLE_SIZE,
        );
        let _ = cr.fill_preserve();
        cr.set_source_rgba(1.0, 0.62, 0.20, 1.0);
        cr.set_line_width(1.5);
        let _ = cr.stroke();
    }
}

/// Face brackets take the editor's warm accent; private text takes the coral
/// the Redact lane gives it.
const FACE_BRACKET: (f64, f64, f64) = (1.0, 0.62, 0.20);
const TEXT_BRACKET: (f64, f64, f64) = (0.98, 0.42, 0.48);

fn scan_bracket_color(kind: RedactionKind) -> (f64, f64, f64) {
    match kind {
        RedactionKind::Text => TEXT_BRACKET,
        RedactionKind::Face | RedactionKind::Manual => FACE_BRACKET,
    }
}

/// Readout chip, matching the preview's over-footage pill
/// (`.recording-editor-add-zoom-bar` / `.recording-editor-stage-chip`): a dark
/// translucent fill, rounded corners, and the editor's Inter type.
const SCAN_CHIP_MARGIN: f64 = 10.0;
const SCAN_CHIP_PAD_X: f64 = 10.0;
const SCAN_CHIP_PAD_Y: f64 = 6.0;
const SCAN_CHIP_RADIUS: f64 = 8.0;
const SCAN_CHIP_LINE_GAP: f64 = 2.0;
const SCAN_CHIP_FILL_ALPHA: f64 = 0.62;

/// One box's glide between the previous scan frame and the newest one.
struct ScanBoxAnim {
    kind: RedactionKind,
    from: RedactionRect,
    to: RedactionRect,
    moved_at: Instant,
    appeared_at: Instant,
    is_new: bool,
}

impl ScanBoxAnim {
    /// The box's current rect: a continuing box glides to its new place over
    /// 80 ms, a new one is already at its place.
    fn rect_at(&self, now: Instant, animate: bool) -> RedactionRect {
        if !animate || !self.is_new {
            let elapsed = now.saturating_duration_since(self.moved_at).as_secs_f64();
            let t = if animate {
                (elapsed / 0.08).clamp(0.0, 1.0)
            } else {
                1.0
            };
            return lerp_redaction_rect(self.from, self.to, ease_out_cubic(t));
        }
        self.to
    }

    /// A new box scales in from 1.25× and fades in over 180 ms.
    fn reveal(&self, now: Instant, animate: bool) -> (f64, f64) {
        if !self.is_new || !animate {
            return (1.0, 1.0);
        }
        let elapsed = now
            .saturating_duration_since(self.appeared_at)
            .as_secs_f64();
        let eased = ease_out_cubic((elapsed / 0.18).clamp(0.0, 1.0));
        (1.25 - 0.25 * eased, eased)
    }
}

fn lerp_redaction_rect(a: RedactionRect, b: RedactionRect, t: f64) -> RedactionRect {
    let t = t.clamp(0.0, 1.0);
    RedactionRect {
        left: a.left + (b.left - a.left) * t,
        top: a.top + (b.top - a.top) * t,
        right: a.right + (b.right - a.right) * t,
        bottom: a.bottom + (b.bottom - a.bottom) * t,
    }
}

/// What the scan preview keeps between draws: the current frame's texture, the
/// boxes gliding toward the newest frame, and the readout chip's layout.
#[derive(Default)]
struct ScanOverlay {
    frame: Option<std::sync::Arc<[u8]>>,
    surface: Option<gtk4::cairo::ImageSurface>,
    boxes: Vec<ScanBoxAnim>,
    chip: Option<ScanChip>,
}

impl ScanOverlay {
    /// Bring the overlay up to date with the state's latest scan frame. The
    /// texture is rebuilt once per received frame, not once per draw.
    fn sync(&mut self, frame: &ScanFrame, now: Instant, animate: bool) {
        if self
            .frame
            .as_ref()
            .is_some_and(|held| std::sync::Arc::ptr_eq(held, &frame.rgb))
        {
            return;
        }
        self.frame = Some(frame.rgb.clone());
        self.surface = scan_surface(frame);
        let previous: Vec<(RedactionKind, RedactionRect)> = self
            .boxes
            .iter()
            .map(|boxed| (boxed.kind, boxed.to))
            .collect();
        let matches = match_scan_boxes(&previous, &frame.boxes);
        let mut next = Vec::with_capacity(frame.boxes.len());
        for (index, (kind, rect)) in frame.boxes.iter().enumerate() {
            match matches[index].and_then(|matched| self.boxes.get(matched)) {
                Some(previous) => next.push(ScanBoxAnim {
                    kind: *kind,
                    from: previous.rect_at(now, animate),
                    to: *rect,
                    moved_at: now,
                    appeared_at: previous.appeared_at,
                    is_new: false,
                }),
                None => next.push(ScanBoxAnim {
                    kind: *kind,
                    from: *rect,
                    to: *rect,
                    moved_at: now,
                    appeared_at: now,
                    is_new: true,
                }),
            }
        }
        self.boxes = next;
    }
}

/// The readout's two text lines, laid out once and re-texted as the scan
/// advances.
struct ScanChip {
    line_one: pango::Layout,
    line_two: pango::Layout,
    text_one: String,
    text_two: String,
    width: f64,
    height: f64,
}

impl ScanChip {
    fn new(cr: &gtk4::cairo::Context) -> Self {
        let context = pangocairo::functions::create_context(cr);
        if let Ok(mut options) = gtk4::cairo::FontOptions::new() {
            options.set_hint_style(gtk4::cairo::HintStyle::None);
            options.set_hint_metrics(gtk4::cairo::HintMetrics::Off);
            pangocairo::functions::context_set_font_options(&context, Some(&options));
        }
        Self {
            line_one: scan_chip_layout(&context, 12.0, pango::Weight::Semibold),
            line_two: scan_chip_layout(&context, 11.0, pango::Weight::Normal),
            text_one: String::new(),
            text_two: String::new(),
            width: 0.0,
            height: 0.0,
        }
    }

    fn set_text(&mut self, one: &str, two: &str) {
        if self.text_one != one {
            self.line_one.set_text(one);
            self.text_one.clear();
            self.text_one.push_str(one);
        }
        if self.text_two != two {
            self.line_two.set_text(two);
            self.text_two.clear();
            self.text_two.push_str(two);
        }
        let (width_one, height_one) = pango_layout_size(&self.line_one);
        let (width_two, height_two) = pango_layout_size(&self.line_two);
        self.width = width_one.max(width_two);
        self.height = height_one + height_two + SCAN_CHIP_LINE_GAP;
    }

    fn line_one_height(&self) -> f64 {
        pango_layout_size(&self.line_one).1
    }
}

fn scan_chip_layout(context: &pango::Context, size: f64, weight: pango::Weight) -> pango::Layout {
    let layout = pango::Layout::new(context);
    let mut description = pango::FontDescription::new();
    description.set_family(crate::typography::UI_FONT_FAMILY);
    description.set_absolute_size(size * f64::from(pango::SCALE));
    description.set_weight(weight);
    layout.set_font_description(Some(&description));
    layout
}

fn pango_layout_size(layout: &pango::Layout) -> (f64, f64) {
    let (_, logical) = layout.extents();
    (
        f64::from(logical.width()) / f64::from(pango::SCALE),
        f64::from(logical.height()) / f64::from(pango::SCALE),
    )
}

/// Build the Cairo texture for one scan frame. The frame's RGB is expanded to
/// Cairo's native `Rgb24` layout (`B, G, R, 0` on little-endian).
fn scan_surface(frame: &ScanFrame) -> Option<gtk4::cairo::ImageSurface> {
    let width = frame.width as i32;
    let height = frame.height as i32;
    if width <= 0 || height <= 0 {
        return None;
    }
    let expected = width as usize * height as usize * 3;
    if frame.rgb.len() < expected {
        return None;
    }
    let stride = width as usize * 4;
    let mut data = vec![0u8; stride * height as usize];
    for (pixel, target) in frame.rgb.chunks_exact(3).zip(data.chunks_exact_mut(4)) {
        target[0] = pixel[2];
        target[1] = pixel[1];
        target[2] = pixel[0];
    }
    gtk4::cairo::ImageSurface::create_for_data(
        data,
        gtk4::cairo::Format::Rgb24,
        width,
        height,
        stride as i32,
    )
    .ok()
}

fn rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    use std::f64::consts::PI;
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let _ = cr.arc(x + width - radius, y + radius, radius, -PI / 2.0, 0.0);
    let _ = cr.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        PI / 2.0,
    );
    let _ = cr.arc(x + radius, y + height - radius, radius, PI / 2.0, PI);
    let _ = cr.arc(x + radius, y + radius, radius, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

fn draw_scan_chip(
    cr: &gtk4::cairo::Context,
    overlay: &mut ScanOverlay,
    frame_time: f64,
    targets: ScanTargets,
    found: (usize, usize),
) {
    let line_one = format!("{} · {}", t("Scanning"), scan_readout_time(frame_time));
    let line_two = scan_found_label(targets, found);
    let chip = overlay.chip.get_or_insert_with(|| ScanChip::new(cr));
    chip.set_text(&line_one, &line_two);

    let x = SCAN_CHIP_MARGIN;
    let y = SCAN_CHIP_MARGIN;
    let box_width = chip.width + SCAN_CHIP_PAD_X * 2.0;
    let box_height = chip.height + SCAN_CHIP_PAD_Y * 2.0;
    rounded_rect(cr, x, y, box_width, box_height, SCAN_CHIP_RADIUS);
    cr.set_source_rgba(0.0, 0.0, 0.0, SCAN_CHIP_FILL_ALPHA);
    let _ = cr.fill();

    cr.move_to(x + SCAN_CHIP_PAD_X, y + SCAN_CHIP_PAD_Y);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
    pangocairo::functions::show_layout(cr, &chip.line_one);
    cr.new_path();

    let line_one_height = chip.line_one_height();
    cr.move_to(
        x + SCAN_CHIP_PAD_X,
        y + SCAN_CHIP_PAD_Y + line_one_height + SCAN_CHIP_LINE_GAP,
    );
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.72);
    pangocairo::functions::show_layout(cr, &chip.line_two);
    cr.new_path();
}

/// Draw the scanner's frame, its lock-on brackets and the readout chip while a
/// scan runs, then the done or cancel fade back to the live frame.
fn draw_scan_overlay(
    state: &VideoEditState,
    cr: &gtk4::cairo::Context,
    width: f64,
    height: f64,
    view: (f64, f64, f64, f64),
    overlay: &Rc<RefCell<ScanOverlay>>,
) {
    if state.video_hidden || width < 2.0 || height < 2.0 {
        return;
    }
    let active_scan = state.redact.scan_targets.is_some() || state.redact.scan.is_some();
    let now = Instant::now();
    let animate =
        gtk4::Settings::default().map_or(true, |settings| settings.is_gtk_enable_animations());
    let (frame_alpha, lock) = if active_scan {
        (1.0, 0.0_f64)
    } else if let Some(end) = state.redact.scan_end {
        if !animate {
            return;
        }
        let age = now.saturating_duration_since(end.at).as_secs_f64();
        if end.cancelled {
            if age >= SCAN_DONE_FADE_SECONDS {
                return;
            }
            (1.0 - ease_out_cubic(age / SCAN_DONE_FADE_SECONDS), 0.0)
        } else if age < SCAN_DONE_HOLD_SECONDS {
            (1.0, (age / SCAN_DONE_HOLD_SECONDS).clamp(0.0, 1.0))
        } else if age < SCAN_DONE_HOLD_SECONDS + SCAN_DONE_FADE_SECONDS {
            (
                1.0 - ease_out_cubic((age - SCAN_DONE_HOLD_SECONDS) / SCAN_DONE_FADE_SECONDS),
                1.0,
            )
        } else {
            return;
        }
    } else {
        return;
    };
    let Some(frame) = state.redact.scan_frame.as_ref() else {
        return;
    };
    let mut overlay = overlay.borrow_mut();
    overlay.sync(frame, now, animate);
    let mut surface = overlay.surface.clone();

    let source_w = state.metadata.width.max(1) as f64;
    let source_h = state.metadata.height.max(1) as f64;
    let (x0, y0) = source_to_zoomed_point(0.0, 0.0, view, width, height);
    let (x1, y1) = source_to_zoomed_point(source_w, source_h, view, width, height);
    if let Some(surface) = surface.take() {
        if x1 > x0 + 1.0 && y1 > y0 + 1.0 {
            let _ = cr.save();
            cr.rectangle(0.0, 0.0, width, height);
            cr.clip();
            cr.translate(x0, y0);
            cr.scale(
                (x1 - x0) / frame.width.max(1) as f64,
                (y1 - y0) / frame.height.max(1) as f64,
            );
            let _ = cr.set_source_surface(&surface, 0.0, 0.0);
            let _ = cr.paint_with_alpha(frame_alpha);
            let _ = cr.restore();
        }
    }

    for boxed in &overlay.boxes {
        let rect = boxed.rect_at(now, animate);
        let (scale, appear) = boxed.reveal(now, animate);
        let (bracket_scale, alpha) = if lock > 0.0 {
            // Final lock: every bracket tightens and flashes to full alpha.
            (1.0 - 0.08 * ease_out_cubic(lock), frame_alpha)
        } else {
            (scale, frame_alpha * appear)
        };
        if alpha <= 0.001 {
            continue;
        }
        draw_redaction_brackets(
            state,
            rect,
            view,
            width,
            height,
            cr,
            bracket_scale,
            alpha,
            scan_bracket_color(boxed.kind),
        );
    }

    if active_scan {
        if let Some(targets) = state.redact.scan_targets {
            draw_scan_chip(
                cr,
                &mut overlay,
                frame.time,
                targets,
                state.redact.scan_found,
            );
        }
    }
}

fn draw_preview_overlays(
    state: &Arc<Mutex<VideoEditState>>,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    placing: bool,
    add_zoom_hover: Option<(f64, f64)>,
    redact_draft: Option<(f64, f64, f64, f64)>,
    redact_resize_draft: Option<RedactionRect>,
    redact_hover: Option<MaskHover>,
    draw_cursor: bool,
    paused: bool,
    scan_overlay: Option<&Rc<RefCell<ScanOverlay>>>,
) {
    let state = state.lock().unwrap();
    let w = width as f64;
    let h = height as f64;
    // Background now lives behind the video (bg_box/bg_picture); this layer
    // stays transparent so footage shows through and only cursors paint here.

    let source_t = state.source_playhead();
    // Match zoom clips on the composition playhead: through a freeze hold
    // the source frame is pinned, but the effects still track the timeline.
    let timeline_t = state.playhead_seconds;
    let view = visible_source_view(&state, timeline_t, source_t, placing);
    let (zoom, _) = state.eval_zoom_at(timeline_t, source_t);
    let mask_time = redaction_mask_time(&state, source_t);

    if let Some(sidecar) = state
        .sidecar
        .as_ref()
        .filter(|sidecar| draw_cursor && sidecar.can_render_cursor_overlay())
    {
        if let Some(mut frame) = sidecar.presented_in_video_at(
            source_t,
            cursor_motion(state.cursor),
            state.metadata.width as f64,
            state.metadata.height as f64,
        ) {
            frame.alpha *= state.cursor_hide_alpha();
            let cursor = overlay_cursor(state.cursor, zoom);
            // Click effects are sized as fractions of the source video width,
            // mapped into the same zoomed space the click points use.
            let reference_width = state.metadata.width as f64 * w / view.2.max(1.0);
            for (x, y, progress) in sidecar.click_ripples_in_video_at(
                source_t,
                cursor.click_window_seconds(),
                state.metadata.width as f64,
                state.metadata.height as f64,
            ) {
                if cursor.click_effect == ClickEffect::Ripple {
                    continue;
                }
                let (px, py) = source_to_zoomed_point(x, y, view, w, h);
                crate::recording::editor::cursor_sprite::draw_click(
                    cr,
                    px,
                    py,
                    progress,
                    cursor,
                    frame.alpha,
                    reference_width,
                );
            }
            let (px, py) = source_to_zoomed_point(frame.x, frame.y, view, w, h);
            let capture = sidecar.cursor_capture(&state.metadata.path, &frame);
            crate::recording::editor::cursor_sprite::draw_recorded(
                cr,
                px,
                py,
                1.0,
                crate::recording::editor::model::press_cursor_scale(sidecar, source_t),
                &frame,
                capture.as_ref(),
                cursor,
                frame.alpha,
            );
        }
    }

    if !draw_cursor {
        // While a scan runs, show the frame the scanner is analysing, its
        // lock-on brackets and a small readout. After it finishes, hold the
        // last frame for a final lock, then cross-fade back to the live frame
        // where the reveal plays.
        if let Some(overlay) = scan_overlay {
            draw_scan_overlay(&state, cr, w, h, view, overlay);
        }

        // A finished scan snaps corner brackets onto every mask visible at the
        // playhead, then leaves before it can become chrome. The done moment's
        // hold and cross-fade run first.
        let animations =
            gtk4::Settings::default().map_or(true, |settings| settings.is_gtk_enable_animations());
        if animations && !state.video_hidden && !reveal_is_pending(&state) {
            if let (Some(revealed), Some(mask_time)) = (state.redact.revealed_at, mask_time) {
                let elapsed = revealed.elapsed().as_secs_f64();
                if elapsed < 0.900 {
                    let enter = (elapsed / 0.220).clamp(0.0, 1.0);
                    let fade_out = ((elapsed - 0.550) / 0.350).clamp(0.0, 1.0);
                    let alpha = crate::recording::editor::click_effect::ease_out_cubic(enter)
                        * (1.0 - fade_out);
                    let scale =
                        1.2 - 0.2 * crate::recording::editor::click_effect::ease_out_cubic(enter);
                    if alpha > 0.001 {
                        for mask in &state.redactions {
                            if let Some(rect) = mask.rect_at(mask_time) {
                                draw_redaction_brackets(
                                    &state,
                                    rect,
                                    view,
                                    w,
                                    h,
                                    cr,
                                    scale,
                                    alpha,
                                    FACE_BRACKET,
                                );
                            }
                        }
                    }
                }
            }
        }

        if let Some((x0, y0, x1, y1)) = redact_draft {
            let x = x0.min(x1);
            let y = y0.min(y1);
            let width = (x1 - x0).abs();
            let height = (y1 - y0).abs();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.52);
            cr.rectangle(x, y, width, height);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 0.62, 0.20, 0.95);
            cr.set_line_width(2.0);
            let _ = cr.stroke();
        }
        if let Some(rect) = redact_resize_draft {
            draw_redaction_resize_draft(&state, rect, view, w, h, cr);
        }
        if paused && state.selected_tool == EditorTool::Redact && !state.video_hidden && !placing {
            if let Some(index) = state.redact.selected {
                if let Some(mask) = state
                    .redactions
                    .get(index)
                    .filter(|mask| !kind_replaced_by_scan(state.redact.scan_targets, mask.kind))
                {
                    // While a handle drag is live, the draft is the rectangle the
                    // user is shaping; otherwise the selected mask's current one.
                    if let Some(rect) = redact_resize_draft
                        .or_else(|| mask_time.and_then(|mask_time| mask.rect_at(mask_time)))
                    {
                        draw_redaction_rect(&state, rect, view, w, h, cr, true);
                        if mask.kind == RedactionKind::Manual && !state.redact.drawing {
                            if let Some(box_) = redaction_widget_rect(&state, rect, view, w, h) {
                                draw_redaction_handles(box_, cr, redact_hover);
                            }
                        }
                    }
                }
            }
        }
        // The selected Manual zoom while its focus is being dragged, else the
        // zoom the armed Add zoom tool would place under the pointer.
        let outline = if placing {
            state
                .selected_zoom_clip()
                .map(|clip| (clip.scale, clip.center))
        } else {
            add_zoom_hover.map(|point| (state.add_zoom_tool_scale(), point))
        };
        if let Some((scale, center)) = outline {
            let (x, y, rect_w, rect_h) = manual_focus_rect(scale, center, view, w, h);
            cr.set_source_rgba(1.0, 0.48, 0.12, 0.22);
            cr.rectangle(x, y, rect_w, rect_h);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 0.62, 0.20, 0.95);
            cr.set_line_width(2.0);
            let _ = cr.stroke();
        }
    }
}

fn overlay_cursor(cursor: CursorSettings, zoom: f64) -> CursorSettings {
    let mut cursor = cursor.clamped();
    cursor.size = crate::recording::editor::cursor_sprite::overlay_scale(cursor.size, zoom);
    cursor
}

fn cursor_motion(cursor: CursorSettings) -> CursorMotion {
    let cursor = cursor.clamped();
    CursorMotion {
        smooth: cursor.smooth,
        hide_idle: cursor.hide_idle,
        idle_ms: cursor.idle_ms,
        speed: cursor.speed,
        rotation_mode: cursor.rotation_mode,
        rotation_ratio: cursor.rotate_on_x_movement_ratio,
        base_rotation_deg: cursor.base_rotation_deg,
    }
}

/// A point on the preview stage as a point inside the video rect, or `None`
/// when it falls in the letterbox around the footage.
///
/// The cursor layer carries the video rect as its margins, so its allocation
/// is the footage and the stage's coordinates reach it by subtracting them.
fn video_layer_point(layer: &DrawingArea, x: f64, y: f64) -> Option<(f64, f64)> {
    let left = layer.margin_start() as f64;
    let top = layer.margin_top() as f64;
    let width = layer.allocated_width().max(0) as f64;
    let height = layer.allocated_height().max(0) as f64;
    if width < 1.0 || height < 1.0 {
        return None;
    }
    let inside = x >= left && y >= top && x <= left + width && y <= top + height;
    inside.then_some((x - left, y - top))
}

fn manual_focus_rect(
    scale: f64,
    center: (f64, f64),
    view: (f64, f64, f64, f64),
    widget_w: f64,
    widget_h: f64,
) -> (f64, f64, f64, f64) {
    let (view_x, view_y, view_w, view_h) = view;
    let rect_w = widget_w / scale.max(1.0);
    let rect_h = widget_h / scale.max(1.0);
    let raw_x = ((center.0 - view_x) / view_w.max(1.0)) * widget_w - rect_w / 2.0;
    let raw_y = ((center.1 - view_y) / view_h.max(1.0)) * widget_h - rect_h / 2.0;
    let x = if rect_w >= widget_w {
        (widget_w - rect_w) / 2.0
    } else {
        raw_x.clamp(0.0, widget_w - rect_w)
    };
    let y = if rect_h >= widget_h {
        (widget_h - rect_h) / 2.0
    } else {
        raw_y.clamp(0.0, widget_h - rect_h)
    };
    (x, y, rect_w, rect_h)
}

#[cfg(test)]
mod tests {
    #[test]
    fn ripple_preview_selects_the_same_recent_clicks_and_video_space_as_export() {
        use super::*;
        use crate::recording::editor::model::VideoMetadata;
        use crate::recording::editor::sidecar::{
            CaptureRegion, ClickSample, CursorKind, PointerSample, PointerSidecar,
        };
        let mut state = VideoEditState::new(VideoMetadata {
            path: "/nonexistent/ripple-preview-fixture.mp4".into(),
            duration_seconds: 5.0,
            width: 1920,
            height: 1080,
            file_size_bytes: 0,
            has_audio: false,
            frame_rate: 30.0,
        });
        let mut sidecar = PointerSidecar::new(
            0,
            CaptureRegion {
                x: 300,
                y: 100,
                w: 960,
                h: 540,
            },
        );
        sidecar.pointer.push(PointerSample {
            t: 0.0,
            x: 10.0,
            y: 20.0,
            kind: CursorKind::Default,
            cursor_id: None,
        });
        for t in [0.2, 1.4, 1.5, 1.6, 1.7, 2.1] {
            sidecar.clicks.push(ClickSample {
                t,
                x: 10.0,
                y: 20.0,
                button: 1,
                cursor_id: None,
            });
        }
        state.sidecar = Some(sidecar);
        let view = (100.0, 50.0, 960.0, 540.0);
        let frame = preview_ripple_frame(&state, view, 2.0).unwrap();
        assert_eq!(frame.view, view);
        assert_eq!(frame.source_width, 1920.0);
        assert_eq!(frame.clicks.len(), 3);
        for (click, age) in frame.clicks.iter().zip([500.0_f64, 400.0, 300.0]) {
            assert!((click.age_ms - age).abs() < 1e-9);
            assert_eq!((click.x, click.y), (20.0, 40.0));
        }
        state.cursor.click_effect = ClickEffect::Circle;
        assert!(preview_ripple_frame(&state, view, 2.0).is_none());
        state.cursor.click_effect = ClickEffect::Ripple;
        state.video_hidden = true;
        assert!(preview_ripple_frame(&state, view, 2.0).is_none());
        state.video_hidden = false;
        state.sidecar.as_mut().unwrap().mark_inferred_from_video();
        assert!(preview_ripple_frame(&state, view, 2.0).is_none());
    }
    #[test]
    fn manual_focus_placement_uses_the_unzoomed_source_view_with_blur_enabled() {
        use crate::recording::editor::model::{
            float_crop_rect, VideoEditState, VideoMetadata, ZoomClip, ZoomMode,
        };
        let mut state = VideoEditState::new(VideoMetadata {
            path: std::path::PathBuf::from("/tmp/manual-focus.mp4"),
            duration_seconds: 1.0,
            width: 320,
            height: 240,
            file_size_bytes: 100,
            has_audio: false,
            frame_rate: 30.0,
        });
        state.zoom_camera.motion_blur = 1.0;
        state.zoom_clips.push(ZoomClip {
            start: 0.0,
            end: 1.0,
            scale: 2.0,
            center: (160.0, 120.0),
            mode: ZoomMode::Manual,
            ..Default::default()
        });
        assert_eq!(
            super::visible_source_view(&state, 0.4, 0.4, true),
            state.crop_or_full()
        );
        let (cx, cy, cw, ch) = state.crop_or_full();
        let (scale, center) = state.eval_zoom_blur_sample_at(0.4, 0.4, 0);
        let (x, y, w, h) = float_crop_rect(
            scale,
            (center.0 - cx, center.1 - cy),
            cw.max(2.0) as u32,
            ch.max(2.0) as u32,
        );
        let preview_view = super::visible_source_view(&state, 0.4, 0.4, false);
        assert_eq!(preview_view, (cx + x, cy + y, w, h));
        assert_ne!(
            preview_view,
            crate::recording::editor::ffmpeg::zoom_blur_view(&state, 0.4, 0.4, 0)
        );
        assert!(preview_view.2 < 320.0);
    }

    #[test]
    fn preview_view_tracks_camera_drift_between_source_pixels() {
        use crate::recording::editor::model::{VideoEditState, VideoMetadata, ZoomClip, ZoomMode};
        use crate::recording::editor::sidecar::{
            CaptureRegion, CursorKind, PointerSample, PointerSidecar,
        };
        let mut state = VideoEditState::new(VideoMetadata {
            path: std::path::PathBuf::from("/tmp/preview-camera-drift.mp4"),
            duration_seconds: 2.0,
            width: 1920,
            height: 1080,
            file_size_bytes: 100,
            has_audio: false,
            frame_rate: 60.0,
        });
        let mut sidecar = PointerSidecar::new(
            0,
            CaptureRegion {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
        );
        for (t, x) in [(0.0, 960.0), (0.4, 964.0), (0.8, 968.0), (1.2, 972.0)] {
            sidecar.pointer.push(PointerSample {
                t,
                x,
                y: 540.0,
                kind: CursorKind::Default,
                cursor_id: None,
            });
        }
        state.sidecar = Some(sidecar);
        state.zoom_clips.push(ZoomClip {
            start: 0.0,
            end: 2.0,
            scale: 2.0,
            center: (960.0, 540.0),
            ease_ms: 0,
            mode: ZoomMode::Auto,
            ..Default::default()
        });

        let t = 0.8;
        let first = super::preview_zoom_blur_view(&state, t, t, 0);
        let second = super::preview_zoom_blur_view(&state, t + 1.0 / 60.0, t + 1.0 / 60.0, 0);
        let first_center = first.0 + first.2 / 2.0;
        let second_center = second.0 + second.2 / 2.0;
        assert!((second_center - first_center).abs() < 1.0);
        assert!(
            (first_center / 2.0 - (first_center / 2.0).round()).abs() > 1e-3,
            "preview centre should retain fractional source coordinates, got {first_center}"
        );
    }

    #[test]
    fn preview_and_export_blur_samples_share_the_model_list() {
        use crate::recording::editor::model::{VideoEditState, VideoMetadata, ZoomClip, ZoomMode};
        use crate::recording::editor::sidecar::{
            CaptureRegion, CursorKind, PointerSample, PointerSidecar,
        };
        let mut state = VideoEditState::new(VideoMetadata {
            path: std::path::PathBuf::from("/tmp/preview-blur-samples.mp4"),
            duration_seconds: 2.0,
            width: 1920,
            height: 1080,
            file_size_bytes: 100,
            has_audio: false,
            frame_rate: 30.0,
        });
        let mut sidecar = PointerSidecar::new(
            0,
            CaptureRegion {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
        );
        for (t, x) in [(0.0, 960.0), (0.4, 1460.0), (0.8, 960.0), (1.2, 460.0)] {
            sidecar.pointer.push(PointerSample {
                t,
                x,
                y: 540.0,
                kind: CursorKind::Default,
                cursor_id: None,
            });
        }
        state.sidecar = Some(sidecar);
        state.zoom_clips.push(ZoomClip {
            start: 0.0,
            end: 2.0,
            scale: 2.0,
            center: (960.0, 540.0),
            ease_ms: 0,
            mode: ZoomMode::Auto,
            ..Default::default()
        });
        state.zoom_camera.motion_blur = 1.0;

        let t = 0.8;
        let views = super::preview_blur_views(&state, t, t, false);
        let cameras = state.zoom_blur_composited_samples_at(t, t);
        assert_eq!(views.len(), state.zoom_blur_sample_count());
        assert_eq!(views.len(), cameras.len());
        for (index, (view, camera)) in views.iter().zip(cameras.iter()).enumerate() {
            assert_eq!(*view, super::preview_view_at(&state, *camera));
            // The exporter reads the same sample and only snaps it to its even
            // pixel grid, so the two can differ by at most that grid's step.
            let exported = crate::recording::editor::ffmpeg::zoom_blur_view(&state, t, t, index);
            assert!((view.0 - exported.0).abs() <= 2.0, "sample {index} x");
            assert!((view.1 - exported.1).abs() <= 2.0, "sample {index} y");
            assert!((view.2 - exported.2).abs() <= 2.0, "sample {index} w");
            assert!((view.3 - exported.3).abs() <= 2.0, "sample {index} h");
        }
        // Placing shows the unzoomed source and composites no extra samples.
        assert_eq!(super::preview_blur_views(&state, t, t, true).len(), 1);
    }

    #[test]
    fn cursor_layer_is_not_css_zoomed() {
        let source = include_str!("preview.rs");
        assert!(source.contains("recording-editor-cursor-layer"));
        assert!(source.contains("cursor_sprite::overlay_scale"));
        assert!(source.contains("source_to_zoomed_point"));
        assert!(
            source.contains("cursor_hide_alpha("),
            "the cursor layer must scale its alpha by the whole-edit hide switch"
        );
        assert!(
            !source.contains("cursor_layer.add_css_class(\"recording-editor-video-zoom-live\")")
        );
        let css = include_str!("../ui_support_css/01.css");
        assert!(css.contains(".recording-editor-cursor-layer"));
        assert!(css.contains("transform: none"));
    }

    #[test]
    fn background_renders_behind_video_not_over_it() {
        let source = include_str!("preview.rs");
        assert!(
            source.contains("recording-editor-preview-bg"),
            "preview must have a background layer behind the video"
        );
        assert!(
            source.contains("recording-editor-preview-bg-image"),
            "wallpaper needs a Cover-fit picture behind the video"
        );
        assert!(
            source.contains("fn apply_preview_background"),
            "preview must drive wallpaper/color from VideoBackground"
        );
        assert!(
            source.contains("VideoBackground::Wallpaper"),
            "preview must handle wallpaper backgrounds"
        );
        assert!(
            source.contains("fn gradient_texture") && source.contains("render_gradient(gradient"),
            "a custom gradient must preview through the shared renderer, not a stand-in"
        );
    }

    #[test]
    fn preview_masks_the_video_card_with_the_shared_squircle() {
        let source = include_str!("preview.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production.contains("SquircleClip::new()")
                && production.contains("squircle.append(&picture)")
                && production.contains("clip.add_overlay(&squircle)")
                && production.contains("fn apply_preview_radius(squircle: &SquircleClip")
                && production.contains("squircle.set_radius(radius)"),
            "the preview must round the video card with the shared squircle mask"
        );
        assert!(
            !production.contains("border-radius: {radius:.0}px"),
            "the circular CSS radius must be gone once the squircle mask is in place"
        );
    }

    #[test]
    fn stage_tools_row_shows_the_export_estimate() {
        // The estimate label was orphaned once before when its home was
        // removed (f3f9195); pin that the footer row parents it so a future
        // cleanup cannot silently drop it again.
        let source = include_str!("preview.rs");
        let start = source
            .find("fn build_stage_tools")
            .expect("stage tools builder");
        let rest = &source[start..];
        let end = rest
            .find("\nfn append_stage_aspect_item")
            .expect("stage tools end");
        let body = &rest[..end];
        assert!(
            body.contains("estimate_label: Label"),
            "stage tools must take the estimate label"
        );
        assert!(
            body.contains("bar.append(&estimate_label)"),
            "stage tools must parent the estimate label"
        );
        assert!(
            body.contains("footer::update_estimate(&estimate_label, &state"),
            "stage tools must paint the estimate on first build"
        );
        let window = include_str!("mod.rs");
        assert!(
            window.contains("estimate_label.add_css_class(\"recording-editor-estimate\")"),
            "the estimate label must carry its muted styling"
        );
    }

    #[test]
    fn preview_insets_the_video_rect_so_the_fill_replaces_black_bars() {
        let source = include_str!("preview.rs");
        assert!(
            source.contains("fn apply_preview_clip"),
            "preview must center the video rect instead of fixed margins"
        );
        assert!(
            source.contains("cursor_layer.set_margin_start"),
            "cursor layer must share the video rect so cursor math stays mapped"
        );
        assert!(
            source.contains("s.video_rect_dimensions()"),
            "preview must inset the fitted video rect inside the Frame canvas"
        );
        assert!(
            source.contains("s.output_dimensions()"),
            "stage must carry the export canvas aspect"
        );
        assert!(
            source.contains(
                ".recording-editor-preview-bg { background: @recording-editor-video-surface; }"
            ),
            "no fill must still paint the video-play-area scene behind the video"
        );
    }

    #[test]
    fn mask_lookup_follows_the_media_clock_only_for_a_live_frame() {
        use super::*;
        // During playback the stream clock is the frame on screen.
        assert_eq!(mask_lookup_time(true, false, 1_500_000), Some(1.5));
        // Paused and while a seek settles, the playhead is the visible frame.
        assert_eq!(mask_lookup_time(false, false, 1_500_000), None);
        assert_eq!(mask_lookup_time(true, true, 1_500_000), None);
        // A stream with no frame yet reports a negative timestamp.
        assert_eq!(mask_lookup_time(true, false, -1), None);
    }
}
