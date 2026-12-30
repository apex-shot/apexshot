//! A pending source-pixel selection. Neither the project nor the export
//! snapshot sees a crop until the user applies it.
use super::{
    image_editor::{options, CropDrag},
    raster,
    theme::Theme,
    widgets as w, Clip, Editor, VideoEditState,
};
use crate::capture::editor::{
    render::draw_crop_overlay,
    types::{CropAspectRatio as Ratio, Point, Rect, ViewTransform},
};
use crate::recording::editor::model::even_dimension;
use rune::{el, Color, Cursor, El, Phase, SurfaceFit, Tx};

pub(super) struct Crop {
    full: Rect,
    rect: Rect,
    ratio: Ratio,
    drag: Option<CropDrag>,
}

impl Crop {
    pub(super) fn new(m: &VideoEditState) -> Self {
        let full = Rect {
            x: 0,
            y: 0,
            width: m.metadata.width as i32,
            height: m.metadata.height as i32,
        };
        let rect = m.crop.map_or(full, |r| Rect {
            x: r.x as i32,
            y: r.y as i32,
            width: r.width as i32,
            height: r.height as i32,
        });
        Self {
            full,
            rect,
            ratio: Ratio::Freeform,
            drag: None,
        }
    }

    fn fit(&mut self, ratio: Ratio) {
        self.ratio = ratio;
        if let Some(rect) = CropDrag::fit(
            self.rect,
            ratio,
            self.full.width as f64,
            self.full.height as f64,
        ) {
            self.rect = rect;
        }
    }

    pub(super) fn bar(&self, t: &Theme) -> El {
        let size = format!(
            "{} × {}",
            even_dimension(self.rect.width as u32),
            even_dimension(self.rect.height as u32)
        );
        options::pill(t)
            .key("crop-bar")
            .child(w::text_button("crop-reset", "Reset", t, false).on_press(
                |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.crop {
                        c.rect = c.full;
                        c.ratio = Ratio::Freeform;
                    }
                },
            ))
            .child(w::label(&size, 12.0, 500.0, t.text_secondary))
            .child(
                w::text_button("crop-cancel", "Cancel", t, false)
                    .fill(Color::TRANSPARENT)
                    .on_press(|s: &mut Editor, _: &mut Tx| s.crop = None),
            )
            .child(
                w::text_button("crop-apply", "Apply", t, true)
                    .on_press(|s: &mut Editor, _: &mut Tx| s.apply_crop()),
            )
    }

    pub(super) fn ratios(&self, t: &Theme) -> El {
        let mut tray = w::segment_tray("crop-ratios", t).w(394.0);
        for ratio in [
            Ratio::Freeform,
            Ratio::Original,
            Ratio::Square,
            Ratio::FourThree,
            Ratio::SixteenNine,
            Ratio::NineSixteen,
        ] {
            let label = if ratio == Ratio::Square {
                "1:1"
            } else {
                ratio.label()
            };
            tray = tray.child(
                w::segment_button(format!("crop-{label}"), label, ratio == self.ratio, t)
                    .grow(1.0)
                    .on_press(move |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.crop {
                            c.fit(ratio);
                        }
                    }),
            );
        }
        tray
    }

    pub(super) fn preview(&self, clip: &Clip, canvas: [f32; 2]) -> El {
        let (sw, sh) = (self.full.width as f64, self.full.height as f64);
        // Keep room outside the image for the same handles the still canvas paints.
        let pad = 12.0;
        let scale = ((canvas[0] as f64 - 2.0 * pad) / sw).min((canvas[1] as f64 - 2.0 * pad) / sh);
        if scale <= 0.0 {
            return el();
        }
        let mut t = ViewTransform::for_image(sw, sh);
        t.scale = scale;
        t.offset_x = pad;
        t.offset_y = pad;
        let (width, height) = (
            (sw * scale + 2.0 * pad).ceil() as u32,
            (sh * scale + 2.0 * pad).ceil() as u32,
        );
        let mut surface = el()
            .key("crop-surface")
            .size(width as f32, height as f32)
            .child(
                el().absolute(pad as f32, pad as f32)
                    .size((sw * scale) as f32, (sh * scale) as f32)
                    .video(&clip.player, SurfaceFit::Stretch)
                    .inert(),
            );
        if let Some(mask) = raster(width, height, |cr| {
            cr.translate(pad, pad);
            cr.scale(scale, scale);
            draw_crop_overlay(cr, sw, sh, self.rect, true, scale);
        }) {
            surface = surface.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(&mask, SurfaceFit::Stretch)
                    .inert(),
            );
        }
        surface
            .cursor(Cursor::Crosshair)
            .on_drag(move |s: &mut Editor, d, _: &mut Tx| {
                let Some(c) = &mut s.crop else { return };
                let p = Point {
                    x: d.x as f64,
                    y: d.y as f64,
                };
                if d.phase == Phase::Down {
                    c.drag = Some(CropDrag::begin(Some(c.rect), p, t, sw, sh));
                    return;
                }
                if let Some(drag) = c.drag {
                    if let Some(rect) = drag.update(
                        t.view_to_image_clamped(p),
                        c.ratio,
                        d.press_mods.shift,
                        sw,
                        sh,
                    ) {
                        c.rect = rect;
                    }
                }
                if d.phase == Phase::Up {
                    c.drag = None;
                }
            })
    }
}

impl Editor {
    pub(super) fn apply_crop(&mut self) {
        if let (Some(c), Some(draft)) = (&mut self.clip, self.crop.take()) {
            let r = draft.rect;
            c.model
                .set_crop(r.x as f64, r.y as f64, r.width as f64, r.height as f64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_crop_is_centered_and_unlocking_preserves_the_selection() {
        let full = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut crop = Crop {
            full,
            rect: full,
            ratio: Ratio::Freeform,
            drag: None,
        };
        crop.fit(Ratio::Square);
        assert_eq!(
            crop.rect,
            Rect {
                x: 420,
                y: 0,
                width: 1080,
                height: 1080
            }
        );
        crop.fit(Ratio::Freeform);
        assert_eq!(crop.rect.width, 1080);
    }
}
