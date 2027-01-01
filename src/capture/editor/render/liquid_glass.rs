//! A thick clear glass rim: what lies under it is bent toward the edge and
//! split into its colours, and the outline catches the light. It works from
//! the outline as drawn, so a level card, a tilted one and the export match.

/// Where the light comes from, on the screen: above and to the left.
const LIGHT: (f32, f32) = (-0.6, -0.8);
/// How far each colour bends, red least.
const BEND: [f32; 3] = [0.76, 1.0, 1.24];
/// Where each colour's glint sits, as a part of the rim's depth.
const GLINT: [f32; 3] = [0.02, 0.055, 0.09];

fn gauss(x: f32, width: f32) -> f32 {
    (-(x / width) * (x / width)).exp()
}

/// The nearest point of the outer edge seen from one pixel of the rim.
#[derive(Clone, Copy)]
struct Near {
    distance: f32,
    /// The direction out of the card there.
    out: (f32, f32),
}

/// A copied piece of the picture under the rim, premultiplied BGRA.
struct Under {
    data: Vec<u8>,
    width: usize,
    height: usize,
    stride: usize,
}

impl Under {
    /// One channel at a fractional pixel, blended from its four neighbours.
    fn sample(&self, x: f32, y: f32, channel: usize) -> f32 {
        let x = (x - 0.5).clamp(0.0, (self.width - 1) as f32);
        let y = (y - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| f32::from(self.data[y * self.stride + x * 4 + channel]);
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
        let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
        (top + (bottom - top) * fy) / 255.0
    }
}

/// The closed outline `path` draws, in the target's pixels.
fn outline(context: &cairo::Context, path: impl Fn(&cairo::Context)) -> Vec<(f32, f32)> {
    context.new_path();
    path(context);
    let Ok(flat) = context.copy_path_flat() else {
        return Vec::new();
    };
    context.new_path();
    let mut points = Vec::new();
    for segment in flat.iter() {
        if let cairo::PathSegment::MoveTo((x, y)) | cairo::PathSegment::LineTo((x, y)) = segment {
            let (x, y) = context.user_to_device(x, y);
            points.push((x as f32, y as f32));
        }
    }
    points
}

/// For each pixel of a `width` x `height` box within `reach` of the outline,
/// how far in it is and which way is out.
fn distances(points: &[(f32, f32)], width: usize, height: usize, reach: f32) -> Vec<Near> {
    let far = Near {
        distance: f32::MAX,
        out: (0.0, -1.0),
    };
    let mut near = vec![far; width * height];
    let turn: f32 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
        .sum::<f32>()
        .signum();
    for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx.hypot(dy);
        if length < 1e-4 {
            continue;
        }
        let normal = (turn * dy / length, -turn * dx / length);
        let span = |low: f32, high: f32, edge: usize| {
            let from = (low - reach).floor().max(0.0) as usize;
            let to = ((high + reach).ceil().max(0.0) as usize).min(edge);
            from..to
        };
        for y in span(a.1.min(b.1), a.1.max(b.1), height) {
            for x in span(a.0.min(b.0), a.0.max(b.0), width) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let along =
                    (((px - a.0) * dx + (py - a.1) * dy) / (length * length)).clamp(0.0, 1.0);
                let (vx, vy) = (a.0 + dx * along - px, a.1 + dy * along - py);
                let distance = vx.hypot(vy);
                let slot = &mut near[y * width + x];
                if distance < slot.distance {
                    // Pointing at the edge from inside is pointing out.
                    let inside = vx * normal.0 + vy * normal.1 > 0.0;
                    let out = if inside && distance > 0.75 {
                        (vx / distance, vy / distance)
                    } else {
                        normal
                    };
                    *slot = Near { distance, out };
                }
            }
        }
    }
    near
}

/// The card's own outline lies this far under the rim.
const TUCK: f64 = 0.9;

/// A smoothed copy of what already lies under and round the rim, for a metal
/// to reflect: the surface, where its corner goes on the target, and how many
/// target pixels one of its pixels covers.
pub(super) fn surroundings<F>(
    context: &cairo::Context,
    gap: f64,
    path: &F,
) -> Option<(cairo::ImageSurface, f64, f64, f64)>
where
    F: Fn(&cairo::Context, f64),
{
    let matrix = context.matrix();
    let band = gap * matrix.xx().hypot(matrix.yx());
    let points = outline(context, |context| path(context, gap * 3.0));
    let (left, top, right, bottom) = points
        .iter()
        .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| {
            (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
        });
    let cell = (band * 2.0).max(2.0);
    let small = |span: f32| (f64::from(span) / cell).ceil() as i32;
    let (width, height) = (small(right - left), small(bottom - top));
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return None;
    }
    let (left, top) = (f64::from(left.floor()), f64::from(top.floor()));
    // Halving in steps averages everything; one large step would skip pixels.
    let steps = cell.log2().floor().max(0.0) as u32;
    let mut scale = f64::from(1u32 << steps);
    let size = |scale: f64| {
        (
            ((f64::from(width) * cell / scale).ceil() as i32).max(1),
            ((f64::from(height) * cell / scale).ceil() as i32).max(1),
        )
    };
    let shrunk = |source: &cairo::Surface, x: f64, y: f64, ratio: f64, size: (i32, i32)| {
        let copy = cairo::ImageSurface::create(cairo::Format::ARgb32, size.0, size.1).ok()?;
        {
            let paint = cairo::Context::new(&copy).ok()?;
            paint.scale(1.0 / ratio, 1.0 / ratio);
            paint.set_source_surface(source, -x, -y).ok()?;
            paint.source().set_extend(cairo::Extend::Pad);
            paint.source().set_filter(cairo::Filter::Bilinear);
            paint.paint().ok()?;
        }
        Some(copy)
    };
    let target = context.group_target();
    target.flush();
    let first = if steps == 0 { 1.0 } else { 2.0 };
    let mut current = first;
    let mut copy = shrunk(&target, left, top, first, size(first))?;
    while current < scale {
        current *= 2.0;
        copy = shrunk(&copy, 0.0, 0.0, 2.0, size(current))?;
    }
    scale = current;
    if cell > scale * 1.01 {
        copy = shrunk(&copy, 0.0, 0.0, cell / scale, (width, height))?;
        scale = cell;
    }
    Some((copy, left, top, scale))
}

/// Paints the rim between the card and `gap` outside it. `path` adds the card's
/// outline grown by its argument.
pub(super) fn paint<F>(context: &cairo::Context, gap: f64, path: &F) -> Option<()>
where
    F: Fn(&cairo::Context, f64),
{
    let matrix = context.matrix();
    let scale = matrix.xx().hypot(matrix.yx());
    let band = (gap * scale) as f32;
    let points = outline(context, |context| path(context, gap));
    if points.len() < 3 || band < 0.5 {
        return None;
    }
    let low = points
        .iter()
        .fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
    let high = points
        .iter()
        .fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
    let (left, top) = (low.0.floor() - 1.0, low.1.floor() - 1.0);
    let width = (high.0.ceil() + 1.0 - left) as usize;
    let height = (high.1.ceil() + 1.0 - top) as usize;
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return None;
    }
    let surface = |width: usize, height: usize| {
        cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32).ok()
    };

    // The rim's own coverage, antialiased along both edges.
    let mut mask = surface(width, height)?;
    {
        let cover = cairo::Context::new(&mask).ok()?;
        cover.set_matrix(cairo::Matrix::new(
            matrix.xx(),
            matrix.yx(),
            matrix.xy(),
            matrix.yy(),
            matrix.x0() - f64::from(left),
            matrix.y0() - f64::from(top),
        ));
        cover.set_fill_rule(cairo::FillRule::EvenOdd);
        path(&cover, gap);
        // A touch under the card, so nothing shows between them.
        path(&cover, -TUCK);
        cover.fill().ok()?;
    }
    let mask_stride = mask.stride() as usize;
    let mask = mask.data().ok()?;

    // What is already there, with room for the bend to reach outward.
    let margin = (band * 3.0).ceil() as usize + 1;
    let under = {
        let (width, height) = (width + margin * 2, height + margin * 2);
        let mut copy = surface(width, height)?;
        {
            let paint = cairo::Context::new(&copy).ok()?;
            let target = context.group_target();
            target.flush();
            paint
                .set_source_surface(
                    &target,
                    margin as f64 - f64::from(left),
                    margin as f64 - f64::from(top),
                )
                .ok()?;
            paint.source().set_extend(cairo::Extend::Pad);
            paint.paint().ok()?;
        }
        let stride = copy.stride() as usize;
        let data = copy.data().ok()?.to_vec();
        Under {
            data,
            width,
            height,
            stride,
        }
    };

    // A tilted card's rim is wider on its near side than its far one, so each
    // pixel is placed between the two edges rather than a set depth in.
    let shift = |points: &[(f32, f32)]| -> Vec<(f32, f32)> {
        points.iter().map(|p| (p.0 - left, p.1 - top)).collect()
    };
    let reach = band * 1.8 + 3.0;
    let near = distances(&shift(&points), width, height, reach);
    let card = outline(context, |context| path(context, 0.0));
    let inner = distances(&shift(&card), width, height, reach);

    let mut glass = surface(width, height)?;
    let stride = glass.stride() as usize;
    {
        let mut data = glass.data().ok()?;
        for y in 0..height {
            for x in 0..width {
                let coverage = f32::from(mask[y * mask_stride + x * 4 + 3]) / 255.0;
                let Near { distance, out } = near[y * width + x];
                if coverage <= 0.0 || distance == f32::MAX {
                    continue;
                }
                let within = inner[y * width + x].distance;
                let band = if within == f32::MAX {
                    band
                } else {
                    (distance + within).max(1.0)
                };
                let depth = (distance / band).clamp(0.0, 1.0);
                // Steep at the edge and level near the card.
                let lens = (1.0 - depth / 0.85).max(0.0).powf(2.0) * band * 2.4;
                let (px, py) = ((x + margin) as f32 + 0.5, (y + margin) as f32 + 0.5);
                let bent = |channel: usize, k: f32| {
                    under.sample(px + out.0 * lens * k, py + out.1 * lens * k, channel)
                };
                // Red, green, blue; the surface holds them the other way round.
                let mut color = [bent(2, BEND[0]), bent(1, BEND[1]), bent(0, BEND[2])];
                let mut alpha = bent(3, 1.0);

                let grey = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
                let shade = 1.0 - 0.14 * gauss(depth - 0.5, 0.18);
                // Glass gathers light: what it carries is richer and brighter.
                for value in &mut color {
                    let vivid = (grey + (*value - grey) * 1.08).clamp(0.0, alpha);
                    *value = (vivid * shade * 1.0 + alpha * 0.06).min(alpha);
                }
                // Over nothing, the glass still has a faint body of its own.
                let body = (1.0 - alpha) * 0.12;
                color = color.map(|v| v + body);
                alpha += body;

                let facing = out.0 * LIGHT.0 + out.1 * LIGHT.1;
                let shine = 0.22 + facing.max(0.0).powi(3) + 0.75 * (-facing).max(0.0).powi(3);
                let glow = gauss(depth, 0.24) * shine * 0.18;
                let inner = gauss(depth - 0.95, (0.6 / band).max(0.06)) * 0.22;
                // Never finer than a pixel, however narrow the rim.
                let fine = (0.8 / band).max(0.05);
                let mut strongest: f32 = 0.0;
                for (i, value) in color.iter_mut().enumerate() {
                    let glint = gauss(depth - GLINT[i], fine) * shine;
                    let light = (glint + glow + inner).min(0.95);
                    *value += (1.0 - *value) * light;
                    strongest = strongest.max(light);
                }
                alpha += (1.0 - alpha) * strongest;

                let at = y * stride + x * 4;
                let byte = |v: f32| (v.clamp(0.0, 1.0) * coverage * 255.0).round() as u8;
                data[at] = byte(color[2].min(alpha));
                data[at + 1] = byte(color[1].min(alpha));
                data[at + 2] = byte(color[0].min(alpha));
                data[at + 3] = byte(alpha);
            }
        }
    }

    let _ = context.save();
    context.identity_matrix();
    context
        .set_source_surface(&glass, f64::from(left), f64::from(top))
        .ok()?;
    context.set_operator(cairo::Operator::Over);
    let _ = context.paint();
    let _ = context.restore();
    // A hairline round the outside keeps the glass apart from a pale backdrop.
    context.new_path();
    path(context, gap + 0.5);
    context.set_source_rgba(0.0, 0.0, 0.0, 0.14);
    context.set_line_width(1.0);
    let _ = context.stroke();
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stripes under a card 200 x 120 with a rim 20 wide.
    fn painted() -> (image::RgbaImage, image::RgbaImage) {
        let stripes = image::RgbaImage::from_fn(280, 200, |x, _| {
            let v = if (x / 6) % 2 == 0 { 40 } else { 200 };
            image::Rgba([v, v, v, 255])
        });
        let surface = super::super::rgba_image_to_surface(&stripes).unwrap();
        {
            let context = cairo::Context::new(&surface).unwrap();
            paint(&context, 20.0, &|context: &cairo::Context, grow: f64| {
                super::super::rounded_rect_path(
                    context,
                    40.0 - grow,
                    40.0 - grow,
                    200.0 + grow * 2.0,
                    120.0 + grow * 2.0,
                    20.0 + grow,
                );
            })
            .unwrap();
        }
        let mut surface = surface;
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let glass = super::super::cairo_argb_to_rgba_image(280, 200, stride, data.as_ref());
        (stripes, glass)
    }

    #[test]
    fn the_rim_bends_the_backdrop_splits_its_colours_and_keeps_to_itself() {
        let (before, after) = painted();
        // The picture and the far backdrop are untouched.
        assert_eq!(after.get_pixel(140, 100), before.get_pixel(140, 100));
        assert_eq!(after.get_pixel(5, 100), before.get_pixel(5, 100));
        // Down the left side the stripes are moved and fringed with colour.
        let rim: Vec<_> = (22..38).map(|x| after.get_pixel(x, 100).0).collect();
        let moved = (22..38)
            .filter(|&x| after.get_pixel(x, 100)[1].abs_diff(before.get_pixel(x, 100)[1]) > 40)
            .count();
        assert!(moved >= 4, "{rim:?}");
        assert!(rim.iter().any(|p| p[0].abs_diff(p[2]) > 30), "{rim:?}");
    }

    #[test]
    fn the_top_left_of_the_outline_is_lit_more_than_the_side_away_from_it() {
        let (_, after) = painted();
        let brightest = |pixels: [(u32, u32); 3]| {
            pixels
                .iter()
                .map(|&(x, y)| u32::from(after.get_pixel(x, y)[1]))
                .max()
                .unwrap()
        };
        let top = brightest([(140, 20), (140, 21), (140, 22)]);
        let right = brightest([(259, 100), (258, 100), (257, 100)]);
        assert!(top > right, "top {top} right {right}");
    }
}
