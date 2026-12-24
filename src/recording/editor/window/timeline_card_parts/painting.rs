use crate::recording::editor::redaction::{
    group_redaction_ranges, redaction_group_duration_label, redaction_group_kind_phrase,
    RedactionGroup,
};

pub fn widget_is_light(widget: &impl gtk4::prelude::IsA<Widget>) -> bool {
    let mut current = Some(widget.clone().upcast::<Widget>());
    while let Some(node) = current {
        if node.has_css_class("editor-theme-light") {
            return true;
        }
        current = node.parent();
    }
    false
}

pub(super) fn draw_scan_activity(
    state: &VideoEditState,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let w = f64::from(width);
    let h = f64::from(height);
    if w < 1.0 || h < 4.0 {
        return;
    }
    let _ = cr.save();
    for (_, _, left, right) in video_layout(state, w) {
        rounded_rect(cr, left, 2., right - left, h - 4., 5.);
    }
    cr.clip();
    cr.set_source_rgba(1., 0.42, 0.1, 0.12);
    let _ = cr.paint();
    let edge = redaction_scan_head_x(state, state.redact.scan_fraction, w).clamp(0., w);
    cr.rectangle(0., 0., edge, h);
    cr.set_source_rgba(1., 0.42, 0.1, 0.22);
    let _ = cr.fill();
    let _ = cr.restore();
}

pub fn draw_ruler(
    state: &Arc<Mutex<VideoEditState>>,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let state = state.lock().unwrap();
    let w = width as f64;
    let h = height as f64;
    let visible = state.visible_span_seconds().max(0.001);
    let major = ruler_major_step(visible);
    let minor = (major / 5.0).max(0.05);
    let view_start = state.x_to_time(0.0, w).max(0.0);
    let view_end = state.x_to_time(w, w).max(view_start);
    let playhead = state.playhead_seconds;
    let (tick_r, tick_g, tick_b) = if light {
        (0.11, 0.13, 0.16)
    } else {
        (1.0, 1.0, 1.0)
    };

    cr.select_font_face(
        crate::typography::UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(10.0));
    cr.set_line_width(ui_px_f(1.0));

    let mut t = (view_start / minor).floor() * minor;
    if t < 0.0 {
        t = 0.0;
    }
    while t <= view_end + 0.0001 {
        let x = state.time_to_x(t, w).floor() + 0.5;
        if x >= -8.0 && x <= w + 8.0 {
            let on_major = near_step(t, major);
            cr.set_source_rgba(
                tick_r,
                tick_g,
                tick_b,
                if light {
                    if on_major {
                        0.42
                    } else {
                        0.16
                    }
                } else if on_major {
                    0.28
                } else {
                    0.10
                },
            );
            cr.move_to(x, if on_major { h - 11.0 } else { h - 5.0 });
            cr.line_to(x, h);
            let _ = cr.stroke();
            if on_major {
                let label = format_ruler_label(t, major);
                let near_playhead = (t - playhead).abs() < major * 0.08;
                cr.set_source_rgba(
                    tick_r,
                    tick_g,
                    tick_b,
                    if light {
                        if near_playhead {
                            0.88
                        } else {
                            0.50
                        }
                    } else if near_playhead {
                        0.92
                    } else {
                        0.52
                    },
                );
                if let Ok(ext) = cr.text_extents(&label) {
                    let label_x = if t <= 0.001 {
                        0.0
                    } else {
                        (x - ext.width() / 2.0).clamp(0.0, w - ext.width())
                    };
                    cr.move_to(label_x, 12.0);
                    let _ = cr.show_text(&label);
                }
            }
        }
        t += minor;
    }
}

pub fn ruler_major_step(visible: f64) -> f64 {
    const STEPS: [f64; 10] = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0];
    *STEPS
        .iter()
        .find(|step| visible / *step <= 10.0)
        .unwrap_or(&STEPS[STEPS.len() - 1])
}

pub fn near_step(value: f64, step: f64) -> bool {
    let scaled = value / step;
    (scaled - scaled.round()).abs() < 0.02
}

pub fn format_ruler_label(seconds: f64, major: f64) -> String {
    let total = seconds.max(0.0);
    if major < 1.0 {
        let minutes = (total / 60.0).floor() as u64;
        let secs = total - minutes as f64 * 60.0;
        return format!("{minutes}:{secs:04.1}");
    }
    let whole = total.round().max(0.0) as u64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

pub fn draw_video_clip(
    state: &Arc<Mutex<VideoEditState>>,
    hovered: Option<usize>,
    dragging: Option<usize>,
    light: bool,
    filmstrip: &[gtk4::gdk_pixbuf::Pixbuf],
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let state = state.lock().unwrap();
    if !state.has_source_video() {
        // Before a video is loaded there is nothing to clip: an empty lane,
        // not a 24px orange nub forced out of the zero-length placeholder.
        return;
    }
    let w = width as f64;
    let h = height as f64;
    let tiles = filmstrip_tile_spans(&state, w);
    let layout = video_layout(&state, w);
    // The hold is drawn inside the final segment (it repeats the last frame),
    // so its width is the only new information the painter needs.
    let pps = pixels_per_second(&state, w);
    let mut lifted = None;
    for &(_, seg_idx, x0, x1) in &layout {
        if dragging == Some(seg_idx) {
            lifted = Some((x0, x1));
            continue;
        }
        let selected = state.selected_segment == Some(seg_idx);
        let faint = dragging.is_some() || (state.selected_segment.is_some() && !selected);
        // Only the final segment can hold a frame open.
        let hold = if state.freeze_applies_to_segment(seg_idx) {
            state.freeze_tail_seconds()
        } else {
            0.0
        };
        draw_video_segment(
            cr,
            x0,
            x1,
            h,
            clip_tone(selected, faint, light),
            selected,
            selected || hovered == Some(seg_idx),
            false,
            &tiles,
            filmstrip,
            hold,
            pps,
        );
    }
    if let Some((x0, x1)) = lifted {
        // A lifted clip is the one being dragged; if it is the last segment
        // its hold rides along, otherwise it trims as plain footage.
        let hold = if state
            .freeze_applies_to_segment(state.segment_order.last().copied().unwrap_or(usize::MAX))
        {
            state.freeze_tail_seconds()
        } else {
            0.0
        };
        draw_video_segment(
            cr,
            x0,
            x1,
            h,
            clip_tone(true, false, light),
            true,
            true,
            true,
            &tiles,
            filmstrip,
            hold,
            pps,
        );
    }
}

/// The "extend duration" region across every lane below the ruler.
///
/// The band used to live inside the video lane alone, so it stopped at the
/// lane seam while the ruler carried its own dim. Drawing it once, over the
/// video lane and the secondary rows, makes the whole area past the clip read
/// as one frosted region from the ruler to the bottom of the stack.
pub fn draw_extend_region(
    state: &Arc<Mutex<VideoEditState>>,
    hovered: bool,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let state = state.lock().unwrap();
    if !state.has_source_video() {
        // Before a video is loaded there is no clip to extend past, so the
        // lanes stay unfrosted rather than becoming one full-width band.
        return;
    }
    let w = width as f64;
    let h = height as f64;
    // The hint belongs to the frosted region itself: it shows while the
    // pointer is over the band, not merely because a clip is selected.
    draw_extend_band(video_end_x(&state, w), w, h, light, hovered, cr);
}

/// How far the white mover line sits inside the frosted panel's left edge.
const EXTEND_MOVER_INSET: f64 = 10.0;

/// The "extend duration" band: everything to the right of the clip, across the
/// whole lane stack.
///
/// The frosted panel starts at the clip's edge and is outlined in black. The
/// white mover line sits inside it, just in from that edge — the handle you
/// drag to grow the clip. While the clip is selected (or hovered) the band
/// carries its hint. Dragging it is `ClipDrag::End`, so the region is the
/// affordance, not decoration.
pub fn draw_extend_band(
    end_x: f64,
    width: f64,
    height: f64,
    light: bool,
    show_hint: bool,
    cr: &gtk4::cairo::Context,
) {
    let band = width - end_x;
    if band < 1.0 {
        return;
    }

    let (r, g, b, a) = if light {
        (0.95, 0.96, 0.99, 0.55)
    } else {
        (0.03, 0.04, 0.06, 0.55)
    };
    let _ = cr.save();
    rounded_rect(cr, end_x, 0.0, band, height, 4.0);
    cr.clip();
    cr.set_source_rgba(r, g, b, a);
    let _ = cr.paint();
    // Fade the scrim in from the panel's edge, so it reads as frosted glass
    // rather than a slab butted against the clip.
    let fade = band.min(96.0);
    let grad = gtk4::cairo::LinearGradient::new(end_x, 0.0, end_x + fade, 0.0);
    grad.add_color_stop_rgba(0.0, r, g, b, a * 0.35);
    grad.add_color_stop_rgba(1.0, r, g, b, 0.0);
    let _ = cr.set_source(&grad);
    let _ = cr.paint();
    let _ = cr.restore();

    // The panel's border: a thin black outline. Black is only ever the border.
    rounded_rect(
        cr,
        end_x + 0.5,
        0.5,
        (band - 1.0).max(0.0),
        (height - 1.0).max(0.0),
        4.0,
    );
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.9);
    cr.set_line_width(ui_px_f(1.0));
    let _ = cr.stroke();

    // The mover: a short white line inside the panel, just in from its left
    // edge. This is the grab point for extending the clip.
    let (mr, mg, mb) = if light {
        (0.10, 0.11, 0.13)
    } else {
        (1.0, 1.0, 1.0)
    };
    cr.set_source_rgba(mr, mg, mb, 0.9);
    let mover_y = (height * 0.30).max(2.0);
    let mover_h = (height * 0.40).max(6.0);
    rounded_rect(
        cr,
        end_x + EXTEND_MOVER_INSET - 1.0,
        mover_y,
        2.0,
        mover_h,
        1.0,
    );
    let _ = cr.fill();

    if !show_hint {
        return;
    }
    let label = crate::i18n::t("Drag to adjust duration");
    cr.select_font_face(
        crate::typography::UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(13.0));
    if let Ok(ext) = cr.text_extents(&label) {
        // Only spell it out when the band is wide enough for the words to sit
        // clear of the divider instead of crowding it.
        if band > ext.width() + 36.0 {
            let (tr, tg, tb, ta) = if light {
                (0.10, 0.12, 0.15, 0.60)
            } else {
                (1.0, 1.0, 1.0, 0.45)
            };
            cr.set_source_rgba(tr, tg, tb, ta);
            cr.move_to(
                end_x + EXTEND_MOVER_INSET + 14.0,
                (height + ext.height()) / 2.0 - 1.0,
            );
            let _ = cr.show_text(&label);
        }
    }
}

pub fn clip_tone(selected: bool, faint: bool, light: bool) -> ClipTone {
    if light {
        return if faint {
            ClipTone {
                fill: (0.78, 0.52, 0.14, 0.16),
                edge: (0.45, 0.25, 0.02, 0.92),
                handle: (0.48, 0.28, 0.03, 0.38),
            }
        } else if selected {
            ClipTone {
                fill: (0.78, 0.52, 0.14, 0.54),
                edge: (0.45, 0.25, 0.02, 0.92),
                handle: (0.48, 0.28, 0.03, 1.0),
            }
        } else {
            ClipTone {
                fill: (0.78, 0.52, 0.14, 0.38),
                edge: (0.45, 0.25, 0.02, 0.92),
                handle: (0.48, 0.28, 0.03, 0.88),
            }
        };
    }

    if faint {
        ClipTone {
            fill: (0.78, 0.58, 0.18, 0.10),
            edge: (0.98, 0.86, 0.42, 0.88),
            handle: (0.98, 0.86, 0.42, 0.30),
        }
    } else if selected {
        ClipTone {
            fill: (0.78, 0.58, 0.18, 0.46),
            edge: (0.98, 0.86, 0.42, 0.88),
            handle: (0.98, 0.86, 0.42, 1.0),
        }
    } else {
        ClipTone {
            fill: (0.78, 0.58, 0.18, 0.28),
            edge: (0.98, 0.86, 0.42, 0.88),
            handle: (0.98, 0.86, 0.42, 0.96),
        }
    }
}

pub fn draw_video_segment(
    cr: &gtk4::cairo::Context,
    x0: f64,
    x1: f64,
    h: f64,
    tone: ClipTone,
    selected: bool,
    show_handles: bool,
    lifted: bool,
    tiles: &[(f64, f64)],
    filmstrip: &[gtk4::gdk_pixbuf::Pixbuf],
    freeze: f64,
    px_per_second: f64,
) {
    let clip_w = (x1 - x0).max(24.0);
    // Inset matches the Motion source lane: a 6px reveal top and bottom inside
    // the 56px lane, so the clip body is 44px in both editors.
    let y = if lifted { 2.0 } else { 6.0 };
    let height = h - 12.0;
    // While frames decode (or ffmpeg is unavailable) the body reads as an
    // empty media lane in Motion's source-lane tone, not an orange slab.
    let tone = if filmstrip.is_empty() {
        ClipTone {
            fill: (0.10, 0.11, 0.13, 0.9),
            ..tone
        }
    } else {
        tone
    };
    draw_translucent_clip(cr, x0, y, clip_w, height, tone, show_handles);
    if !filmstrip.is_empty() && !tiles.is_empty() {
        let _ = cr.save();
        rounded_rect(cr, x0, y, clip_w, height, 5.0);
        cr.clip();
        for (index, pixbuf) in filmstrip.iter().enumerate() {
            let Some(&(span_start, span_end)) = tiles.get(index) else {
                continue;
            };
            if span_end <= x0 || span_start >= x0 + clip_w {
                continue;
            }
            let tile_x = span_start.max(x0);
            let tile_w = (span_end.min(x0 + clip_w) - tile_x).max(1.0);
            paint_cover_pixbuf(cr, pixbuf, tile_x, y, tile_w, height);
        }
        // Past the last frame there is nothing to sample, so the hold repeats
        // the final frame — that is what a freeze *is*, and it keeps the clip
        // reading as footage instead of a black slab.
        if freeze > 0.0 {
            if let Some(last) = filmstrip.last() {
                let hold_x0 = x0 + clip_w - freeze * px_per_second;
                let mut tile_x = hold_x0;
                // One held frame per natural frame-width, at the lane's height.
                // Sizing the repeats to the hold instead (`freeze * pps / 3`)
                // stretched each copy: `paint_cover_pixbuf` then cropped into a
                // zoomed slice of the frame, which read as a smear.
                let src_w = last.width().max(1) as f64;
                let src_h = last.height().max(1) as f64;
                let tile_w = (height * src_w / src_h).clamp(8.0, 240.0);
                while tile_x < x0 + clip_w {
                    paint_cover_pixbuf(
                        cr,
                        last,
                        tile_x,
                        y,
                        tile_w.min(x0 + clip_w - tile_x),
                        height,
                    );
                    tile_x += tile_w;
                }
            }
        }
        let _ = cr.restore();
    }
    if freeze > 0.0 {
        // Mark where the footage stops and the hold begins.
        let mark = (x0 + clip_w - freeze * px_per_second).floor() + 0.5;
        if mark > x0 + 1.0 && mark < x0 + clip_w - 1.0 {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
            cr.set_line_width(ui_px_f(1.0));
            cr.set_dash(&[3.0, 3.0], 0.0);
            cr.move_to(mark, y + 3.0);
            cr.line_to(mark, y + height - 3.0);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
    }
    if selected {
        rounded_rect(
            cr,
            x0 + 0.5,
            y + 0.5,
            (clip_w - 1.0).max(0.0),
            (height - 1.0).max(0.0),
            4.5,
        );
        let (r, g, b, a) = tone.edge;
        cr.set_source_rgba(r, g, b, a);
        cr.set_line_width(ui_px_f(1.5));
        let _ = cr.stroke();
    }
}

fn paint_cover_pixbuf(
    cr: &gtk4::cairo::Context,
    pixbuf: &gtk4::gdk_pixbuf::Pixbuf,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) {
    let src_w = f64::from(pixbuf.width()).max(1.0);
    let src_h = f64::from(pixbuf.height()).max(1.0);
    let scale = (width / src_w).max(height / src_h);
    let painted_w = src_w * scale;
    let painted_h = src_h * scale;
    let _ = cr.save();
    cr.rectangle(x, y, width, height);
    cr.clip();
    cr.translate(
        x + (width - painted_w) / 2.0,
        y + (height - painted_h) / 2.0,
    );
    cr.scale(scale, scale);
    cr.set_source_pixbuf(pixbuf, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

pub fn draw_zoom_clips(
    state: &Arc<Mutex<VideoEditState>>,
    hover_time: Option<f64>,
    dragging: Option<usize>,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let state = state.lock().unwrap();
    let w = width as f64;
    let h = height as f64;
    let clips: Vec<(usize, f64, f64)> = state
        .zoom_clips
        .iter()
        .enumerate()
        .map(|(index, clip)| (index, clip.start, clip.end))
        .collect();
    for &(index, start, end) in &clips {
        if dragging == Some(index) {
            continue;
        }
        draw_one_zoom(&state, cr, w, h, index, start, end, dragging, false, light);
    }
    if let Some(index) = dragging {
        if let Some(&(_, start, end)) = clips.iter().find(|(i, _, _)| *i == index) {
            draw_one_zoom(&state, cr, w, h, index, start, end, dragging, true, light);
        }
    }
    if state.has_source_video() && clips.is_empty() && hover_time.is_none() {
        draw_empty_zoom_lane(cr, w, h, light);
    }
    if let Some(start) = hover_time {
        // A hovering pointer previews the next click. With a clip on the
        // clipboard that click pastes, so the "add a clip here" box would be
        // describing the wrong action — and at 1.8s it is narrower than most
        // pasted spans, so its dashed edge showed through the ghost as a stray
        // vertical line.
        if state.clipboard_duration_for().is_none() {
            if let Some((start, end)) = suggested_zoom_range(&state, start) {
                draw_zoom_suggestion(&state, cr, w, h, start, end, light);
            }
        }
    }
}

/// The open Zoom lane with nothing on it: one dashed drop area in the zoom
/// clips' blue, inviting a hover to place the first clip.
fn draw_empty_zoom_lane(cr: &gtk4::cairo::Context, w: f64, h: f64, light: bool) {
    let margin_x = 4.0;
    let margin_y = 4.0;
    let (edge, ink) = if light {
        ((0.08, 0.22, 0.62, 0.52), (0.05, 0.16, 0.52, 0.86))
    } else {
        ((0.34, 0.48, 1.0, 0.58), (0.52, 0.64, 1.0, 0.92))
    };
    rounded_rect(
        cr,
        margin_x,
        margin_y,
        (w - margin_x * 2.0).max(0.0),
        (h - margin_y * 2.0).max(0.0),
        6.0,
    );
    cr.set_source_rgba(edge.0, edge.1, edge.2, edge.3);
    cr.set_line_width(ui_px_f(1.0));
    cr.set_dash(&[5.0, 4.0], 0.0);
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);

    let label = t("Hover to Add Zoom");
    cr.select_font_face(
        crate::typography::UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(ui_px_f(11.0));
    let text_w = cr
        .text_extents(&label)
        .ok()
        .map_or(0.0, |extents| extents.x_advance());
    let (ascent, descent) = cr
        .font_extents()
        .map_or((8.5, 2.5), |extents| (extents.ascent(), extents.descent()));
    cr.set_source_rgba(ink.0, ink.1, ink.2, ink.3);
    cr.move_to(
        ((w - text_w) / 2.0).max(margin_x + 4.0),
        (h - (ascent + descent)) / 2.0 + ascent,
    );
    let _ = cr.show_text(&label);
}

pub fn draw_one_zoom(
    state: &VideoEditState,
    cr: &gtk4::cairo::Context,
    w: f64,
    h: f64,
    index: usize,
    start: f64,
    end: f64,
    dragging: Option<usize>,
    lifted: bool,
    light: bool,
) {
    let x0 = state.time_to_x(start, w);
    let x1 = state.time_to_x(end, w);
    let clip_w = (x1 - x0).max(22.0);
    let selected = lifted || state.selected_zoom == Some(index);
    let faint = !lifted && (dragging.is_some() || (state.selected_zoom.is_some() && !selected));
    // Solid #0000FF body, opaque in both themes. Only unselected clips recede,
    // and they do it by fading the same solid fill rather than lightening the
    // hue, so every pill stays the same blue.
    let ring = if light {
        (0.0, 0.0, 0.45)
    } else {
        (1.0, 1.0, 1.0)
    };
    // A clip disabled from its context menu keeps its place on the timeline but
    // no longer feeds the preview, so it is drawn hollow: the ring and handles
    // stay, and the fill drops to a hint. That is the difference between "this
    // clip is not the selection" (a faded solid) and "this clip is off".
    let disabled = state.zoom_clips[index].hidden;
    let blue = ClipTone {
        fill: if disabled {
            (0.0, 0.0, 1.0, 0.12)
        } else {
            (0.0, 0.0, 1.0, if faint { 0.55 } else { 1.0 })
        },
        edge: (ring.0, ring.1, ring.2, 0.95),
        handle: (ring.0, ring.1, ring.2, if faint { 0.40 } else { 0.95 }),
    };
    let y = if lifted { 1.0 } else { 7.0 };
    let height = h - 14.0;
    draw_translucent_clip(cr, x0, y, clip_w, height, blue, lifted || selected);
    if selected {
        rounded_rect(
            cr,
            x0 + 0.5,
            y + 0.5,
            (clip_w - 1.0).max(0.0),
            (height - 1.0).max(0.0),
            4.5,
        );
        let (r, g, b, a) = blue.edge;
        cr.set_source_rgba(r, g, b, a);
        cr.set_line_width(ui_px_f(1.5));
        let _ = cr.stroke();
    }
    if clip_w > 40.0 {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
        cr.select_font_face(
            crate::typography::UI_FONT_FAMILY,
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Normal,
        );
        cr.set_font_size(ui_px_f(11.0));
        cr.move_to(x0 + 14.0, y + height * 0.62);
        let label = if clip_w > 92.0 {
            let mode = match state.zoom_clips[index].mode {
                crate::recording::editor::model::ZoomMode::Auto => t("Auto"),
                crate::recording::editor::model::ZoomMode::Manual => t("Manual"),
            };
            format!(
                "{mode}  {}",
                format_zoom_scale(state.zoom_clips[index].scale)
            )
        } else {
            t("Zoom")
        };
        let _ = cr.show_text(&label);
    }
}

/// The span a click on the empty zoom lane would place, so the lane can draw
/// its ghost at the length the click really produces.
pub fn suggested_zoom_range(state: &VideoEditState, start: f64) -> Option<(f64, f64)> {
    let start = start.max(0.0);
    let end = start + ADD_ZOOM_DURATION_SECONDS;
    let overlaps = state
        .zoom_clips
        .iter()
        .any(|clip| start < clip.end && end > clip.start);
    (!overlaps).then_some((start, end))
}

pub fn draw_zoom_suggestion(
    state: &VideoEditState,
    cr: &gtk4::cairo::Context,
    w: f64,
    h: f64,
    start: f64,
    end: f64,
    light: bool,
) {
    let x0 = state.time_to_x(start, w);
    let x1 = state.time_to_x(end, w);
    let clip_w = (x1 - x0).max(22.0);
    let y = 7.0;
    let height = h - 14.0;
    rounded_rect(cr, x0, y, clip_w, height, 5.0);
    if light {
        cr.set_source_rgba(0.18, 0.37, 0.72, 0.20);
    } else {
        cr.set_source_rgba(0.30, 0.48, 0.86, 0.12);
    }
    let _ = cr.fill_preserve();
    if light {
        cr.set_source_rgba(0.10, 0.24, 0.52, 0.58);
    } else {
        cr.set_source_rgba(0.72, 0.84, 1.0, 0.38);
    }
    cr.set_line_width(ui_px_f(1.0));
    cr.set_dash(&[4.0, 3.0], 0.0);
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);
    if clip_w > 40.0 {
        if light {
            cr.set_source_rgba(0.05, 0.13, 0.31, 0.72);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.42);
        }
        cr.select_font_face(
            crate::typography::UI_FONT_FAMILY,
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Normal,
        );
        cr.set_font_size(ui_px_f(11.0));
        cr.move_to(x0 + 14.0, y + height * 0.62);
        let zoom_label = t("Zoom");
        let _ = cr.show_text(&zoom_label);
    }
}

/// One secondary lane at whatever height it is eased to: the full drawing, the
/// thin resting strip, or a cross-fade of both while the lanes trade height.
pub fn draw_fading_lane(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    progress: f64,
    full: &dyn Fn(&gtk4::cairo::Context, i32, i32),
    thin: &dyn Fn(&gtk4::cairo::Context, i32, i32),
) {
    if progress >= 0.999 {
        full(cr, width, height);
    } else if progress <= 0.001 {
        thin(cr, width, height);
    } else {
        cr.push_group();
        thin(cr, width, height);
        let _ = cr.pop_group_to_source();
        let _ = cr.paint_with_alpha(1.0 - progress);
        cr.push_group();
        full(cr, width, height);
        let _ = cr.pop_group_to_source();
        let _ = cr.paint_with_alpha(progress);
    }
}

/// A resting lane: its name at the left edge and one slim bar per clip. A bar
/// running under the name fades in from transparent, so the name never sits on
/// solid colour.
pub fn draw_thin_lane(
    state: &VideoEditState,
    label: &str,
    bars: &[(f64, f64, (f64, f64, f64, f64))],
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    draw_thin_lane_bars(state, label, bars, cr, width, height);
    draw_lane_label(label, light, cr, width, height, false);
}

/// The bars of a thin lane. Their left ends fade out under the label so the
/// name always has a clear background.
fn draw_thin_lane_bars(
    state: &VideoEditState,
    label: &str,
    bars: &[(f64, f64, (f64, f64, f64, f64))],
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let label_end = 6.0 + lane_label_width(cr, label);
    let fade_end = label_end + 40.0;

    let bar_h = (h - 4.0).max(3.0);
    let y = (h - bar_h) / 2.0;
    for &(start, end, fill) in bars {
        let x0 = state.time_to_x(start, w);
        let x1 = state.time_to_x(end, w).max(x0 + 4.0);
        rounded_rect(cr, x0, y, x1 - x0, bar_h, (bar_h * 0.35).min(5.0));
        if x0 < fade_end {
            let fade = gtk4::cairo::LinearGradient::new(0.0, 0.0, fade_end, 0.0);
            fade.add_color_stop_rgba(0.0, fill.0, fill.1, fill.2, 0.0);
            fade.add_color_stop_rgba(label_end / fade_end, fill.0, fill.1, fill.2, fill.3 * 0.15);
            fade.add_color_stop_rgba(1.0, fill.0, fill.1, fill.2, fill.3);
            let _ = cr.set_source(&fade);
        } else {
            cr.set_source_rgba(fill.0, fill.1, fill.2, fill.3);
        }
        let _ = cr.fill();
    }
}

/// Width the lane label's text needs at its 12 px bold face.
fn lane_label_width(cr: &gtk4::cairo::Context, label: &str) -> f64 {
    cr.select_font_face(
        crate::typography::UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(ui_px_f(12.0));
    cr.text_extents(label)
        .ok()
        .map_or(40.0, |extents| extents.x_advance())
}

/// The lane's name, drawn last so nothing paints over it. With `backdrop`, a
/// small pill of the lane surface sits behind it for lanes whose content runs
/// the full width instead of fading under the name.
fn draw_lane_label(
    label: &str,
    light: bool,
    cr: &gtk4::cairo::Context,
    _width: i32,
    height: i32,
    backdrop: bool,
) {
    let h = height.max(1) as f64;
    let text_w = lane_label_width(cr, label);
    let text_h = cr
        .text_extents(label)
        .ok()
        .map_or(9.0, |extents| extents.height());
    if backdrop {
        let pad_x = 3.0;
        let pad_y = 2.0;
        let pill_w = text_w + pad_x * 2.0;
        let pill_h = (text_h + pad_y * 2.0).min(h);
        let pill_y = (h - pill_h) / 2.0;
        rounded_rect(cr, 6.0 - pad_x, pill_y, pill_w, pill_h, pill_h / 2.0);
        if light {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
        } else {
            cr.set_source_rgba(0.059, 0.059, 0.059, 0.92);
        }
        let _ = cr.fill();
    }
    let ink = if light { 0.0 } else { 1.0 };
    cr.set_source_rgba(ink, ink, ink, 0.6);
    cr.move_to(6.0, (h + text_h) / 2.0);
    let _ = cr.show_text(label);
}

/// The Zoom lane resting: its clips as slim blue bars.
pub fn draw_thin_zoom_lane(
    state: &VideoEditState,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let bars: Vec<(f64, f64, (f64, f64, f64, f64))> = state
        .zoom_clips
        .iter()
        .map(|clip| (clip.start, clip.end, (0.0, 0.0, 1.0, 0.95)))
        .collect();
    draw_thin_lane(state, &t("Zoom"), &bars, light, cr, width, height);
}

/// The Sound lane resting: one slim bar per kept piece, in its sound fill so a
/// silent piece already reads quieter than the rest.
pub fn draw_thin_sound_lane(
    state: &VideoEditState,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let bars: Vec<(f64, f64, (f64, f64, f64, f64))> = state
        .placed_segment_slots()
        .into_iter()
        .map(|(index, start, _, _)| {
            let muted = state.is_muted() || state.segment_is_muted(index);
            (
                start,
                start + state.segment_timeline_duration(index),
                sound_tone(light, muted).fill,
            )
        })
        .collect();
    draw_thin_lane(state, &t("Sound"), &bars, light, cr, width, height);
}

/// One growing stretch of live scan hits, in composition time. The right edge
/// eases from `previous_end` to `end` after each new hit, so a bar appears by
/// growing instead of popping in a picket fence of ticks.
#[derive(Clone, Copy)]
pub struct RedactionLaneSegment {
    start: f64,
    end: f64,
    kind: RedactionKind,
    previous_end: f64,
    extended_at: std::time::Instant,
}

/// How long a live bar takes to reach a newly discovered end.
const REDACTION_BAR_GROW_SECONDS: f64 = 0.300;
/// How long the live bars and the final masks cross-fade in place at the end.
pub const REDACTION_SETTLE_SECONDS: f64 = 0.200;

impl RedactionLaneSegment {
    /// A newly born bar grows its right edge from `start` to `end`.
    pub fn new(start: f64, end: f64, kind: RedactionKind, now: std::time::Instant) -> Self {
        Self {
            start,
            end: end.max(start),
            kind,
            previous_end: start,
            extended_at: now,
        }
    }

    /// Extend the bar to `end`, animating from whatever edge is on screen so a
    /// hit arriving mid-grow does not make the bar jump.
    pub fn extend(&mut self, end: f64, now: std::time::Instant) {
        let end = end.max(self.end).max(self.start);
        if end <= self.end {
            return;
        }
        self.previous_end = self.displayed_end(now);
        self.end = end;
        self.extended_at = now;
    }

    /// Where the right edge is this frame.
    pub fn displayed_end(&self, now: std::time::Instant) -> f64 {
        let elapsed = now
            .saturating_duration_since(self.extended_at)
            .as_secs_f64();
        let progress = (elapsed / REDACTION_BAR_GROW_SECONDS).clamp(0.0, 1.0);
        self.previous_end
            + (self.end - self.previous_end)
                * crate::recording::editor::click_effect::ease_out_cubic(progress)
    }

    pub fn start(&self) -> f64 {
        self.start
    }

    pub fn end(&self) -> f64 {
        self.end
    }

    pub fn kind(&self) -> RedactionKind {
        self.kind
    }
}

/// What the redaction lane animates this frame.
#[derive(Clone, Copy)]
pub struct RedactionLaneAnim<'a> {
    pub scan_fraction: Option<f64>,
    /// Detectors of the scan in flight. Their masks are about to be replaced,
    /// so the lane hides them while the live bars are built.
    pub scan_targets: Option<ScanTargets>,
    pub segments: &'a [RedactionLaneSegment],
    /// Eased `0..=1` cross-fade from live bars to final masks. `None` while
    /// scanning and while the lane rests.
    pub settle: Option<f64>,
    pub animations: bool,
}

pub fn animations_enabled() -> bool {
    gtk4::Settings::default().map_or(true, |settings| settings.is_gtk_enable_animations())
}

/// The redaction lane's colour per kind: warm orange for faces, a coral twin
/// for private text, and a neutral warm grey for masks drawn by hand.
fn redaction_tone(kind: RedactionKind, light: bool) -> (f64, f64, f64) {
    match kind {
        RedactionKind::Face => {
            if light {
                (0.86, 0.32, 0.05)
            } else {
                (0.95, 0.43, 0.15)
            }
        }
        RedactionKind::Text => {
            if light {
                (0.82, 0.20, 0.34)
            } else {
                (0.98, 0.42, 0.48)
            }
        }
        RedactionKind::Manual => {
            if light {
                (0.45, 0.42, 0.37)
            } else {
                (0.66, 0.62, 0.56)
            }
        }
    }
}

/// Composition-time intervals for one mask, with adjacent spans merged so
/// per-frame tracking does not draw as a row of seams.
pub fn redaction_intervals(state: &VideoEditState, mask: &RedactionMask) -> Vec<(f64, f64)> {
    let mut intervals = Vec::<(f64, f64)>::new();
    for (segment, composition, start, end) in state.placed_segment_slots() {
        let speed = state.segment_speed(segment);
        let first = mask.spans.partition_point(|span| span.end <= start);
        for span in mask.spans[first..]
            .iter()
            .take_while(|span| span.start < end)
        {
            let source_start = span.start.max(start);
            let source_end = span.end.min(end);
            if source_end <= source_start {
                continue;
            }
            intervals.push((
                composition + (source_start - start) / speed,
                composition + (source_end - start) / speed,
            ));
        }
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (start, end) in intervals {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 + 1e-6 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
}

/// Map a source time onto the composition, or `None` when that footage was
/// cut away.
fn source_time_to_composition(state: &VideoEditState, source_t: f64) -> Option<f64> {
    for (segment, composition, start, end) in state.placed_segment_slots() {
        if source_t >= start - 1e-6 && source_t <= end + 1e-6 {
            let clamped = source_t.clamp(start, end);
            return Some(composition + (clamped - start) / state.segment_speed(segment));
        }
    }
    None
}

/// Composition time for a source time a scan hit landed on, or `None` when
/// that footage was cut away. Live lane bars are accumulated in composition
/// time, so the 0.6 s merge window matches what the lane shows.
pub fn redaction_hit_composition(state: &VideoEditState, source_t: f64) -> Option<f64> {
    source_time_to_composition(state, source_t)
}

/// Source time under a composition time, or `None` when that position falls
/// in a cut gap between placed segments. The inverse of the projection the
/// lane draws, so a pill edge dragged on the timeline trims the source span
/// that edge came from.
pub fn composition_time_to_source(state: &VideoEditState, composition_t: f64) -> Option<f64> {
    if !composition_t.is_finite() {
        return None;
    }
    for (segment, composition, start, end) in state.placed_segment_slots() {
        let speed = state.segment_speed(segment).max(1e-6);
        let duration = (end - start) / speed;
        if composition_t >= composition - 1e-6 && composition_t <= composition + duration + 1e-6 {
            let clamped = composition_t.clamp(composition, composition + duration);
            return Some(start + (clamped - composition) * speed);
        }
    }
    None
}

/// The lane-wide alphas at this frame: how opaque the live scan bars are and
/// how opaque the masks the finished scan replaced are. They cross-fade over
/// [`REDACTION_SETTLE_SECONDS`].
fn redaction_lane_alphas(anim: Option<&RedactionLaneAnim<'_>>) -> (f64, f64) {
    let animations = anim.map_or(true, |anim| anim.animations);
    match anim.and_then(|anim| anim.settle) {
        Some(progress) if animations => {
            let progress = progress.clamp(0.0, 1.0);
            (1.0 - progress, progress)
        }
        Some(_) => (0.0, 1.0),
        None => (1.0, 1.0),
    }
}

/// The alpha one mask draws at this frame, or `None` while a scan replaces its
/// kind. Only the kinds the finished scan replaced cross-fade in place:
/// hand-drawn masks and detectors that were not scanned stay exactly as they
/// were while the new bars settle.
fn redaction_mask_draw_alpha(
    state: &VideoEditState,
    mask: &RedactionMask,
    mask_index: usize,
    anim: Option<&RedactionLaneAnim<'_>>,
    mask_alpha: f64,
) -> Option<f64> {
    let replaced_by_scan =
        anim.and_then(|anim| anim.scan_targets)
            .is_some_and(|targets| match mask.kind {
                RedactionKind::Face => targets.faces,
                RedactionKind::Text => targets.text,
                RedactionKind::Manual => false,
            });
    if replaced_by_scan {
        return None;
    }
    let selected = state.redact.selected == Some(mask_index);
    let base_alpha = if selected { 0.95 } else { 0.60 };
    let settling_kind = anim.is_some_and(|anim| {
        anim.segments
            .iter()
            .any(|segment| segment.kind() == mask.kind)
    });
    Some(if mask.kind == RedactionKind::Manual || !settling_kind {
        base_alpha
    } else {
        base_alpha * mask_alpha
    })
}

/// Where the scan head sits for `fraction` of the source.
fn redaction_scan_head_x(state: &VideoEditState, fraction: f64, width: f64) -> f64 {
    let fraction = fraction.clamp(0.0, 1.0);
    let source_t = state.metadata.duration_seconds.max(0.0) * fraction;
    source_time_to_composition(state, source_t)
        .map(|composition| state.time_to_x(composition, width))
        .unwrap_or(width * fraction)
}

/// The redaction lane: source-time spans projected into composition time.
/// While a scan runs, its head reveals the masks that are not part of the scan
/// and the live bars found so far, all drawn in the finished lane's style.
pub fn draw_redaction_lane(
    state: &VideoEditState,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    anim: Option<&RedactionLaneAnim<'_>>,
) {
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let now = std::time::Instant::now();
    // While a scan runs the head bounds everything the lane draws, so the
    // masks already in the lane grow in behind the live bars instead of
    // showing whole to the right of it.
    let scan_head = anim.and_then(|anim| {
        anim.scan_fraction
            .map(|fraction| redaction_scan_head_x(state, fraction, w))
    });

    let (live_alpha, mask_alpha) = redaction_lane_alphas(anim);

    let mut bars = Vec::new();
    for (mask_index, mask) in state.redactions.iter().enumerate() {
        let Some(alpha) = redaction_mask_draw_alpha(state, mask, mask_index, anim, mask_alpha)
        else {
            continue;
        };
        if alpha <= 0.001 {
            continue;
        }
        let (r, g, b) = redaction_tone(mask.kind, light);
        bars.extend(
            redaction_intervals(state, mask)
                .into_iter()
                .map(|(start, end)| (start, end, (r, g, b, alpha))),
        );
    }

    // Live bars: each hit extends its kind's open bar or starts a new one, and
    // the right edge grows with the same ease the finished lane uses, so a
    // scan shows the real masks appearing without a later rebuild. They are
    // drawn by the same routine below, so they match the finished bars.
    if live_alpha > 0.001 {
        if let Some(anim) = anim {
            for segment in anim.segments {
                let (r, g, b) = redaction_tone(segment.kind(), light);
                bars.push((
                    segment.start(),
                    segment.displayed_end(now),
                    (r, g, b, 0.60 * live_alpha),
                ));
            }
        }
    }

    // One clipped pass draws every bar exactly as the finished lane does.
    // While a scan runs the head bounds all of it, so the masks already in
    // the lane grow in from the left together with the live bars and nothing
    // shows to the right of the head.
    if let Some(head) = scan_head {
        let _ = cr.save();
        cr.rectangle(0.0, 0.0, head.max(0.0), h);
        cr.clip();
    }
    draw_thin_lane_bars(state, &t("Redact"), &bars, cr, width, height);
    if scan_head.is_some() {
        let _ = cr.restore();
    }

    // The label is painted last, on a pill of the lane surface, so neither the
    // bars nor the live segments can sit on top of it.
    draw_lane_label(&t("Redact"), light, cr, width, height, true);
}

/// The narrowest a pill is drawn, so a group too short to read still has a
/// grab area, matching the open Zoom lane's clips.
const REDACTION_PILL_MIN_WIDTH: f64 = 22.0;
/// The open lane's one row sits inset from the lane's edges so the pill reads
/// with the same breathing room as the open Zoom clips.
const REDACTION_PILL_PAD: f64 = 7.0;

/// One group pill in the open Redact lane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RedactionPill {
    pub x0: f64,
    pub x1: f64,
    pub y: f64,
    pub h: f64,
}

impl RedactionPill {
    /// The width the pill is drawn at, including the minimum grab width.
    pub fn draw_width(&self) -> f64 {
        (self.x1 - self.x0).max(REDACTION_PILL_MIN_WIDTH)
    }
}

/// The open lane's mask groups, in composition-time order. Masks the running
/// scan is about to replace are left out, exactly as the painter hides them,
/// so interaction lands on the group it drew.
pub(crate) fn redaction_mask_groups(state: &VideoEditState) -> Vec<RedactionGroup> {
    let mut ranges = Vec::new();
    for (index, mask) in state.redactions.iter().enumerate() {
        if redaction_kind_is_replaced_by_scan(state, mask.kind) {
            continue;
        }
        for (start, end) in redaction_intervals(state, mask) {
            ranges.push((Some(index), mask.kind, start, end));
        }
    }
    group_redaction_ranges(&ranges)
}

pub(crate) fn redaction_kind_is_replaced_by_scan(
    state: &VideoEditState,
    kind: RedactionKind,
) -> bool {
    state.redact.scan_targets.is_some_and(|targets| match kind {
        RedactionKind::Face => targets.faces,
        RedactionKind::Text => targets.text,
        RedactionKind::Manual => false,
    })
}

/// Lay the groups out as one row of pills spanning the lane's height.
pub(crate) fn redaction_group_pills(
    groups: &[RedactionGroup],
    state: &VideoEditState,
    width: f64,
    height: f64,
) -> Vec<RedactionPill> {
    let h = (height - 2.0 * REDACTION_PILL_PAD).max(6.0);
    groups
        .iter()
        .map(|group| RedactionPill {
            x0: state.time_to_x(group.start, width),
            x1: state.time_to_x(group.end, width),
            y: REDACTION_PILL_PAD,
            h,
        })
        .collect()
}

/// The open lane's pill colours: the thin lane's kind hue as the body, a
/// darker ring in the light theme and white in the dark one, like the open
/// Zoom lane's clips.
fn redaction_pill_tone(
    (r, g, b): (f64, f64, f64),
    alpha: f64,
    light: bool,
    selected: bool,
    hovered: bool,
    faint: bool,
) -> ClipTone {
    let (er, eg, eb) = if light {
        (r * 0.52, g * 0.52, b * 0.52)
    } else {
        (1.0, 1.0, 1.0)
    };
    let fill = if faint {
        alpha * 0.62
    } else if hovered && !selected {
        alpha.max(0.72)
    } else {
        alpha
    };
    ClipTone {
        fill: (r, g, b, fill.clamp(0.0, 1.0)),
        edge: (er, eg, eb, 0.95),
        handle: (er, eg, eb, if faint { 0.40 } else { 0.95 }),
    }
}

/// The open Redact lane: one row of time groups, each pill in the hue of its
/// majority kind. A mixed group carries the minority kind as a thin stripe
/// along its bottom edge. While a scan runs the head reveals the pills exactly
/// as it reveals the thin lane's bars, and the live hits form groups of their
/// own until the finished masks replace them.
pub fn draw_redaction_open_lane(
    state: &VideoEditState,
    hovered: Option<usize>,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    anim: Option<&RedactionLaneAnim<'_>>,
) {
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let now = std::time::Instant::now();
    let scan_head = anim.and_then(|anim| {
        anim.scan_fraction
            .map(|fraction| redaction_scan_head_x(state, fraction, w))
    });
    let (live_alpha, mask_alpha) = redaction_lane_alphas(anim);
    let alphas: Vec<Option<f64>> = state
        .redactions
        .iter()
        .enumerate()
        .map(|(index, mask)| redaction_mask_draw_alpha(state, mask, index, anim, mask_alpha))
        .collect();
    let selected_group = state.redact.selected_group;
    let groups = redaction_mask_groups(state);
    let pills = redaction_group_pills(&groups, state, w, h);

    let mut live_ranges = Vec::new();
    if let Some(anim) = anim {
        for segment in anim.segments {
            live_ranges.push((
                None,
                segment.kind(),
                segment.start(),
                segment.displayed_end(now),
            ));
        }
    }
    let live_groups = group_redaction_ranges(&live_ranges);
    let live_pills = redaction_group_pills(&live_groups, state, w, h);

    cr.select_font_face(
        crate::typography::UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(11.0));
    let (ascent, descent) = cr
        .font_extents()
        .map_or((8.5, 2.5), |extents| (extents.ascent(), extents.descent()));
    let font = (ascent, descent);

    // While a scan runs the head bounds everything the lane draws, so the
    // masks already in the lane grow in from the left with the live pills.
    if let Some(head) = scan_head {
        let _ = cr.save();
        cr.rectangle(0.0, 0.0, head.max(0.0), h);
        cr.clip();
    }

    for (ordinal, (group, pill)) in groups.iter().zip(&pills).enumerate() {
        let alpha = group
            .masks
            .iter()
            .filter_map(|index| alphas.get(*index).copied().flatten())
            .fold(0.0_f64, f64::max);
        if alpha <= 0.001 {
            continue;
        }
        let selected = selected_group.is_some_and(|(start, end)| group.matches(start, end));
        let hovered = hovered == Some(ordinal);
        let faint = selected_group.is_some() && !selected;
        draw_redaction_group_pill(
            cr, group, pill, alpha, light, selected, hovered, faint, font,
        );
    }

    if live_alpha > 0.001 {
        for (group, pill) in live_groups.iter().zip(&live_pills) {
            draw_redaction_group_pill(
                cr,
                group,
                pill,
                0.60 * live_alpha,
                light,
                false,
                false,
                false,
                font,
            );
        }
    }

    if scan_head.is_some() {
        let _ = cr.restore();
    }
}

/// One group pill: body, selected ring, minority stripe and, when it fits, the
/// group label.
fn draw_redaction_group_pill(
    cr: &gtk4::cairo::Context,
    group: &RedactionGroup,
    pill: &RedactionPill,
    alpha: f64,
    light: bool,
    selected: bool,
    hovered: bool,
    faint: bool,
    font: (f64, f64),
) {
    let majority = group.majority_kind().unwrap_or(RedactionKind::Manual);
    let (r, g, b) = redaction_tone(majority, light);
    let tone = redaction_pill_tone((r, g, b), alpha, light, selected, hovered, faint);
    let pill_w = pill.draw_width();
    // The open lane is still growing during the height ease; a grip or a
    // label needs the pill to be tall enough to hold it.
    let tall_enough = pill.h >= 10.0;
    draw_translucent_clip(
        cr,
        pill.x0,
        pill.y,
        pill_w,
        pill.h,
        tone,
        tall_enough && (selected || hovered),
    );
    if selected {
        rounded_rect(
            cr,
            pill.x0 + 0.5,
            pill.y + 0.5,
            (pill_w - 1.0).max(0.0),
            (pill.h - 1.0).max(0.0),
            4.5,
        );
        cr.set_source_rgba(tone.edge.0, tone.edge.1, tone.edge.2, tone.edge.3);
        cr.set_line_width(ui_px_f(1.5));
        let _ = cr.stroke();
    }
    if let Some(minority) = group.minority_kind() {
        let (mr, mg, mb) = redaction_tone(minority, light);
        let _ = cr.save();
        rounded_rect(cr, pill.x0, pill.y, pill_w, pill.h, 5.0);
        cr.clip();
        cr.rectangle(pill.x0, pill.y + pill.h - 2.0, pill_w, 2.0);
        cr.set_source_rgba(mr, mg, mb, tone.fill.3);
        let _ = cr.fill();
        let _ = cr.restore();
    }
    if group.masks.is_empty() || !tall_enough {
        return;
    }
    let Some(label) = redaction_group_fit_label(cr, group, pill_w) else {
        return;
    };
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
    let baseline = pill.y + (pill.h - (font.0 + font.1)) / 2.0 + font.0;
    cr.move_to(pill.x0 + 14.0, baseline);
    let _ = cr.show_text(&label);
}

/// The most detailed group label that fits the pill, or a shorter one without
/// the duration when the whole label would not fit.
fn redaction_group_fit_label(
    cr: &gtk4::cairo::Context,
    group: &RedactionGroup,
    pill_width: f64,
) -> Option<String> {
    let phrase = redaction_group_kind_phrase(group);
    let full = format!(
        "{} · {}",
        phrase,
        redaction_group_duration_label(group.duration())
    );
    [full, phrase].into_iter().find(|label| {
        let text_w = text_width(cr, label);
        pill_width > text_w + 24.0
    })
}

/// The sound lane's colours: the pill, the waveform inside it and the ring a
/// selected piece draws.
#[derive(Clone, Copy)]
struct SoundTone {
    fill: (f64, f64, f64, f64),
    wave: (f64, f64, f64, f64),
    edge: (f64, f64, f64, f64),
}

fn sound_tone(light: bool, muted: bool) -> SoundTone {
    let mut tone = if light {
        SoundTone {
            fill: (0.90, 0.86, 0.99, 1.0),
            wave: (0.40, 0.24, 0.76, 0.95),
            edge: (0.34, 0.18, 0.68, 1.0),
        }
    } else {
        SoundTone {
            fill: (0.19, 0.13, 0.34, 1.0),
            wave: (0.72, 0.58, 1.0, 0.95),
            edge: (0.80, 0.70, 1.0, 1.0),
        }
    };
    if muted {
        // A muted piece keeps its span and its ring; the fill and the waveform
        // drop back so "silent" reads differently from "quiet".
        tone.fill.3 = 0.45;
        tone.wave.3 = 0.35;
    }
    tone
}

/// The expanded sound lane: one pill per cut piece, its waveform inside it.
///
/// A piece's pill is the piece itself, so the row reads as the same
/// composition the video lane shows. The waveform is the recording's loudness
/// over the footage under each column; a piece with no measurement yet shows a
/// flat line instead of an empty pill.
pub fn draw_sound_lane(
    state: &Arc<Mutex<VideoEditState>>,
    peaks: Option<&Peaks>,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let state = state.lock().unwrap();
    if !state.has_source_video() {
        return;
    }
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let step = 3.0;
    let inset = 4.0;

    for (index, composition_start, _, _) in state.placed_segment_slots() {
        let x0 = state.time_to_x(composition_start, w);
        let x1 = state
            .time_to_x(
                composition_start + state.segment_timeline_duration(index),
                w,
            )
            .max(x0 + 22.0);
        let pill_w = x1 - x0;
        let y = 2.0;
        let pill_h = (h - 4.0).max(10.0);
        let muted = state.is_muted() || state.segment_is_muted(index);
        let tone = sound_tone(light, muted);

        rounded_rect(cr, x0, y, pill_w, pill_h, 8.0);
        cr.set_source_rgba(tone.fill.0, tone.fill.1, tone.fill.2, tone.fill.3);
        let _ = cr.fill();

        let wave_left = x0 + inset;
        let wave_right = x1 - inset;
        match peaks {
            Some(peaks) if wave_right > wave_left => {
                let tallest = (pill_h - 8.0).max(2.0);
                let bar_w = 2.0;
                let mut x = wave_left;
                while x < wave_right {
                    let level = sound_level(&state, peaks, w, x, (x + step).min(wave_right));
                    let bar_h = (f64::from(level).sqrt() * tallest).max(1.0);
                    let bar_y = y + (pill_h - bar_h) / 2.0;
                    rounded_rect(cr, x, bar_y, bar_w, bar_h, bar_w / 2.0);
                    cr.set_source_rgba(tone.wave.0, tone.wave.1, tone.wave.2, tone.wave.3);
                    let _ = cr.fill();
                    x += step;
                }
            }
            _ => {
                cr.set_source_rgba(tone.wave.0, tone.wave.1, tone.wave.2, tone.wave.3);
                cr.set_line_width(ui_px_f(1.0));
                cr.move_to(wave_left, y + pill_h / 2.0);
                cr.line_to(wave_right.max(wave_left), y + pill_h / 2.0);
                let _ = cr.stroke();
            }
        }

        if muted {
            // Hatch the pill so a silent piece reads as struck out at a
            // glance, without changing the span it keeps.
            let _ = cr.save();
            rounded_rect(cr, x0, y, pill_w, pill_h, 8.0);
            cr.clip();
            cr.set_source_rgba(tone.wave.0, tone.wave.1, tone.wave.2, 0.30);
            cr.set_line_width(ui_px_f(1.0));
            let pitch = 6.0;
            let mut offset = -pill_h;
            while offset < pill_w {
                cr.move_to(x0 + offset, y + pill_h);
                cr.line_to(x0 + offset + pill_h, y);
                let _ = cr.stroke();
                offset += pitch;
            }
            let _ = cr.restore();
        }

        cr.select_font_face(
            crate::typography::UI_FONT_FAMILY,
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Normal,
        );
        cr.set_font_size(ui_px_f(11.0));
        let padding = 6.0;
        let baseline = y + pill_h * 0.62;
        let right = x1 - inset;
        let speed = state.segment_speed(index);
        let speed_label = ((speed - 1.0).abs() > 1e-9).then(|| format_clip_speed(speed));
        // A muted piece carries one chip across its mark, its word and its
        // speed, so no label sits straight on the waveform bars.
        let mut chip_painted = false;
        if muted {
            let glyph = 12.0;
            let glyph_x = x0 + inset;
            let text_x = glyph_x + glyph + 4.0;
            let muted_label = t("Muted");
            let muted_w = text_width(cr, &muted_label);
            if text_x + muted_w <= right {
                let speed_x = text_x + muted_w + 6.0;
                let chip_right = match speed_label.as_ref() {
                    Some(label) if speed_x + text_width(cr, label) <= right => {
                        speed_x + text_width(cr, label)
                    }
                    _ => text_x + muted_w,
                };
                draw_label_chip(cr, glyph_x - 4.0, chip_right + 4.0, baseline, tone.fill);
                chip_painted = true;
                draw_mute_glyph(cr, glyph_x, y + (pill_h - glyph) / 2.0, glyph, tone.edge);
                cr.set_source_rgba(tone.edge.0, tone.edge.1, tone.edge.2, tone.edge.3);
                cr.move_to(text_x, baseline);
                let _ = cr.show_text(&muted_label);
                // The speed follows the mute mark and its word, so the two
                // never sit on top of each other on a silent piece.
                if chip_right > text_x + muted_w {
                    if let Some(label) = speed_label.as_ref() {
                        cr.move_to(speed_x, baseline);
                        let _ = cr.show_text(label);
                    }
                }
            }
        }
        if let Some(label) = speed_label.as_ref() {
            if !chip_painted {
                let label_w = text_width(cr, label);
                if x0 + padding + label_w <= right {
                    draw_label_chip(
                        cr,
                        x0 + padding - 4.0,
                        x0 + padding + label_w + 4.0,
                        baseline,
                        tone.fill,
                    );
                    cr.set_source_rgba(tone.edge.0, tone.edge.1, tone.edge.2, tone.edge.3);
                    cr.move_to(x0 + padding, baseline);
                    let _ = cr.show_text(label);
                }
            }
        }

        if state.selected_segment == Some(index) {
            rounded_rect(
                cr,
                x0 + 1.0,
                y + 1.0,
                (pill_w - 2.0).max(0.0),
                (pill_h - 2.0).max(0.0),
                7.0,
            );
            cr.set_source_rgba(tone.edge.0, tone.edge.1, tone.edge.2, tone.edge.3);
            cr.set_line_width(ui_px_f(2.0));
            let _ = cr.stroke();
        }
    }
}

/// The recording's loudness between two x positions, mapped through the
/// retained footage so a cut, a reordered piece or a speed change reads the
/// source it actually plays.
fn sound_level(state: &VideoEditState, peaks: &Peaks, width: f64, from_x: f64, to_x: f64) -> f32 {
    let source_at = |x: f64| {
        state
            .playback_position(state.x_to_time(x, width))
            .map(|(_, source)| source)
    };
    match (source_at(from_x), source_at(to_x)) {
        (Some(from), Some(to)) => peaks.level(from, to),
        _ => 0.0,
    }
}

/// The width `label` takes at the current font.
fn text_width(cr: &gtk4::cairo::Context, label: &str) -> f64 {
    cr.text_extents(label)
        .map(|extents| {
            extents
                .x_advance()
                .max(extents.x_bearing() + extents.width())
        })
        .unwrap_or(0.0)
}

/// The opaque chip a lane label sits on: without it the text and the waveform
/// bars share the same violet and the label is hard to read.
fn draw_label_chip(
    cr: &gtk4::cairo::Context,
    left: f64,
    right: f64,
    baseline: f64,
    fill: (f64, f64, f64, f64),
) {
    let chip_h = 16.0;
    // Centre the chip on the text's own box rather than on its baseline, so
    // the ink sits evenly inside it.
    let centre = cr
        .font_extents()
        .map_or(baseline - chip_h / 4.0, |extents| {
            baseline + (extents.descent() - extents.ascent()) / 2.0
        });
    rounded_rect(
        cr,
        left,
        centre - chip_h / 2.0,
        (right - left).max(0.0),
        chip_h,
        4.0,
    );
    cr.set_source_rgba(fill.0, fill.1, fill.2, 1.0);
    let _ = cr.fill();
}

/// A speaker with a cross, `size` square, drawn from its top-left corner.
fn draw_mute_glyph(
    cr: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    size: f64,
    colour: (f64, f64, f64, f64),
) {
    let _ = cr.save();
    cr.set_source_rgba(colour.0, colour.1, colour.2, colour.3);
    let point = |across: f64, down: f64| (x + across * size, y + down * size);
    let body = [
        (0.08, 0.36),
        (0.30, 0.36),
        (0.55, 0.14),
        (0.55, 0.86),
        (0.30, 0.64),
        (0.08, 0.64),
    ];
    for (index, (across, down)) in body.iter().enumerate() {
        let (across, down) = point(*across, *down);
        if index == 0 {
            cr.move_to(across, down);
        } else {
            cr.line_to(across, down);
        }
    }
    cr.close_path();
    let _ = cr.fill();

    cr.set_line_width(0.10 * size);
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    for (from_across, from_down, to_across, to_down) in
        [(0.68, 0.36, 0.94, 0.64), (0.94, 0.36, 0.68, 0.64)]
    {
        let (from_across, from_down) = point(from_across, from_down);
        let (to_across, to_down) = point(to_across, to_down);
        cr.move_to(from_across, from_down);
        cr.line_to(to_across, to_down);
        let _ = cr.stroke();
    }
    let _ = cr.restore();
}

#[derive(Clone, Copy)]
pub struct ClipTone {
    fill: (f64, f64, f64, f64),
    edge: (f64, f64, f64, f64),
    handle: (f64, f64, f64, f64),
}

pub fn draw_translucent_clip(
    cr: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    tone: ClipTone,
    show_handles: bool,
) {
    rounded_rect(cr, x, y, width, height, 5.0);
    cr.set_source_rgba(tone.fill.0, tone.fill.1, tone.fill.2, tone.fill.3);
    let _ = cr.fill();
    if !show_handles {
        return;
    }

    let inset = HANDLE_INSET;
    let handle_w = HANDLE_WIDTH;
    let handle_h = (height - inset * 2.0).max(10.0);
    let handle_y = y + (height - handle_h) / 2.0;
    draw_edge_handle(cr, x + inset, handle_y, handle_w, handle_h, tone);
    draw_edge_handle(
        cr,
        x + width - handle_w - inset,
        handle_y,
        handle_w,
        handle_h,
        tone,
    );
}

pub fn draw_edge_handle(
    cr: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    tone: ClipTone,
) {
    cr.set_source_rgba(tone.handle.0, tone.handle.1, tone.handle.2, tone.handle.3);
    rounded_rect(cr, x, y, width, height, 2.0);
    let _ = cr.fill();
}

pub fn draw_playhead(
    state: &Arc<Mutex<VideoEditState>>,
    hover_time: Option<f64>,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let state = state.lock().unwrap();
    let w = width as f64;
    let h = height as f64;
    if let Some(time) = hover_time {
        let hover_x = state.time_to_x(time, w);
        if (hover_x - state.time_to_x(state.playhead_seconds, w)).abs() > 1.0 {
            paint_hover_line(cr, hover_x, h);
        }
    }
    paint_playhead_mark(cr, state.time_to_x(state.playhead_seconds, w), h, light);
}

/// Pointer read-out line, matching the Motion timeline: a red hairline with no
/// capsule, drawn under the playhead.
pub fn paint_hover_line(cr: &gtk4::cairo::Context, x: f64, h: f64) {
    let x = x.floor() + 0.5;
    cr.set_source_rgba(0.80, 0.22, 0.20, 0.95);
    cr.set_line_width(ui_px_f(2.0));
    cr.move_to(x, 0.0);
    cr.line_to(x, h);
    let _ = cr.stroke();
}

pub fn paint_playhead_mark(cr: &gtk4::cairo::Context, x: f64, h: f64, light: bool) {
    let x = x.floor() + 0.5;
    let (stem_r, stem_g, stem_b) = if light {
        (0.07, 0.08, 0.09)
    } else {
        (0.86, 0.90, 0.98)
    };
    const HANDLE_W: f64 = 12.0;
    const HANDLE_H: f64 = 26.0;
    const HANDLE_TOP: f64 = 2.0;

    cr.set_source_rgba(stem_r, stem_g, stem_b, 0.9);
    cr.set_line_width(ui_px_f(1.5));
    cr.move_to(x, HANDLE_TOP + HANDLE_H);
    cr.line_to(x, h);
    let _ = cr.stroke();

    let hx = x - HANDLE_W / 2.0;
    rounded_rect(cr, hx, HANDLE_TOP, HANDLE_W, HANDLE_H, HANDLE_H / 2.0);
    if light {
        cr.set_source_rgba(0.94, 0.96, 1.0, 1.0);
    } else {
        cr.set_source_rgba(0.04, 0.05, 0.07, 1.0);
    }
    let _ = cr.fill_preserve();
    cr.set_source_rgba(stem_r, stem_g, stem_b, 1.0);
    cr.set_line_width(ui_px_f(1.5));
    let _ = cr.stroke();
}

pub fn rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -0.5 * std::f64::consts::PI, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, 0.5 * std::f64::consts::PI);
    cr.arc(
        x + r,
        y + h - r,
        r,
        0.5 * std::f64::consts::PI,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        1.5 * std::f64::consts::PI,
    );
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::model::{VideoEditState, VideoMetadata, ZoomClip, ZoomMode};
    use gtk4::cairo::{Context, Format, ImageSurface};
    use std::path::PathBuf;

    fn metadata() -> VideoMetadata {
        VideoMetadata {
            path: PathBuf::from("/tmp/input.mp4"),
            duration_seconds: 10.0,
            width: 1920,
            height: 1080,
            file_size_bytes: 100 * 1024 * 1024,
            has_audio: true,
            frame_rate: 30.0,
        }
    }

    /// ARgb32 stores each pixel as one native-endian u32; the top byte is the
    /// alpha channel, so the RGB below is premultiplied by it.
    fn zoom_pill_pixel(light: bool) -> [u8; 4] {
        let mut state = VideoEditState::new(metadata());
        state.timeline_scale = 0.0;
        state.zoom_clips.push(ZoomClip {
            start: 1.0,
            end: 4.0,
            scale: 1.5,
            mode: ZoomMode::Auto,
            ..Default::default()
        });
        state.selected_zoom = Some(0);

        let mut surface = ImageSurface::create(Format::ARgb32, 400, 56).unwrap();
        {
            let cr = Context::new(&surface).unwrap();
            draw_one_zoom(&state, &cr, 400.0, 56.0, 0, 1.0, 4.0, None, false, light);
        }
        surface.flush();

        let width = surface.width() as usize;
        let x = state.time_to_x(2.0, 400.0).round() as usize;
        let data = surface.data().unwrap();
        let offset = (28 * width + x) * 4;
        [
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]
    }

    #[test]
    fn zoom_pills_are_solid_blue_in_both_themes() {
        for light in [false, true] {
            let [b, g, r, a] = zoom_pill_pixel(light);
            assert_eq!(a, 255, "the pill body must be opaque (light: {light})");
            assert_eq!(
                (r, g, b),
                (0, 0, 255),
                "the pill body must be solid #0000FF, not a translucent tint",
            );
        }
    }

    #[test]
    fn whole_second_ruler_labels_round_and_carry() {
        assert_eq!(super::format_ruler_label(0.0, 2.0), "0:00");
        assert_eq!(super::format_ruler_label(2.0, 2.0), "0:02");
        assert_eq!(super::format_ruler_label(4.0, 2.0), "0:04");
        assert_eq!(super::format_ruler_label(6.0, 2.0), "0:06");
        assert_eq!(super::format_ruler_label(8.0, 2.0), "0:08");
        assert_eq!(
            super::format_ruler_label(3.9999999999999996, 2.0),
            "0:04",
            "an accumulated tick error must still read as the second it is"
        );
        assert_eq!(
            super::format_ruler_label(59.60000000000001, 2.0),
            "1:00",
            "rounding must carry into the next minute"
        );
        assert_eq!(super::format_ruler_label(0.4, 0.5), "0:00.4");
    }
}

/// Draw the webcam layout-change lane: one orange bar per layout cue, with
/// each cue owning the time until the next change.
pub fn draw_webcam_lane(
    state: &VideoEditState,
    light: bool,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
) {
    let layouts = state.webcam_layouts.clone().unwrap_or_default();
    let end = state.content_end_seconds().max(0.0);
    let mut bars = Vec::new();
    for (index, cue) in layouts.cues.iter().enumerate() {
        let until = layouts
            .cues
            .get(index + 1)
            .map(|next| next.at)
            .unwrap_or(end)
            .max(cue.at + 0.05);
        bars.push((cue.at, until, (1.0, 0.45, 0.12, 0.95)));
    }
    if bars.is_empty() {
        bars.push((0.0, end.max(0.05), (1.0, 0.45, 0.12, 0.35)));
    }
    draw_thin_lane(state, &t("Webcam"), &bars, light, cr, width, height);
}
