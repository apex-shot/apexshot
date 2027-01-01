//! Frame bands painted into the card's own edge: refracting glass, polished
//! metal, and insets that take their colour from the picture. They are part of
//! the card's pixels, so the preview, the export and a tilted pose all match.
//!
//! The metal's studio reflection follows Rune's `liquid_metal` fill (MIT).

use image::RgbaImage;

use super::super::types::{DrawColor, FrameStyle};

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

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn gauss(x: f32, width: f32) -> f32 {
    (-(x / width) * (x / width)).exp()
}

/// Smooth value in -1..1 that drifts over `x`, `y`.
fn noise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let corner = |dx: f32, dy: f32| {
        let (px, py) = (ix + dx, iy + dy);
        let angle = (px * 127.1 + py * 311.7).sin() * 43758.547;
        let (sin, cos) = (angle.fract() * std::f32::consts::TAU).sin_cos();
        cos * (fx - dx) + sin * (fy - dy)
    };
    let (ux, uy) = (smoothstep(0.0, 1.0, fx), smoothstep(0.0, 1.0, fy));
    let top = corner(0.0, 0.0) + (corner(1.0, 0.0) - corner(0.0, 0.0)) * ux;
    let bottom = corner(0.0, 1.0) + (corner(1.0, 1.0) - corner(0.0, 1.0)) * ux;
    (top + (bottom - top) * uy) * 1.4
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

/// One pixel of the band.
struct Point {
    x: f32,
    y: f32,
    /// Distance inward from the card's outline.
    depth: f32,
    /// Outward normal of the outline.
    nx: f32,
    ny: f32,
    /// Position across the card, -1..1.
    qx: f32,
    qy: f32,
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

/// The picture bent into a thick glass rim, each colour by its own amount,
/// with light catching the edge.
fn glass(image: &Soft, p: &Point, band: f32) -> Rgb {
    let across = (p.depth / band).clamp(0.0, 1.0);
    let bend = band * 2.8 * (1.0 - across) * (1.0 - across);
    let at = |k: f32| image.at(p.x - p.nx * bend * k, p.y - p.ny * bend * k);
    let mut color = saturate([at(0.6)[0], at(1.0)[1], at(1.5)[2]], 1.9);
    // Silvered, so the rim reads even over a white page.
    color = mix(color, [0.86, 0.87, 0.90], 0.28);

    // Streaks of dispersed light that wander round the rim.
    let around = p.qy.atan2(p.qx) * 2.4;
    let streak =
        smoothstep(-0.05, 0.45, noise(around, 0.4)) * (1.0 - smoothstep(0.45, 0.85, across));
    let warm = mix(
        [0.98, 0.82, 0.10],
        [0.38, 0.07, 0.05],
        smoothstep(-0.2, 0.2, noise(around * 2.3, 7.1)),
    );
    color = mix(color, warm, streak * 0.9);

    // Light from above and left, answering faintly from the far side.
    let facing = -0.5 * p.nx - 0.866 * p.ny;
    let lit = facing.max(0.0).powi(3) + 0.6 * (-facing).max(0.0).powi(3);
    let outer = gauss(across - 0.22, 0.10) * (0.40 + 0.60 * lit);
    let inner = gauss(across - 0.86, 0.08) * (0.35 + 0.45 * (1.0 - lit));
    color = mix(color, [1.0; 3], (outer + inner).min(0.95));
    // The edges of the glass itself.
    scale(
        color,
        1.0 - 0.30 * gauss(across, 0.07) - 0.22 * gauss(across - 0.98, 0.07),
    )
}

/// A photo studio seen in a polished tube, by reflected direction.
fn studio(r: [f32; 3], contrast: f32) -> Rgb {
    let up = -r[1];
    let e = up + 0.1;
    let sky = 0.2 + 0.6 * (-e.max(0.0) * 3.2).exp() + 0.45 * (-e.max(0.0) * 24.0).exp();
    let key_light = (r[0] * -0.297 + r[1] * -0.811 + r[2] * 0.494).clamp(-1.0, 1.0);
    let key = smoothstep(0.80, 0.95, key_light) * 2.4;
    let strip = gauss(r[0] - 0.6, 0.075)
        * smoothstep(-0.05, 0.2, e)
        * (1.0 - smoothstep(0.55, 0.9, up))
        * 1.7;
    let fill = gauss(r[0] + 0.72, 0.045)
        * smoothstep(0.0, 0.25, e)
        * (1.0 - smoothstep(0.4, 0.8, up))
        * 0.55;
    let floor = smoothstep(0.05, 1.0, -e);
    let pool = 0.16 * gauss(r[0] + 0.25, 0.35) * smoothstep(0.25, 0.9, -e);
    let ground =
        (0.014 + 0.3 * floor * floor + pool + 0.05 * gauss(e + 0.06, 0.04)) / (contrast * contrast);
    let horizon = smoothstep(-0.014, 0.014, e);
    let lights = (key + strip + fill) * contrast;
    let above = scale(
        [0.97, 0.99, 1.03],
        sky * (1.0 - 0.18 * (contrast - 1.0).clamp(0.0, 1.0)) + lights,
    );
    mix(scale([1.04, 1.0, 0.95], ground), above, horizon)
}

fn to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// A liquid metal tube of `tint`; `long` is the card's long edge.
fn metal(p: &Point, band: f32, long: f32, tint: Rgb) -> Rgb {
    let half = (band * 0.5).max(1e-3);
    let x = ((p.depth - half) / half).clamp(-0.97, 0.97);
    let slope = x / (1.0 - x * x).sqrt();
    // Round tube, a slight dome over the whole card, and slow ripples.
    let mut tilt = [
        -p.nx * slope + p.qx * 0.55 * 0.14,
        -p.ny * slope + p.qy * 0.14,
    ];
    let (u, v) = (p.x / long * 9.0, p.y / long * 9.0);
    let (wu, wv) = (noise(u * 0.6, v * 0.6 + 1.7), noise(u * 0.6 + 4.3, v * 0.6));
    let height = |u: f32, v: f32| noise(u + wu, v + wv) + 0.5 * noise(u * 2.03 - wv, v * 2.03 + wu);
    let h = height(u, v);
    let ripple = 0.3 * (1.0 - 0.6 * x * x);
    tilt[0] -= (height(u + 0.04, v) - h) / 0.04 * ripple;
    tilt[1] -= (height(u, v + 0.04) - h) / 0.04 * ripple;

    let length = (tilt[0] * tilt[0] + tilt[1] * tilt[1] + 1.0).sqrt();
    let n = [tilt[0] / length, tilt[1] / length, 1.0 / length];
    let (sin, cos) = (-0.12f32).sin_cos();
    let (rx, ry) = (2.0 * n[2] * n[0], 2.0 * n[2] * n[1]);
    let r = [
        cos * rx - sin * ry,
        sin * rx + cos * ry,
        2.0 * n[2] * n[2] - 1.0,
    ];
    let f0 = tint.map(to_linear);
    // Dark metals want a deeper floor and sharper lights.
    let contrast = if 0.2126 * f0[0] + 0.7152 * f0[1] + 0.0722 * f0[2] < 0.35 {
        1.35
    } else {
        1.0
    };
    let env = studio(r, contrast);
    let graze = (1.0 - n[2]).clamp(0.0, 1.0).powi(5);
    let mut out = [0.0; 3];
    for i in 0..3 {
        let c = (f0[i] + (1.0 - f0[i]) * graze) * env[i];
        // Lights roll off instead of clipping.
        let knee = 0.78;
        let c = if c > knee {
            knee + (1.0 - knee) * (1.0 - (-(c - knee) / (1.0 - knee)).exp())
        } else {
            c
        };
        out[i] = to_srgb(c);
    }
    out
}

/// Paints `style`'s band into the edge of `card`, which has corners of
/// `radius`. Does nothing for any other style.
pub fn bake_frame_band(
    card: &mut RgbaImage,
    style: FrameStyle,
    radius: f64,
    thickness: f64,
    tint: DrawColor,
) {
    let (width, height) = card.dimensions();
    if !style.is_band() || thickness <= 0.01 || width < 4 || height < 4 {
        return;
    }
    let (w, h) = (width as f32, height as f32);
    let (half_w, half_h) = (w / 2.0, h / 2.0);
    let band = (thickness as f32).clamp(1.0, half_w.min(half_h));
    let radius = (radius as f32).clamp(0.0, half_w.min(half_h));
    let tint = [tint.r as f32, tint.g as f32, tint.b as f32];
    let long = w.max(h);
    // Glass keeps shapes but not letters; an inset keeps only colour.
    let soft = match style {
        FrameStyle::LiquidGlass => Soft::new(card, band / 2.5),
        FrameStyle::LiquidMetal => Soft::new(card, long),
        _ => Soft::new(card, band * 2.5),
    };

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
                (radius - length, gx / g, gy / g)
            } else if half_w - dx.abs() < half_h - dy.abs() {
                (half_w - dx.abs(), dx.signum(), 0.0)
            } else {
                (half_h - dy.abs(), 0.0, dy.signum())
            };
            let coverage = (band - depth + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let point = Point {
                    x: px,
                    y: py,
                    depth: depth.max(0.0),
                    nx,
                    ny,
                    qx: dx / half_w,
                    qy: dy / half_h,
                };
                let color = match style {
                    FrameStyle::LiquidGlass => glass(&soft, &point, band),
                    FrameStyle::LiquidMetal => metal(&point, band, long, tint),
                    FrameStyle::LightInset => {
                        let c = soft.at(px - nx * band * 2.0, py - ny * band * 2.0);
                        let c = mix(saturate(c, 1.9), [1.0; 3], 0.52);
                        // A hairline keeps a pale band apart from a pale page.
                        scale(c, 1.0 - 0.10 * gauss(point.depth - band + 0.8, 0.8))
                    }
                    _ => {
                        let c = soft.at(px - nx * band * 2.0, py - ny * band * 2.0);
                        scale(saturate(c, 2.1), 0.36)
                    }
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

    const BANDS: [FrameStyle; 4] = [
        FrameStyle::LiquidGlass,
        FrameStyle::LiquidMetal,
        FrameStyle::LightInset,
        FrameStyle::DarkInset,
    ];

    fn card(color: [u8; 3]) -> RgbaImage {
        RgbaImage::from_pixel(400, 300, image::Rgba([color[0], color[1], color[2], 255]))
    }

    fn baked(style: FrameStyle, color: [u8; 3]) -> RgbaImage {
        let mut image = card(color);
        bake_frame_band(&mut image, style, 20.0, 8.0, style.spec().border_color);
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

    #[test]
    fn metal_takes_the_chosen_tint() {
        let mut image = card([255, 255, 255]);
        let blue = DrawColor::new(0.2, 0.4, 1.0, 1.0);
        bake_frame_band(&mut image, FrameStyle::LiquidMetal, 20.0, 12.0, blue);
        let (mut r, mut b) = (0u32, 0u32);
        for x in 40..360 {
            for y in 0..12 {
                let p = image.get_pixel(x, y).0;
                r += u32::from(p[0]);
                b += u32::from(p[2]);
            }
        }
        assert!(b > r * 5 / 4, "red {r} blue {b}");
    }
}
