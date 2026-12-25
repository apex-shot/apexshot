//! Motion timeline chrome — same dock/card language as the video editor.
//!
//! The dock uses fixed compact rows: a short ruler, the source filmstrip, the
//! motion lane, and the text lane. Every row keeps its height, so the preview
//! above never moves when a selection changes.

use crate::capture::editor::ui_support::ui_px;
use crate::capture::editor::ui_support::ui_px_f;
use crate::capture::editor::ui_support::ui_px_i;
use gtk4::cairo::{Context, Filter, ImageSurface, Matrix};
use gtk4::{
    prelude::*, Align, Box as GtkBox, Button, DrawingArea, Image, Label, Orientation, Overlay,
};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use crate::i18n::t;
use crate::recording::editor::model::{
    affine_from_three_points, project_card_corners, MotionSegment, MotionState, MotionTransform,
    DEFAULT_MOTION_DURATION_SECONDS,
};
use crate::typography::UI_FONT_FAMILY;

use super::motion_mode::{MotionHoverTrack, MotionRuntime};

/// Row metrics of the compact dock, in logical pixels.
const RULER_HEIGHT: f64 = 28.0;
/// The source filmstrip sits on top, motion under it, and text last.
const TEXT_LANE_HEIGHT: f64 = 31.0;
const MOTION_LANE_HEIGHT: f64 = 46.0;
const SOURCE_LANE_HEIGHT: f64 = 46.0;
const LANE_GAP: f64 = 12.0;
pub(super) const CLIP_INSET: f64 = 0.5;

/// The source badge's cast: a blurred silhouette with enough pad for the
/// blur to fall off before the surface edge.
const BADGE_SHADOW_PAD: f64 = 10.0;
const BADGE_SHADOW_ICON: f64 = 20.0;

thread_local! {
    static BADGE_SHADOW: OnceCell<Option<ImageSurface>> = const { OnceCell::new() };
}

pub(super) struct MotionTimeline {
    pub dock: GtkBox,
    pub play_btn: Button,
    pub skip_back: Button,
    pub skip_forward: Button,
    pub playhead_clock: Label,
    pub duration_clock: Label,
    pub ruler: DrawingArea,
    pub source_track: DrawingArea,
    pub track: DrawingArea,
    pub text_track: DrawingArea,
    pub playhead: DrawingArea,
    pub hover_playhead: DrawingArea,
    pub playhead_hovered: Rc<Cell<bool>>,
}

fn lane_area(height: f64) -> DrawingArea {
    let area = DrawingArea::new();
    area.add_css_class("recording-editor-card-zoom-track");
    area.set_hexpand(true);
    area.set_size_request(-1, ui_px(height));
    area
}

pub(super) fn build_motion_timeline(runtime: Rc<RefCell<MotionRuntime>>) -> MotionTimeline {
    let dock = GtkBox::new(Orientation::Vertical, 0);
    dock.add_css_class("recording-editor-timeline-dock");
    dock.add_css_class("editor-motion-timeline-dock");
    dock.add_css_class("recording-editor-timeline-compact");
    dock.set_hexpand(true);
    dock.set_vexpand(false);
    dock.set_valign(Align::End);

    let card = GtkBox::new(Orientation::Vertical, 0);
    card.add_css_class("recording-editor-timeline-card");
    card.set_hexpand(true);

    let playhead_clock = Label::new(Some("0:00"));
    playhead_clock.add_css_class("recording-editor-timeline-clock");
    let duration_clock = Label::new(Some(&format_clock(DEFAULT_MOTION_DURATION_SECONDS)));
    duration_clock.add_css_class("recording-editor-timeline-clock");

    let play_btn = icon_button("media-playback-start-symbolic", &t("Play"));
    play_btn.add_css_class("recording-editor-timeline-play");
    let skip_back = icon_button("media-skip-backward-symbolic", &t("Skip back 1s"));
    let skip_forward = icon_button("media-skip-forward-symbolic", &t("Skip forward 1s"));

    let toolbar = gtk4::CenterBox::new();
    toolbar.add_css_class("recording-editor-timeline-toolbar");
    toolbar.set_hexpand(true);

    let center = GtkBox::new(Orientation::Horizontal, 8);
    center.add_css_class("recording-editor-timeline-transport");
    center.set_halign(Align::Center);
    center.set_hexpand(false);
    center.append(&playhead_clock);
    center.append(&skip_back);
    center.append(&play_btn);
    center.append(&skip_forward);
    center.append(&duration_clock);

    toolbar.set_center_widget(Some(&center));

    // The ruler and playhead are painted by hand rather than styled, so they
    // need the same light/dark decision the themed surfaces get.
    let light_theme = !crate::capture::editor::ui_support::prefers_dark_glass_theme();

    let ruler = DrawingArea::new();
    ruler.add_css_class("recording-editor-card-ruler");
    ruler.set_hexpand(true);
    ruler.set_size_request(-1, ui_px_i(RULER_HEIGHT as i32));
    ruler.set_draw_func({
        let runtime = runtime.clone();
        move |_, cr, width, height| draw_ruler(cr, width, height, &runtime, light_theme)
    });

    // The source is a real timeline clip, not an implied backdrop. ApexShot
    // has one static source, so the lane spans the entire Motion composition.
    let source_track = lane_area(SOURCE_LANE_HEIGHT);
    source_track.set_draw_func({
        let runtime = runtime.clone();
        move |_, cr, width, height| draw_source_track(cr, width, height, &runtime)
    });

    let text_track = lane_area(TEXT_LANE_HEIGHT);
    text_track.set_tooltip_text(Some(&t("Text")));
    text_track.set_draw_func({
        let runtime = runtime.clone();
        move |_, cr, width, height| draw_lane(cr, width, height, &runtime, true)
    });

    let track = lane_area(MOTION_LANE_HEIGHT);
    track.set_tooltip_text(Some(&t("Motion")));
    track.set_draw_func({
        let runtime = runtime.clone();
        move |_, cr, width, height| draw_lane(cr, width, height, &runtime, false)
    });

    let tracks = GtkBox::new(Orientation::Vertical, LANE_GAP as i32);
    tracks.add_css_class("recording-editor-card-tracks");
    tracks.set_hexpand(true);
    tracks.append(&ruler);
    tracks.append(&source_track);
    tracks.append(&track);
    tracks.append(&text_track);

    let board = Overlay::new();
    board.add_css_class("recording-editor-card-board");
    board.set_hexpand(true);
    board.set_child(Some(&tracks));

    let playhead = DrawingArea::new();
    playhead.add_css_class("recording-editor-card-playhead");
    playhead.set_hexpand(true);
    playhead.set_vexpand(true);
    playhead.set_can_target(false);

    let playhead_hovered = Rc::new(Cell::new(false));
    // Pure draw: the playhead is painted in this static overlay and follows
    // model state, so a scrub never writes widget geometry or invalidates
    // layout (the video editor card works the same way). The ruler is the
    // grab surface, and hover hit-tests the drawn head in board coordinates
    // (`playhead_head_hit`) instead of a positioned handle widget.
    playhead.set_draw_func({
        let runtime = runtime.clone();
        move |_, cr, width, height| {
            draw_playhead(cr, width, height, &runtime, light_theme);
        }
    });
    // Hover read-out: a red hairline under the playhead. It tracks the pointer
    // anywhere over the timeline (no capsule yet); snapping and other behavior
    // will attach to it later.
    let hover_playhead = DrawingArea::new();
    hover_playhead.set_hexpand(true);
    hover_playhead.set_vexpand(true);
    hover_playhead.set_can_target(false);
    hover_playhead.set_draw_func({
        let runtime = runtime.clone();
        move |_, cr, width, height| draw_hover_playhead(cr, width, height, &runtime)
    });
    board.add_overlay(&hover_playhead);
    board.add_overlay(&playhead);

    card.append(&toolbar);
    card.append(&board);
    dock.append(&card);

    MotionTimeline {
        dock,
        play_btn,
        skip_back,
        skip_forward,
        playhead_clock,
        duration_clock,
        ruler,
        source_track,
        track,
        text_track,
        playhead,
        hover_playhead,
        playhead_hovered,
    }
}

fn draw_source_track(cr: &Context, width: i32, height: i32, runtime: &Rc<RefCell<MotionRuntime>>) {
    let runtime = runtime.borrow();
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let inset = CLIP_INSET;
    let y = inset;
    let clip_h = (h - inset * 2.0).max(1.0);

    rounded_rect(cr, 0.0, y, w, clip_h, 5.0);
    cr.set_source_rgba(0.10, 0.11, 0.13, 0.9);
    let _ = cr.fill();

    // The preview texture is plenty for the source strip and far cheaper to
    // sample than the full-resolution still.
    if let Some(card) = runtime.card_preview.as_ref().or(runtime.card.as_ref()) {
        let _ = cr.save();
        rounded_rect(cr, 0.0, y, w, clip_h, 5.0);
        cr.clip();
        let image_w = card.width().max(1) as f64;
        let image_h = card.height().max(1) as f64;
        // Repeated cover thumbnails make the still readable across the full
        // duration without inventing motion that does not exist in the source.
        let thumbnail_w: f64 = 92.0;
        let mut thumbnail_x = 0.0;
        while thumbnail_x < w {
            let tile_w = thumbnail_w.min(w - thumbnail_x);
            let scale = (tile_w / image_w).max(clip_h / image_h);
            let painted_w = image_w * scale;
            let painted_h = image_h * scale;
            let _ = cr.save();
            cr.rectangle(thumbnail_x, y, tile_w, clip_h);
            cr.clip();
            cr.translate(
                thumbnail_x + (tile_w - painted_w) / 2.0,
                y + (clip_h - painted_h) / 2.0,
            );
            cr.scale(scale, scale);
            cr.set_source_surface(card, 0.0, 0.0).ok();
            cr.source().set_filter(gtk4::cairo::Filter::Bilinear);
            let _ = cr.paint();
            let _ = cr.restore();
            thumbnail_x += thumbnail_w;
        }
        let _ = cr.restore();
    }

    draw_source_chip(cr, w, y, clip_h, runtime.motion.duration);

    if runtime.source_selected {
        rounded_rect(
            cr,
            0.5,
            y + 0.5,
            (w - 1.0).max(0.0),
            (clip_h - 1.0).max(0.0),
            4.5,
        );
        cr.set_source_rgba(0.80, 0.88, 1.0, 0.90);
        cr.set_line_width(ui_px_f(1.5));
        let _ = cr.stroke();
    }
}

/// The badge's cast, built once: a rounded silhouette blurred three times so
/// the halo is a real gradient instead of stacked rings.
fn badge_shadow() -> Option<ImageSurface> {
    BADGE_SHADOW.with(|cache| cache.get_or_init(build_badge_shadow).clone())
}

fn build_badge_shadow() -> Option<ImageSurface> {
    let size = (BADGE_SHADOW_ICON + BADGE_SHADOW_PAD * 2.0) as i32;
    let mut surface = ImageSurface::create(gtk4::cairo::Format::ARgb32, size, size).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        rounded_rect(
            &cr,
            BADGE_SHADOW_PAD,
            BADGE_SHADOW_PAD,
            BADGE_SHADOW_ICON,
            BADGE_SHADOW_ICON,
            5.0,
        );
        cr.set_source_rgba(0.0, 0.0, 0.0, 1.0);
        let _ = cr.fill();
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let mut image = crate::capture::editor::render::cairo_argb_to_rgba_image(
        size as u32,
        size as u32,
        stride,
        data.as_ref(),
    );
    drop(data);
    let rect = crate::capture::editor::types::Rect {
        x: 0,
        y: 0,
        width: size,
        height: size,
    };
    for _ in 0..3 {
        crate::capture::editor::render::apply_blur_rect(&mut image, rect, 3.0, true);
    }
    crate::capture::editor::render::rgba_image_to_surface(&image)
}

/// The source lane's identity badge: the image glyph, "Image", and the clip
/// length, set directly on the filmstrip and centred on the clip.
fn draw_source_chip(cr: &Context, width: f64, y: f64, clip_h: f64, duration: f64) {
    let title = t("Image");
    let duration_label = format!("{}s", duration.round().max(0.0) as i64);
    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(ui_px_f(11.0));
    let title_w = cr
        .text_extents(&title)
        .map(|ext| ext.width())
        .unwrap_or(0.0);
    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(10.0));
    let duration_w = cr
        .text_extents(&duration_label)
        .map(|ext| ext.width())
        .unwrap_or(0.0);

    let icon_size = 20.0;
    let gap = 7.0;
    let block_w = icon_size + gap + title_w.max(duration_w);
    let block_h = 30.0;
    let block_x = ((width - block_w) / 2.0).clamp(8.0, (width - block_w - 8.0).max(8.0));
    let block_y = y + (clip_h - block_h) / 2.0;

    let icon_x = block_x;
    let icon_y = block_y + (block_h - icon_size) / 2.0;
    // A real blurred silhouette, not stacked rings: the badge reads as a
    // floating tag over the filmstrip.
    if let Some(shadow) = badge_shadow() {
        cr.set_source_surface(
            &shadow,
            icon_x - BADGE_SHADOW_PAD,
            icon_y - BADGE_SHADOW_PAD + 2.0,
        )
        .ok();
        let _ = cr.paint();
        let _ = cr.paint();
    }
    rounded_rect(cr, icon_x, icon_y, icon_size, icon_size, 5.0);
    cr.set_source_rgba(0.93, 0.95, 0.99, 1.0);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.16);
    cr.set_line_width(ui_px_f(1.0));
    let _ = cr.stroke();
    let _ = cr.save();
    rounded_rect(cr, icon_x, icon_y, icon_size, icon_size, 5.0);
    cr.clip();
    cr.set_source_rgba(0.07, 0.07, 0.09, 1.0);
    // Sun and two peaks, kept apart so the mark reads as a picture rather
    // than one solid mound.
    cr.arc(icon_x + 6.4, icon_y + 6.2, 2.0, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    cr.move_to(icon_x + 2.5, icon_y + 17.0);
    cr.line_to(icon_x + 7.5, icon_y + 11.0);
    cr.line_to(icon_x + 10.6, icon_y + 14.2);
    cr.line_to(icon_x + 16.0, icon_y + 7.5);
    cr.line_to(icon_x + 17.5, icon_y + 9.0);
    cr.line_to(icon_x + 17.5, icon_y + 17.0);
    cr.close_path();
    let _ = cr.fill();
    let _ = cr.restore();

    let text_x = icon_x + icon_size + gap;
    paint_outlined_text(cr, text_x, block_y + 12.0, &title, 11.0, true, 0.98);
    paint_outlined_text(
        cr,
        text_x,
        block_y + 24.0,
        &duration_label,
        10.0,
        false,
        0.92,
    );
}

/// White type with a soft drop and a dark outline, the recipe that stays
/// legible over a bright still as well as a dark one.
fn paint_outlined_text(
    cr: &Context,
    x: f64,
    baseline: f64,
    text: &str,
    size: f64,
    bold: bool,
    alpha: f64,
) {
    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        if bold {
            gtk4::cairo::FontWeight::Bold
        } else {
            gtk4::cairo::FontWeight::Normal
        },
    );
    cr.set_font_size(size);
    for (dx, dy, shade) in [
        (0.0, 2.0, 0.10),
        (1.0, 1.0, 0.12),
        (-1.0, 1.0, 0.12),
        (0.0, 1.0, 0.22),
    ] {
        cr.new_path();
        cr.move_to(x + dx, baseline + dy);
        cr.text_path(text);
        cr.set_source_rgba(0.0, 0.0, 0.0, shade);
        let _ = cr.fill();
    }
    cr.new_path();
    cr.move_to(x, baseline);
    cr.text_path(text);
    cr.set_line_width(ui_px_f(2.0));
    cr.set_source_rgba(0.05, 0.05, 0.07, 0.55);
    let _ = cr.stroke_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
    let _ = cr.fill();
}

fn icon_button(icon_name: &str, tooltip: &str) -> Button {
    let button = Button::new();
    button.set_has_frame(false);
    button.add_css_class("recording-editor-timeline-icon");
    button.set_tooltip_text(Some(tooltip));
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(ui_px(14.0));
    button.set_child(Some(&icon));
    button.set_valign(Align::Center);
    button
}

fn time_to_x(time: f64, duration: f64, width: f64) -> f64 {
    (time / duration.max(0.001)).clamp(0.0, 1.0) * width
}

fn draw_ruler(
    cr: &Context,
    width: i32,
    height: i32,
    runtime: &Rc<RefCell<MotionRuntime>>,
    light: bool,
) {
    let runtime = runtime.borrow();
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let duration = runtime.motion.duration.max(0.001);
    let playhead = runtime.motion.playhead;
    let major = ruler_major_step(duration);
    let minor = (major / 5.0).max(0.05);

    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(11.0));
    cr.set_line_width(ui_px_f(1.0));

    // Ticks step by index, not by accumulating `minor`: a running sum drifts
    // below whole seconds and a label floors to the second before it.
    let steps = (duration / minor + 0.0001).floor() as i64;
    for step in 0..=steps {
        let tick = step as f64 * minor;
        let x = time_to_x(tick, duration, w).floor() + 0.5;
        let on_major = ((tick / major) - (tick / major).round()).abs() < 0.02;
        let (tick_r, tick_g, tick_b) = if light {
            (0.07, 0.08, 0.09)
        } else {
            (1.0, 1.0, 1.0)
        };
        let tick_alpha = if on_major {
            if light {
                0.24
            } else {
                0.28
            }
        } else if light {
            0.08
        } else {
            0.10
        };
        cr.set_source_rgba(tick_r, tick_g, tick_b, tick_alpha);
        cr.move_to(x, if on_major { h - 11.0 } else { h - 5.0 });
        cr.line_to(x, h);
        let _ = cr.stroke();
        if on_major {
            let label = format_ruler_label(tick, major);
            let near_playhead = (tick - playhead).abs() < major * 0.08;
            let label_alpha = if near_playhead {
                0.92
            } else if light {
                0.60
            } else {
                0.52
            };
            cr.set_source_rgba(tick_r, tick_g, tick_b, label_alpha);
            if let Ok(ext) = cr.text_extents(&label) {
                let label_x = if tick <= 0.001 {
                    0.0
                } else {
                    (x - ext.width() / 2.0).clamp(0.0, w - ext.width())
                };
                cr.move_to(label_x, 12.0);
                let _ = cr.show_text(&label);
            }
        }
    }
}

fn ruler_major_step(visible: f64) -> f64 {
    const STEPS: [f64; 8] = [0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0];
    *STEPS
        .iter()
        .find(|step| visible / *step <= 10.0)
        .unwrap_or(&STEPS[STEPS.len() - 1])
}

fn format_ruler_label(seconds: f64, major: f64) -> String {
    let total = seconds.max(0.0);
    let minutes = (total / 60.0).floor() as u64;
    let secs = total - minutes as f64 * 60.0;
    if major < 1.0 {
        format!("{minutes}:{secs:04.1}")
    } else {
        // A tick a hair under a whole second still names that second.
        format!("{minutes}:{:02}", (secs + 1e-6).floor() as u64)
    }
}

/// Empty-lane affordance: a ghost of the clip the next click will create,
/// starting at the red hover hairline and running for the default clip length.
/// It names the clip kind so the row explains itself.
fn draw_add_track(
    cr: &Context,
    w: f64,
    h: f64,
    duration: f64,
    start: f64,
    end: f64,
    label: &str,
    tint: (f64, f64, f64),
    edge: (f64, f64, f64),
) {
    // The span comes from the model, so the ghost begins exactly at the hover
    // line and is only shown when the click would really create that clip.
    let x0 = time_to_x(start, duration, w);
    let x1 = time_to_x(end, duration, w);
    let clip_w = (x1 - x0).max(1.0);
    let y = CLIP_INSET;
    let clip_h = (h - CLIP_INSET * 2.0).max(1.0);
    rounded_rect(cr, x0, y, clip_w, clip_h, 5.0);
    cr.set_source_rgba(tint.0, tint.1, tint.2, 0.18);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(edge.0, edge.1, edge.2, 0.45);
    cr.set_line_width(ui_px_f(1.0));
    let _ = cr.stroke();

    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(11.0));
    let label_ext = cr.text_extents(label).ok();
    let label_w = label_ext.map(|ext| ext.width()).unwrap_or(0.0);
    let plus_r = 5.0;
    let content_w = plus_r * 2.0 + 7.0 + label_w;
    let cy = y + clip_h / 2.0;

    cr.set_source_rgba(0.94, 0.96, 1.0, 0.9);
    cr.set_line_width(ui_px_f(1.6));
    let cx = if content_w + 16.0 <= clip_w {
        x0 + (clip_w - content_w) / 2.0 + plus_r
    } else {
        x0 + clip_w / 2.0
    };
    cr.move_to(cx - plus_r, cy);
    cr.line_to(cx + plus_r, cy);
    cr.move_to(cx, cy - plus_r);
    cr.line_to(cx, cy + plus_r);
    let _ = cr.stroke();

    if content_w + 16.0 <= clip_w {
        if let Some(ext) = label_ext {
            cr.move_to(
                x0 + (clip_w - content_w) / 2.0 + plus_r * 2.0 + 7.0,
                cy - ext.y_bearing() - ext.height() / 2.0,
            );
            let _ = cr.show_text(label);
        }
    }
}

/// Solid clip palette for the Motion lanes.
///
/// A text clip uses the editor's primary button orange (`#ff670d`), so the clip
/// and the button that creates it read as the same colour. A motion clip uses
/// the editor palette's own azure (`#0a85ff`, from `DRAW_COLORS`), rather than
/// the video editor's flat pure-blue zoom clips, so the two timelines stay
/// visually distinct.
///
/// Selection never lightens either hue. A clip that whitens on click reads as
/// a washed-out version of itself, so a selected clip keeps the lane's one
/// solid fill and states the selection with the deeper same-hue ring and grips
/// below.
const MOTION_CLIP_BLUE: (f64, f64, f64) = (0.04, 0.52, 1.00);
const MOTION_CLIP_BLUE_DEEP: (f64, f64, f64) = (0.02, 0.29, 0.72);
const MOTION_CLIP_BLUE_EDGE: (f64, f64, f64) = (0.55, 0.78, 1.00);
const TEXT_CLIP_ORANGE: (f64, f64, f64) = (1.0, 103.0 / 255.0, 13.0 / 255.0);
const TEXT_CLIP_ORANGE_DEEP: (f64, f64, f64) = (0.62, 0.22, 0.0);
const TEXT_CLIP_ORANGE_EDGE: (f64, f64, f64) = (1.0, 178.0 / 255.0, 115.0 / 255.0);

/// A connected seam splits one still preview across the boundary: each clip
/// keeps half of the same pose, separated by a hairline so the cut stays
/// visible. The reserve keeps the normal thumbnail and labels out of that
/// half, and the margin leaves the body a little breathing room.
const MOTION_SEAM_GAP: f64 = 1.5;
const MOTION_SEAM_MARGIN: f64 = 7.0;
/// Poses, anchors, and touching edges count as shared only at this scale.
const MOTION_SEAM_EPSILON: f64 = 1e-9;

/// How the "no camera change" labels split between the wide and narrow
/// layouts. `Stacked` keeps the Animation title with a crossed-circle row
/// under it; `Single` drops the title and centres one line when that is all
/// the labels column can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoAnimationLayout {
    None,
    Single,
    Stacked,
}

const NO_ANIMATION_GLYPH_WIDTH: f64 = 10.0;
const NO_ANIMATION_LABEL_GAP: f64 = 5.0;
const NO_ANIMATION_STACKED_ELBOW: f64 = 18.0;

/// Colors for one effect clip. `faint` is the sibling state while another
/// clip in the same lane owns the selection: it steps back so the selected
/// clip reads first without disappearing. Every state keeps the lane's one
/// solid hue and fades it, rather than desaturating toward white, so all the
/// clips in a lane stay recognisably the same colour.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ClipTone {
    fill: (f64, f64, f64, f64),
    edge: (f64, f64, f64, f64),
    handle: (f64, f64, f64, f64),
    label: f64,
}

/// A motion clip's shared seams. A side is set only when the neighbouring
/// clip is enabled, flush with this one, and leaves the timeline at the same
/// pose and zoom anchor this clip enters or leaves on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ClipConnections {
    connects_previous: bool,
    connects_next: bool,
}

fn motion_clip_tone(selected: bool, faint: bool) -> ClipTone {
    // One fill for every state: selection is the ring and the grips, so a
    // clicked clip keeps its colour instead of turning pale.
    let blue = MOTION_CLIP_BLUE;
    if selected {
        ClipTone {
            fill: (blue.0, blue.1, blue.2, 1.0),
            edge: (
                MOTION_CLIP_BLUE_DEEP.0,
                MOTION_CLIP_BLUE_DEEP.1,
                MOTION_CLIP_BLUE_DEEP.2,
                0.95,
            ),
            handle: (
                MOTION_CLIP_BLUE_DEEP.0,
                MOTION_CLIP_BLUE_DEEP.1,
                MOTION_CLIP_BLUE_DEEP.2,
                0.98,
            ),
            label: 0.96,
        }
    } else if faint {
        ClipTone {
            fill: (blue.0, blue.1, blue.2, 0.55),
            edge: (0.0, 0.0, 0.0, 0.0),
            handle: (0.0, 0.0, 0.0, 0.0),
            label: 0.55,
        }
    } else {
        ClipTone {
            fill: (blue.0, blue.1, blue.2, 0.95),
            edge: (0.0, 0.0, 0.0, 0.0),
            handle: (0.0, 0.0, 0.0, 0.0),
            label: 0.92,
        }
    }
}

fn text_clip_tone(selected: bool, faint: bool) -> ClipTone {
    // Same rule as the Motion lane: the fill is the button orange in every
    // state, and selection is the deeper same-hue ring rather than a lighter
    // fill.
    let orange = TEXT_CLIP_ORANGE;
    if selected {
        ClipTone {
            fill: (orange.0, orange.1, orange.2, 1.0),
            edge: (
                TEXT_CLIP_ORANGE_DEEP.0,
                TEXT_CLIP_ORANGE_DEEP.1,
                TEXT_CLIP_ORANGE_DEEP.2,
                0.95,
            ),
            handle: (
                TEXT_CLIP_ORANGE_DEEP.0,
                TEXT_CLIP_ORANGE_DEEP.1,
                TEXT_CLIP_ORANGE_DEEP.2,
                0.98,
            ),
            label: 0.96,
        }
    } else if faint {
        ClipTone {
            fill: (orange.0, orange.1, orange.2, 0.55),
            edge: (0.0, 0.0, 0.0, 0.0),
            handle: (0.0, 0.0, 0.0, 0.0),
            label: 0.55,
        }
    } else {
        ClipTone {
            fill: (orange.0, orange.1, orange.2, 0.95),
            edge: (0.0, 0.0, 0.0, 0.0),
            handle: (0.0, 0.0, 0.0, 0.0),
            label: 0.92,
        }
    }
}

fn disabled_clip_tone(mut tone: ClipTone, disabled: bool) -> ClipTone {
    if disabled {
        let gray = (tone.fill.0 + tone.fill.1 + tone.fill.2) / 3.0;
        tone.fill.0 = (tone.fill.0 + gray) / 2.0;
        tone.fill.1 = (tone.fill.1 + gray) / 2.0;
        tone.fill.2 = (tone.fill.2 + gray) / 2.0;
        tone.fill.3 *= 0.55;
        tone.edge.3 *= 0.55;
        tone.handle.3 *= 0.6;
        tone.label *= 0.65;
    }
    tone
}

/// Edge grips that advertise trim-dragging on the selected clip. They render
/// only with a selection, which keeps unselected lanes quiet.
fn draw_trim_handles(cr: &Context, x0: f64, y: f64, clip_w: f64, clip_h: f64, tone: ClipTone) {
    let handle_h = (clip_h - 12.0).max(10.0);
    let handle_y = y + (clip_h - handle_h) / 2.0;
    cr.set_source_rgba(tone.handle.0, tone.handle.1, tone.handle.2, tone.handle.3);
    if clip_w < 10.0 {
        return;
    }
    let inset = (clip_w * 0.15).min(6.0);
    for handle_x in [x0 + inset, x0 + clip_w - inset - 3.0] {
        rounded_rect(cr, handle_x, handle_y, 3.0, handle_h, 2.0);
        let _ = cr.fill();
    }
}

/// The clip spans of one lane: `(start, end, disabled)`.
fn lane_clips(runtime: &MotionRuntime, text: bool) -> Vec<(f64, f64, bool)> {
    if text {
        runtime
            .motion
            .text_segments
            .iter()
            .map(|clip| (clip.start, clip.end, clip.is_disabled))
            .collect()
    } else {
        runtime
            .motion
            .segments
            .iter()
            .map(|clip| (clip.start, clip.end, clip.is_disabled))
            .collect()
    }
}

fn motion_poses_match(left: MotionTransform, right: MotionTransform) -> bool {
    let close = |a: f64, b: f64| (a - b).abs() <= MOTION_SEAM_EPSILON;
    close(left.scale, right.scale)
        && close(left.rotation_x, right.rotation_x)
        && close(left.rotation_y, right.rotation_y)
        && close(left.rotation_z, right.rotation_z)
        && close(left.perspective, right.perspective)
        && close(left.pos_x, right.pos_x)
        && close(left.pos_y, right.pos_y)
}

/// Two motion clips chain into one shared preview only when the camera is
/// already exactly where the next move starts. A gap, a disabled clip, or a
/// changed pose or anchor breaks the chain instead of inventing a connector.
fn motion_segments_connect(left: &MotionSegment, right: &MotionSegment) -> bool {
    !left.is_disabled
        && !right.is_disabled
        && (left.end - right.start).abs() <= MOTION_SEAM_EPSILON
        && (left.zoom_anchor_x - right.zoom_anchor_x).abs() <= MOTION_SEAM_EPSILON
        && (left.zoom_anchor_y - right.zoom_anchor_y).abs() <= MOTION_SEAM_EPSILON
        && motion_poses_match(left.final_pose(), right.incoming_pose())
}

/// Half of one still preview. The still keeps the clip's normal preview
/// footprint, so the pair reads as one thumbnail rather than two tags.
fn motion_seam_half_width(clip_h: f64) -> f64 {
    ((clip_h * 1.45).clamp(28.0, 56.0) / 2.0).max(8.0)
}

fn motion_seam_reserve(clip_h: f64) -> f64 {
    motion_seam_half_width(clip_h) + MOTION_SEAM_GAP / 2.0 + MOTION_SEAM_MARGIN
}

fn motion_seam_pair_fits(clip_w: f64, clip_h: f64, sides: u8) -> bool {
    clip_w + MOTION_SEAM_EPSILON >= motion_seam_reserve(clip_h) * f64::from(sides)
}

fn motion_clip_connections(
    motion: &MotionState,
    width: f64,
    duration: f64,
    clip_h: f64,
) -> Vec<ClipConnections> {
    let count = motion.segments.len();
    let mut previous = vec![false; count];
    let mut next = vec![false; count];
    for index in 0..count.saturating_sub(1) {
        if motion_segments_connect(&motion.segments[index], &motion.segments[index + 1]) {
            next[index] = true;
            previous[index + 1] = true;
        }
    }

    // A clip that touches two seams must hold both halves plus their margins;
    // otherwise drop both sides instead of letting the two previews collide.
    let duration = duration.max(0.001);
    for (index, segment) in motion.segments.iter().enumerate() {
        let sides = u8::from(previous[index]) + u8::from(next[index]);
        if sides == 0 {
            continue;
        }
        let clip_w = (time_to_x(segment.end, duration, width)
            - time_to_x(segment.start, duration, width))
        .max(1.0);
        if motion_seam_pair_fits(clip_w, clip_h, sides) {
            continue;
        }
        if previous[index] {
            previous[index] = false;
            next[index - 1] = false;
        }
        if next[index] {
            next[index] = false;
            previous[index + 1] = false;
        }
    }

    (0..count)
        .map(|index| ClipConnections {
            connects_previous: previous[index],
            connects_next: next[index],
        })
        .collect()
}

/// A fixed-height clip lane. The drawing is identical for every state, so a
/// selection never resizes the row or moves the preview above it.
fn draw_lane(
    cr: &Context,
    width: i32,
    height: i32,
    runtime: &Rc<RefCell<MotionRuntime>>,
    text: bool,
) {
    let runtime = runtime.borrow();
    draw_clip_track(cr, width, height, &runtime, text);
}

/// The clip lane: hover affordances, then the clips with their labels, and
/// the trim grips on a selected clip. A selection steps this lane's other
/// clips back so the edited clip reads first, without dimming the other lane.
fn draw_clip_track(cr: &Context, width: i32, height: i32, runtime: &MotionRuntime, text: bool) {
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let duration = runtime.motion.duration.max(0.001);
    let hover_track = if text {
        MotionHoverTrack::Text
    } else {
        MotionHoverTrack::Motion
    };
    // The insertion ghost only appears when the click would really create a
    // clip there; `*_add_span` is the same span the click handler inserts.
    let hover_span = (runtime.hover_track == Some(hover_track))
        .then_some(runtime.hover_time)
        .flatten()
        .and_then(|hover| insertion_span(&runtime.motion, text, hover, w));
    let clips = lane_clips(runtime, text);
    let lane_clip_h = (h - CLIP_INSET * 2.0).max(1.0);
    // Seams are computed once per lane and handed to the clip layouts by
    // index, so both halves of a pair use the same shared thumbnail frame.
    let connections = if text {
        Vec::new()
    } else {
        motion_clip_connections(&runtime.motion, w, duration, lane_clip_h)
    };

    if text && clips.is_empty() && hover_span.is_none() {
        draw_empty_text_lane(cr, w, h);
    }
    if !text {
        // A free leading gap offers a one-second Intro. The ghost disappears
        // under the moving insertion ghost so only one span is highlighted.
        if let Some((start, end)) = motion_intro_span(&runtime.motion) {
            let covered = hover_span.is_some_and(|(hover_start, _)| hover_start < end);
            if !covered {
                draw_intro_suggestion(cr, w, h, duration, start, end);
            }
        }
    }
    if let Some((start, end)) = hover_span {
        let (label, tint, edge) = if text {
            (t("Text"), TEXT_CLIP_ORANGE, TEXT_CLIP_ORANGE_EDGE)
        } else {
            (t("Motion"), MOTION_CLIP_BLUE, MOTION_CLIP_BLUE_EDGE)
        };
        draw_add_track(cr, w, h, duration, start, end, &label, tint, edge);
    }

    let selected = if text {
        runtime.motion.selected_text
    } else {
        runtime.motion.selected
    };
    let has_selection = selected.is_some();
    for (index, &(start, end, disabled)) in clips.iter().enumerate() {
        if text && index > 0 && clips[index - 1].0 == start && clips[index - 1].1 == end {
            continue;
        }
        let x0 = time_to_x(start, duration, w);
        let x1 = time_to_x(end, duration, w);
        let clip_w = (x1 - x0).max(1.0);
        let y = CLIP_INSET;
        let clip_h = (h - CLIP_INSET * 2.0).max(1.0);
        let is_selected = selected == Some(index)
            || (text
                && runtime
                    .motion
                    .selected_text_segment()
                    .is_some_and(|line| line.start == start && line.end == end));
        let faint = has_selection && !is_selected;
        let tone = disabled_clip_tone(
            if text {
                text_clip_tone(is_selected, faint)
            } else {
                motion_clip_tone(is_selected, faint)
            },
            disabled,
        );
        if !text && index == 0 {
            if let Some((width, destination_x)) = opening_thumbnails(&runtime.motion, w) {
                let segment = &runtime.motion.segments[index];
                rounded_rect(cr, x0, y, clip_w, clip_h, 9.0);
                cr.set_source_rgba(tone.fill.0, tone.fill.1, tone.fill.2, tone.fill.3);
                let _ = cr.fill();
                for (pose, x) in [
                    (segment.incoming_pose(), x0 + (clip_w - width) / 2.0),
                    (segment.final_pose(), destination_x),
                ] {
                    let _ = cr.save();
                    rounded_rect(cr, x, y + 1.0, width, clip_h - 2.0, 8.0);
                    cr.clip();
                    cr.push_group();
                    paint_motion_thumbnail_backdrop(cr, x, y, width, clip_h, 1.0);
                    paint_motion_thumbnail_texture(cr, runtime, pose, x, y, width, clip_h);
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha(tone.label);
                    let _ = cr.restore();
                }
                if is_selected {
                    rounded_rect(cr, x0 + 0.75, y + 0.75, clip_w - 1.5, clip_h - 1.5, 8.25);
                    cr.set_source_rgba(tone.edge.0, tone.edge.1, tone.edge.2, tone.edge.3);
                    cr.set_line_width(ui_px_f(1.5));
                    let _ = cr.stroke();
                }
                continue;
            }
        }
        rounded_rect(cr, x0, y, clip_w, clip_h, 5.0);
        cr.set_source_rgba(tone.fill.0, tone.fill.1, tone.fill.2, tone.fill.3);
        let _ = cr.fill();

        if clip_w > 20.0 {
            let _ = cr.save();
            rounded_rect(cr, x0, y, clip_w, clip_h, 5.0);
            cr.clip();
            let center_y = y + clip_h / 2.0;
            if text {
                let label = runtime.motion.text_segments[index..]
                    .iter()
                    .take_while(|s| s.start == start && s.end == end)
                    .flat_map(|s| s.text.split_whitespace())
                    .collect::<Vec<_>>()
                    .join(" ");
                draw_text_clip_caption(cr, x0, center_y, clip_w, tone.label, &label);
            } else if let Some(segment) = runtime.motion.segments.get(index) {
                let connection = connections.get(index).copied().unwrap_or_default();
                draw_motion_clip_details(
                    cr, runtime, segment, x0, y, clip_w, clip_h, tone.label, connection,
                );
            }
            let _ = cr.restore();
        }
        if is_selected {
            rounded_rect(
                cr,
                x0 + 0.5,
                y + 0.5,
                (clip_w - 1.0).max(0.0),
                (clip_h - 1.0).max(0.0),
                4.5,
            );
            cr.set_source_rgba(tone.edge.0, tone.edge.1, tone.edge.2, tone.edge.3);
            cr.set_line_width(ui_px_f(1.5));
            let _ = cr.stroke();
            draw_trim_handles(cr, x0, y, clip_w, clip_h, tone);
        }
    }
}

/// Both drawing and hit testing use the actual gap, never the hover ghost.
/// The destination is a held pose, not a second editable clip.
fn opening_thumbnails(motion: &MotionState, width: f64) -> Option<(f64, f64)> {
    let first = motion.segments.first()?;
    let clip_w = time_to_x(first.end, motion.duration, width);
    if first.start != 0.0 || first.timing.transition_duration <= 0.0 || clip_w <= 20.0 {
        return None;
    }
    let next = motion
        .segments
        .get(1)
        .map_or(motion.duration, |clip| clip.start);
    let thumb_w = ((MOTION_LANE_HEIGHT - 2.0 * CLIP_INSET) * 1.7).min(clip_w - 10.0);
    let destination_x = clip_w + 8.0;
    (destination_x + thumb_w <= time_to_x(next, motion.duration, width))
        .then_some((thumb_w, destination_x))
}

pub(super) fn available_motion_span(
    motion: &MotionState,
    time: f64,
    width: f64,
) -> Option<(f64, f64)> {
    let span = motion.motion_add_span(time)?;
    if let Some((thumb_w, destination_x)) = opening_thumbnails(motion, width) {
        // Check the fitted start too: a nearby clip can force the candidate
        // back over the held pose even when the pointer is past it.
        let reserved_end = (destination_x + thumb_w).max(time_to_x(2.0, motion.duration, width));
        if time_to_x(time.min(span.0), motion.duration, width) < reserved_end {
            return None;
        }
    }
    Some(span)
}

/// The one-second Intro a free leading motion gap offers. `None` once a clip
/// starts before the first second, because a default move could not fit.
fn motion_intro_span(motion: &MotionState) -> Option<(f64, f64)> {
    motion.motion_add_span(0.0)
}

/// Use the same snapping for the ghost and the click. If snapping lands
/// inside the next clip, fit the new move into the gap under the pointer.
pub(super) fn insertion_span(
    motion: &MotionState,
    text: bool,
    time: f64,
    width: f64,
) -> Option<(f64, f64)> {
    let tolerance = 10.0 * motion.duration / width.max(1.0);
    if text {
        let span = motion.text_add_span(time)?;
        return motion
            .text_add_span(motion.snap_text_time(time, tolerance, None))
            .or(Some(span));
    }
    let span = available_motion_span(motion, time, width)?;
    if let Some(intro) = motion_intro_span(motion) {
        if time <= intro.1 {
            return Some(intro);
        }
    }
    let snapped = motion.snap_effect_time(time, tolerance, None);
    available_motion_span(motion, snapped, width).or(Some(span))
}

fn draw_motion_clip_details(
    cr: &Context,
    runtime: &MotionRuntime,
    segment: &MotionSegment,
    x0: f64,
    y: f64,
    clip_w: f64,
    clip_h: f64,
    opacity: f64,
    connections: ClipConnections,
) {
    let (zoom_changed, layout_changed) = segment.animation_changes();
    let animated = zoom_changed || layout_changed;
    // Shared seam halves own the clip's edges. Reserve them before laying out
    // the easing curve, still preview, and labels so nothing overlaps.
    let left_reserve = if connections.connects_previous {
        motion_seam_reserve(clip_h)
    } else {
        0.0
    };
    let right_reserve = if connections.connects_next {
        motion_seam_reserve(clip_h)
    } else {
        0.0
    };
    let body_x = x0 + left_reserve;
    let body_right = (x0 + clip_w - right_reserve).max(body_x);
    let body_w = (body_right - body_x).max(0.0);

    let ease_width = if animated {
        easing_silhouette_width(segment, body_w)
    } else {
        0.0
    };
    if animated {
        draw_easing_silhouette(cr, segment, body_x, y, clip_h, ease_width, opacity);
    }

    let mut thumb = motion_thumbnail_width(body_w, clip_h);
    let show_labels = if animated {
        thumb.is_some_and(|thumb_w| motion_clip_labels_fit(body_w, thumb_w))
    } else {
        cr.select_font_face(
            UI_FONT_FAMILY,
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Normal,
        );
        cr.set_font_size(ui_px_f(10.0));
        let label_width = cr
            .text_extents(&t("No animation"))
            .map_or(64.0, |ext| ext.width())
            + NO_ANIMATION_GLYPH_WIDTH
            + NO_ANIMATION_LABEL_GAP;
        // Favor the label over the still when only one can fit.
        if body_w >= label_width + 18.0 {
            let room = body_w - label_width - 24.0;
            thumb = thumb
                .map(|width| width.min(room))
                .filter(|width| *width >= 20.0);
            true
        } else {
            false
        }
    };
    let thumb_rect = thumb.map(|thumb_w| {
        let thumb_h = (clip_h - 6.0).max(10.0);
        let max_x = body_right - thumb_w - 8.0;
        let ideal_x = body_x + ease_width + 8.0;
        // When the labels are kept, reserve their width before parking the
        // thumbnail after the easing curve; a full-width curve would otherwise
        // leave no room and silently drop them.
        let bound = if show_labels {
            body_right - thumb_w - 118.0
        } else {
            max_x
        };
        let thumb_x = ideal_x
            .min(bound)
            .max(body_x + 8.0)
            .min(max_x.max(body_x + 8.0));
        (thumb_x, y + (clip_h - thumb_h) / 2.0, thumb_w, thumb_h)
    });
    if let Some((thumb_x, thumb_y, thumb_w, thumb_h)) = thumb_rect {
        if segment.start == 0.0
            && animated
            && thumb_w >= 44.0
            && segment.timing.transition_duration > 0.0
        {
            let half = (thumb_w - 2.0) * 0.5;
            paint_motion_thumbnail(
                cr,
                runtime,
                segment.incoming_pose(),
                thumb_x,
                thumb_y,
                half,
                thumb_h,
                opacity,
            );
            paint_motion_thumbnail(
                cr,
                runtime,
                segment.final_pose(),
                thumb_x + half + 2.0,
                thumb_y,
                half,
                thumb_h,
                opacity,
            );
        } else {
            paint_motion_thumbnail(
                cr,
                runtime,
                segment.final_pose(),
                thumb_x,
                thumb_y,
                thumb_w,
                thumb_h,
                opacity,
            );
        }
    }
    if show_labels {
        let labels_x = thumb_rect.map_or(body_x + 12.0, |(x, _, w, _)| x + w + 10.0);
        let available = (body_right - labels_x - 6.0).max(0.0);
        draw_motion_clip_labels(cr, labels_x, available, y, clip_h, opacity, segment);
    }

    draw_motion_seam_previews(
        cr,
        runtime,
        segment,
        x0,
        y,
        clip_w,
        clip_h,
        opacity,
        connections,
    );
}

/// Width of the filled progress region: the transition's share of the clip,
/// so the silhouette describes the timing the clip actually plays.
fn easing_silhouette_width(segment: &MotionSegment, clip_w: f64) -> f64 {
    let span = segment.duration();
    if span <= f64::EPSILON {
        return 0.0;
    }
    let ease = segment
        .timing
        .clamped()
        .transition_duration
        .clamp(0.0, span);
    clip_w * (ease / span).clamp(0.0, 1.0)
}

/// The area under the clip's real easing curve, sampled through
/// `MotionEffectTransformTiming::apply` so ease and spring both match playback.
fn draw_easing_silhouette(
    cr: &Context,
    segment: &MotionSegment,
    x0: f64,
    y: f64,
    clip_h: f64,
    width: f64,
    opacity: f64,
) {
    if width < 2.0 || clip_h < 2.0 {
        return;
    }
    let timing = segment.timing.clamped();
    let bottom = y + clip_h;
    const STEPS: usize = 24;
    cr.new_path();
    cr.move_to(x0, bottom);
    for step in 0..=STEPS {
        let progress = step as f64 / STEPS as f64;
        let value = timing.apply(progress).clamp(0.0, 1.0);
        cr.line_to(x0 + width * progress, bottom - clip_h * value);
    }
    cr.line_to(x0 + width, bottom);
    cr.close_path();
    cr.set_source_rgba(
        MOTION_CLIP_BLUE_DEEP.0,
        MOTION_CLIP_BLUE_DEEP.1,
        MOTION_CLIP_BLUE_DEEP.2,
        (0.55 * opacity).clamp(0.0, 1.0),
    );
    let _ = cr.fill();
}

/// A thumbnail fits while its clip keeps 12px of breathing room. When the
/// clip narrows the thumbnail narrows with it, then disappears; labels wait
/// until the wider layout has room for both.
fn motion_thumbnail_width(clip_w: f64, clip_h: f64) -> Option<f64> {
    let available = clip_w - 12.0;
    if available < 20.0 {
        return None;
    }
    let base = (clip_h * 1.45).clamp(28.0, 56.0);
    Some(base.min(available))
}

fn motion_clip_labels_fit(clip_w: f64, thumb_w: f64) -> bool {
    clip_w >= thumb_w + 118.0
}

/// The clip's `to` pose as a small framed still: the cached preview texture is
/// sampled once through the shared corner projection, so zoom, pan, roll and
/// tilt all show without compositing a frame per draw.
fn paint_motion_thumbnail(
    cr: &Context,
    runtime: &MotionRuntime,
    pose: MotionTransform,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    opacity: f64,
) {
    paint_motion_thumbnail_backdrop(cr, x, y, w, h, opacity);
    paint_motion_thumbnail_texture(cr, runtime, pose, x, y, w, h);
    rounded_rect(
        cr,
        x + 0.5,
        y + 0.5,
        (w - 1.0).max(0.0),
        (h - 1.0).max(0.0),
        3.5,
    );
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.32 * opacity);
    cr.set_line_width(ui_px_f(1.0));
    let _ = cr.stroke();
}

fn paint_motion_thumbnail_backdrop(cr: &Context, x: f64, y: f64, w: f64, h: f64, opacity: f64) {
    rounded_rect(cr, x, y, w, h, 4.0);
    cr.set_source_rgba(0.86, 0.89, 0.94, (0.96 * opacity).clamp(0.0, 1.0));
    let _ = cr.fill();
}

fn paint_motion_thumbnail_texture(
    cr: &Context,
    runtime: &MotionRuntime,
    pose: MotionTransform,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) {
    let Some(surface) = runtime.card_preview.as_ref().or(runtime.card.as_ref()) else {
        return;
    };
    // The preview texture is already downscaled; projecting its own pixel
    // size keeps one sample per painted pixel and no full-frame composite.
    let image_w = surface.width().max(1) as f64;
    let image_h = surface.height().max(1) as f64;
    let inset = 2.0;
    let inner_w = (w - inset * 2.0).max(1.0);
    let inner_h = (h - inset * 2.0).max(1.0);
    let fit = (inner_w / image_w).min(inner_h / image_h) * 0.92;
    let cx = x + w / 2.0 - pose.pos_x * w * 0.5;
    let cy = y + h / 2.0 - pose.pos_y * h * 0.5;
    let corners = project_card_corners(image_w, image_h, fit, pose, cx, cy);
    let matrix = affine_from_three_points(
        [(0.0, 0.0), (image_w, 0.0), (0.0, image_h)],
        [corners[0], corners[1], corners[3]],
    )
    .map(|(xx, yx, xy, yy, dx, dy)| Matrix::new(xx, yx, xy, yy, dx, dy));
    let Some(matrix) = matrix else {
        return;
    };
    let _ = cr.save();
    rounded_rect(cr, x + inset, y + inset, inner_w, inner_h, 3.0);
    cr.clip();
    cr.transform(matrix);
    cr.set_source_surface(surface, 0.0, 0.0).ok();
    cr.source().set_filter(Filter::Bilinear);
    let _ = cr.paint();
    let _ = cr.restore();
}

/// Two flush motion clips at the same pose share one still preview. Each clip
/// paints its own half of the same frame, so the texture lines up across the
/// seam while the hairline gap keeps the boundary visible.
fn draw_motion_seam_previews(
    cr: &Context,
    runtime: &MotionRuntime,
    segment: &MotionSegment,
    x0: f64,
    y: f64,
    clip_w: f64,
    clip_h: f64,
    opacity: f64,
    connections: ClipConnections,
) {
    if !connections.connects_previous && !connections.connects_next {
        return;
    }
    let half_w = motion_seam_half_width(clip_h);
    let frame_w = half_w * 2.0 + MOTION_SEAM_GAP;
    let frame_h = (clip_h - 6.0).max(10.0);
    let frame_y = y + (clip_h - frame_h) / 2.0;

    // Clip the regular rounded thumbnail at the shared boundary. Both
    // halves use the same origin, leaving only the gap between the clips.
    let paint_half = |boundary: f64, visible_x: f64, pose: MotionTransform| {
        let _ = cr.save();
        cr.new_path();
        cr.rectangle(visible_x, frame_y, half_w, frame_h);
        cr.clip();
        paint_motion_thumbnail(
            cr,
            runtime,
            pose,
            boundary - frame_w / 2.0,
            frame_y,
            frame_w,
            frame_h,
            opacity,
        );
        let _ = cr.restore();
    };
    if connections.connects_next {
        let end = x0 + clip_w;
        paint_half(end, end - frame_w / 2.0, segment.final_pose());
    }
    if connections.connects_previous {
        paint_half(x0, x0 + MOTION_SEAM_GAP / 2.0, segment.incoming_pose());
    }
}

fn no_animation_layout(available: f64, row_width: f64) -> NoAnimationLayout {
    if available + MOTION_SEAM_EPSILON >= row_width + NO_ANIMATION_STACKED_ELBOW {
        NoAnimationLayout::Stacked
    } else if available + MOTION_SEAM_EPSILON >= row_width {
        NoAnimationLayout::Single
    } else {
        NoAnimationLayout::None
    }
}

fn draw_motion_clip_labels(
    cr: &Context,
    x: f64,
    available: f64,
    y: f64,
    clip_h: f64,
    opacity: f64,
    segment: &MotionSegment,
) {
    if available < 40.0 {
        return;
    }
    let (zoom, layout) = segment.animation_changes();
    let animated = zoom || layout;
    let center_y = y + clip_h / 2.0;
    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(10.0));
    cr.set_source_rgba(0.84, 0.92, 1.0, 0.82 * opacity);

    if !animated {
        let no_animation = t("No animation");
        let label_w = cr
            .text_extents(&no_animation)
            .map_or(64.0, |ext| ext.width());
        let row_w = NO_ANIMATION_GLYPH_WIDTH + NO_ANIMATION_LABEL_GAP + label_w;
        match no_animation_layout(available, row_w) {
            NoAnimationLayout::Stacked => {
                let title = t("Animation");
                cr.move_to(x, center_y - 3.0);
                let _ = cr.show_text(&title);
                cr.set_source_rgba(0.90, 0.95, 1.0, 0.92 * opacity);
                let row_y = center_y + 10.0;
                draw_no_animation_glyph(cr, x, row_y - 4.0, opacity);
                cr.move_to(x + NO_ANIMATION_GLYPH_WIDTH + NO_ANIMATION_LABEL_GAP, row_y);
                let _ = cr.show_text(&no_animation);
            }
            NoAnimationLayout::Single => {
                // One line, centred in the labels column, once the two-line
                // layout no longer fits.
                cr.set_source_rgba(0.90, 0.95, 1.0, 0.92 * opacity);
                let label_x = x + ((available - row_w) / 2.0).max(0.0);
                draw_no_animation_glyph(cr, label_x, center_y, opacity);
                cr.move_to(
                    label_x + NO_ANIMATION_GLYPH_WIDTH + NO_ANIMATION_LABEL_GAP,
                    center_y + 3.5,
                );
                let _ = cr.show_text(&no_animation);
            }
            NoAnimationLayout::None => {}
        }
        return;
    }

    let title = if segment.start == 0.0 {
        t("Intro")
    } else {
        t("Animation")
    };
    cr.move_to(x, center_y - 3.0);
    let _ = cr.show_text(&title);

    cr.set_font_size(ui_px_f(10.0));
    let row_y = center_y + 10.0;
    let mut cursor = x;
    cr.set_source_rgba(0.90, 0.95, 1.0, 0.92 * opacity);
    if zoom {
        let label = t("Zoom");
        let label_w = cr.text_extents(&label).map_or(26.0, |ext| ext.width());
        if cursor + 10.0 + label_w <= x + available {
            draw_zoom_glyph(cr, cursor, row_y - 4.0, opacity);
            cursor += 10.0;
            cr.move_to(cursor, row_y);
            let _ = cr.show_text(&label);
            cursor += label_w + 8.0;
        }
    }
    if layout {
        let label = t("Layout");
        let label_w = cr.text_extents(&label).map_or(34.0, |ext| ext.width());
        if cursor + 10.0 + label_w <= x + available {
            draw_layout_glyph(cr, cursor, row_y - 4.0, opacity);
            cursor += 10.0;
            cr.move_to(cursor, row_y);
            let _ = cr.show_text(&label);
        }
    }
}

fn draw_no_animation_glyph(cr: &Context, x: f64, cy: f64, opacity: f64) {
    let cx = x + NO_ANIMATION_GLYPH_WIDTH / 2.0;
    let radius = 3.6;
    cr.set_source_rgba(0.90, 0.95, 1.0, 0.92 * opacity);
    cr.set_line_width(ui_px_f(1.1));
    cr.new_path();
    cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();
    let diagonal = radius * std::f64::consts::FRAC_1_SQRT_2;
    cr.new_path();
    cr.move_to(cx - diagonal, cy - diagonal);
    cr.line_to(cx + diagonal, cy + diagonal);
    let _ = cr.stroke();
}

fn draw_zoom_glyph(cr: &Context, x: f64, cy: f64, opacity: f64) {
    cr.set_source_rgba(0.90, 0.95, 1.0, 0.92 * opacity);
    cr.set_line_width(ui_px_f(1.2));
    cr.new_path();
    cr.arc(x + 3.2, cy, 2.8, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();
    cr.move_to(x + 5.3, cy + 2.1);
    cr.line_to(x + 8.0, cy + 4.8);
    let _ = cr.stroke();
}

fn draw_layout_glyph(cr: &Context, x: f64, cy: f64, opacity: f64) {
    let cx = x + 4.0;
    cr.set_source_rgba(0.90, 0.95, 1.0, 0.92 * opacity);
    cr.set_line_width(ui_px_f(1.1));
    cr.new_path();
    cr.move_to(cx, cy - 4.0);
    cr.line_to(cx, cy + 4.0);
    cr.move_to(cx - 4.0, cy);
    cr.line_to(cx + 4.0, cy);
    for (dx, dy, sx, sy) in [
        (0.0, -4.0, 1.6, 1.4),
        (0.0, 4.0, 1.6, -1.4),
        (-4.0, 0.0, 1.4, 1.6),
        (4.0, 0.0, -1.4, 1.6),
    ] {
        cr.move_to(cx + dx - sx, cy + dy - sy);
        cr.line_to(cx + dx, cy + dy);
        cr.line_to(cx + dx + sx, cy + dy - sy);
    }
    let _ = cr.stroke();
}

/// The empty text lane's invitation. It is only drawn until the pointer
/// arrives; hover then shows the moving insertion ghost instead.
fn draw_empty_text_lane(cr: &Context, w: f64, h: f64) {
    let y = CLIP_INSET;
    let clip_h = (h - CLIP_INSET * 2.0).max(1.0);
    rounded_rect(
        cr,
        0.5,
        y + 0.5,
        (w - 1.0).max(0.0),
        (clip_h - 1.0).max(0.0),
        5.0,
    );
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.035);
    let _ = cr.fill_preserve();
    cr.set_dash(&[4.0, 3.0], 0.0);
    cr.set_source_rgba(
        TEXT_CLIP_ORANGE.0,
        TEXT_CLIP_ORANGE.1,
        TEXT_CLIP_ORANGE.2,
        0.62,
    );
    cr.set_line_width(ui_px_f(1.0));
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);

    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(ui_px_f(11.0));
    let label = t("Hover to Add Text");
    if let Ok(extents) = cr.text_extents(&label) {
        if extents.width() + 24.0 <= w {
            cr.set_source_rgba(
                TEXT_CLIP_ORANGE.0,
                TEXT_CLIP_ORANGE.1,
                TEXT_CLIP_ORANGE.2,
                0.92,
            );
            cr.move_to(
                (w - extents.width()) / 2.0,
                y + clip_h / 2.0 - extents.y_bearing() - extents.height() / 2.0,
            );
            let _ = cr.show_text(&label);
        }
    }
}

/// The leading free motion gap's dashed Intro. A click inside the highlighted
/// span inserts the default move at zero instead of under the pointer.
fn draw_intro_suggestion(cr: &Context, w: f64, h: f64, duration: f64, start: f64, end: f64) {
    let x0 = time_to_x(start, duration, w);
    let x1 = time_to_x(end, duration, w);
    let span_w = (x1 - x0).max(1.0);
    let y = CLIP_INSET;
    let clip_h = (h - CLIP_INSET * 2.0).max(1.0);
    rounded_rect(cr, x0, y, span_w, clip_h, 5.0);
    cr.set_source_rgba(0.06, 0.07, 0.09, 0.55);
    let _ = cr.fill_preserve();
    cr.set_dash(&[4.0, 3.0], 0.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
    cr.set_line_width(ui_px_f(1.0));
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);

    cr.select_font_face(
        UI_FONT_FAMILY,
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(ui_px_f(12.0));
    let label = t("Intro");
    let label_w = cr
        .text_extents(&label)
        .map(|ext| ext.width())
        .unwrap_or(26.0);
    let icon_w = 15.0;
    let gap = 7.0;
    let content_w = icon_w + gap + label_w;
    if span_w < content_w + 12.0 {
        return;
    }
    let content_x = x0 + (span_w - content_w) / 2.0;
    let cy = y + clip_h / 2.0;
    let icon_x = content_x;
    let icon_y = cy - 5.0;
    cr.set_source_rgba(0.82, 0.84, 0.88, 0.78);
    cr.set_line_width(ui_px_f(1.3));
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    // Two chevrons beside a small diamond, the reference's leading mark.
    for offset in [0.0, 3.4] {
        cr.move_to(icon_x + offset + 3.6, icon_y);
        cr.line_to(icon_x + offset, icon_y + 5.0);
        cr.line_to(icon_x + offset + 3.6, icon_y + 10.0);
    }
    cr.move_to(icon_x + 11.0, icon_y + 3.0);
    cr.line_to(icon_x + 13.5, icon_y + 5.0);
    cr.line_to(icon_x + 11.0, icon_y + 7.0);
    cr.line_to(icon_x + 8.5, icon_y + 5.0);
    cr.close_path();
    let _ = cr.stroke();

    cr.set_source_rgba(0.82, 0.84, 0.88, 0.78);
    if let Ok(extents) = cr.text_extents(&label) {
        cr.move_to(
            content_x + icon_w + gap,
            cy - extents.y_bearing() - extents.height() / 2.0,
        );
        let _ = cr.show_text(&label);
    }
}

fn draw_text_clip_caption(cr: &Context, x: f64, cy: f64, width: f64, opacity: f64, caption: &str) {
    let layout = pangocairo::functions::create_layout(cr);
    let mut font = pango::FontDescription::new();
    font.set_family(UI_FONT_FAMILY);
    font.set_absolute_size(12.0 * f64::from(pango::SCALE));
    layout.set_font_description(Some(&font));
    layout.set_text("Aa");
    let (icon_width, h) = layout.pixel_size();
    let icon_width = f64::from(icon_width);
    let available = width - 30.0 - icon_width;
    let show_text = available >= 24.0 && !caption.is_empty();
    let left = if show_text {
        x + 12.0
    } else {
        x + (width - icon_width) * 0.5
    };
    cr.set_source_rgba(1.0, 1.0, 1.0, opacity);
    cr.move_to(left, cy - f64::from(h) * 0.5);
    pangocairo::functions::show_layout(cr, &layout);
    if show_text {
        font.set_absolute_size(11.0 * f64::from(pango::SCALE));
        font.set_weight(pango::Weight::Semibold);
        layout.set_font_description(Some(&font));
        layout.set_text(caption);
        layout.set_width((available * f64::from(pango::SCALE)) as i32);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        cr.move_to(
            left + icon_width + 6.0,
            cy - f64::from(layout.pixel_size().1) * 0.5,
        );
        pangocairo::functions::show_layout(cr, &layout);
    }
}

const PLAYHEAD_HANDLE_W: f64 = 12.0;
const PLAYHEAD_HANDLE_H: f64 = 26.0;
const PLAYHEAD_HANDLE_TOP: f64 = 2.0;
const PLAYHEAD_HOVER_SLOP: f64 = 6.0;

/// Hit-test for the playhead *head* (the capsule) only. The stem below it must
/// not count as grabbing the head.
pub(in crate::capture::editor::window) fn playhead_head_hit(
    pointer_x: f64,
    pointer_y: f64,
    line_x: f64,
) -> bool {
    let half_w = PLAYHEAD_HANDLE_W / 2.0;
    pointer_y <= PLAYHEAD_HANDLE_TOP + PLAYHEAD_HANDLE_H + PLAYHEAD_HOVER_SLOP
        && (pointer_x - line_x).abs() <= half_w + PLAYHEAD_HOVER_SLOP
}

/// Pointer read-out line. Unlike the playhead it has no capsule, so it can be
/// drawn under everything and updated on every motion event cheaply.
fn draw_hover_playhead(
    cr: &Context,
    width: i32,
    height: i32,
    runtime: &Rc<RefCell<MotionRuntime>>,
) {
    let runtime = runtime.borrow();
    let Some(time) = runtime.hover_time else {
        return;
    };
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let x = time_to_x(time, runtime.motion.duration, w).floor() + 0.5;
    cr.set_source_rgba(0.80, 0.22, 0.20, 0.95);
    cr.set_line_width(ui_px_f(2.0));
    cr.move_to(x, 0.0);
    cr.line_to(x, h);
    let _ = cr.stroke();
}

fn draw_playhead(
    cr: &Context,
    width: i32,
    height: i32,
    runtime: &Rc<RefCell<MotionRuntime>>,
    light: bool,
) {
    let runtime = runtime.borrow();
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let x = time_to_x(runtime.motion.playhead, runtime.motion.duration, w).floor() + 0.5;

    let opening = runtime
        .motion
        .selected_segment()
        .is_some_and(|clip| clip.start == 0.0 && clip.timing.transition_duration > 0.0);
    let (stem_r, stem_g, stem_b) = if opening {
        (0.86, 0.22, 0.20)
    } else if light {
        (0.07, 0.08, 0.09)
    } else {
        (0.86, 0.90, 0.98)
    };
    cr.set_source_rgba(stem_r, stem_g, stem_b, 0.9);
    cr.set_line_width(ui_px_f(1.5));
    cr.move_to(x, PLAYHEAD_HANDLE_TOP + PLAYHEAD_HANDLE_H);
    cr.line_to(x, h);
    let _ = cr.stroke();

    // The stem must pierce the capsule's center even on the first/last frame.
    // Clamping the capsule into the board pushed it off the stem, so let it
    // clip at the edge instead, like the video editor's playhead mark.
    let hx = x - PLAYHEAD_HANDLE_W / 2.0;

    // Handle: dark capsule with a light outline.
    rounded_rect(
        cr,
        hx,
        PLAYHEAD_HANDLE_TOP,
        PLAYHEAD_HANDLE_W,
        PLAYHEAD_HANDLE_H,
        PLAYHEAD_HANDLE_H / 2.0,
    );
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

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_path();
    cr.move_to(x + r, y);
    cr.line_to(x + w - r, y);
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.line_to(x + w, y + h - r);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.line_to(x + r, y + h);
    cr.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.line_to(x, y + r);
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
}

pub(super) fn format_clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as i64;
    format!("{}:{:02}", total / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::{
        disabled_clip_tone, easing_silhouette_width, format_ruler_label, motion_clip_connections,
        motion_clip_labels_fit, motion_clip_tone, motion_intro_span, motion_seam_half_width,
        motion_seam_pair_fits, motion_seam_reserve, motion_thumbnail_width, no_animation_layout,
        ruler_major_step, text_clip_tone, ClipConnections, NoAnimationLayout,
    };
    use crate::recording::editor::model::MotionState;

    fn production_source() -> &'static str {
        include_str!("motion_timeline.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap()
    }

    #[test]
    fn lucide_symbolic_icons_use_filled_outlines_instead_of_svg_strokes() {
        for svg in [
            include_str!("../../../../data/icons/spline-symbolic.svg"),
            include_str!("../../../../data/icons/type-symbolic.svg"),
        ] {
            assert!(svg.contains("fill=\"#222222\""));
            assert!(!svg.contains("stroke=") && !svg.contains("fill=\"none\""));
        }
    }

    #[test]
    fn timeline_hover_never_queues_large_preview_paints_per_pointer_event() {
        let controls = include_str!("motion_mode/controls/timeline.rs");
        let hover = controls
            .split("let hover = EventControllerMotion::new();")
            .nth(1)
            .unwrap();
        let hover = hover.split("board.add_controller(hover);").next().unwrap();
        assert!(hover.contains("preview_dirty = true"));
        assert!(!hover.contains("preview.queue_draw()"));
        let playback = include_str!("motion_mode/controls/playback.rs");
        assert!(playback.contains("add_tick_callback"));
        assert!(!playback.contains("timeout_add_local"));
    }

    #[test]
    fn tab_delete_buttons_are_replaced_by_clip_menu_deletion() {
        assert!(!include_str!("motion_mode/build.rs").contains("delete_btn"));
        assert!(!include_str!("motion_mode/parts.rs").contains("delete_btn"));
        assert!(include_str!("motion_mode/controls/clip_menu.rs").contains("remove_selected()"));
        assert!(include_str!("motion_mode/controls/mod.rs").contains("gdk::Key::Delete"));
    }

    #[test]
    fn disabled_clips_stay_visible_but_dim_their_fill_and_label() {
        for tone in [motion_clip_tone(true, false), text_clip_tone(true, false)] {
            let disabled = disabled_clip_tone(tone, true);
            assert!(disabled.fill.3 > 0.0 && disabled.fill.3 < tone.fill.3);
            assert!(disabled.label > 0.0 && disabled.label < tone.label);
            assert_eq!(disabled_clip_tone(tone, false), tone);
        }
    }

    #[test]
    fn motion_timeline_reuses_video_editor_dock_classes() {
        let source = include_str!("motion_timeline.rs");
        assert!(
            source.contains("recording-editor-timeline-dock")
                && source.contains("recording-editor-timeline-toolbar")
                && source.contains("recording-editor-timeline-transport")
                && source.contains("recording-editor-card-ruler")
                && source.contains("recording-editor-card-zoom-track")
                && source.contains("recording-editor-card-playhead"),
            "Motion timeline must use the video editor card chrome, not a flat orange strip"
        );
    }

    #[test]
    fn selected_clip_outshines_unselected_and_faint_siblings() {
        for (selected, unselected, faint) in [
            (
                motion_clip_tone(true, false),
                motion_clip_tone(false, false),
                motion_clip_tone(false, true),
            ),
            (
                text_clip_tone(true, false),
                text_clip_tone(false, false),
                text_clip_tone(false, true),
            ),
        ] {
            assert!(selected.fill.3 > unselected.fill.3);
            assert!(unselected.fill.3 > faint.fill.3);
            assert!(
                selected.edge.3 >= 0.9,
                "the selected clip needs a bright outline"
            );
            assert!(selected.label > unselected.label);
            assert!(unselected.label > faint.label);
        }
    }

    #[test]
    fn motion_playhead_stays_draw_only_like_the_video_editor_card() {
        let source = include_str!("motion_timeline.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        assert!(
            !source.contains("set_margin_start") && !source.contains("set_width_request"),
            "the playhead must be painted from model state, not positioned as a widget"
        );
        let controls = include_str!("motion_mode/controls/timeline.rs");
        assert!(
            !controls.contains("playhead_handle") && !controls.contains("set_margin_start"),
            "scrubbing must not move a handle widget or invalidate layout"
        );
    }

    #[test]
    fn clip_selection_fades_siblings_in_its_own_lane() {
        let source = include_str!("motion_timeline.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        // Each lane reads only its own selection.
        assert!(source.contains(
            "runtime.motion.selected_text\n    } else {\n        runtime.motion.selected\n    };"
        ));
        assert!(source.contains("let has_selection = selected.is_some();"));
        assert!(source.contains("let faint = has_selection && !is_selected;"));
        assert!(source.contains("text_clip_tone(is_selected, faint)"));
        assert!(source.contains("motion_clip_tone(is_selected, faint)"));
        assert!(
            !source.contains(
                "runtime.motion.selected.is_some() || runtime.motion.selected_text.is_some()"
            ),
            "selection must not dim the other lane"
        );
    }

    #[test]
    fn fixed_rows_stack_source_above_motion_above_text() {
        assert_eq!(super::TEXT_LANE_HEIGHT, 31.0);
        assert_eq!(super::MOTION_LANE_HEIGHT, 46.0);
        assert_eq!(super::SOURCE_LANE_HEIGHT, 46.0);
        assert_eq!(super::LANE_GAP, 12.0);
        let source = production_source();
        let film = source.find("tracks.append(&source_track)").unwrap();
        let motion = source.find("tracks.append(&track)").unwrap();
        let text = source.find("tracks.append(&text_track)").unwrap();
        assert!(film < motion && motion < text);
        assert!(
            !source.contains("lanes.step") && !source.contains("THIN_LANE_HEIGHT"),
            "the rows must keep their heights instead of easing"
        );
    }

    #[test]
    fn intro_suggestion_only_offers_a_full_leading_second() {
        let mut motion = MotionState::default();
        assert_eq!(motion_intro_span(&motion), Some((0.0, 1.0)));

        motion.add_segment_at(2.8).unwrap();
        assert_eq!(motion_intro_span(&motion), Some((0.0, 1.0)));

        let mut short_gap = MotionState::default();
        short_gap.add_segment_at(0.5).unwrap();
        assert_eq!(motion_intro_span(&short_gap), None);
    }

    #[test]
    fn opening_destination_is_not_an_insertion_target() {
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).unwrap();
        motion.segments[0].timing.transition_duration = 1.0;
        let width = motion.duration * 100.0;
        assert_eq!(super::insertion_span(&motion, false, 1.5, width), None);
        assert_eq!(
            super::insertion_span(&motion, false, 2.0, width),
            Some((2.0, 3.0))
        );
        motion.add_segment_at(2.9).unwrap();
        assert_eq!(super::insertion_span(&motion, false, 2.1, width), None);
    }

    #[test]
    fn intro_click_inserts_at_zero_without_overlapping() {
        let mut motion = MotionState::default();
        motion.add_segment_at(2.0).unwrap();
        assert_eq!(
            motion.motion_add_span(2.5),
            None,
            "a clip is a select target"
        );
        assert_eq!(motion.motion_add_span(4.0), Some((4.0, 5.0)));

        let (intro_start, intro_end) = motion_intro_span(&motion).unwrap();
        assert_eq!((intro_start, intro_end), (0.0, 1.0));
        motion.add_segment_at(intro_start).unwrap();
        let spans: Vec<(f64, f64)> = motion
            .segments
            .iter()
            .map(|segment| (segment.start, segment.end))
            .collect();
        assert_eq!(spans, vec![(0.0, 1.0), (2.0, 3.0)]);
        assert!(spans.windows(2).all(|pair| pair[0].1 <= pair[1].0 + 1e-9));
    }

    #[test]
    fn motion_thumbnail_narrows_before_it_disappears_and_labels_wait_for_room() {
        let wide = motion_thumbnail_width(220.0, 38.0).unwrap();
        let narrow = motion_thumbnail_width(60.0, 38.0).unwrap();
        assert!(narrow < wide);
        assert!(motion_clip_labels_fit(220.0, wide));
        assert!(!motion_clip_labels_fit(60.0, narrow));
        assert!(narrow <= 60.0 - 12.0);
        assert_eq!(motion_thumbnail_width(24.0, 38.0), None);
    }

    #[test]
    fn easing_silhouette_covers_the_clip_transition_share() {
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).unwrap();
        // The default 1.2s transition is capped by the one-second clip, so a
        // fresh move's silhouette spans the whole clip.
        assert!((easing_silhouette_width(&motion.segments[0], 200.0) - 200.0).abs() < 1e-6);

        motion.segments[0].timing.transition_duration = 0.5;
        assert!((easing_silhouette_width(&motion.segments[0], 200.0) - 100.0).abs() < 1e-6);
        let timing = motion.segments[0].timing.clamped();
        assert!(timing.apply(0.0).abs() < 1e-6);
        assert!((timing.apply(1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn ruler_labels_name_whole_seconds_without_flooring_below_them() {
        let major = ruler_major_step(10.0);
        let minor = major / 5.0;
        let steps = (10.0 / minor + 0.0001).floor() as i64;
        let labels: Vec<String> = (0..=steps)
            .map(|step| step as f64 * minor)
            .filter(|tick| ((tick / major) - (tick / major).round()).abs() < 0.02)
            .map(|tick| format_ruler_label(tick, major))
            .collect();
        assert_eq!(labels.len(), 11);
        assert_eq!(labels.last().map(String::as_str), Some("0:10"));
        assert_eq!(format_ruler_label(2.999_999_9, 1.0), "0:03");
    }

    #[test]
    fn connected_previews_need_enabled_flush_clips_on_the_same_seam() {
        let mut motion = MotionState::default();
        motion.add_segment_at(0.0).unwrap();
        motion.add_segment_at(1.0).unwrap();
        assert_eq!(
            motion_clip_connections(&motion, 600.0, motion.duration, 40.0),
            vec![
                ClipConnections {
                    connects_previous: false,
                    connects_next: true,
                },
                ClipConnections {
                    connects_previous: true,
                    connects_next: false,
                },
            ]
        );

        let mut disabled = motion.clone();
        disabled.segments[1].is_disabled = true;
        assert_eq!(
            motion_clip_connections(&disabled, 600.0, disabled.duration, 40.0),
            vec![ClipConnections::default(); 2]
        );

        let mut reanchored = motion.clone();
        reanchored.segments[1].zoom_anchor_x = 0.25;
        assert_eq!(
            motion_clip_connections(&reanchored, 600.0, reanchored.duration, 40.0),
            vec![ClipConnections::default(); 2]
        );

        let mut gapped = motion;
        gapped.segments[1].start = 1.5;
        assert_eq!(
            motion_clip_connections(&gapped, 600.0, gapped.duration, 40.0),
            vec![ClipConnections::default(); 2]
        );
    }

    #[test]
    fn seam_halves_wait_until_each_clip_can_hold_its_half() {
        let half = motion_seam_half_width(40.0);
        let reserve = motion_seam_reserve(40.0);
        assert!(reserve > half);
        assert!(motion_seam_pair_fits(100.0, 40.0, 1));
        assert!(!motion_seam_pair_fits(reserve - 1.0, 40.0, 1));
        assert!(motion_seam_pair_fits(reserve * 2.0, 40.0, 2));
        assert!(!motion_seam_pair_fits(reserve * 2.0 - 1.0, 40.0, 2));
    }

    #[test]
    fn no_animation_labels_fall_back_to_a_single_line_as_room_narrows() {
        assert_eq!(no_animation_layout(120.0, 80.0), NoAnimationLayout::Stacked);
        assert_eq!(no_animation_layout(90.0, 80.0), NoAnimationLayout::Single);
        assert_eq!(no_animation_layout(70.0, 80.0), NoAnimationLayout::None);
    }

    #[test]
    fn motion_details_use_the_effective_pose_helpers() {
        let source = production_source();
        assert!(source.contains("segment.animation_changes()"));
        assert!(!source.contains("motion_segment_has_zoom"));
        assert!(!source.contains("motion_segment_has_layout"));
        assert!(source.contains("segment.final_pose()"));
        assert!(source.contains("segment.incoming_pose()"));
    }
}
