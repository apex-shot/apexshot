//! The fill card's in-preview eyedropper.
//!
//! Sampling happens on the image editor's own preview instead of handing the
//! click to a desktop portal: the card stays open, the preview is frozen once
//! so the overlay cannot sample the pill it draws, and a click applies the
//! colour to the sink that armed the picker.

use crate::capture::editor::ui_support::ui_px_f;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    gdk, glib, Align, DrawingArea, EventControllerKey, EventControllerMotion, GestureClick, Widget,
};

use super::{hex_string, rounded_rect};

/// The hint pill that follows the pointer: its box, the chip inside it, and
/// how far it sits from the pointer so the target pixel stays visible.
const PILL_WIDTH: f64 = 100.0;
const PILL_HEIGHT: f64 = 30.0;
const PILL_RADIUS: f64 = 8.0;
const PILL_OFFSET: f64 = 16.0;
const CHIP_SIZE: f64 = 14.0;
const CHIP_INSET: f64 = 8.0;

/// Which eyedropper button armed the picker, so pressing the same one again
/// cancels instead of restarting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PickerSlot {
    Color,
    Gradient,
}

pub(crate) struct PreviewSampler {
    preview: glib::WeakRef<DrawingArea>,
    active: RefCell<Option<ActivePick>>,
}

struct ActivePick {
    slot: PickerSlot,
    overlay: DrawingArea,
    /// The frozen frame's native ARGB bytes, sampled without touching
    /// the surface again.
    pixels: Rc<Vec<u8>>,
    stride: usize,
    width: i32,
    height: i32,
    sink: RefCell<Option<Rc<dyn Fn((u8, u8, u8))>>>,
}

impl PreviewSampler {
    pub(crate) fn new(preview: &DrawingArea) -> Self {
        Self {
            preview: preview.downgrade(),
            active: RefCell::new(None),
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.active.borrow().is_some()
    }

    /// Stop sampling, dropping the frozen overlay and its controllers. Safe to
    /// call when nothing is armed, so every teardown path can just call it.
    pub(super) fn cancel(&self) {
        let Some(pick) = self.active.borrow_mut().take() else {
            return;
        };
        if let Some(shell) = pick.overlay.parent().and_downcast::<gtk4::Overlay>() {
            shell.remove_overlay(&pick.overlay);
        }
    }

    /// Arm the picker for `slot`, or cancel if that same button is already
    /// armed. A different slot restarts from a fresh frozen frame.
    pub(crate) fn arm(self: &Rc<Self>, slot: PickerSlot, sink: Rc<dyn Fn((u8, u8, u8))>) {
        let same_slot = self
            .active
            .borrow()
            .as_ref()
            .map(|pick| pick.slot == slot)
            .unwrap_or(false);
        self.cancel();
        if same_slot {
            return;
        }

        let Some(preview) = self.preview.upgrade() else {
            return;
        };
        let Some(shell) = preview.parent().and_downcast::<gtk4::Overlay>() else {
            return;
        };
        if !preview.is_mapped() || !shell.is_mapped() {
            return;
        }
        let Some(window) = shell.root().and_downcast::<gtk4::Window>() else {
            return;
        };
        let Some(shell_bounds) = shell.compute_bounds(&window) else {
            return;
        };
        // A zoomed still can ask for a preview far larger than the window, so
        // only the visible part is frozen and allocated.
        let window_bounds =
            gtk4::graphene::Rect::new(0.0, 0.0, window.width() as f32, window.height() as f32);
        let Some(visible) = shell_bounds.intersection(&window_bounds) else {
            return;
        };
        if visible.width() < 1.0 || visible.height() < 1.0 {
            return;
        }
        let crop = (
            f64::from(visible.x() - shell_bounds.x()),
            f64::from(visible.y() - shell_bounds.y()),
        );
        let size = (
            (visible.width().ceil() as i32).max(1),
            (visible.height().ceil() as i32).max(1),
        );
        let shell_size = (
            f64::from(shell_bounds.width()),
            f64::from(shell_bounds.height()),
        );
        // Rearming on the same frame can catch the overlay between commits,
        // when it no longer snapshots; the preview still does, and its own
        // bounds place it inside the shell's coordinates.
        let frozen = freeze(&shell, shell_size, crop, size).or_else(|| {
            let preview_bounds = preview.compute_bounds(&shell)?;
            freeze(
                &preview,
                (
                    f64::from(preview_bounds.width()),
                    f64::from(preview_bounds.height()),
                ),
                (
                    crop.0 - f64::from(preview_bounds.x()),
                    crop.1 - f64::from(preview_bounds.y()),
                ),
                size,
            )
        });
        let Some((surface, pixels, stride)) = frozen else {
            return;
        };

        let pointer = Rc::new(Cell::new(None::<(f64, f64)>));
        let area = DrawingArea::new();
        area.set_can_focus(false);
        area.set_size_request(size.0, size.1);
        area.set_halign(Align::Start);
        area.set_valign(Align::Start);
        area.set_margin_start(crop.0.round() as i32);
        area.set_margin_top(crop.1.round() as i32);
        area.set_cursor_from_name(Some("crosshair"));
        let overlay_pixels = Rc::new(pixels);
        area.set_draw_func({
            let surface = surface.clone();
            let pixels = overlay_pixels.clone();
            let pointer = pointer.clone();
            move |_, cr, width, height| {
                let _ = cr.set_source_surface(&surface, 0.0, 0.0);
                let _ = cr.paint();
                let Some(at) = pointer.get() else {
                    return;
                };
                let Some(color) = sample_pixel(&pixels, stride, size, at) else {
                    return;
                };
                draw_pill(cr, at, (f64::from(width), f64::from(height)), color);
            }
        });

        let motion = EventControllerMotion::new();
        motion.connect_motion({
            let pointer = pointer.clone();
            let area = area.downgrade();
            move |_, x, y| {
                pointer.set(Some((x, y)));
                if let Some(area) = area.upgrade() {
                    area.queue_draw();
                }
            }
        });
        motion.connect_leave({
            let pointer = pointer.clone();
            let area = area.downgrade();
            move |_| {
                pointer.set(None);
                if let Some(area) = area.upgrade() {
                    area.queue_draw();
                }
            }
        });
        area.add_controller(motion);

        let click = GestureClick::new();
        click.set_button(0);
        click.connect_pressed({
            let sampler = Rc::downgrade(self);
            move |gesture, _, x, y| {
                // Claim every button so the preview under the overlay is never
                // edited by the click that samples or cancels it.
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                let button = gesture.current_button();
                let Some(sampler) = sampler.upgrade() else {
                    return;
                };
                if button == gdk::BUTTON_SECONDARY {
                    sampler.cancel();
                    return;
                }
                if button != gdk::BUTTON_PRIMARY {
                    return;
                }
                let Some(color) = sampler.color_at((x, y)) else {
                    return;
                };
                sampler.commit(color);
            }
        });
        area.add_controller(click);

        shell.add_overlay(&area);
        *self.active.borrow_mut() = Some(ActivePick {
            slot,
            overlay: area,
            pixels: overlay_pixels,
            stride,
            width: size.0,
            height: size.1,
            sink: RefCell::new(Some(sink)),
        });
    }

    /// Whether a press at `(x, y)` in `window` coordinates landed on the
    /// frozen overlay. The card's dismissal controller asks this so a click
    /// meant for sampling is not claimed and does not close the card.
    fn covers(&self, window: &gtk4::Window, x: f64, y: f64) -> bool {
        let active = self.active.borrow();
        let Some(pick) = active.as_ref() else {
            return false;
        };
        let Some(bounds) = pick.overlay.compute_bounds(window) else {
            return false;
        };
        bounds.contains_point(&gtk4::graphene::Point::new(x as f32, y as f32))
    }

    fn color_at(&self, point: (f64, f64)) -> Option<(u8, u8, u8)> {
        let active = self.active.borrow();
        let pick = active.as_ref()?;
        sample_pixel(&pick.pixels, pick.stride, (pick.width, pick.height), point)
    }

    /// Apply the sampled colour once and put the picker away. The sink runs
    /// after teardown so a sink that repaints the card cannot re-enter a
    /// borrow of the active pick.
    fn commit(&self, color: (u8, u8, u8)) {
        let sink = self
            .active
            .borrow()
            .as_ref()
            .and_then(|pick| pick.sink.borrow_mut().take());
        self.cancel();
        if let Some(sink) = sink {
            sink(color);
        }
    }
}

/// Escape cancels sampling without closing the card. The controller is
/// expected to be seated on the toplevel in the capture phase, so it answers
/// whether keyboard focus sits in the card or on the window the preview lives
/// in, and only while a pick is armed.
pub(crate) fn escape_controller(sampler: &Rc<PreviewSampler>) -> EventControllerKey {
    let keys = EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let sampler = Rc::downgrade(sampler);
        move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            let Some(sampler) = sampler.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !sampler.is_active() {
                return glib::Propagation::Proceed;
            }
            sampler.cancel();
            glib::Propagation::Stop
        }
    });
    keys
}

pub(crate) fn dismissal_controller(
    popover: &gtk4::Popover,
    sampler: Option<&Rc<PreviewSampler>>,
) -> GestureClick {
    let dismissal = GestureClick::new();
    dismissal.set_propagation_phase(gtk4::PropagationPhase::Capture);
    dismissal.set_button(0);
    let popover = popover.downgrade();
    let sampler = sampler.map(Rc::downgrade);
    dismissal.connect_pressed(move |gesture, _, x, y| {
        let Some(popover) = popover.upgrade().filter(WidgetExt::is_visible) else {
            return;
        };
        if let Some(sampler) = sampler.as_ref().and_then(std::rc::Weak::upgrade) {
            if let Some(window) = popover.root().and_downcast::<gtk4::Window>() {
                if sampler.covers(&window, x, y) {
                    return;
                }
            }
        }
        gesture.set_state(gtk4::EventSequenceState::Claimed);
        popover.popdown();
    });
    dismissal
}

/// Tear the picker down whenever `widget` leaves the screen: the preview's own
/// unmapping (a mode switch) and the card closing both have to leave no
/// overlay, cursor, or callback behind.
pub(crate) fn cancel_on_unmap(widget: &impl IsA<Widget>, sampler: &Rc<PreviewSampler>) {
    let sampler = Rc::downgrade(sampler);
    widget.connect_unmap(move |_| {
        if let Some(sampler) = sampler.upgrade() {
            sampler.cancel();
        }
    });
}

/// Freeze `widget` once into a Cairo surface and a native ARGB byte copy.
///
/// The surface holds only the part of the widget that is inside `crop` (the
/// widget's local coordinates) and is `size` logical pixels large; the node is
/// offset by `crop` so the surface's origin is the crop's origin.
fn freeze(
    widget: &impl IsA<Widget>,
    widget_size: (f64, f64),
    crop: (f64, f64),
    size: (i32, i32),
) -> Option<(gtk4::cairo::ImageSurface, Vec<u8>, usize)> {
    if widget_size.0 < 1.0 || widget_size.1 < 1.0 {
        return None;
    }
    let paintable = gtk4::WidgetPaintable::new(Some(widget));
    let snapshot = gtk4::Snapshot::new();
    paintable.snapshot(&snapshot, widget_size.0, widget_size.1);
    let node = snapshot.to_node()?;

    let mut surface =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, size.0, size.1).ok()?;
    let stride = surface.stride() as usize;
    {
        let cr = gtk4::cairo::Context::new(&surface).ok()?;
        cr.translate(-crop.0, -crop.1);
        node.draw(&cr);
    }
    surface.flush();
    // `data()` needs a mutable surface, and sampling must not borrow it again
    // per motion event, so the bytes are copied out once here.
    let pixels = surface.data().ok()?.to_vec();
    Some((surface, pixels, stride))
}

/// The frozen pixel under `point`, flooring and clamping to the surface. The
/// point is already in overlay coordinates, which are the surface's own,
/// because the overlay is seated at the crop origin.
fn sample_pixel(
    pixels: &[u8],
    stride: usize,
    size: (i32, i32),
    point: (f64, f64),
) -> Option<(u8, u8, u8)> {
    let (width, height) = size;
    if width <= 0 || height <= 0 {
        return None;
    }
    let x = (point.0.floor() as i64).clamp(0, i64::from(width) - 1) as usize;
    let y = (point.1.floor() as i64).clamp(0, i64::from(height) - 1) as usize;
    let offset = y * stride + x * 4;
    let pixel = pixels.get(offset..offset + 4)?;
    Some(straighten([pixel[0], pixel[1], pixel[2], pixel[3]]))
}

/// Cairo's ARgb32 is premultiplied and native-endian: little-endian hosts lay
/// the bytes out B, G, R, A. The pill and the fill want straight RGB.
fn straighten(bytes: [u8; 4]) -> (u8, u8, u8) {
    let (b, g, r, a) = if cfg!(target_endian = "little") {
        (bytes[0], bytes[1], bytes[2], bytes[3])
    } else {
        (bytes[3], bytes[2], bytes[1], bytes[0])
    };
    let unhide = |channel: u8| {
        if a == 0 {
            return 0;
        }
        let straight = (u32::from(channel) * 255 + u32::from(a) / 2) / u32::from(a);
        straight.min(255) as u8
    };
    (unhide(r), unhide(g), unhide(b))
}

/// Where the pill sits for a pointer position: to its bottom right, flipped
/// left or up near an edge, and clamped so it never leaves the overlay. The
/// 16px gap is what keeps the sampled pixel visible under the pill.
fn pill_origin(pointer: (f64, f64), area: (f64, f64), pill: (f64, f64)) -> (f64, f64) {
    let mut x = pointer.0 + PILL_OFFSET;
    let mut y = pointer.1 + PILL_OFFSET;
    if x + pill.0 > area.0 {
        x = pointer.0 - PILL_OFFSET - pill.0;
    }
    if y + pill.1 > area.1 {
        y = pointer.1 - PILL_OFFSET - pill.1;
    }
    (
        x.clamp(0.0, (area.0 - pill.0).max(0.0)),
        y.clamp(0.0, (area.1 - pill.1).max(0.0)),
    )
}

fn draw_pill(
    cr: &gtk4::cairo::Context,
    pointer: (f64, f64),
    area: (f64, f64),
    color: (u8, u8, u8),
) {
    let (x, y) = pill_origin(pointer, area, (PILL_WIDTH, PILL_HEIGHT));
    cr.set_source_rgb(
        0x1b as f64 / 255.0,
        0x1b as f64 / 255.0,
        0x1b as f64 / 255.0,
    );
    rounded_rect(cr, x, y, PILL_WIDTH, PILL_HEIGHT, PILL_RADIUS);
    let _ = cr.fill();

    let chip_x = x + CHIP_INSET;
    let chip_y = y + (PILL_HEIGHT - CHIP_SIZE) / 2.0;
    cr.set_source_rgb(
        f64::from(color.0) / 255.0,
        f64::from(color.1) / 255.0,
        f64::from(color.2) / 255.0,
    );
    rounded_rect(cr, chip_x, chip_y, CHIP_SIZE, CHIP_SIZE, 3.0);
    let _ = cr.fill();

    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.select_font_face(
        "monospace",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(ui_px_f(11.0));
    cr.move_to(chip_x + CHIP_SIZE + 6.0, y + PILL_HEIGHT / 2.0 + 4.0);
    let _ = cr.show_text(&hex_string(color));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One ARgb32 pixel's bytes as cairo stores them on this host.
    fn argb_bytes(color: (u8, u8, u8), alpha: u8) -> [u8; 4] {
        let premultiplied = |channel: u8| (u32::from(channel) * u32::from(alpha) / 255) as u8;
        let (r, g, b) = (
            premultiplied(color.0),
            premultiplied(color.1),
            premultiplied(color.2),
        );
        if cfg!(target_endian = "little") {
            [b, g, r, alpha]
        } else {
            [alpha, r, g, b]
        }
    }

    #[test]
    fn a_sample_floors_and_clamps_to_the_frozen_image() {
        let stride = 8;
        let mut pixels = vec![0u8; stride * 2];
        pixels[0..4].copy_from_slice(&argb_bytes((255, 0, 0), 255));
        pixels[4..8].copy_from_slice(&argb_bytes((0, 255, 0), 255));
        pixels[stride..stride + 4].copy_from_slice(&argb_bytes((0, 0, 255), 255));
        pixels[stride + 4..stride + 8].copy_from_slice(&argb_bytes((9, 8, 7), 255));
        let size = (2, 2);

        assert_eq!(
            sample_pixel(&pixels, stride, size, (0.9, 0.9)),
            Some((255, 0, 0))
        );
        assert_eq!(
            sample_pixel(&pixels, stride, size, (1.0, 0.0)),
            Some((0, 255, 0))
        );
        assert_eq!(
            sample_pixel(&pixels, stride, size, (0.0, 1.0)),
            Some((0, 0, 255))
        );
        assert_eq!(
            sample_pixel(&pixels, stride, size, (-40.0, -40.0)),
            Some((255, 0, 0))
        );
        assert_eq!(
            sample_pixel(&pixels, stride, size, (99.0, 99.0)),
            Some((9, 8, 7))
        );
        assert_eq!(sample_pixel(&pixels, stride, (0, 0), (0.0, 0.0)), None);
    }

    #[test]
    fn premultiplied_pixels_come_back_straight() {
        // Blue 128 and red 64 over alpha 128 are 255 and 128 once straight.
        let half_transparent = if cfg!(target_endian = "little") {
            [128, 0, 64, 128]
        } else {
            [128, 64, 0, 128]
        };
        assert_eq!(straighten(half_transparent), (128, 0, 255));
        assert_eq!(straighten(argb_bytes((255, 128, 0), 255)), (255, 128, 0));
        assert_eq!(straighten(argb_bytes((0, 0, 0), 0)), (0, 0, 0));
    }

    #[test]
    fn the_pill_follows_and_flips_inside_the_edges() {
        let area = (260.0, 200.0);
        let pill = (PILL_WIDTH, PILL_HEIGHT);
        assert_eq!(pill_origin((10.0, 10.0), area, pill), (26.0, 26.0));
        // Near the right and bottom edges it flips so the pointer stays clear.
        assert_eq!(pill_origin((250.0, 190.0), area, pill), (134.0, 144.0));
        // An overlay smaller than the pill clamps to its own corner.
        assert_eq!(pill_origin((40.0, 10.0), (80.0, 20.0), pill), (0.0, 0.0));
    }

    #[test]
    fn the_pill_reads_the_hex_at_the_colour_edges() {
        assert_eq!(super::super::hex_string((0, 0, 0)), "#000000");
        assert_eq!(super::super::hex_string((255, 255, 255)), "#FFFFFF");
        assert_eq!(super::super::hex_string((1, 2, 3)), "#010203");
    }
}
