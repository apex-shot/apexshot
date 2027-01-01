//! The Studio preview mark over the canvas, as the GTK editor paints it: an
//! unlicensed document with a Studio style, and any Motion preview, cannot be
//! captured clean from the screen. Only the screen carries it; exports are
//! stopped by the Studio card before any pixels are written.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use image::RgbaImage;
use rune::Pixels;

use super::RuneImageEditorState;
use crate::capture::editor::render::cairo_argb_to_rgba_image;
use crate::capture::editor::studio_watermark::{self as mark, Ink, MarkRect, ScreenRect, Stage};
use crate::capture::editor::types::Tool;

/// How long a licence read stays good for painting.
const LICENSE_TTL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct PreviewMark {
    unlocked: Cell<Option<(Instant, bool)>>,
    text_ratio: Cell<Option<f64>>,
    drawn: RefCell<Option<Drawn>>,
    /// What the last poll saw, to redraw when a licence is activated.
    pub(super) was_due: bool,
}

struct Drawn {
    rect: MarkRect,
    ink: Ink,
    clip: ScreenRect,
    scale: f32,
    layer: Layer,
}

/// The mark's pixels and where they go on the canvas.
#[derive(Clone)]
pub(super) struct Layer {
    pub(super) pixels: Pixels,
    pub(super) bounds: [f32; 4],
}

impl PreviewMark {
    fn unlocked(&self) -> bool {
        let now = Instant::now();
        if let Some((at, value)) = self.unlocked.get() {
            if now.duration_since(at) < LICENSE_TTL {
                return value;
            }
        }
        let value = crate::studio_entitlement::studio_unlocked();
        self.unlocked.set(Some((now, value)));
        value
    }

    #[cfg(test)]
    pub(super) fn assume_license(&self, unlocked: bool) {
        self.unlocked.set(Some((Instant::now(), unlocked)));
    }

    fn layer(&self, rect: MarkRect, ink: Ink, clip: ScreenRect, scale: f32) -> Option<Layer> {
        if let Some(drawn) = self.drawn.borrow().as_ref() {
            if drawn.rect == rect && drawn.ink == ink && drawn.clip == clip && drawn.scale == scale
            {
                return Some(drawn.layer.clone());
            }
        }
        // The shadow spreads past the mark.
        let pad = (rect.height * 0.7 + 4.0).ceil();
        let (left, top) = ((rect.x - pad).floor(), (rect.y - pad).floor());
        let (width, height) = (
            (rect.width + 2.0 * pad).ceil(),
            (rect.height + 2.0 * pad).ceil(),
        );
        let device = f64::from(scale.max(1.0));
        let mut surface = cairo::ImageSurface::create(
            cairo::Format::ARgb32,
            (width * device).ceil() as i32,
            (height * device).ceil() as i32,
        )
        .ok()?;
        {
            let context = cairo::Context::new(&surface).ok()?;
            context.scale(device, device);
            context.translate(-left, -top);
            context.rectangle(clip.x, clip.y, clip.width, clip.height);
            context.clip();
            mark::paint(&context, rect, ink);
        }
        surface.flush();
        let (w, h, stride) = (
            surface.width() as u32,
            surface.height() as u32,
            surface.stride() as usize,
        );
        let image = cairo_argb_to_rgba_image(w, h, stride, surface.data().ok()?.as_ref());
        let layer = Layer {
            pixels: Pixels::from_rgba(w, h, image.into_raw()),
            bounds: [left as f32, top as f32, width as f32, height as f32],
        };
        *self.drawn.borrow_mut() = Some(Drawn {
            rect,
            ink,
            clip,
            scale,
            layer: layer.clone(),
        });
        Some(layer)
    }
}

/// Ink for a mark over the composed picture on screen, from the few pixels
/// the choice samples.
fn ink_for_picture(pixels: &Pixels, mark: MarkRect, shown: ScreenRect) -> Ink {
    const GRID: u32 = 5;
    let area = ScreenRect {
        x: mark.x,
        y: mark.y,
        width: mark.width,
        height: mark.height,
    };
    let samples = pixels.with_rgba(|width, height, data| {
        RgbaImage::from_fn(GRID, GRID, |column, row| {
            let at = |start: f64, size: f64, step: u32| {
                start + size * (f64::from(step) + 0.5) / f64::from(GRID)
            };
            let x = (at(mark.x, mark.width, column) - shown.x) / shown.width * f64::from(width);
            let y = (at(mark.y, mark.height, row) - shown.y) / shown.height * f64::from(height);
            if x < 0.0 || y < 0.0 || x >= f64::from(width) || y >= f64::from(height) {
                return image::Rgba([0; 4]);
            }
            let offset = (y as usize * width as usize + x as usize) * 4;
            let mut pixel = [0; 4];
            if let Some(found) = data.get(offset..offset + 4) {
                pixel.copy_from_slice(found);
            }
            image::Rgba(pixel)
        })
    });
    samples.map_or_else(Ink::light, |samples| {
        mark::ink_for_image(&samples, mark, area)
    })
}

impl RuneImageEditorState {
    pub(super) fn studio_mark_due(&self) -> bool {
        let Some(editor) = &self.editor else {
            return false;
        };
        let styled = self.motion.active()
            || (editor.selected_tool != Tool::Crop && editor.needs_studio_preview_mark());
        styled && !self.preview_mark.unlocked()
    }

    pub(super) fn studio_mark(&self) -> Option<Layer> {
        if !self.studio_mark_due() {
            return None;
        }
        let editor = self.editor.as_ref()?;
        let (x, y, width, height) = self.image_rect()?;
        let canvas = ScreenRect {
            x: x.into(),
            y: y.into(),
            width: width.into(),
            height: height.into(),
        };
        let visible = ScreenRect {
            x: 0.0,
            y: 0.0,
            width: self.canvas_size[0].into(),
            height: self.canvas_size[1].into(),
        };
        // Motion's card moves, so its mark sits in the middle of the frame.
        let card = if self.motion.active() {
            canvas
        } else {
            let layout = editor.background_layout_for(&editor.working_image);
            let scale = canvas.width / layout.canvas_width.max(1.0);
            ScreenRect {
                x: canvas.x + layout.image_rect.x * scale,
                y: canvas.y + layout.image_rect.y * scale,
                width: layout.image_rect.width * scale,
                height: layout.image_rect.height * scale,
            }
        };
        let ratio = match self.preview_mark.text_ratio.get() {
            Some(ratio) => ratio,
            None => {
                let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok()?;
                let ratio = mark::text_ratio(&cairo::Context::new(&surface).ok()?);
                self.preview_mark.text_ratio.set(Some(ratio));
                ratio
            }
        };
        let rect = mark::place(
            Stage {
                canvas,
                image: card,
                visible,
            },
            ratio,
        )?;
        let ink = if self.motion.active() {
            ink_for_picture(&self.pixels, rect, canvas)
        } else {
            mark::ink_for_image(&editor.working_image, rect, card)
        };
        self.preview_mark
            .layer(rect, ink, canvas.intersect(visible)?, self.display_scale)
    }
}
