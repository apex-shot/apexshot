//! The preview's scan display, ported from the Linux editor: while a scan
//! runs, the frame the scanner is reading, corner brackets gliding onto each
//! detection and a readout chip; when it ends, a hold, a cross-fade back to
//! the live frame, and brackets snapping onto the revealed masks.

use super::timeline::ScanView;
use crate::i18n::t;
use crate::recording::editor::click_effect::ease_out_cubic;
use crate::recording::editor::redaction::{
    match_scan_boxes, scan_found_label, scan_readout_time, RedactionKind, RedactionMask,
    RedactionRect, ScanFrame, ScanTargets, SCAN_DONE_FADE_SECONDS, SCAN_DONE_HOLD_SECONDS,
};
use gtk4::cairo::Context;
use std::time::Instant;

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

/// What the scan preview keeps between draws: the current frame's texture and
/// the boxes gliding toward the newest frame.
#[derive(Default)]
pub(super) struct ScanOverlay {
    frame: Option<std::sync::Arc<[u8]>>,
    surface: Option<gtk4::cairo::ImageSurface>,
    boxes: Vec<ScanBoxAnim>,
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
    for (pixel, target) in frame
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(data.as_chunks_mut::<4>().0)
    {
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
    cr.arc(x + width - radius, y + radius, radius, -PI / 2.0, 0.0);
    cr.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        PI / 2.0,
    );
    cr.arc(x + radius, y + height - radius, radius, PI / 2.0, PI);
    cr.arc(x + radius, y + radius, radius, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

fn draw_redaction_brackets(
    cr: &Context,
    rect: RedactionRect,
    source: (f64, f64),
    map: &dyn Fn(f64, f64) -> (f64, f64),
    scale: f64,
    alpha: f64,
    color: (f64, f64, f64),
) {
    let (x0, y0) = map(rect.left * source.0, rect.top * source.1);
    let (x1, y1) = map(rect.right * source.0, rect.bottom * source.1);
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

fn draw_scan_chip(cr: &Context, frame_time: f64, targets: ScanTargets, found: (usize, usize)) {
    let line_one = format!("{} · {}", t("Scanning"), scan_readout_time(frame_time));
    let line_two = scan_found_label(targets, found);
    cr.select_font_face(
        "Inter",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(12.0);
    let one = cr.text_extents(&line_one).ok();
    let one_w = one.map_or(0.0, |extents| extents.x_advance());
    let one_h = 12.0;
    cr.select_font_face(
        "Inter",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(11.0);
    let two = cr.text_extents(&line_two).ok();
    let two_w = two.map_or(0.0, |extents| extents.x_advance());
    let two_h = 11.0;
    let x = SCAN_CHIP_MARGIN;
    let y = SCAN_CHIP_MARGIN;
    let box_width = one_w.max(two_w) + SCAN_CHIP_PAD_X * 2.0;
    let box_height = one_h + two_h + SCAN_CHIP_LINE_GAP + SCAN_CHIP_PAD_Y * 2.0 + 4.0;
    rounded_rect(cr, x, y, box_width, box_height, SCAN_CHIP_RADIUS);
    cr.set_source_rgba(0.0, 0.0, 0.0, SCAN_CHIP_FILL_ALPHA);
    let _ = cr.fill();
    cr.select_font_face(
        "Inter",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(12.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
    cr.move_to(x + SCAN_CHIP_PAD_X, y + SCAN_CHIP_PAD_Y + one_h);
    let _ = cr.show_text(&line_one);
    cr.select_font_face(
        "Inter",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(11.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.72);
    cr.move_to(
        x + SCAN_CHIP_PAD_X,
        y + SCAN_CHIP_PAD_Y + one_h + SCAN_CHIP_LINE_GAP + two_h + 2.0,
    );
    let _ = cr.show_text(&line_two);
    cr.new_path();
}

/// Draw the scanner's frame, its lock-on brackets and the readout chip while a
/// scan runs, then the done or cancel fade back to the live frame. `width` and
/// `height` are the area the video is drawn in; `view` is the source region
/// the camera shows.
pub(super) fn draw_scan_overlay(
    cr: &Context,
    width: f64,
    height: f64,
    source: (u32, u32),
    view: super::zoom::ViewRect,
    scan: &ScanView,
    overlay: &mut ScanOverlay,
) {
    if width < 2.0 || height < 2.0 {
        return;
    }
    let active_scan = scan.active;
    let now = Instant::now();
    let animate =
        gtk4::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
    let (frame_alpha, lock) = if active_scan {
        (1.0, 0.0_f64)
    } else if let Some(end) = scan.end {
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
    let Some(frame) = scan.frame.as_ref() else {
        return;
    };
    let source_w = f64::from(source.0.max(1));
    let source_h = f64::from(source.1.max(1));
    let Some(video) = super::cursor::video_rect_for(width, height, source_w, source_h) else {
        return;
    };
    let map = |x: f64, y: f64| {
        let (px, py) = super::zoom::source_to_stage((x, y), view, video.width, video.height);
        (video.x + px, video.y + py)
    };
    overlay.sync(frame, now, animate);
    let mut surface = overlay.surface.clone();

    let (x0, y0) = map(0.0, 0.0);
    let (x1, y1) = map(source_w, source_h);
    if let Some(surface) = surface.take() {
        if x1 > x0 + 1.0 && y1 > y0 + 1.0 {
            let _ = cr.save();
            cr.rectangle(video.x, video.y, video.width, video.height);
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
            cr,
            rect,
            (source_w, source_h),
            &map,
            bracket_scale,
            alpha,
            scan_bracket_color(boxed.kind),
        );
    }

    if active_scan {
        if let Some(targets) = scan.targets {
            draw_scan_chip(cr, frame.time, targets, scan.found);
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Brackets that snap onto every mask at the playhead once a finished scan's
/// masks are revealed, then leave before they become chrome.
pub(super) fn draw_reveal_brackets(
    cr: &Context,
    width: f64,
    height: f64,
    source: (u32, u32),
    view: super::zoom::ViewRect,
    scan: &ScanView,
    masks: &[RedactionMask],
    source_seconds: f64,
) {
    let animations =
        gtk4::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
    let Some(revealed) = scan.revealed_at else {
        return;
    };
    let now = Instant::now();
    if !animations || now < revealed {
        return;
    }
    let elapsed = now.saturating_duration_since(revealed).as_secs_f64();
    if elapsed >= 0.900 {
        return;
    }
    let source_w = f64::from(source.0.max(1));
    let source_h = f64::from(source.1.max(1));
    let Some(video) = super::cursor::video_rect_for(width, height, source_w, source_h) else {
        return;
    };
    let map = |x: f64, y: f64| {
        let (px, py) = super::zoom::source_to_stage((x, y), view, video.width, video.height);
        (video.x + px, video.y + py)
    };
    let enter = (elapsed / 0.220).clamp(0.0, 1.0);
    let fade_out = ((elapsed - 0.550) / 0.350).clamp(0.0, 1.0);
    let alpha = ease_out_cubic(enter) * (1.0 - fade_out);
    let scale = 1.2 - 0.2 * ease_out_cubic(enter);
    if alpha <= 0.001 {
        return;
    }
    for mask in masks {
        if let Some(rect) = mask.rect_at(source_seconds) {
            draw_redaction_brackets(
                cr,
                rect,
                (source_w, source_h),
                &map,
                scale,
                alpha,
                FACE_BRACKET,
            );
        }
    }
}

/// Whether the scan display still moves: a scan is running, its done or
/// cancel fade is playing, or the reveal is pending or playing.
pub(super) fn animating(scan: &ScanView) -> bool {
    let now = Instant::now();
    let fading = scan.end.is_some_and(|end| {
        now.saturating_duration_since(end.at).as_secs_f64()
            < SCAN_DONE_HOLD_SECONDS + SCAN_DONE_FADE_SECONDS
    });
    let revealing = scan
        .revealed_at
        .is_some_and(|at| now < at || now.saturating_duration_since(at).as_secs_f64() < 0.900);
    scan.active || fading || revealing
}

/// A finished scan's masks stay off the live frame until the scan frame has
/// held and faded, so they are revealed rather than cut in.
pub(super) fn masks_hidden(scan: &ScanView) -> bool {
    scan.revealed_at.is_some_and(|at| Instant::now() < at)
}
