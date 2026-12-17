use crate::recording::editor::model::{MotionWatermark, WatermarkStyle};

/// A painted wordmark with its measured natural size.
struct CanvasWatermarkText {
    layout: pango::Layout,
    width: f64,
    height: f64,
}

/// One canvas watermark resolved to stage pixels. `content_*` excludes the
/// pill padding the style adds around it.
struct CanvasWatermarkLayout {
    content_x: f64,
    content_y: f64,
    content_width: f64,
    content_height: f64,
    pad: f64,
    image: Option<(f64, f64, f64, f64)>,
    text: Option<(pango::Layout, f64, f64)>,
}

/// Lay a wordmark out as a single ellipsized line at `font_px`. The returned
/// width is the visible line width, so a short word does not reserve a full
/// pill just because it could have been longer.
fn canvas_watermark_text(
    context: &Context,
    text: &str,
    font_px: f64,
    max_width: f64,
) -> CanvasWatermarkText {
    let layout = pangocairo::functions::create_layout(context);
    let mut description = pango::FontDescription::new();
    description.set_family(crate::typography::UI_FONT_FAMILY);
    description.set_weight(pango::Weight::Semibold);
    description.set_absolute_size(font_px.max(1.0) * f64::from(pango::SCALE));
    layout.set_font_description(Some(&description));
    layout.set_text(text);
    layout.set_single_paragraph_mode(true);
    let (_, logical) = layout.pixel_extents();
    // Fit ordinary names beside a logo before shortening longer captions.
    if f64::from(logical.width()) > max_width {
        let scale = (max_width / f64::from(logical.width())).max(0.65);
        description.set_absolute_size((font_px * scale).max(1.0) * f64::from(pango::SCALE));
        layout.set_font_description(Some(&description));
    }
    let (_, logical) = layout.pixel_extents();
    let natural_width = f64::from(logical.width());
    let height = f64::from(logical.height()).max(1.0);
    let max_width = max_width.max(1.0);
    if natural_width > max_width + 0.5 {
        layout.set_width((max_width * f64::from(pango::SCALE)).round().max(1.0) as i32);
        layout.set_ellipsize(pango::EllipsizeMode::End);
    }
    CanvasWatermarkText {
        layout,
        width: natural_width.min(max_width).max(1.0),
        height,
    }
}

/// Resolve one stage-fixed watermark. The mark is sized from the stage, not
/// the card, so camera zoom and card entrance effects never move or scale it.
fn canvas_watermark_layout(
    context: &Context,
    stage: MotionStage,
    mark: &MotionWatermark,
    image: Option<&ImageSurface>,
) -> Option<CanvasWatermarkLayout> {
    if !mark.enabled {
        return None;
    }
    let stage_w = stage.bounds_w.max(1.0);
    let stage_h = stage.bounds_h.max(1.0);
    let stage_x = stage.center_x - stage_w * 0.5;
    let stage_y = stage.center_y - stage_h * 0.5;
    let margin = stage_w.min(stage_h) * mark.inset.clamp(0.0, 0.45);
    let available_w = (stage_w - margin * 2.0).max(1.0);
    let available_h = (stage_h - margin * 2.0).max(1.0);
    let budget = (stage_w * mark.size.clamp(0.02, 0.8))
        .min(available_w)
        .max(1.0);

    let image = image
        .filter(|surface| mark.mode.uses_image() && surface.width() > 0 && surface.height() > 0);
    let text = mark
        .mode
        .uses_text()
        .then_some(mark.text.trim())
        .filter(|text| !text.is_empty());

    let padded = matches!(mark.style, WatermarkStyle::Glass | WatermarkStyle::Badge);
    let pad = if padded {
        (budget * 0.05).min(available_h * 0.18)
    } else {
        0.0
    };
    let content_budget = (budget - pad * 2.0).max(1.0);
    let content_available_h = (available_h - pad * 2.0).max(1.0);
    // A single line's natural height is about 1.3x its font size. Keep the
    // padded line inside the stage even on a very short preview pane.
    let font = (content_budget * 0.20)
        .min(content_available_h * 0.5)
        .max(1.0);

    let mut image_box = None;
    let mut text_box = None;
    let (content_width, content_height) = match (image, text) {
        (Some(surface), Some(text)) => {
            let (source_w, source_h) = (f64::from(surface.width()), f64::from(surface.height()));
            let aspect = source_w / source_h;
            let mut image_h = font * 1.25;
            let mut image_w = image_h * aspect;
            let max_image_w = content_budget * 0.45;
            if image_w > max_image_w {
                image_w = max_image_w;
                image_h = image_w / aspect;
            }
            if image_h > content_available_h {
                image_h = content_available_h;
                image_w = (image_h * aspect).min(max_image_w);
                image_h = image_w / aspect;
            }
            let gap = font * 0.35;
            let text_available = (content_budget - image_w - gap).max(1.0);
            let text = canvas_watermark_text(context, text, font, text_available);
            let text_width = text.width;
            let height = image_h.max(text.height);
            image_box = Some((0.0, (height - image_h) * 0.5, image_w, image_h));
            text_box = Some((text, image_w + gap));
            (image_w + gap + text_width, height)
        }
        (Some(surface), None) => {
            let aspect = f64::from(surface.width()) / f64::from(surface.height());
            let mut image_w = content_budget;
            let mut image_h = image_w / aspect;
            if image_h > content_available_h {
                image_h = content_available_h;
                image_w = image_h * aspect;
            }
            image_box = Some((0.0, 0.0, image_w, image_h));
            (image_w, image_h)
        }
        (None, Some(text)) => {
            let text = canvas_watermark_text(context, text, font, content_budget);
            let (width, height) = (text.width.max(1.0), text.height);
            text_box = Some((text, 0.0));
            (width, height)
        }
        (None, None) => return None,
    };

    let outer_w = content_width + pad * 2.0;
    let outer_h = content_height + pad * 2.0;
    // Map the entire pad to the usable travel, not the outer canvas.
    // Even a large mark can reach every corner without dead zones.
    let outer_x =
        stage_x + margin + mark.position.0.clamp(0.0, 1.0) * (available_w - outer_w).max(0.0);
    let outer_y =
        stage_y + margin + mark.position.1.clamp(0.0, 1.0) * (available_h - outer_h).max(0.0);
    let content_x = outer_x + pad;
    let content_y = outer_y + pad;

    Some(CanvasWatermarkLayout {
        content_x,
        content_y,
        content_width,
        content_height,
        pad,
        image: image_box.map(|(x, y, width, height)| (content_x + x, content_y + y, width, height)),
        text: text_box.map(|(text, x)| {
            (
                text.layout,
                content_x + x,
                content_y + (content_height - text.height) * 0.5,
            )
        }),
    })
}

fn canvas_watermark_ink(mark: &MotionWatermark) -> [f64; 4] {
    if mark.dark {
        [0.11, 0.13, 0.16, 0.98]
    } else {
        [1.0, 1.0, 1.0, 0.98]
    }
}

/// Paint a stage-fixed watermark. UI style samples call this directly with
/// their own `MotionStage`; the Motion compositor calls it after the card and
/// titles so the mark never inherits the camera transform.
pub(crate) fn paint_canvas_watermark(
    context: &Context,
    stage: MotionStage,
    mark: &MotionWatermark,
    image: Option<&ImageSurface>,
) {
    let Some(layout) = canvas_watermark_layout(context, stage, mark, image) else {
        return;
    };
    let stage_w = stage.bounds_w.max(0.0);
    let stage_h = stage.bounds_h.max(0.0);
    let _ = context.save();
    if stage_w > 0.0 && stage_h > 0.0 {
        context.rectangle(
            stage.center_x - stage_w * 0.5,
            stage.center_y - stage_h * 0.5,
            stage_w,
            stage_h,
        );
        context.clip();
    }
    if mark.style == WatermarkStyle::Shadow {
        paint_canvas_watermark_shadow(context, &layout, image, mark);
    }
    context.new_path();
    if matches!(mark.style, WatermarkStyle::Glass | WatermarkStyle::Badge) {
        paint_canvas_watermark_pill(context, &layout, mark);
    }
    if let (Some(surface), Some(rect)) = (image, layout.image) {
        paint_canvas_watermark_image(context, surface, rect);
    }
    if let Some((text, x, y)) = layout.text.as_ref() {
        let ink = canvas_watermark_ink(mark);
        context.set_source_rgba(ink[0], ink[1], ink[2], ink[3]);
        context.move_to(*x, *y);
        pangocairo::functions::show_layout(context, text);
    }
    let _ = context.restore();
}

fn paint_canvas_watermark_pill(
    context: &Context,
    layout: &CanvasWatermarkLayout,
    mark: &MotionWatermark,
) {
    let x = layout.content_x - layout.pad;
    let y = layout.content_y - layout.pad;
    let width = layout.content_width + layout.pad * 2.0;
    let height = layout.content_height + layout.pad * 2.0;
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    context.new_path();
    rounded_rectangle(context, x, y, width, height, height * 0.5);
    match mark.style {
        WatermarkStyle::Glass => {
            use gtk4::cairo::{Operator, RadialGradient};
            let radius = height * 0.5;
            rounded_rectangle(context, x, y, width, height, radius);
            let base = gtk4::cairo::LinearGradient::new(0.0, y, 0.0, y + height);
            if mark.dark {
                base.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.74);
                base.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.46);
            } else {
                base.add_color_stop_rgba(0.0, 0.12, 0.14, 0.19, 0.34);
                base.add_color_stop_rgba(1.0, 0.03, 0.04, 0.07, 0.52);
            }
            let _ = context.set_source(&base);
            let _ = context.fill_preserve();
            // Soft reflected light across the top, like the Prism band: the
            // backdrop stays visible through the mark instead of a flat fill.
            let _ = context.save();
            context.clip();
            let sheen_cx = x + width * 0.28;
            let sheen_cy = y + height * 0.08;
            let sheen =
                RadialGradient::new(sheen_cx, sheen_cy, 0.0, sheen_cx, sheen_cy, width * 0.65);
            sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, if mark.dark { 0.28 } else { 0.22 });
            sheen.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
            let _ = context.set_source(&sheen);
            let _ = context.paint();
            let _ = context.restore();
            // Bright inner lip, stronger at the top.
            context.new_path();
            rounded_rectangle(
                context,
                x + 0.75,
                y + 0.75,
                width - 1.5,
                height - 1.5,
                (radius - 0.75).max(0.0),
            );
            let lip = gtk4::cairo::LinearGradient::new(0.0, y, 0.0, y + height);
            if mark.dark {
                lip.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.88);
                lip.add_color_stop_rgba(1.0, 0.45, 0.45, 0.5, 0.24);
            } else {
                lip.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.48);
                lip.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.13);
            }
            let _ = context.set_source(&lip);
            context.set_line_width((height * 0.025).clamp(0.8, 2.0));
            context.set_operator(Operator::Screen);
            let _ = context.stroke();
            context.set_operator(Operator::Over);
            // Fine outer contact line separates the glass from light scenes.
            context.new_path();
            rounded_rectangle(
                context,
                x + 0.25,
                y + 0.25,
                width - 0.5,
                height - 0.5,
                radius,
            );
            if mark.dark {
                context.set_source_rgba(0.0, 0.0, 0.0, 0.18);
            } else {
                context.set_source_rgba(0.0, 0.0, 0.0, 0.26);
            }
            context.set_line_width(1.0);
            let _ = context.stroke();
        }
        _ => {
            if mark.dark {
                context.set_source_rgba(1.0, 1.0, 1.0, 0.97);
            } else {
                context.set_source_rgba(0.06, 0.07, 0.09, 0.97);
            }
            let _ = context.fill();
        }
    }
}

fn paint_canvas_watermark_shadow(
    context: &Context,
    layout: &CanvasWatermarkLayout,
    image: Option<&ImageSurface>,
    mark: &MotionWatermark,
) {
    let falloff = (layout.content_height * 0.06).max(1.0);
    // The shadow has to separate content from the scene behind it, so it
    // contrasts with the ink rather than always being dark.
    let (shadow_r, shadow_g, shadow_b) = if mark.dark {
        (1.0, 1.0, 1.0)
    } else {
        (0.0, 0.0, 0.0)
    };
    if let (Some(surface), Some(rect)) = (image, layout.image) {
        paint_canvas_watermark_image_shadow(
            context,
            surface,
            rect,
            falloff,
            (shadow_r, shadow_g, shadow_b),
        );
    }
    if let Some((text, x, y)) = layout.text.as_ref() {
        let _ = context.save();
        context.translate(0.0, falloff);
        context.set_source_rgba(shadow_r, shadow_g, shadow_b, 0.34);
        context.set_line_join(gtk4::cairo::LineJoin::Round);
        context.set_line_width(falloff * 1.4);
        context.move_to(*x, *y);
        pangocairo::functions::layout_path(context, text);
        let _ = context.stroke_preserve();
        let _ = context.fill();
        let _ = context.restore();
    }
}

/// A shaped silhouette, not a box: mask the image's alpha with black so a
/// transparent logo casts no rectangle. The spread layers imitate a soft
/// blur without allocating a frame-sized raster.
fn paint_canvas_watermark_image_shadow(
    context: &Context,
    image: &ImageSurface,
    (x, y, width, height): (f64, f64, f64, f64),
    falloff: f64,
    (shadow_r, shadow_g, shadow_b): (f64, f64, f64),
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let source_w = f64::from(image.width().max(1));
    let source_h = f64::from(image.height().max(1));
    let _ = context.save();
    for (spread, offset, alpha) in [
        (falloff * 1.6, falloff * 1.7, 0.10),
        (falloff * 0.7, falloff, 0.16),
        (0.0, falloff * 0.4, 0.20),
    ] {
        let draw_width = width + spread * 2.0;
        let draw_height = height + spread * 2.0;
        let _ = context.save();
        context.translate(x - spread, y - spread + offset);
        context.scale(draw_width / source_w, draw_height / source_h);
        context.set_source_rgba(shadow_r, shadow_g, shadow_b, alpha);
        let _ = context.mask_surface(image, 0.0, 0.0);
        let _ = context.restore();
    }
    let _ = context.restore();
}

fn paint_canvas_watermark_image(
    context: &Context,
    image: &ImageSurface,
    (x, y, width, height): (f64, f64, f64, f64),
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let source_w = f64::from(image.width().max(1));
    let source_h = f64::from(image.height().max(1));
    let _ = context.save();
    context.translate(x, y);
    context.scale(width / source_w, height / source_h);
    let _ = context.set_source_surface(image, 0.0, 0.0);
    context.source().set_filter(Filter::Bilinear);
    let _ = context.paint();
    let _ = context.restore();
}
