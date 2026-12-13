//! Blurred card silhouette shared by the still and Motion compositors.

use gtk4::cairo::{Context, Filter, Format, ImageSurface};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SceneShadowGeometry {
    pub bounds: (f64, f64, f64, f64),
    pub corners: [(f64, f64); 4],
    pub radius: f64,
    pub opacity: f64,
    pub blur: f64,
    pub offset: (f64, f64),
}

// One box pass, transposed so the next pass can use the same row loop.
// Samples beyond the mask are transparent, never repetitions of its edge.
fn blur_rows(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    stride: usize,
    out_stride: usize,
    radius: usize,
) {
    let count = (2 * radius + 1) as u32;
    for y in 0..height {
        let row = &src[y * stride..y * stride + width];
        let mut sum: u32 = row[..radius.min(width)].iter().map(|&v| u32::from(v)).sum();
        for x in 0..width {
            if x + radius < width {
                sum += u32::from(row[x + radius]);
            }
            dst[x * out_stride + y] = ((sum + count / 2) / count) as u8;
            if x >= radius {
                sum -= u32::from(row[x - radius]);
            }
        }
    }
}

pub(crate) fn shadow_mask(geometry: SceneShadowGeometry, max_edge: f64) -> Option<ImageSurface> {
    let (x, y, width, height) = geometry.bounds;
    let scale = (max_edge / width.max(height)).min(1.0);
    let w = (width * scale).ceil().max(1.0) as usize;
    let h = (height * scale).ceil().max(1.0) as usize;
    let mut mask = ImageSurface::create(Format::A8, w as i32, h as i32).ok()?;
    {
        let context = Context::new(&mask).ok()?;
        context.scale(w as f64 / width, h as f64 / height);
        trace_rounded_quad(&context, geometry, 1.0, (x, y));
        context.fill().ok()?;
    }
    let stride = mask.stride() as usize;
    let mut scratch = vec![0; w * h];
    let radius = (geometry.blur * scale * 0.4).floor().max(1.0) as usize;
    {
        let mut pixels = mask.data().ok()?;
        for _ in 0..3 {
            blur_rows(&pixels, &mut scratch, w, h, stride, h, radius);
            blur_rows(&scratch, &mut pixels, h, w, h, stride, radius);
        }
    }
    Some(mask)
}

pub(crate) fn paint_shadow_mask(
    context: &Context,
    surface: &ImageSurface,
    bounds: (f64, f64, f64, f64),
    opacity: f64,
) {
    let (x, y, width, height) = bounds;
    let _ = context.save();
    context.rectangle(x, y, width, height);
    context.clip();
    context.translate(x, y);
    context.scale(
        width / f64::from(surface.width()),
        height / f64::from(surface.height()),
    );
    context.set_source_rgba(0.0, 0.0, 0.0, opacity.clamp(0.0, 1.0));
    let pattern = gtk4::cairo::SurfacePattern::create(surface);
    pattern.set_filter(Filter::Bilinear);
    context.mask(&pattern).ok();
    context.restore().ok();
}

// Cache the three presets separately at each quality. Neither light position
// nor opacity affects the silhouette. Blur before clipping to the stage:
// a narrow margin must not turn into a solid band at the canvas edge.
type Masks = std::cell::RefCell<Vec<(SceneShadowGeometry, ImageSurface)>>;
thread_local! {
    static LIVE_MASKS: Masks = const { std::cell::RefCell::new(Vec::new()) };
    static FINAL_MASKS: Masks = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn mask_geometry(geometry: SceneShadowGeometry) -> SceneShadowGeometry {
    let (mut x, mut y) = geometry.corners[0];
    let (mut right, mut bottom) = (x, y);
    for (cx, cy) in geometry.corners {
        x = x.min(cx);
        y = y.min(cy);
        right = right.max(cx);
        bottom = bottom.max(cy);
    }
    let (width, height) = (right - x, bottom - y);
    let pad = (geometry.blur * 1.35).ceil() + 2.0;
    SceneShadowGeometry {
        bounds: (x - pad, y - pad, width + 2.0 * pad, height + 2.0 * pad),
        offset: (0.0, 0.0),
        opacity: 1.0,
        ..geometry
    }
}

fn cached_mask(
    geometry: SceneShadowGeometry,
    interactive: bool,
) -> Option<(ImageSurface, (f64, f64, f64, f64))> {
    let key = mask_geometry(geometry);
    let (cache, edge) = if interactive {
        (&LIVE_MASKS, 192.0)
    } else {
        (&FINAL_MASKS, 720.0)
    };
    let surface = cache.with_borrow_mut(|masks| {
        let entry = if let Some(index) = masks.iter().position(|(k, _)| *k == key) {
            masks.remove(index)
        } else {
            (key, shadow_mask(key, edge)?)
        };
        let surface = entry.1.clone();
        masks.insert(0, entry);
        masks.truncate(3);
        Some(surface)
    })?;
    let (x, y, w, h) = key.bounds;
    Some((
        surface,
        (x + geometry.offset.0, y + geometry.offset.1, w, h),
    ))
}

pub(crate) fn paint_shadow(context: &Context, geometry: SceneShadowGeometry, interactive: bool) {
    if geometry.opacity.clamp(0.0, 1.0) <= 0.001 {
        return;
    }
    if geometry.blur < 0.5 {
        let (x, y, width, height) = geometry.bounds;
        let _ = context.save();
        context.rectangle(x, y, width, height);
        context.clip();
        context.set_source_rgba(0.0, 0.0, 0.0, geometry.opacity.clamp(0.0, 1.0));
        trace_rounded_quad(context, geometry, 1.0, (0.0, 0.0));
        context.fill().ok();
        context.restore().ok();
    } else if let Some((surface, bounds)) = cached_mask(geometry, interactive) {
        let (x, y, w, h) = geometry.bounds;
        let _ = context.save();
        context.rectangle(x, y, w, h);
        context.clip();
        paint_shadow_mask(context, &surface, bounds, geometry.opacity);
        context.restore().ok();
    }
}

#[cfg(test)]
#[test]
fn live_shadow_reuses_the_mask_across_light_and_opacity_changes() {
    let mut geometry = SceneShadowGeometry {
        bounds: (10.0, 10.0, 800.0, 600.0),
        corners: [
            (110.0, 110.0),
            (710.0, 110.0),
            (710.0, 510.0),
            (110.0, 510.0),
        ],
        radius: 24.0,
        opacity: 1.0,
        blur: 48.0,
        offset: (0.0, 0.0),
    };
    let (first, bounds) = cached_mask(geometry, true).unwrap();
    geometry.offset = (24.0, -12.0);
    geometry.opacity = 0.4;
    let (moved, translated) = cached_mask(geometry, true).unwrap();
    assert_eq!(first.to_raw_none(), moved.to_raw_none());
    assert_eq!(translated.0, bounds.0 + 24.0);
    assert_eq!(translated.1, bounds.1 - 12.0);
    geometry.blur = 88.0;
    assert_ne!(
        first.to_raw_none(),
        cached_mask(geometry, true).unwrap().0.to_raw_none()
    );
    geometry.blur = 48.0;
    assert_eq!(
        first.to_raw_none(),
        cached_mask(geometry, true).unwrap().0.to_raw_none()
    );
    let mut target = ImageSurface::create(Format::ARgb32, 820, 620).unwrap();
    paint_shadow(&Context::new(&target).unwrap(), geometry, true);
    let stride = target.stride() as usize;
    let data = target.data().unwrap();
    let alpha = |x: usize, y: usize| {
        let i = y * stride + x * 4;
        u32::from_ne_bytes(data[i..i + 4].try_into().unwrap()) >> 24
    };
    assert_eq!(alpha(5, 300), 0);
    assert!((100..=103).contains(&alpha(410, 310)));
    assert!(alpha(730, 300) > alpha(90, 300));
}

fn trace_rounded_quad(
    context: &Context,
    geometry: SceneShadowGeometry,
    scale: f64,
    origin: (f64, f64),
) {
    let points = geometry.corners.map(|(x, y)| {
        (
            (x + geometry.offset.0 - origin.0) * scale,
            (y + geometry.offset.1 - origin.1) * scale,
        )
    });
    let mut shortest = f64::INFINITY;
    for index in 0..4 {
        let a = points[index];
        let b = points[(index + 1) % 4];
        shortest = shortest.min((b.0 - a.0).hypot(b.1 - a.1));
    }
    let radius = (geometry.radius * scale).clamp(0.0, shortest / 2.0);
    if radius <= 0.5 {
        context.move_to(points[0].0, points[0].1);
        for point in &points[1..] {
            context.line_to(point.0, point.1);
        }
        context.close_path();
        return;
    }
    let direction = |a: (f64, f64), b: (f64, f64)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx.hypot(dy).max(1e-6);
        (dx / length, dy / length)
    };
    for index in 0..4 {
        let previous = points[(index + 3) % 4];
        let corner = points[index];
        let next = points[(index + 1) % 4];
        let incoming = direction(previous, corner);
        let outgoing = direction(corner, next);
        let start = (
            corner.0 - incoming.0 * radius,
            corner.1 - incoming.1 * radius,
        );
        let end = (
            corner.0 + outgoing.0 * radius,
            corner.1 + outgoing.1 * radius,
        );
        if index == 0 {
            context.move_to(start.0, start.1);
        } else {
            context.line_to(start.0, start.1);
        }
        let control_1 = (
            start.0 + (corner.0 - start.0) * (2.0 / 3.0),
            start.1 + (corner.1 - start.1) * (2.0 / 3.0),
        );
        let control_2 = (
            end.0 + (corner.0 - end.0) * (2.0 / 3.0),
            end.1 + (corner.1 - end.1) * (2.0 / 3.0),
        );
        context.curve_to(
            control_1.0,
            control_1.1,
            control_2.0,
            control_2.1,
            end.0,
            end.1,
        );
    }
    context.close_path();
}
