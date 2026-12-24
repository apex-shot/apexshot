use crate::capture::editor::ui_support::ui_px_f;
use crate::capture::editor::ui_support::ui_px_i;
use gtk4::cairo::{Antialias, FontSlant, FontWeight};
use gtk4::{prelude::*, Box as GtkBox, DrawingArea, Orientation, Overlay, ScrolledWindow};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;

use super::super::{
    state::EditorState,
    types::{DrawColor, Point, Rect},
};

pub(super) const CANVAS_PADDING: i32 = 24;
pub(super) const EYEDROPPER_LOUPE_SIZE: i32 = 132;

/// Preview-only camera. The model and exports stay in image coordinates.
/// Offsets are logical pixels from the centre of the fitted frame.
#[derive(Clone, Default)]
pub(super) struct PreviewPan {
    offset: Rc<Cell<(f64, f64)>>,
    frame: Rc<Cell<(f64, f64, f64, f64)>>,
    limit: Rc<Cell<(f64, f64)>>,
}

impl PreviewPan {
    pub(super) fn place(&self, frame: (f64, f64, f64, f64), zoom: f64) -> (f64, f64) {
        self.frame.set(frame);
        let excess = (zoom - 1.0).max(0.0) * 0.5;
        self.limit.set((frame.2 * excess, frame.3 * excess));
        self.set(self.offset.get());
        let (dx, dy) = self.offset.get();
        (
            frame.0 - frame.2 * excess + dx,
            frame.1 - frame.3 * excess + dy,
        )
    }

    pub(super) fn contains(&self, p: Point) -> bool {
        let (x, y, w, h) = self.frame.get();
        p.x >= x && p.y >= y && p.x <= x + w && p.y <= y + h
    }

    pub(super) fn origin(&self) -> (f64, f64) {
        self.offset.get()
    }

    pub(super) fn set(&self, (x, y): (f64, f64)) {
        let (w, h) = self.limit.get();
        self.offset.set((x.clamp(-w, w), y.clamp(-h, h)));
    }

    pub(super) fn zoom(&self, ratio: f64) {
        let (x, y) = self.origin();
        self.offset.set((x * ratio, y * ratio));
    }

    pub(super) fn centre_on(&self, x: f64, y: f64, zoom: f64) {
        let (_, _, w, h) = self.frame.get();
        self.offset
            .set(((0.5 - x) * w * zoom, (0.5 - y) * h * zoom));
    }
}

/// Horizontal origin that centres `content_w` inside `viewport_w`.
///
/// Content narrower than the viewport is centred; content wider (a zoomed
/// image) is pinned to one padding so the scroll starts at a sane left edge.
pub(super) fn centred_viewport_x(content_w: f64, viewport_w: f64, canvas_padding: f64) -> f64 {
    ((viewport_w - content_w) / 2.0).max(canvas_padding)
}

/// Vertical origin that centres the preview in the pane the user sees.
///
/// The strip under the floating toolbar is a *floor*, not the centre line: when
/// the pane has room to spare the preview floats to the middle instead of
/// sinking to sit just under the tools and leaving a lopsided gap. `top_clearance`
/// keeps the toolbar and any docked tool bar above the image, and `bottom_pad`
/// keeps it off the bottom edge.
///
/// A preview too tall to centre against that floor — zoomed in, or a pane that
/// barely fits it — clamps to `top_clearance`, which is the old push-down
/// behaviour: the image stays below the chrome and panning covers inspection.
pub(super) fn centred_canvas_top(
    pane_height: f64,
    content_height: f64,
    top_clearance: f64,
    bottom_pad: f64,
) -> f64 {
    let centred = (pane_height - content_height) / 2.0;
    // Farthest down the preview may sit while still clearing the bottom edge.
    let lowest = (pane_height - content_height - bottom_pad).max(top_clearance);
    centred.clamp(top_clearance, lowest)
}
const EYEDROPPER_LOUPE_GRID_SIZE: i32 = 15;
const EYEDROPPER_LOUPE_PIXEL_SIZE: f64 = 8.0;

pub(super) struct CanvasShellParts {
    pub root: GtkBox,
    pub drawing_area: DrawingArea,
    pub canvas_overlay: Overlay,
    pub canvas_scroller: ScrolledWindow,
    pub canvas_eyedropper_ring: DrawingArea,
    /// Cross-fades the canvas from the frame on screen now to whatever it
    /// paints next; used when a change restyles the whole canvas at once.
    pub canvas_crossfade: Rc<dyn Fn()>,
}

pub(super) fn build_canvas_shell(
    img_width: i32,
    img_height: i32,
    eyedropper_loupe_size: i32,
) -> CanvasShellParts {
    let drawing_area = DrawingArea::new();
    drawing_area.set_hexpand(true);
    drawing_area.set_vexpand(true);
    drawing_area.set_halign(gtk4::Align::Fill);
    drawing_area.set_valign(gtk4::Align::Fill);
    drawing_area.set_focusable(true);
    drawing_area.set_focus_on_click(true);
    drawing_area.set_content_width(img_width);
    drawing_area.set_content_height(img_height);
    drawing_area.add_css_class("editor-canvas");

    let canvas_overlay = Overlay::new();
    canvas_overlay.set_hexpand(true);
    canvas_overlay.set_vexpand(true);
    canvas_overlay.set_halign(gtk4::Align::Fill);
    canvas_overlay.set_valign(gtk4::Align::Fill);
    canvas_overlay.set_child(Some(&drawing_area));
    // First overlay, so it sits directly above the canvas and under every
    // floating bar and chip added later; it never takes input.
    let canvas_fade = gtk4::Picture::new();
    canvas_fade.set_can_target(false);
    canvas_fade.set_can_focus(false);
    canvas_fade.set_content_fit(gtk4::ContentFit::Fill);
    canvas_fade.set_halign(gtk4::Align::Fill);
    canvas_fade.set_valign(gtk4::Align::Fill);
    canvas_fade.set_visible(false);
    canvas_overlay.add_overlay(&canvas_fade);
    canvas_overlay.set_measure_overlay(&canvas_fade, false);
    let canvas_crossfade = crossfade_action(&drawing_area, &canvas_fade);

    let canvas_scroller = ScrolledWindow::new();
    canvas_scroller.set_hexpand(true);
    canvas_scroller.set_vexpand(true);
    canvas_scroller.set_has_frame(false);
    canvas_scroller.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic);
    canvas_scroller.set_overlay_scrolling(true);
    canvas_scroller.set_child(Some(&canvas_overlay));

    let canvas_eyedropper_ring = DrawingArea::new();
    canvas_eyedropper_ring.add_css_class("editor-screen-eyedropper-ring");
    canvas_eyedropper_ring.set_halign(gtk4::Align::Start);
    canvas_eyedropper_ring.set_valign(gtk4::Align::Start);
    canvas_eyedropper_ring.set_size_request(eyedropper_loupe_size, eyedropper_loupe_size);
    canvas_eyedropper_ring.set_visible(false);
    canvas_eyedropper_ring.set_can_target(false);
    canvas_overlay.add_overlay(&canvas_eyedropper_ring);

    let canvas_workspace = GtkBox::new(Orientation::Horizontal, 0);
    canvas_workspace.set_hexpand(true);
    canvas_workspace.set_vexpand(true);
    canvas_workspace.add_css_class("editor-canvas-workspace");
    canvas_workspace.append(&canvas_scroller);

    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.add_css_class("editor-canvas-frame");
    root.append(&canvas_workspace);

    CanvasShellParts {
        root,
        drawing_area,
        canvas_overlay,
        canvas_scroller,
        canvas_eyedropper_ring,
        canvas_crossfade,
    }
}

/// How long a whole-canvas restyle takes to fade in.
const CROSSFADE: std::time::Duration = std::time::Duration::from_millis(260);

/// The canvas's cross-fade: freeze the frame on screen into `fade`, laid over
/// the canvas, then fade that copy out on the frame clock so the next paint
/// shows through it. A fade started mid-fade restarts from the current frame.
fn crossfade_action(area: &DrawingArea, fade: &gtk4::Picture) -> Rc<dyn Fn()> {
    let area = area.downgrade();
    let fade = fade.downgrade();
    let running: Rc<RefCell<Option<gtk4::TickCallbackId>>> = Rc::new(RefCell::new(None));
    Rc::new(move || {
        let (Some(area), Some(fade)) = (area.upgrade(), fade.upgrade()) else {
            return;
        };
        if let Some(tick) = running.borrow_mut().take() {
            tick.remove();
        }
        // Nothing on screen yet: the change simply appears.
        if !area.is_mapped() || area.width() <= 0 || area.height() <= 0 {
            fade.set_visible(false);
            return;
        }
        let frozen = gtk4::WidgetPaintable::new(Some(&area)).current_image();
        fade.set_paintable(Some(&frozen));
        fade.set_opacity(1.0);
        fade.set_visible(true);
        let start = Cell::new(None::<i64>);
        let done = Rc::downgrade(&running);
        let tick = fade.add_tick_callback(move |fade, clock| {
            let now = clock.frame_time();
            let begun = start.get().unwrap_or(now);
            start.set(Some(begun));
            let progress = ((now - begun) as f64 / CROSSFADE.as_micros() as f64).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);
            fade.set_opacity(1.0 - eased);
            if progress < 1.0 {
                return gtk4::glib::ControlFlow::Continue;
            }
            fade.set_visible(false);
            fade.set_paintable(None::<&gtk4::gdk::Paintable>);
            if let Some(running) = done.upgrade() {
                running.borrow_mut().take();
            }
            gtk4::glib::ControlFlow::Break
        });
        *running.borrow_mut() = Some(tick);
    })
}

pub(super) fn sample_editor_color_at_point(
    state: &EditorState,
    image_point: Point,
) -> Option<DrawColor> {
    let rendered = state.to_rendered_image().ok()?;
    sample_rendered_color_at_point(&rendered, image_point)
}

#[allow(dead_code)]
pub(super) fn crop_canvas_overflow(
    crop_rect: Option<Rect>,
    image_width: f64,
    image_height: f64,
    scale: f64,
    crop_mode_active: bool,
) -> (f64, f64, f64, f64) {
    if !crop_mode_active {
        // Outside of crop mode: report the actual pixel overflow for any
        // committed crop_selection that extends outside the image, so the
        // user can see the expanded region even when a different tool is
        // selected.
        let (left, top, right, bottom) = if let Some(rect) = crop_rect {
            (
                (-rect.x).max(0) as f64 * scale,
                (-rect.y).max(0) as f64 * scale,
                ((rect.x + rect.width) as f64 - image_width).max(0.0) * scale,
                ((rect.y + rect.height) as f64 - image_height).max(0.0) * scale,
            )
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
        return (left.ceil(), top.ceil(), right.ceil(), bottom.ceil());
    }

    // Crop mode active: return a CONSTANT fixed gutter on every side.
    //
    // This is the key invariant that prevents GTK layout churn:
    //  - The canvas size is computed once when crop mode is entered.
    //  - It never changes while the crop handle is dragged, no matter how
    //    far outside the image the rect moves.
    //  - The draw function uses these same offsets to centre the image
    //    inside the gutter and draws handles at their true positions.
    let reserve = 180.0;
    (reserve, reserve, reserve, reserve)
}

pub(super) fn sample_rendered_color_at_point(
    rendered: &RgbaImage,
    image_point: Point,
) -> Option<DrawColor> {
    let width = rendered.width();
    let height = rendered.height();
    if width == 0 || height == 0 {
        return None;
    }

    let sample_x = image_point
        .x
        .floor()
        .clamp(0.0, width.saturating_sub(1) as f64) as u32;
    let sample_y = image_point
        .y
        .floor()
        .clamp(0.0, height.saturating_sub(1) as f64) as u32;

    let rgba = rendered.get_pixel(sample_x, sample_y).0;
    Some(DrawColor::new(
        rgba[0] as f64 / 255.0,
        rgba[1] as f64 / 255.0,
        rgba[2] as f64 / 255.0,
        rgba[3] as f64 / 255.0,
    ))
}

pub(super) fn eyedropper_loupe_position(cursor_x: f64, cursor_y: f64) -> (i32, i32) {
    let half_size = f64::from(ui_px_i(EYEDROPPER_LOUPE_SIZE)) / 2.0;
    (
        (cursor_x - half_size).round() as i32,
        (cursor_y - half_size).round() as i32,
    )
}

pub(super) fn draw_eyedropper_loupe(
    context: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    rendered: &RgbaImage,
    image_point: Point,
) {
    if width <= 0 || height <= 0 {
        return;
    }

    let image_width = rendered.width();
    let image_height = rendered.height();
    if image_width == 0 || image_height == 0 {
        return;
    }

    let center_x = width as f64 / 2.0;
    let center_y = height as f64 / 2.0;
    let radius = width.min(height) as f64 / 2.0 - 2.0;
    if radius <= 0.0 {
        return;
    }

    let center_px_x = image_point
        .x
        .floor()
        .clamp(0.0, image_width.saturating_sub(1) as f64) as i32;
    let center_px_y = image_point
        .y
        .floor()
        .clamp(0.0, image_height.saturating_sub(1) as f64) as i32;

    let grid_size = EYEDROPPER_LOUPE_GRID_SIZE.max(1);
    let half_grid = grid_size / 2;
    let grid_extent = grid_size as f64 * EYEDROPPER_LOUPE_PIXEL_SIZE;
    let grid_start_x = center_x - grid_extent / 2.0;
    let grid_start_y = center_y - grid_extent / 2.0;

    let _ = context.save();
    context.arc(center_x, center_y, radius, 0.0, TAU);
    context.clip();

    // Disable antialiasing for crisp pixel edges
    context.set_antialias(Antialias::None);

    context.set_source_rgba(0.06, 0.07, 0.09, 0.94);
    let _ = context.paint();

    let max_source_x = image_width.saturating_sub(1) as i32;
    let max_source_y = image_height.saturating_sub(1) as i32;

    for row in 0..grid_size {
        for col in 0..grid_size {
            let source_x = (center_px_x + col - half_grid).clamp(0, max_source_x) as u32;
            let source_y = (center_px_y + row - half_grid).clamp(0, max_source_y) as u32;
            let rgba = rendered.get_pixel(source_x, source_y).0;

            context.set_source_rgba(
                rgba[0] as f64 / 255.0,
                rgba[1] as f64 / 255.0,
                rgba[2] as f64 / 255.0,
                rgba[3] as f64 / 255.0,
            );

            let dest_x = grid_start_x + col as f64 * EYEDROPPER_LOUPE_PIXEL_SIZE;
            let dest_y = grid_start_y + row as f64 * EYEDROPPER_LOUPE_PIXEL_SIZE;
            context.rectangle(
                dest_x,
                dest_y,
                EYEDROPPER_LOUPE_PIXEL_SIZE,
                EYEDROPPER_LOUPE_PIXEL_SIZE,
            );
            let _ = context.fill();
        }
    }

    context.set_source_rgba(0.0, 0.0, 0.0, 0.28);
    context.set_line_width(ui_px_f(1.0));
    for line in 0..=grid_size {
        let x = grid_start_x + line as f64 * EYEDROPPER_LOUPE_PIXEL_SIZE;
        context.move_to(x, grid_start_y);
        context.line_to(x, grid_start_y + grid_extent);

        let y = grid_start_y + line as f64 * EYEDROPPER_LOUPE_PIXEL_SIZE;
        context.move_to(grid_start_x, y);
        context.line_to(grid_start_x + grid_extent, y);
    }
    let _ = context.stroke();

    // Draw target pixel highlight (center pixel)
    let target_x = grid_start_x + half_grid as f64 * EYEDROPPER_LOUPE_PIXEL_SIZE;
    let target_y = grid_start_y + half_grid as f64 * EYEDROPPER_LOUPE_PIXEL_SIZE;
    let target_size = EYEDROPPER_LOUPE_PIXEL_SIZE;

    context.rectangle(target_x, target_y, target_size, target_size);
    context.set_source_rgba(0.0, 0.0, 0.0, 0.96);
    context.set_line_width(ui_px_f(2.0));
    let _ = context.stroke_preserve();
    context.set_source_rgba(1.0, 1.0, 1.0, 0.97);
    context.set_line_width(ui_px_f(1.0));
    let _ = context.stroke();

    let _ = context.restore();

    // Draw outer ring with antialiasing for smoothness
    context.arc(center_x, center_y, radius - 0.5, 0.0, TAU);
    context.set_source_rgba(1.0, 1.0, 1.0, 0.98);
    context.set_line_width(ui_px_f(2.6));
    let _ = context.stroke_preserve();
    context.set_source_rgba(0.0, 0.0, 0.0, 0.74);
    context.set_line_width(ui_px_f(1.2));
    let _ = context.stroke();

    draw_eyedropper_loupe_readout(
        context,
        rendered,
        center_x,
        center_y,
        radius,
        center_px_x,
        center_px_y,
    );
}

/// The picked colour as hex, on a badge in the ring's lower interior: the
/// loupe magnifies pixels but never says which colour a click would take.
fn draw_eyedropper_loupe_readout(
    context: &gtk4::cairo::Context,
    rendered: &RgbaImage,
    center_x: f64,
    center_y: f64,
    radius: f64,
    center_px_x: i32,
    center_px_y: i32,
) {
    let rgba = rendered.get_pixel(center_px_x as u32, center_px_y as u32).0;
    let hex = format!("#{:02X}{:02X}{:02X}", rgba[0], rgba[1], rgba[2]);

    context.select_font_face("monospace", FontSlant::Normal, FontWeight::Bold);
    context.set_font_size(ui_px_f(12.0));
    let Ok(extents) = context.text_extents(&hex) else {
        return;
    };

    let pad_x = 6.0;
    let pad_y = 3.0;
    let width = extents.width() + pad_x * 2.0;
    let height = extents.height() + pad_y * 2.0;
    let badge_center_y = (center_y + radius * 0.55).min(center_y + radius - height / 2.0 - 3.0);
    let left = center_x - width / 2.0;
    let top = badge_center_y - height / 2.0;
    if width > radius * 1.6 || height > radius {
        return;
    }

    crate::capture::editor::render::rounded_rect_path(context, left, top, width, height, 6.0);
    context.set_source_rgba(0.06, 0.07, 0.09, 0.92);
    let _ = context.fill_preserve();
    context.set_source_rgba(1.0, 1.0, 1.0, 0.22);
    context.set_line_width(ui_px_f(1.0));
    let _ = context.stroke();

    context.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    context.move_to(
        left + pad_x - extents.x_bearing(),
        top + pad_y - extents.y_bearing(),
    );
    let _ = context.show_text(&hex);
}

#[cfg(test)]
mod tests {
    use super::{centred_canvas_top, centred_viewport_x, crop_canvas_overflow};
    use crate::capture::editor::types::Rect;

    #[test]
    fn crop_canvas_overflow_is_constant_in_crop_mode_huge_rect() {
        // Canvas size must not change just because the crop handle went far outside.
        let overflow = crop_canvas_overflow(
            Some(Rect {
                x: -20_000,
                y: -15_000,
                width: 40_500,
                height: 30_500,
            }),
            500.0,
            500.0,
            1.0,
            true,
        );
        assert_eq!(overflow, (180.0, 180.0, 180.0, 180.0));
    }

    #[test]
    fn crop_canvas_overflow_is_constant_in_crop_mode_small_rect() {
        // Even with a modest out-of-bounds crop, the return is the same constant.
        let overflow = crop_canvas_overflow(
            Some(Rect {
                x: -20,
                y: -12,
                width: 540,
                height: 524,
            }),
            500.0,
            500.0,
            1.0,
            true,
        );
        assert_eq!(overflow, (180.0, 180.0, 180.0, 180.0));
    }

    #[test]
    fn crop_canvas_overflow_is_constant_in_crop_mode_no_rect() {
        // Even with no crop rect at all, crop mode returns the fixed gutter.
        let overflow = crop_canvas_overflow(None, 500.0, 500.0, 1.0, true);
        assert_eq!(overflow, (180.0, 180.0, 180.0, 180.0));
    }

    #[test]
    fn crop_canvas_overflow_huge_and_small_both_cap_at_reserve() {
        // All crop-mode calls return the same tuple — they are identical.
        let huge = crop_canvas_overflow(
            Some(Rect {
                x: -20_000,
                y: -15_000,
                width: 40_500,
                height: 30_500,
            }),
            500.0,
            500.0,
            1.0,
            true,
        );
        let small = crop_canvas_overflow(
            Some(Rect {
                x: -20,
                y: -12,
                width: 540,
                height: 524,
            }),
            500.0,
            500.0,
            1.0,
            true,
        );
        assert_eq!(huge, small);
    }

    /// The pane the user sees, the toolbar/dock floor and the bottom padding
    /// used by the tests below: a 900px canvas with the 56px chrome strip plus a
    /// 24px canvas padding.
    const PANE: f64 = 900.0;
    const TOP_CLEARANCE: f64 = 24.0 + 56.0;
    const BOTTOM_PAD: f64 = 24.0;

    #[test]
    fn short_preview_centres_in_the_pane_with_equal_gaps() {
        // Plenty of room: the image floats to the middle of the pane, splitting
        // the slack evenly above and below rather than sinking under the tools.
        let top = centred_canvas_top(PANE, 400.0, TOP_CLEARANCE, BOTTOM_PAD);
        assert_eq!(top, (PANE - 400.0) / 2.0);
        assert_eq!(top, PANE - top - 400.0, "gaps above and below match");
    }

    #[test]
    fn preview_only_pushed_down_when_the_floor_requires_it() {
        // Not enough slack to centre: the preview sits on the toolbar floor
        // instead of drifting under it, but no lower than it has to. 780px
        // leaves only 60px above it, less than the 80px floor.
        let top = centred_canvas_top(PANE, 780.0, TOP_CLEARANCE, BOTTOM_PAD);
        assert_eq!(top, TOP_CLEARANCE);
    }

    #[test]
    fn docked_bar_lifts_the_floor_only_when_centring_would_breach_it() {
        // Room to spare: a docked bar raises the floor, but the centred preview
        // already clears it, so it does not move.
        let centred = centred_canvas_top(PANE, 400.0, TOP_CLEARANCE, BOTTOM_PAD);
        let with_bar = centred_canvas_top(PANE, 400.0, TOP_CLEARANCE + 42.0, BOTTOM_PAD);
        assert_eq!(with_bar, centred, "spare space absorbs the docked bar");

        // Pressed for room: the same bar pushes the preview down to stay clear.
        let tight = centred_canvas_top(PANE, 780.0, TOP_CLEARANCE, BOTTOM_PAD);
        let tight_with_bar = centred_canvas_top(PANE, 780.0, TOP_CLEARANCE + 42.0, BOTTOM_PAD);
        assert_eq!(tight_with_bar, TOP_CLEARANCE + 42.0);
        assert_eq!(tight, TOP_CLEARANCE);
    }

    #[test]
    fn preview_taller_than_the_pane_keeps_its_top_aligned_start() {
        // Zoomed past the pane: there is no slack to centre, so the preview
        // starts just below the chrome and the scroller covers inspection.
        let top = centred_canvas_top(PANE, 1400.0, TOP_CLEARANCE + 42.0, BOTTOM_PAD);
        assert_eq!(top, TOP_CLEARANCE + 42.0);
        assert!(
            top >= TOP_CLEARANCE && (PANE - 1400.0 - BOTTOM_PAD) < TOP_CLEARANCE,
            "clamped to the floor when the content overflows"
        );
    }

    #[test]
    fn zoom_uses_the_fitted_frame_and_pan_reaches_all_four_corners() {
        let pan = super::PreviewPan::default();
        let frame = (80.0, 120.0, 800.0, 600.0);
        assert_eq!(pan.place(frame, 2.0), (-320.0, -180.0));
        for x in [-1.0, 1.0] {
            for y in [-1.0, 1.0] {
                pan.set((x * 5000.0, y * 5000.0));
                let (left, top) = pan.place(frame, 2.0);
                assert_eq!(left, if x > 0.0 { 80.0 } else { -720.0 });
                assert_eq!(top, if y > 0.0 { 120.0 } else { -480.0 });
                assert!(!pan.contains(super::Point { x: 79.0, y: 200.0 }));
            }
        }
        assert_eq!(pan.place(frame, 1.0), (80.0, 120.0));
        assert_eq!(pan.origin(), (0.0, 0.0));
    }

    #[test]
    fn centred_viewport_x_keeps_the_left_padding_when_content_overflows() {
        assert_eq!(centred_viewport_x(600.0, 1000.0, 24.0), 200.0);
        assert_eq!(centred_viewport_x(1400.0, 1000.0, 24.0), 24.0);
    }
}
