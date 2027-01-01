//! Insets painted into the card's own edge in a shade of what is beside them. They are
//! part of the card's pixels, so the preview, the export and a tilted pose all
//! match.

use image::RgbaImage;

use super::super::types::FrameStyle;

type Rgb = [f32; 3];

fn add(a: Rgb, b: Rgb) -> Rgb {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: Rgb, k: f32) -> Rgb {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    add(scale(a, 1.0 - t), scale(b, t))
}

fn saturate(c: Rgb, k: f32) -> Rgb {
    let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    c.map(|v| (l + (v - l) * k).clamp(0.0, 1.0))
}

fn gauss(x: f32, width: f32) -> f32 {
    (-(x / width) * (x / width)).exp()
}

/// The picture at a fractional pixel, blended from its four neighbours.
fn sample(image: &RgbaImage, x: f32, y: f32) -> Rgb {
    let (w, h) = image.dimensions();
    let x = (x - 0.5).clamp(0.0, (w - 1) as f32);
    let y = (y - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: u32, y: u32| {
        let p = image.get_pixel(x, y).0;
        [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0)
    };
    mix(
        mix(at(x0, y0), at(x1, y0), fx),
        mix(at(x0, y1), at(x1, y1), fx),
        fy,
    )
}

/// A copy of the picture with detail smaller than `cell` smoothed away.
struct Soft {
    image: RgbaImage,
    sx: f32,
    sy: f32,
}

impl Soft {
    fn new(source: &RgbaImage, cell: f32) -> Self {
        let (w, h) = source.dimensions();
        let small = |v: u32| ((v as f32 / cell).round() as u32).clamp(1, v);
        let image = image::imageops::thumbnail(source, small(w), small(h));
        Self {
            sx: image.width() as f32 / w as f32,
            sy: image.height() as f32 / h as f32,
            image,
        }
    }

    fn at(&self, x: f32, y: f32) -> Rgb {
        sample(&self.image, x * self.sx, y * self.sy)
    }
}

/// Paints `style`'s band into the edge of `card`, which has corners of
/// `radius`. Does nothing for any other style.
pub fn bake_frame_band(card: &mut RgbaImage, style: FrameStyle, radius: f64, thickness: f64) {
    let (width, height) = card.dimensions();
    if !style.is_band() || thickness <= 0.01 || width < 4 || height < 4 {
        return;
    }
    let (w, h) = (width as f32, height as f32);
    let (half_w, half_h) = (w / 2.0, h / 2.0);
    let band = (thickness as f32).clamp(1.0, half_w.min(half_h));
    let radius = (radius as f32).clamp(0.0, half_w.min(half_h));
    // The band keeps the picture's colour and none of its detail.
    let soft = Soft::new(card, band * 2.5);

    let reach = (band + 1.0).ceil() as u32;
    let corner = (radius.max(band) + 1.0).ceil() as u32;
    for y in 0..height {
        let full = y < corner || y + corner >= height;
        let mut x = 0;
        while x < width {
            if !full && x == reach && width > reach * 2 {
                x = width - reach;
            }
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (px - half_w, py - half_h);
            let (ex, ey) = (dx.abs() - (half_w - radius), dy.abs() - (half_h - radius));
            let (depth, nx, ny) = if ex > 0.0 && ey > 0.0 {
                // The card's corners are superellipses, not circles.
                let length = (ex.powi(4) + ey.powi(4)).sqrt().sqrt();
                let (gx, gy) = (ex.powi(3) * dx.signum(), ey.powi(3) * dy.signum());
                let g = (gx * gx + gy * gy).sqrt().max(1e-6);
                // Levels of the superellipse bunch up at the corner; dividing
                // by how fast they change gives a true distance.
                let depth = (radius - length) * length.powi(3) / g;
                (depth, gx / g, gy / g)
            } else if half_w - dx.abs() < half_h - dy.abs() {
                (half_w - dx.abs(), dx.signum(), 0.0)
            } else {
                (half_h - dy.abs(), 0.0, dy.signum())
            };
            let coverage = (band - depth + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let picture = soft.at(px - nx * band * 2.0, py - ny * band * 2.0);
                // A fine line along the outer edge, and the light caught at
                // the bottom right corner.
                let rim = gauss(depth - 0.7, 0.9);
                let catch = (nx * 0.66 + ny * 0.75).max(0.0).powi(6) * gauss(depth, band * 0.6);
                let color = if style == FrameStyle::LightInset {
                    let lifted = saturate(picture, 1.5).map(|v| (v * 1.35 + 0.11).min(1.0));
                    let c = mix(lifted, [1.0; 3], (rim * 0.34 + catch * 1.1).min(1.0));
                    // A hairline keeps a pale band apart from a pale page.
                    scale(c, 1.0 - 0.10 * gauss(depth - band + 0.8, 0.8))
                } else {
                    let deep = scale(saturate(picture, 1.4), 0.52);
                    mix(deep, [1.0; 3], (rim * 0.09 + catch * 0.45).min(1.0))
                };
                let pixel = card.get_pixel_mut(x, y);
                for i in 0..3 {
                    let old = f32::from(pixel.0[i]) / 255.0;
                    let new = old + (color[i].clamp(0.0, 1.0) - old) * coverage;
                    pixel.0[i] = (new * 255.0).round() as u8;
                }
            }
            x += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BANDS: [FrameStyle; 2] = [FrameStyle::LightInset, FrameStyle::DarkInset];

    fn card(color: [u8; 3]) -> RgbaImage {
        RgbaImage::from_pixel(400, 300, image::Rgba([color[0], color[1], color[2], 255]))
    }

    fn baked(style: FrameStyle, color: [u8; 3]) -> RgbaImage {
        let mut image = card(color);
        bake_frame_band(&mut image, style, 20.0, 8.0);
        image
    }

    #[test]
    fn a_band_stays_in_the_edge_and_leaves_the_picture_alone() {
        for style in BANDS {
            let image = baked(style, [90, 140, 220]);
            assert_eq!(image.get_pixel(200, 150).0, [90, 140, 220, 255]);
            assert_eq!(image.get_pixel(200, 12).0, [90, 140, 220, 255], "{style:?}");
            let changed = image
                .enumerate_pixels()
                .filter(|(_, _, p)| p.0 != [90, 140, 220, 255])
                .count();
            assert!(changed > 3000, "{style:?} painted only {changed}");
        }
    }

    #[test]
    fn insets_take_their_colour_from_the_picture() {
        for (color, channel) in [([220, 90, 80], 0), ([80, 100, 220], 2)] {
            let light = baked(FrameStyle::LightInset, color).get_pixel(200, 3).0;
            let dark = baked(FrameStyle::DarkInset, color).get_pixel(200, 3).0;
            for p in [light, dark] {
                assert!((0..3).all(|i| i == channel || p[channel] > p[i]), "{p:?}");
            }
            assert!(light[1] > color[1] && dark[channel] < color[channel]);
        }
    }
}
