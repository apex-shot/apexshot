use super::*;
use crate::capture::editor::render::{
    cairo_argb_to_rgba_image, frame_has_attached_border, grown_rounded_rect_path, rounded_rect_path,
};
use crate::capture::editor::types::FRAME_WIDTH;

#[test]
fn static_watermark_is_flattened_and_survives_worker_snapshots() {
    use crate::recording::editor::model::WatermarkMode;

    let mut state = EditorState::new(RgbaImage::from_pixel(
        320,
        200,
        image::Rgba([20, 20, 20, 255]),
    ));
    state.background_aspect_ratio = CropAspectRatio::Original;
    let original = state.render_final_image().unwrap();
    state.watermark.enabled = true;
    state.watermark.canvas = true;
    state.watermark.mode = WatermarkMode::Text;
    state.watermark.text = "Example".into();
    state.watermark.size = 0.6;
    state.watermark.position = (0.5, 0.5);
    let marked = state.render_final_image().unwrap();
    assert_eq!(marked.dimensions(), original.dimensions());
    assert_ne!(marked, original);

    let snapshot = state.export_snapshot();
    let worker = std::thread::spawn(move || snapshot().render_final_image().unwrap())
        .join()
        .unwrap();
    assert_eq!(worker, marked);

    state.watermark.enabled = false;
    assert_eq!(state.render_final_image().unwrap(), original);
}

#[test]
fn static_image_watermark_is_composited_after_the_transformed_card() {
    use crate::recording::editor::model::WatermarkMode;

    let mut state = EditorState::new(RgbaImage::from_pixel(
        320,
        200,
        image::Rgba([20, 20, 20, 255]),
    ));
    state.background_aspect_ratio = CropAspectRatio::Original;
    state.static_image_transform.yaw = 12.0;
    let original = state.render_final_image().unwrap();
    state.watermark.canvas = true;
    state.watermark.mode = WatermarkMode::Image;
    state.watermark.image_file_name =
        Some(concat!(env!("CARGO_MANIFEST_DIR"), "/media/apexshot-logo-400.png").into());
    state.watermark.size = 0.5;
    state.watermark.position = (0.5, 0.5);
    let marked = state.render_final_image().unwrap();
    assert_eq!(marked.dimensions(), original.dimensions());
    assert_ne!(marked, original);
}

#[test]
fn static_watermark_handles_an_unavailable_image_without_losing_text() {
    use crate::recording::editor::model::WatermarkMode;

    let mut state = EditorState::new(RgbaImage::from_pixel(
        320,
        200,
        image::Rgba([20, 20, 20, 255]),
    ));
    state.background_aspect_ratio = CropAspectRatio::Original;
    let original = state.render_final_image().unwrap();
    state.watermark.canvas = true;
    state.watermark.mode = WatermarkMode::ImageText;
    state.watermark.image_file_name = Some("/nonexistent/apexshot-watermark.png".into());
    state.watermark.text = "Example".into();
    state.watermark.size = 0.6;
    assert_ne!(state.render_final_image().unwrap(), original);
    state.watermark.text.clear();
    assert_eq!(state.render_final_image().unwrap(), original);
}

#[test]
fn appearance_export_dimensions_match_rendered_frames() {
    use crate::capture::editor::types::{BackgroundStyle, DrawColor, FrameStyle};
    for style in FrameStyle::ALL {
        for filled in [false, true] {
            for tilted in [false, true] {
                let mut state = EditorState::new(RgbaImage::from_pixel(
                    32,
                    20,
                    image::Rgba([180, 90, 40, 255]),
                ));
                state.frame_style = style;
                state.border_thickness = style.spec().border_thickness;
                state.background_corner_radius = 8.0;
                state.background_padding = 24.0;
                if filled {
                    state.background_style =
                        BackgroundStyle::PlainColor(DrawColor::new(0.2, 0.3, 0.4, 1.0));
                }
                if tilted {
                    state.static_image_transform.yaw = 12.0;
                }
                for aspect in [CropAspectRatio::Original, CropAspectRatio::Square] {
                    state.background_aspect_ratio = aspect;
                    for upscale in [
                        SourceUpscale::Off,
                        SourceUpscale::Neural2x,
                        SourceUpscale::Neural4x,
                    ] {
                        state.source_upscale = upscale;
                        let rendered = state
                            .upscaled_export_state(false)
                            .unwrap()
                            .render_final_image()
                            .unwrap();
                        assert_eq!(state.export_dimensions(upscale), rendered.dimensions(), "{style:?}, filled={filled}, tilted={tilted}, aspect={aspect:?}, upscale={upscale:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn appearance_upscale_checks_the_final_canvas_before_inference() {
    use crate::capture::editor::types::{BackgroundStyle, DrawColor};
    let mut state = EditorState::new(RgbaImage::new(1024, 1024));
    state.background_aspect_ratio = CropAspectRatio::Original;
    assert_eq!(
        state.export_dimensions(SourceUpscale::Neural4x),
        (4096, 4096)
    );
    assert!(state
        .validate_upscale_export(SourceUpscale::Neural4x)
        .is_ok());
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.2, 0.3, 0.4, 1.0));
    state.background_padding = 160.0;
    assert!(state
        .validate_upscale_export(SourceUpscale::Neural2x)
        .is_ok());
    assert!(state
        .validate_upscale_export(SourceUpscale::Neural4x)
        .unwrap_err()
        .contains("16-megapixel"));
    state.source_upscale = SourceUpscale::Neural4x;
    assert!(state
        .render_final_image()
        .unwrap_err()
        .to_string()
        .contains("16-megapixel"));
}

#[test]
fn neural_image_export_grows_the_result_without_modifying_the_document() {
    let mut state = EditorState::new(RgbaImage::from_pixel(
        12,
        8,
        image::Rgba([200, 100, 50, 255]),
    ));
    state.source_upscale = SourceUpscale::Neural2x;
    let result = state.render_final_image().unwrap();
    assert_eq!(result.dimensions(), (24, 16));
    assert_eq!(state.base_image.dimensions(), (12, 8));
    assert_eq!(state.working_image.dimensions(), (12, 8));
    let snapshot = state.export_snapshot();
    let result = std::thread::spawn(move || snapshot().render_final_image().unwrap())
        .join()
        .unwrap();
    assert_eq!(result.dimensions(), (24, 16));
}

#[test]
fn neural_exports_draw_vector_annotations_over_the_enhanced_source() {
    let line = AnnotationAction::Line {
        start: Point { x: 2.0, y: 4.0 },
        end: Point { x: 10.0, y: 4.0 },
        color: DrawColor::new(1.0, 0.0, 0.0, 1.0),
        stroke_size: 2.0,
        shadow: false,
    };
    let mut state = EditorState::new(RgbaImage::from_pixel(
        12,
        8,
        image::Rgba([200, 100, 50, 255]),
    ));
    state.actions.push(line);
    state.source_upscale = SourceUpscale::Neural2x;

    let static_result = state.render_final_image().unwrap();
    assert_eq!(static_result.dimensions(), (24, 16));
    let center = static_result.get_pixel(12, 8);
    assert!(
        center[0] >= 250 && center[1] <= 5 && center[2] <= 5,
        "{center:?}"
    );

    let motion_card = state.to_motion_export_card().unwrap();
    assert_eq!(motion_card.dimensions(), (24, 16));
    let center = motion_card.get_pixel(12, 8);
    assert!(
        center[0] >= 250 && center[1] <= 5 && center[2] <= 5,
        "{center:?}"
    );

    assert_eq!(state.working_image.dimensions(), (12, 8));
    assert_eq!(state.actions.len(), 1);
}

#[test]
fn disabled_upscale_keeps_motion_annotations_at_source_pixels() {
    let mut state = EditorState::new(RgbaImage::from_pixel(
        12,
        8,
        image::Rgba([200, 100, 50, 255]),
    ));
    state.actions.push(AnnotationAction::Line {
        start: Point { x: 2.0, y: 4.0 },
        end: Point { x: 10.0, y: 4.0 },
        color: DrawColor::new(1.0, 0.0, 0.0, 1.0),
        stroke_size: 2.0,
        shadow: false,
    });
    let card = state.to_motion_export_card().unwrap();
    assert_eq!(card.dimensions(), (12, 8));
    let center = card.get_pixel(6, 4);
    assert!(
        center[0] >= 250 && center[1] <= 5 && center[2] <= 5,
        "{center:?}"
    );
}

#[test]
fn image_export_snapshot_renders_in_a_worker_without_live_editor_state() {
    let mut state = EditorState::new(RgbaImage::from_pixel(
        48,
        32,
        image::Rgba([180, 120, 60, 255]),
    ));
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.1, 0.2, 0.3, 1.0));
    state.background_padding = 40.0;
    state.background_corner_radius = 12.0;
    state.background_noise = 0.1;
    state.frame_style = FrameStyle::Border;
    state.border_thickness = 4.0;
    state.border_color = DrawColor::new(0.9, 0.1, 0.2, 1.0);
    state.shadow_opacity = 0.4;
    state.shadow_blur = 6.0;
    state.shadow_offset_x = 2.0;
    state.shadow_offset_y = 5.0;
    let expected = state.render_final_image().unwrap();
    let snapshot = state.export_snapshot();
    state.background_padding = 100.0;
    state.actions.clear();
    let actual = std::thread::spawn(move || snapshot().render_final_image().unwrap())
        .join()
        .unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn final_image_applies_focus_overlay() {
    let mut image = RgbaImage::new(12, 12);
    for y in 0..12 {
        for x in 0..12 {
            image.put_pixel(x, y, image::Rgba([180, 170, 160, 255]));
        }
    }

    let mut state = EditorState::new(image);
    state.actions.push(AnnotationAction::Focus {
        rect: Rect {
            x: 3,
            y: 3,
            width: 6,
            height: 6,
        },
        intensity: 58.0,
    });
    state.rebuild_effect_layer();

    let final_image = state.render_final_image().unwrap();
    let inside = *final_image.get_pixel(4, 4);
    let outside = *final_image.get_pixel(1, 1);

    assert_eq!(inside, image::Rgba([180, 170, 160, 255]));
    assert!(outside[0] < 180);
    assert!(outside[1] < 170);
    assert!(outside[2] < 160);
}

#[test]
fn final_image_shadow_does_not_replace_background_with_black_mask() {
    let image = RgbaImage::from_pixel(400, 240, image::Rgba([220, 220, 220, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 40.0;
    state.shadow_opacity = 0.45;

    let final_image = state.render_final_image().expect("final image");
    let corner = *final_image.get_pixel(0, 0);

    assert_ne!(corner, image::Rgba([0, 0, 0, 255]));
    assert_eq!(corner, image::Rgba([255, 255, 255, 255]));
}

#[test]
fn final_image_background_keeps_screenshot_at_native_scale_by_default() {
    let mut image = RgbaImage::new(400, 300);
    image.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    image.put_pixel(399, 299, image::Rgba([0, 0, 255, 255]));

    let mut state = EditorState::new(image.clone());
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;

    let final_image = state.render_final_image().expect("final image");

    // A fill floors the stored 0px padding to the shared breathing room, so
    // the canvas grows by that gap on each side while the screenshot itself
    // stays 1:1 inside it.
    let gap = crate::capture::editor::types::BACKGROUND_MIN_GAP.round() as u32;
    assert_eq!(final_image.dimensions(), (400 + gap * 2, 300 + gap * 2));
    assert_eq!(*final_image.get_pixel(gap, gap), *image.get_pixel(0, 0));
    assert_eq!(
        *final_image.get_pixel(gap + 399, gap + 299),
        *image.get_pixel(399, 299)
    );
}

#[test]
fn final_image_card_shadow_visibly_darkens_pixels_below_card() {
    let image = RgbaImage::from_pixel(400, 240, image::Rgba([220, 220, 220, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 40.0;
    state.background_insert = 0.0;
    state.background_corner_radius = 18.0;
    // The shared Appearance panel drives the still's shadow now; a raised
    // opacity with a downward offset is what the panel produces.
    state.shadow_opacity = 0.45;
    state.shadow_blur = 40.0;
    state.shadow_offset_x = 0.0;
    state.shadow_offset_y = 24.0;

    let final_image = state.render_final_image().expect("final image");
    let shadow_pixel = *final_image.get_pixel(final_image.width() / 2, 290);

    assert!(
        shadow_pixel[0] < 235,
        "expected visible shadow below the card, got pixel {:?}",
        shadow_pixel
    );
}

#[test]
fn final_image_draws_annotations_on_top_of_background_padding() {
    // Screenshot 100x100 mid-gray; white background padding; red pen stroke
    // placed on the top-left wallpaper (negative screenshot coords).
    // Before the fix the stroke was baked into the screenshot and clipped away,
    // so the wallpaper pixel stayed white (annotation "underneath" the wallpaper).
    let image = RgbaImage::from_pixel(100, 100, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 40.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    state.actions.push(AnnotationAction::Pen {
        points: vec![Point { x: -8.0, y: -8.0 }, Point { x: -2.0, y: -8.0 }],
        color: DrawColor::new(1.0, 0.0, 0.0, 1.0),
        stroke_size: 4.0,
    });

    let final_image = state.render_final_image().expect("final image");
    // Canvas is 120x120; screenshot at (10, 10); stroke maps to canvas y=2, x=2..8.
    let pixel = *final_image.get_pixel(5, 2);
    assert!(
        pixel[0] > 200 && pixel[1] < 100 && pixel[2] < 100,
        "expected red annotation on wallpaper padding, got pixel {:?}",
        pixel
    );
}

#[test]
fn annotation_canvas_bounds_include_wallpaper_padding() {
    let image = RgbaImage::from_pixel(100, 100, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 40.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;

    let (min_x, min_y, max_x, max_y) = state.annotation_canvas_bounds();
    assert!(
        min_x < 0.0 && min_y < 0.0,
        "padding should map to negative coords, got ({}, {})",
        min_x,
        min_y
    );
    assert!(
        max_x > 100.0 && max_y > 100.0,
        "padding should extend beyond screenshot, got ({}, {})",
        max_x,
        max_y
    );
}

#[test]
fn number_marker_can_be_placed_on_background_padding() {
    let image = RgbaImage::from_pixel(400, 300, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 40.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;

    let (min_x, _, _, _) = state.annotation_canvas_bounds();
    assert!(
        min_x < 0.0,
        "expected negative canvas origin, got {}",
        min_x
    );
    // Request a point inside the left wallpaper padding; the marker must not be
    // snapped back onto the screenshot (old behavior clamped to 0..image).
    state.add_number_marker(Point {
        x: min_x + 20.0,
        y: 150.0,
    });
    match state.actions.last().expect("number action") {
        AnnotationAction::Number { position, .. } => {
            assert!(
                position.x < 0.0,
                "number should stay on wallpaper padding, got x={}",
                position.x
            );
        }
        other => panic!("expected number action, got {:?}", other),
    }
}

#[test]
fn final_image_draws_border_on_top_of_wallpaper_background() {
    let image = RgbaImage::from_pixel(100, 100, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 40.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    state.border_thickness = 6.0;
    state.border_color = DrawColor::new(1.0, 0.0, 0.0, 1.0);

    let layout = state.background_layout_for(&state.working_image);
    let final_image = state.render_final_image().expect("final image");
    // The outside border sits around the card, so sample just left of the
    // image edge at the card's vertical center.
    let edge_x = (layout.image_rect.x - 1.0).floor() as u32;
    let center_y = (layout.image_rect.y + layout.image_rect.height / 2.0) as u32;
    let edge = *final_image.get_pixel(edge_x, center_y);
    assert!(
        edge[0] as i32 - edge[1] as i32 > 30 && edge[0] as i32 - edge[2] as i32 > 30,
        "expected red border on card edge, got pixel {:?}",
        edge
    );
}

fn retro_backing_is_solid_down_right(
    backing: &crate::capture::editor::types::FrameBacking,
) -> bool {
    backing.offset_x > 0.0
        && backing.offset_y > 0.0
        && backing.rotation_deg.abs() < f64::EPSILON
        && backing.color == DrawColor::new(0.0, 0.0, 0.0, 1.0)
}

#[test]
fn retro_draws_thin_border_with_solid_window_behind_card() {
    let image = RgbaImage::from_pixel(400, 400, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 0.0, 0.0, 1.0));
    state.background_padding = 80.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    let spec = FrameStyle::Retro.spec();
    state.frame_style = FrameStyle::Retro;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let final_image = state.render_final_image().expect("final image");
    let (w, h) = (final_image.width(), final_image.height());
    let x = w / 2;
    let is_gray = |px: &image::Rgba<u8>| px[0] == 100 && px[1] == 100 && px[2] == 100;
    // The sheet is a solid black drop, with or without a fill.
    let sheet = spec.backing1.expect("retro sheet").color;
    assert_eq!(sheet, DrawColor::new(0.0, 0.0, 0.0, 1.0));
    let is_sheet = |px: &image::Rgba<u8>| {
        let channel = |value: f64| (value * 255.0).round() as u8;
        px[0].abs_diff(channel(sheet.r)) <= 2
            && px[1].abs_diff(channel(sheet.g)) <= 2
            && px[2].abs_diff(channel(sheet.b)) <= 2
    };
    let is_dark = |px: &image::Rgba<u8>| px[0].max(px[1]).max(px[2]) < 160;
    let is_red = |px: &image::Rgba<u8>| px[0] == 255 && px[1] == 0 && px[2] == 0;
    let is_reddish = |px: &image::Rgba<u8>| px[0] > 150 && px[1] < 150 && px[2] < 150;
    let first_gray = (0..h)
        .find(|y| is_gray(final_image.get_pixel(x, *y)))
        .expect("card top");
    let last_gray = (0..h)
        .rev()
        .find(|y| is_gray(final_image.get_pixel(x, *y)))
        .expect("card bottom");
    // Thin border directly around the card (fractional layout anti-aliases
    // the edge, so accept any dark pixel here).
    assert!(
        is_dark(final_image.get_pixel(x, first_gray - 1)),
        "expected thin top border above card, got {:?}",
        final_image.get_pixel(x, first_gray - 1)
    );
    assert!(
        is_dark(final_image.get_pixel(x, last_gray + 1)),
        "expected thin bottom border below card, got {:?}",
        final_image.get_pixel(x, last_gray + 1)
    );
    // Offset window peeks below the card but not above it: the sheet only
    // extends down-right, just past the thin border.
    assert!(
        is_sheet(final_image.get_pixel(x, last_gray + 4)),
        "expected retro window peeking below card, got {:?}",
        final_image.get_pixel(x, last_gray + 4)
    );
    assert!(
        is_reddish(final_image.get_pixel(x, first_gray - 6)),
        "retro window must not peek above card, got {:?}",
        final_image.get_pixel(x, first_gray - 6)
    );
    // Spot-check the backdrop itself.
    assert!(is_red(final_image.get_pixel(2, 2)));
}

#[test]
fn retro_window_renders_without_background_and_follows_radius() {
    let image = RgbaImage::from_pixel(400, 400, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::None;
    state.background_aspect_ratio = CropAspectRatio::Original;
    state.background_corner_radius = 24.0;
    let spec = FrameStyle::Retro.spec();
    state.frame_style = FrameStyle::Retro;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let final_image = state.render_final_image().expect("final image");
    // Canvas grows to hold the thin border plus the offset window.
    assert!(
        final_image.width() > 400 && final_image.height() > 400,
        "expected grown canvas, got {}x{}",
        final_image.width(),
        final_image.height()
    );
    let (w, h) = (final_image.width(), final_image.height());
    let sheet = spec.backing1.expect("retro sheet").color;
    let is_sheet = |px: &image::Rgba<u8>| {
        let channel = |value: f64| (value * 255.0).round() as u8;
        px[0].abs_diff(channel(sheet.r)) <= 2
            && px[1].abs_diff(channel(sheet.g)) <= 2
            && px[2].abs_diff(channel(sheet.b)) <= 2
    };
    // The window peeks along the right/bottom edges but not top-left.
    assert!(
        is_sheet(final_image.get_pixel(w - 1, h / 2)),
        "expected retro window along right edge, got {:?}",
        final_image.get_pixel(w - 1, h / 2)
    );
    assert!(
        final_image.get_pixel(2, 2)[3] < 128,
        "retro window must not peek top-left, got {:?}",
        final_image.get_pixel(2, 2)
    );
    // Border radius rounds the card with a smooth continuous corner: the
    // extreme corner is still cut away, but the fuller diagonal — which a
    // circular arc would already cut — stays covered by the Retro frame
    // tracing the same smooth outline.
    let extreme = *final_image.get_pixel(1, 1);
    assert!(
        extreme[3] < 128,
        "expected smooth card corner to cut the extreme corner, got {:?}",
        extreme
    );
    let diagonal = *final_image.get_pixel(5, 5);
    assert!(
        diagonal[3] > 200,
        "expected smooth corner diagonal to stay covered, got {:?}",
        diagonal
    );
    let inside = *final_image.get_pixel(30, 30);
    assert_eq!(
        inside,
        image::Rgba([100, 100, 100, 255]),
        "expected image inside the rounded corner, got {:?}",
        inside
    );
}

#[test]
fn retro_border_stays_sharp_when_radius_is_zero() {
    let image = RgbaImage::from_pixel(400, 400, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::None;
    state.background_aspect_ratio = CropAspectRatio::Original;
    state.background_corner_radius = 0.0;
    let spec = FrameStyle::Retro.spec();
    state.frame_style = FrameStyle::Retro;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let final_image = state.render_final_image().expect("final image");
    // Mitered frame: the extreme outer corner is border, not a rounded cutout.
    let corner = *final_image.get_pixel(1, 1);
    assert_eq!(
        corner,
        image::Rgba([0, 0, 0, 255]),
        "expected sharp black frame corner at radius 0, got {:?}",
        corner
    );
    // Card itself stays square too.
    assert_eq!(
        *final_image.get_pixel(30, 30),
        image::Rgba([100, 100, 100, 255])
    );
}

#[test]
fn transparent_four_three_canvas_matches_the_filled_dimensions() {
    let image = || RgbaImage::from_pixel(300, 900, image::Rgba([70, 110, 160, 255]));

    let mut transparent = EditorState::new(image());
    transparent.background_style = BackgroundStyle::None;
    transparent.background_padding = 24.0;
    transparent.background_aspect_ratio = CropAspectRatio::FourThree;
    transparent.background_corner_radius = 0.0;
    transparent.shadow_opacity = 0.0;

    let mut filled = EditorState::new(image());
    filled.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    filled.background_padding = 24.0;
    filled.background_aspect_ratio = CropAspectRatio::FourThree;
    filled.background_corner_radius = 0.0;
    filled.shadow_opacity = 0.0;

    let transparent = transparent.render_final_image().expect("transparent still");
    let filled = filled.render_final_image().expect("filled still");
    assert_eq!(transparent.dimensions(), filled.dimensions());
    let (width, height) = transparent.dimensions();
    assert!(
        (f64::from(width) / f64::from(height) - 4.0 / 3.0).abs() < 0.01,
        "expected a 4:3 transparent canvas, got {width}x{height}"
    );
    assert_eq!(
        transparent.get_pixel(0, 0)[3],
        0,
        "the canvas surround must stay transparent"
    );
    assert_eq!(
        filled.get_pixel(0, 0)[3],
        255,
        "the filled canvas keeps its opaque fill"
    );
}

#[test]
fn transparent_original_export_stays_native() {
    let image = RgbaImage::from_pixel(100, 50, image::Rgba([40, 80, 120, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::None;
    state.background_aspect_ratio = CropAspectRatio::Original;
    state.background_padding = 0.0;
    state.background_insert = 0.0;
    state.background_corner_radius = 0.0;
    state.shadow_opacity = 0.0;

    let out = state.render_final_image().expect("final image");
    assert_eq!(out.dimensions(), (100, 50));
    assert_eq!(*out.get_pixel(0, 0), image::Rgba([40, 80, 120, 255]));
}

#[test]
fn transparent_export_rounds_the_card_like_a_filled_one() {
    let image = || RgbaImage::from_pixel(400, 300, image::Rgba([40, 80, 120, 255]));

    let mut state = EditorState::new(image());
    state.background_style = BackgroundStyle::None;
    state.background_aspect_ratio = CropAspectRatio::FourThree;
    state.background_corner_radius = 24.0;
    state.shadow_opacity = 0.0;

    let out = state
        .render_final_image()
        .expect("rounded transparent still");
    // A fixed-aspect stage floors a zero padding to the shared minimum, so the
    // transparent canvas lands on the same size a filled one would.
    assert_eq!(out.dimensions(), (421, 316));
    assert_eq!(
        out.get_pixel(41, 31)[3],
        0,
        "the rounded corner at the card's top-left must stay transparent"
    );
    assert_eq!(out.get_pixel(0, 0)[3], 0, "the surround stays transparent");
    assert_eq!(
        *out.get_pixel(200, 150),
        image::Rgba([40, 80, 120, 255]),
        "the card stays opaque inside the radius"
    );

    let mut filled = EditorState::new(image());
    filled.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    filled.background_aspect_ratio = CropAspectRatio::FourThree;
    filled.background_corner_radius = 24.0;
    filled.shadow_opacity = 0.0;
    let filled = filled.render_final_image().expect("filled still");
    assert_eq!(
        out.dimensions(),
        filled.dimensions(),
        "the transparent canvas must match the filled canvas at zero padding"
    );
}

#[test]
fn annotation_bounds_include_the_transparent_letterbox() {
    let mut state = EditorState::new(RgbaImage::from_pixel(
        300,
        900,
        image::Rgba([10, 20, 30, 255]),
    ));
    state.background_aspect_ratio = CropAspectRatio::FourThree;
    let (min_x, min_y, max_x, max_y) = state.annotation_canvas_bounds();
    assert!(
        min_x < 0.0 && min_y < 0.0,
        "a tall image in a 4:3 canvas gets letterboxing on both axes, got ({min_x}, {min_y})"
    );
    assert!(
        max_x > 300.0 && max_y > 900.0,
        "annotations must be addressable across the transparent canvas, got ({max_x}, {max_y})"
    );
}

#[test]
fn inset_border_paints_inside_the_card_edge() {
    let image = RgbaImage::from_pixel(400, 400, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 0.0, 0.0, 1.0));
    state.background_padding = 80.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    for style in [FrameStyle::InsetLight, FrameStyle::InsetDark] {
        let spec = style.spec();
        assert!((spec.border_thickness - 3.0).abs() < f64::EPSILON);
        assert!(spec.inset_border);
        state.frame_style = style;
        state.border_thickness = spec.border_thickness;
        state.border_color = spec.border_color;

        let final_image = state.render_final_image().expect("final image");
        // No outside frame: canvas stays image + padding, edge pixel is backdrop.
        assert_eq!(final_image.width(), 560);
        assert_eq!(
            *final_image.get_pixel(280, 79),
            image::Rgba([255, 0, 0, 255]),
            "inset must not paint outside the card for {:?}",
            style
        );
        // Just inside the edge the inset line shows.
        let edge = *final_image.get_pixel(280, 81);
        // Deep inside stays image.
        let inner = *final_image.get_pixel(280, 90);
        assert_eq!(inner, image::Rgba([100, 100, 100, 255]));
        match style {
            FrameStyle::InsetLight => assert!(
                edge[0] > 200 && edge[1] > 200 && edge[2] > 200,
                "expected light inset line, got {:?}",
                edge
            ),
            _ => assert!(
                edge[0] < 60 && edge[1] < 60 && edge[2] < 60,
                "expected dark inset line, got {:?}",
                edge
            ),
        }
    }
}

/// The rounded rect `[x, y, width, height]` grown by `grow`, filled.
fn outline_mask(width: u32, height: u32, rect: [f64; 4], radius: f64, grow: f64) -> RgbaImage {
    let mut mask = cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
        .expect("mask");
    {
        let context = cairo::Context::new(&mask).expect("mask context");
        let [x, y, w, h] = rect;
        grown_rounded_rect_path(&context, x, y, w, h, radius, grow);
        context.set_source_rgb(1.0, 1.0, 1.0);
        context.fill().expect("mask fill");
    }
    mask.flush();
    let stride = mask.stride() as usize;
    let data = mask.data().expect("mask bytes");
    let image = cairo_argb_to_rgba_image(width, height, stride, &data);
    image
}

#[test]
fn attached_outside_borders_have_no_background_seam_at_rounded_corners() {
    for style in [FrameStyle::Border, FrameStyle::Retro] {
        let spec = style.spec();
        let mut state = EditorState::new(RgbaImage::from_pixel(
            800,
            800,
            image::Rgba([220, 0, 0, 255]),
        ));
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.0, 1.0, 0.0, 1.0));
        state.background_padding = 50.0;
        state.shadow_opacity = 0.0;
        state.background_corner_radius = 20.0;
        state.frame_style = style;
        state.border_thickness = spec.border_thickness;
        state.border_color = spec.border_color;
        let layout = state.background_layout_for(&state.working_image);
        let output = state.render_final_image().expect("rounded border image");
        let unit = layout.scale_factor * layout.draw_scale;
        let safe_expand = state.border_thickness * unit - 1.0;
        let card_x = layout.image_rect.x;
        let card_y = layout.image_rect.y;
        let radius = state.background_corner_radius * unit;
        let inside = outline_mask(
            output.width(),
            output.height(),
            [
                card_x,
                card_y,
                layout.image_rect.width,
                layout.image_rect.height,
            ],
            radius,
            safe_expand,
        );
        let start_x = (card_x - 10.0).max(0.0) as u32;
        let start_y = (card_y - 10.0).max(0.0) as u32;
        let end_x = (card_x + 45.0) as u32;
        let end_y = (card_y + 45.0) as u32;
        let mut checked = 0;
        for y in start_y..end_y {
            for x in start_x..end_x {
                if inside.get_pixel(x, y)[3] < 250 {
                    continue;
                }
                checked += 1;
                let pixel = output.get_pixel(x, y);
                assert!(
                    pixel[1] <= 12,
                    "{style:?} exposes the green background at ({x},{y}): {pixel:?}"
                );
            }
        }
        assert!(checked > 500);
    }
}

#[test]
fn attached_inset_borders_cover_the_images_rounded_corner_edge() {
    let mut mask = cairo::ImageSurface::create(cairo::Format::ARgb32, 800, 800).expect("mask");
    {
        let context = cairo::Context::new(&mask).expect("mask context");
        rounded_rect_path(&context, 0.0, 0.0, 800.0, 800.0, 40.0);
        context.set_source_rgb(1.0, 1.0, 1.0);
        context.fill().expect("mask fill");
    }
    mask.flush();
    let stride = mask.stride() as usize;
    let mask = cairo_argb_to_rgba_image(800, 800, stride, &mask.data().expect("mask bytes"));
    for style in [FrameStyle::InsetLight, FrameStyle::InsetDark] {
        let spec = style.spec();
        let mut state = EditorState::new(RgbaImage::from_pixel(
            800,
            800,
            image::Rgba([220, 0, 0, 255]),
        ));
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.0, 1.0, 0.0, 1.0));
        state.background_padding = 50.0;
        state.shadow_opacity = 0.0;
        state.background_corner_radius = 20.0;
        state.frame_style = style;
        state.border_thickness = spec.border_thickness;
        state.border_color = spec.border_color;
        let output = state.render_final_image().expect("rounded inset image");
        let inset = state.border_thickness * 2.0 - 1.0;
        let color = spec.border_color;
        let expected = [
            220.0 * (1.0 - color.a) + color.r * 255.0 * color.a,
            color.g * 255.0 * color.a,
            color.b * 255.0 * color.a,
        ];
        let clear = outline_mask(800, 800, [0.0, 0.0, 800.0, 800.0], 40.0, -inset);
        let mut checked = 0;
        for y in 0..45 {
            for x in 0..45 {
                if mask.get_pixel(x, y)[3] < 250 || clear.get_pixel(x, y)[3] > 0 {
                    continue;
                }
                checked += 1;
                let pixel = output.get_pixel(100 + x, 100 + y);
                for channel in 0..3 {
                    assert!((f64::from(pixel[channel]) - expected[channel]).abs() <= 12.0,
                        "{style:?} leaves image colour uncovered at ({x},{y}): {pixel:?}, expected {expected:?}");
                }
            }
        }
        assert!(checked > 100);
    }
}

#[test]
fn attached_border_fill_preserves_transparency_and_unaffected_presets() {
    let mut image = RgbaImage::from_pixel(400, 400, image::Rgba([220, 0, 0, 255]));
    image.put_pixel(200, 200, image::Rgba([0, 0, 0, 0]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::None;
    state.background_corner_radius = 20.0;
    state.frame_style = FrameStyle::Border;
    state.border_thickness = FrameStyle::Border.spec().border_thickness;
    state.border_color = FrameStyle::Border.spec().border_color;
    let output = state
        .render_final_image()
        .expect("transparent bordered image");
    let card = state.background_layout_for(&state.working_image).image_rect;
    assert_eq!(
        output.get_pixel(card.x.round() as u32 + 200, card.y.round() as u32 + 200)[3],
        0
    );
    for style in [
        FrameStyle::Liquid,
        FrameStyle::GlassLight,
        FrameStyle::GlassDark,
        FrameStyle::Outline,
        FrameStyle::Card,
        FrameStyle::Stack,
        FrameStyle::Stack2,
    ] {
        assert!(
            !frame_has_attached_border(style),
            "{style:?} must retain its existing treatment"
        );
    }
}

#[test]
fn frame_style_presets_resolve_to_distinct_outside_borders() {
    assert_eq!(FrameStyle::ALL.len(), 12);
    assert_eq!(FrameStyle::Default.spec().border_thickness, 0.0);
    for style in [FrameStyle::Border, FrameStyle::Retro] {
        assert!(
            (style.spec().border_thickness - FRAME_WIDTH).abs() < f64::EPSILON,
            "{:?} should share the common frame width",
            style
        );
    }
    // Outline is a floating hairline: no color frame on the card, a gray
    // ring held off the image by a background gap.
    let outline = FrameStyle::Outline.spec();
    assert!((outline.border_thickness - 0.0).abs() < f64::EPSILON);
    let ring = outline.outer1.expect("outline floating ring");
    assert!((ring.thickness - 1.0).abs() < f64::EPSILON);
    assert!((ring.gap - 2.0).abs() < f64::EPSILON);
    assert_eq!(ring.color, DrawColor::new(0.7, 0.7, 0.7, 1.0));
    assert!(outline.outer2.is_none());
    assert!(outline.backing1.is_none() && outline.backing2.is_none());
    assert!(FrameStyle::Card.spec().backing1.is_none());
    assert!(FrameStyle::Card.spec().backing2.is_none());
    assert!(FrameStyle::Stack.spec().backing1.is_some());
    assert!(FrameStyle::Stack.spec().backing2.is_none());
    assert!(FrameStyle::Stack2.spec().backing1.is_some());
    assert!(FrameStyle::Stack2.spec().backing2.is_some());
    let retro = FrameStyle::Retro.spec();
    assert!(retro.outer1.is_none());
    assert!(retro.outer2.is_none());
    assert!((retro.border_thickness - FRAME_WIDTH).abs() < f64::EPSILON);
    let retro_back = retro.backing1.expect("retro hard shadow behind card");
    assert!(retro_backing_is_solid_down_right(&retro_back));
    assert!(retro.backing2.is_none());
    assert_eq!(FrameStyle::Default.label(), "Clean");
    assert_eq!(FrameStyle::Stack2.label(), "Cascade");
}

#[test]
fn frame_style_labels_are_unique_and_follow_preset_order() {
    let labels = FrameStyle::ALL.map(FrameStyle::label);
    assert_eq!(
        labels,
        [
            "Clean", "Frost", "Smoke", "Prism", "Pearl", "Slate", "Halo", "Ink", "Offset", "Bevel",
            "Tilt", "Cascade",
        ]
    );
    assert_eq!(
        labels
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        FrameStyle::ALL.len()
    );
}

#[test]
fn frame_style_serde_ids_remain_stable() {
    let serialized_ids = [
        (FrameStyle::Default, "\"Default\""),
        (FrameStyle::GlassLight, "\"GlassLight\""),
        (FrameStyle::GlassDark, "\"GlassDark\""),
        (FrameStyle::Liquid, "\"Liquid\""),
        (FrameStyle::InsetLight, "\"InsetLight\""),
        (FrameStyle::InsetDark, "\"InsetDark\""),
        (FrameStyle::Outline, "\"Outline\""),
        (FrameStyle::Border, "\"Border\""),
        (FrameStyle::Retro, "\"Retro\""),
        (FrameStyle::Card, "\"Card\""),
        (FrameStyle::Stack, "\"Stack\""),
        (FrameStyle::Stack2, "\"Stack2\""),
    ];
    for (style, serialized_id) in serialized_ids {
        assert_eq!(serde_json::to_string(&style).unwrap(), serialized_id);
        assert_eq!(
            serde_json::from_str::<FrameStyle>(serialized_id).unwrap(),
            style
        );
    }
}

#[test]
fn bevel_uses_a_two_tone_edge_while_tilt_keeps_its_single_sheet() {
    let bevel = FrameStyle::Card.spec();
    assert!((bevel.border_thickness - 1.5).abs() < f64::EPSILON);
    assert!(!bevel.inset_border && !bevel.liquid && !bevel.frost);
    assert_eq!(bevel.border_color, DrawColor::new(0.08, 0.09, 0.12, 0.55));
    assert_eq!(
        bevel.outer1,
        Some(FrameOuterStroke {
            thickness: 0.75,
            color: DrawColor::new(1.0, 1.0, 1.0, 0.65),
            gap: 0.0,
        })
    );
    assert!(bevel.outer2.is_none());
    assert!(bevel.backing1.is_none() && bevel.backing2.is_none());

    let tilt = FrameStyle::Stack.spec();
    assert_eq!(tilt.border_thickness, 0.0);
    assert_eq!(tilt.border_color, DrawColor::new(1.0, 1.0, 1.0, 0.0));
    assert!(tilt.outer1.is_none() && tilt.outer2.is_none());
    assert_eq!(
        tilt.backing1,
        Some(FrameBacking {
            offset_x: 0.0,
            offset_y: 0.0,
            rotation_deg: -2.0,
            center_pivot: true,
            color: DrawColor::new(0.75, 0.75, 0.77, 1.0),
        })
    );
    assert!(tilt.backing2.is_none());
}

#[test]
fn outline_floats_a_hairline_off_the_card_with_a_gap() {
    let image = RgbaImage::from_pixel(400, 400, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 0.0, 0.0, 1.0));
    state.background_padding = 80.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    let spec = FrameStyle::Outline.spec();
    state.frame_style = FrameStyle::Outline;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let layout = state.background_layout_for(&state.working_image);
    let final_image = state.render_final_image().expect("final image");
    let card_x = layout.image_rect.x;
    let card_y = layout.image_rect.y;
    let center_x = (card_x + layout.image_rect.width / 2.0) as u32;
    // The 1px ring sits 2px outside the card, with a background gap between.
    let ring = *final_image.get_pixel(center_x, (card_y - 3.0) as u32);
    assert!(
        (ring[0] as i32 - 178).abs() < 4
            && (ring[0] as i32 - ring[1] as i32).abs() < 4
            && (ring[0] as i32 - ring[2] as i32).abs() < 4,
        "expected gray hairline ring, got {:?}",
        ring
    );
    assert_eq!(
        *final_image.get_pixel(center_x, (card_y - 1.0) as u32),
        image::Rgba([255, 0, 0, 255]),
        "expected background gap between ring and card"
    );
    assert_eq!(
        *final_image.get_pixel(center_x, (card_y + 1.0) as u32),
        image::Rgba([100, 100, 100, 255])
    );
}

#[test]
fn bevel_export_draws_a_thin_two_tone_edge_without_backing() {
    let image = RgbaImage::from_pixel(400, 400, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::None;
    state.background_aspect_ratio = CropAspectRatio::Original;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 24.0;
    state.background_insert = 0.0;
    let spec = FrameStyle::Card.spec();
    state.frame_style = FrameStyle::Card;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let final_image = state.render_final_image().expect("final image");
    assert!(final_image.width() > 400 && final_image.width() <= 406);
    assert!(final_image.height() > 400 && final_image.height() <= 406);
    assert_eq!(
        *final_image.get_pixel(final_image.width() / 2, final_image.height() / 2),
        image::Rgba([100, 100, 100, 255])
    );
    let y = final_image.height() / 2;
    let highlight = *final_image.get_pixel(0, y);
    let bevel_edge = *final_image.get_pixel(1, y);
    assert!(
        highlight[3] > 0 && bevel_edge[3] > 0 && highlight[0] > bevel_edge[0],
        "expected the outer highlight to remain brighter than the charcoal edge: {highlight:?} vs {bevel_edge:?}"
    );
    assert_eq!(final_image.get_pixel(0, 0)[3], 0);
}

#[test]
fn stack_preset_fans_diagonally_top_right_and_bottom_left() {
    let image = RgbaImage::from_pixel(100, 100, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 80.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    let spec = FrameStyle::Stack.spec();
    state.frame_style = FrameStyle::Stack;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let layout = state.background_layout_for(&state.working_image);
    let final_image = state.render_final_image().expect("final image");
    let card_x = layout.image_rect.x;
    let card_y = layout.image_rect.y;
    let card_w = layout.image_rect.width;
    let card_h = layout.image_rect.height;
    // The center-pivot sheet peeks above the top edge on the right half and
    // below the bottom edge on the left.
    let top_x = (card_x + card_w * 0.9) as u32;
    let top = *final_image.get_pixel(top_x, (card_y - 1.0) as u32);
    assert!(
        top[0] > 150
            && top[0] < 235
            && (top[0] as i32 - top[1] as i32).abs() < 14
            && (top[0] as i32 - top[2] as i32).abs() < 14,
        "expected diagonal sheet peeking above top-right, got pixel {:?}",
        top
    );
    let bottom_x = (card_x + card_w * 0.25) as u32;
    let bottom = *final_image.get_pixel(bottom_x, (card_y + card_h + 1.0) as u32);
    assert!(
        bottom[0] > 150
            && bottom[0] < 235
            && (bottom[0] as i32 - bottom[1] as i32).abs() < 14
            && (bottom[0] as i32 - bottom[2] as i32).abs() < 14,
        "expected diagonal sheet peeking below bottom-left, got pixel {:?}",
        bottom
    );
    // Top-left and bottom-right stay clean background.
    assert_eq!(
        *final_image.get_pixel(10, 10),
        image::Rgba([255, 255, 255, 255])
    );
    assert_eq!(
        *final_image.get_pixel(70, 70),
        image::Rgba([100, 100, 100, 255])
    );
}

#[test]
fn stack2_preset_draws_two_backing_sheets_like_stacked_prints() {
    // Mirrors the reference: red backdrop, gray sheets peeking top-left.
    let image = RgbaImage::from_pixel(200, 120, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 0.0, 0.0, 1.0));
    state.background_padding = 80.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    let spec = FrameStyle::Stack2.spec();
    state.frame_style = FrameStyle::Stack2;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let final_image = state.render_final_image().expect("final image");
    let card = state.background_layout_for(&state.working_image).image_rect;
    // Both sheets peek out above and left of the card: the far one a mid
    // gray, the near one lighter, neither tinted by the red fill.
    let peeking = |low: u8, high: u8| {
        final_image.enumerate_pixels().any(|(x, y, p)| {
            (f64::from(x) < card.x || f64::from(y) < card.y)
                && p[0] > low
                && p[0] < high
                && (p[0] as i32 - p[1] as i32).abs() < 12
                && (p[0] as i32 - p[2] as i32).abs() < 12
        })
    };
    assert!(peeking(115, 175), "expected the far gray backing sheet");
    assert!(peeking(175, 225), "expected the near gray backing sheet");
    // Card itself stays intact and borderless.
    assert_eq!(
        *final_image.get_pixel(140, 100),
        image::Rgba([100, 100, 100, 255])
    );
}

#[test]
fn liquid_glass_lights_the_band_from_the_top_and_stays_translucent() {
    // A red backdrop proves both halves of the look at once: the glass stays
    // clear (red reads through it) while the light pools along the top edge
    // (band and rim brighter at the top than at the bottom).
    let image = RgbaImage::from_pixel(400, 400, image::Rgba([100, 100, 100, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 0.0, 0.0, 1.0));
    state.background_padding = 80.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;
    state.background_insert = 0.0;
    let spec = FrameStyle::Liquid.spec();
    assert!(spec.liquid, "Liquid must opt into the glass renderer");
    assert!(!spec.inset_border);
    let rim = spec.outer1.expect("liquid specular rim");
    state.frame_style = FrameStyle::Liquid;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;

    let layout = state.background_layout_for(&state.working_image);
    let frame = state.render_final_image().expect("final image");
    let luma = |px: &image::Rgba<u8>| {
        0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2])
    };
    let gap = (spec.border_thickness + rim.thickness).round() as u32;
    let card_top = layout.image_rect.y;
    let card_bottom = card_top + layout.image_rect.height;
    let mid = gap.div_ceil(2);
    let top_band = *frame.get_pixel(280, (card_top - f64::from(mid)) as u32);
    let bottom_band = *frame.get_pixel(280, (card_bottom + f64::from(mid) - 1.0) as u32);
    let brightest = |range: std::ops::Range<u32>| {
        range
            .map(|y| frame.get_pixel(280, y)[1])
            .max()
            .expect("non-empty range")
    };
    // Red saturates the red channel, so the highlight is measured on green:
    // full-strength white over red leaves ~229, the faded bottom ~127.
    let top_rim = brightest(
        (card_top - f64::from(gap) - 1.0).max(0.0) as u32
            ..(card_top - f64::from(gap) + 2.0).max(0.0) as u32,
    );
    let bottom_rim = brightest(
        (card_bottom + f64::from(gap) - 2.0).max(0.0) as u32
            ..(card_bottom + f64::from(gap) + 1.0).max(0.0) as u32,
    );

    assert!(
        luma(&top_band) > luma(&bottom_band) + 6.0,
        "top of the band should be lit brighter than the bottom: {top_band:?} vs {bottom_band:?}"
    );
    assert!(
        i32::from(top_rim) > i32::from(bottom_rim) + 40,
        "specular rim should fade from the top of the card to the bottom: \
         {top_rim:?} vs {bottom_rim:?}"
    );
    // Clear glass: the red backdrop still dominates the band, so it must not
    // read as an opaque white frame (the flat look this preset replaced).
    assert!(
        bottom_band[0] > 200 && bottom_band[1] < 90 && bottom_band[2] < 90,
        "band should stay translucent over the backdrop, got {bottom_band:?}"
    );
    assert!(
        (rim.thickness - 1.0).abs() < f64::EPSILON
            && (spec.border_thickness - 2.5).abs() < f64::EPSILON,
        "liquid glass should have a 3.5px edge: 2.5px body plus 1px rim"
    );
}

/// The glass presets blend a band over the wallpaper: Frost lifts it toward
/// white, Smoke multiplies it darker while keeping its hue, and Prism adds a
/// light wash, all inside the band and nowhere past it.
#[test]
fn glass_presets_blend_their_band_over_the_fill() {
    let fill = [60u8, 90, 200];
    let render = |style: FrameStyle| {
        let mut state = EditorState::new(RgbaImage::from_pixel(
            400,
            400,
            image::Rgba([25, 25, 25, 255]),
        ));
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(
            f64::from(fill[0]) / 255.0,
            f64::from(fill[1]) / 255.0,
            f64::from(fill[2]) / 255.0,
            1.0,
        ));
        state.background_padding = 80.0;
        state.shadow_opacity = 0.0;
        state.background_corner_radius = 20.0;
        state.frame_style = style;
        state.border_thickness = style.spec().border_thickness;
        state.render_final_image().expect("final image")
    };
    let luma = |px: &image::Rgba<u8>| {
        0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2])
    };
    let fill_luma = luma(&image::Rgba([fill[0], fill[1], fill[2], 255]));
    for (style, lighter) in [
        (FrameStyle::GlassLight, true),
        (FrameStyle::GlassDark, false),
        (FrameStyle::Liquid, true),
    ] {
        let image = render(style);
        // The card's first fully dark row down the middle column; the band
        // starts just under it, so step a pixel clear before sampling.
        let x = image.width() / 2;
        let top = (0..image.height())
            .find(|y| image.get_pixel(x, *y).0 == [25, 25, 25, 255])
            .expect("card top");
        let band = luma(image.get_pixel(x, top - 2));
        if lighter {
            assert!(
                band > fill_luma + 8.0,
                "{style:?} band {band} over fill {fill_luma}"
            );
        } else {
            assert!(
                band < fill_luma - 8.0,
                "{style:?} band {band} over fill {fill_luma}"
            );
            let px = image.get_pixel(x, top - 2);
            assert!(px[2] > px[0], "Smoke keeps the fill's hue: {px:?}");
        }
        let clear = image.get_pixel(x, top - 40);
        assert_eq!(
            clear.0,
            [fill[0], fill[1], fill[2], 255],
            "{style:?} must leave the fill past its band untouched"
        );
    }
}

/// Pearl's white inset band disappears on a white screenshot unless its
/// inner hairline is drawn, which made it indistinguishable from Clean.
#[test]
fn pearl_stays_visible_on_a_white_screenshot() {
    let render = |style: FrameStyle| {
        let mut state = EditorState::new(RgbaImage::from_pixel(
            300,
            200,
            image::Rgba([255, 255, 255, 255]),
        ));
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.2, 0.2, 0.3, 1.0));
        state.background_padding = 60.0;
        state.shadow_opacity = 0.0;
        state.frame_style = style;
        state.border_thickness = style.spec().border_thickness;
        state.border_color = style.spec().border_color;
        state.render_final_image().expect("final image")
    };
    let clean = render(FrameStyle::Default);
    let pearl = render(FrameStyle::InsetLight);
    assert_eq!(clean.dimensions(), pearl.dimensions());
    let differing = clean
        .pixels()
        .zip(pearl.pixels())
        .filter(|(a, b)| a.0.iter().zip(b.0.iter()).any(|(x, y)| x.abs_diff(*y) > 20))
        .count();
    assert!(
        differing > 200,
        "Pearl must read on a white card: {differing} pixels differ"
    );
}

#[test]
fn only_stroked_outside_borders_get_an_underlay() {
    use crate::capture::editor::render::frame_needs_underlay;
    for style in FrameStyle::ALL {
        let spec = style.spec();
        let expected = spec.border_thickness > 0.0
            && !spec.liquid
            && !spec.inset_border
            && !frame_has_attached_border(style);
        assert_eq!(
            frame_needs_underlay(style, spec.border_thickness),
            expected,
            "{style:?}"
        );
        assert!(
            !frame_needs_underlay(style, 0.0),
            "{style:?} without a border"
        );
    }
    assert!(
        FrameStyle::ALL
            .iter()
            .any(|style| frame_needs_underlay(*style, style.spec().border_thickness)),
        "some preset strokes an outside border"
    );
}

#[test]
fn glass_frost_siblings_share_the_3px_edge_with_opposite_tints() {
    let luma = |px: &image::Rgba<u8>| {
        0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2])
    };
    let mut band_luma = [0.0; 2];
    for (index, style) in [FrameStyle::GlassLight, FrameStyle::GlassDark]
        .into_iter()
        .enumerate()
    {
        let spec = style.spec();
        assert!(spec.liquid, "{style:?} must use the glass renderer");
        assert!(
            spec.frost,
            "{style:?} must retain its tinted Cairo approximation"
        );
        let rim = spec.outer1.expect("glass specular rim");
        assert!(
            (rim.thickness - 1.0).abs() < f64::EPSILON
                && (spec.border_thickness - 2.5).abs() < f64::EPSILON,
            "{style:?} must share the 3.5px glass geometry"
        );
        let image = RgbaImage::from_pixel(400, 400, image::Rgba([60, 60, 60, 255]));
        let mut state = EditorState::new(image);
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.5, 0.5, 0.5, 1.0));
        state.background_padding = 80.0;
        state.shadow_opacity = 0.0;
        state.background_corner_radius = 0.0;
        state.background_insert = 0.0;
        state.frame_style = style;
        state.border_thickness = spec.border_thickness;
        state.border_color = spec.border_color;
        let layout = state.background_layout_for(&state.working_image);
        let frame = state.render_final_image().expect("final image");
        let sample_y = (layout.image_rect.y + layout.image_rect.height + 1.0) as u32;
        band_luma[index] = luma(frame.get_pixel(280, sample_y));
    }
    assert!(
        band_luma[0] > band_luma[1] + 25.0,
        "Glass Light frost should read milky over smoked Glass Dark: {:?}",
        band_luma
    );
}

#[test]
fn frost_band_is_one_even_veil_from_edge_to_edge() {
    let base = [60u8, 90, 200];
    let mut state = EditorState::new(RgbaImage::from_pixel(
        400,
        400,
        image::Rgba([25, 25, 25, 255]),
    ));
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(
        f64::from(base[0]) / 255.0,
        f64::from(base[1]) / 255.0,
        f64::from(base[2]) / 255.0,
        1.0,
    ));
    state.background_padding = 80.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 20.0;
    state.frame_style = FrameStyle::GlassLight;
    state.border_thickness = FrameStyle::GlassLight.spec().border_thickness;
    let layout = state.background_layout_for(&state.working_image);
    let frame = state.render_final_image().expect("final image");

    let fill = *frame.get_pixel(40, 40);
    let expected = |channel: usize| 0.45 * 255.0 + 0.55 * f64::from(fill[channel]);
    let assert_veil = |label: &str, pixel: &image::Rgba<u8>| {
        for channel in 0..3 {
            let got = f64::from(pixel[channel]);
            assert!(
                (got - expected(channel)).abs() <= 2.0,
                "{label} at {pixel:?}: channel {channel} should be one 45% white veil over {fill:?}"
            );
        }
    };
    let card_lo = layout.image_rect.y;
    let card_hi = card_lo + layout.image_rect.height;
    let band_ys = [
        (card_lo - 2.0) as u32,
        (card_lo - 3.0) as u32,
        (card_hi + 1.0) as u32,
        (card_hi + 2.0) as u32,
    ];
    for x in [160, 280, 400] {
        for y in band_ys {
            assert_veil("horizontal band", frame.get_pixel(x, y));
        }
    }
    for y in [160, 280, 400] {
        for x in band_ys {
            assert_veil("vertical band", frame.get_pixel(x, y));
        }
    }
    assert_eq!(
        *frame.get_pixel(78, 78),
        fill,
        "Frost must follow the rounded corner instead of filling its cut-out"
    );
}

#[test]
fn smoke_and_prism_keep_their_own_glass_recipe() {
    let base = [60u8, 90, 200];
    let render = |style: FrameStyle, border_thickness: f64| {
        let mut state = EditorState::new(RgbaImage::from_pixel(
            400,
            400,
            image::Rgba([25, 25, 25, 255]),
        ));
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(
            f64::from(base[0]) / 255.0,
            f64::from(base[1]) / 255.0,
            f64::from(base[2]) / 255.0,
            1.0,
        ));
        state.background_padding = 80.0;
        state.shadow_opacity = 0.0;
        state.background_corner_radius = 20.0;
        state.frame_style = style;
        state.border_thickness = border_thickness;
        let layout = state.background_layout_for(&state.working_image);
        let image = state.render_final_image().expect("final image");
        (image, layout)
    };

    let (smoke, smoke_layout) = render(
        FrameStyle::GlassDark,
        FrameStyle::GlassDark.spec().border_thickness,
    );
    let card_lo = smoke_layout.image_rect.y;
    let card_hi = card_lo + smoke_layout.image_rect.height;
    let fill = *smoke.get_pixel(40, 40);
    let smoked = |channel: usize| f64::from(fill[channel]) * 0.40;
    let assert_smoke = |label: &str, pixel: &image::Rgba<u8>| {
        for channel in 0..3 {
            assert!(
                (f64::from(pixel[channel]) - smoked(channel)).abs() <= 2.0,
                "{label} at {pixel:?}: channel {channel} should stay multiplied over {fill:?}"
            );
        }
    };
    let smoke_top = (card_lo - 3.0) as u32;
    let smoke_bottom = (card_hi + 2.0) as u32;
    for x in [160, 280, 400] {
        assert_smoke("top", smoke.get_pixel(x, smoke_top));
        assert_smoke("bottom", smoke.get_pixel(x, smoke_bottom));
    }
    for y in [160, 280, 400] {
        assert_smoke("left", smoke.get_pixel(smoke_top, y));
        assert_smoke("right", smoke.get_pixel(smoke_bottom, y));
    }

    // Give the wash a full pixel to itself between the outer lip and the
    // contact line, even when a card edge lands on a fractional coordinate.
    let prism_thickness = 8.0;
    let (prism, prism_layout) = render(FrameStyle::Liquid, prism_thickness);
    let prism_lo = prism_layout.image_rect.y;
    let prism_hi = prism_lo + prism_layout.image_rect.height;
    let gap = (prism_thickness
        + FrameStyle::Liquid
            .spec()
            .outer1
            .expect("glass specular rim")
            .thickness)
        * prism_layout.scale_factor
        * prism_layout.draw_scale;
    let top = prism_lo - gap;
    let bottom = prism_hi + gap;
    let washed = |center_y: f64, channel: usize| {
        let t = (center_y - top) / (bottom - top);
        let alpha = 0.16 + (0.09 - 0.16) * t;
        (f64::from(fill[channel]) + alpha * 255.0).min(255.0)
    };
    let assert_prism = |label: &str, center_y: f64, pixel: &image::Rgba<u8>| {
        for channel in 0..3 {
            let expected = washed(center_y, channel);
            assert!(
                (f64::from(pixel[channel]) - expected).abs() <= 3.0,
                "{label} at {pixel:?}: channel {channel} should stay the additive wash {expected}"
            );
        }
    };
    let prism_top = (prism_lo - gap / 2.0).floor() as u32;
    let prism_bottom = (prism_hi + gap / 2.0).floor() as u32;
    for x in [160, 280, 400] {
        assert_prism(
            "top",
            f64::from(prism_top) + 0.5,
            prism.get_pixel(x, prism_top),
        );
        assert_prism(
            "bottom",
            f64::from(prism_bottom) + 0.5,
            prism.get_pixel(x, prism_bottom),
        );
    }
    for y in [160, 280, 400] {
        let center_y = f64::from(y) + 0.5;
        assert_prism("left", center_y, prism.get_pixel(prism_top, y));
        assert_prism("right", center_y, prism.get_pixel(prism_bottom, y));
    }
}

#[test]
fn dump_liquid_glass_preview() {
    let sample_input = std::env::var_os("APEXSHOT_GLASS_SAMPLE_INPUT");
    let padding = if sample_input.is_some() { 30.0 } else { 60.0 };
    let image = sample_input
        .map(|path| image::open(path).expect("sample image").into_rgba8())
        .unwrap_or_else(|| RgbaImage::from_pixel(1373, 882, image::Rgba([150, 160, 175, 255])));
    let output = std::env::var_os("APEXSHOT_GLASS_SAMPLE_OUTPUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    std::fs::create_dir_all(&output).expect("sample output directory");
    let spec = FrameStyle::Liquid.spec();
    let mut cases: Vec<(&str, BackgroundStyle)> = vec![
        (
            "purple",
            BackgroundStyle::Gradient(crate::recording::editor::model::VideoGradient {
                stops: vec![
                    crate::recording::editor::model::GradientStop::new(0.0, 0x4a, 0x1d, 0x8c),
                    crate::recording::editor::model::GradientStop::new(1.0, 0xd8, 0xb4, 0xff),
                ],
                ..Default::default()
            }),
        ),
        (
            "wallpaper",
            BackgroundStyle::Wallpaper(
                crate::capture::editor::window::background_panel::background_gradient_asset_path(
                    "wallpaper-001.jpg",
                ),
            ),
        ),
        (
            "black",
            BackgroundStyle::PlainColor(DrawColor::new(0.05, 0.05, 0.06, 1.0)),
        ),
        (
            "pink",
            BackgroundStyle::Gradient(crate::recording::editor::model::VideoGradient {
                stops: vec![
                    crate::recording::editor::model::GradientStop::new(0.0, 245, 139, 211),
                    crate::recording::editor::model::GradientStop::new(0.45, 205, 40, 194),
                    crate::recording::editor::model::GradientStop::new(1.0, 31, 12, 70),
                ],
                angle_degrees: 20.0,
                ..Default::default()
            }),
        ),
        (
            "navy",
            BackgroundStyle::PlainColor(DrawColor::new(0.04, 0.06, 0.12, 1.0)),
        ),
        (
            "white",
            BackgroundStyle::PlainColor(DrawColor::new(0.98, 0.98, 0.98, 1.0)),
        ),
    ];
    let checker_path = output.join("glass-sample-checker.png");
    let mut checker = RgbaImage::new(240, 240);
    for (x, y, pixel) in checker.enumerate_pixels_mut() {
        let light = ((x / 12) + (y / 12)) % 2 == 0;
        let value = if light { 245 } else { 20 };
        *pixel = image::Rgba([value, value, value, 255]);
    }
    checker.save(&checker_path).expect("checker fill");
    cases.push(("checker", BackgroundStyle::Wallpaper(checker_path)));
    if let Some(background) = std::env::var_os("APEXSHOT_GLASS_SAMPLE_BACKGROUND") {
        cases.push((
            "reference",
            BackgroundStyle::Wallpaper(std::path::PathBuf::from(background)),
        ));
    }
    for (name, style) in cases {
        let mut state = EditorState::new(image.clone());
        state.background_style = style;
        state.background_padding = padding;
        state.shadow_opacity = 0.45;
        state.background_corner_radius = 20.0;
        state.frame_style = FrameStyle::Liquid;
        state.border_thickness = spec.border_thickness;
        state.border_color = spec.border_color;
        let out = state.render_final_image().expect("final image");
        image::save_buffer(
            output.join(format!("glass-{name}.png")),
            &out,
            out.width(),
            out.height(),
            image::ColorType::Rgba8,
        )
        .expect("save");
    }

    if let Some(background) = std::env::var_os("APEXSHOT_GLASS_SAMPLE_BACKGROUND") {
        for (name, style) in [
            ("light-reference", FrameStyle::GlassLight),
            ("dark-reference", FrameStyle::GlassDark),
        ] {
            let spec = style.spec();
            let mut state = EditorState::new(image.clone());
            state.background_style = BackgroundStyle::Wallpaper(background.clone().into());
            state.background_padding = padding;
            state.shadow_opacity = 0.45;
            state.background_corner_radius = 20.0;
            state.frame_style = style;
            state.border_thickness = spec.border_thickness;
            state.border_color = spec.border_color;
            let out = state.render_final_image().expect("tinted final image");
            out.save(output.join(format!("glass-{name}.png")))
                .expect("tinted sample");
        }
        for (name, style) in [
            ("inset-light", FrameStyle::InsetLight),
            ("inset-dark", FrameStyle::InsetDark),
            ("border", FrameStyle::Border),
            ("retro", FrameStyle::Retro),
        ] {
            let spec = style.spec();
            let mut state = EditorState::new(image.clone());
            state.background_style = BackgroundStyle::Wallpaper(background.clone().into());
            state.background_padding = padding;
            state.background_corner_radius = 20.0;
            state.frame_style = style;
            state.border_thickness = spec.border_thickness;
            state.border_color = spec.border_color;
            let out = state.render_final_image().expect("frame final image");
            out.save(output.join(format!("frame-{name}.png")))
                .expect("frame sample");
        }
    }

    // Tinted siblings on black: Glass Light should glow whitish, Glass Dark
    // should deepen while keeping its edge light.
    for (name, style) in [
        ("light-black", FrameStyle::GlassLight),
        ("dark-black", FrameStyle::GlassDark),
    ] {
        let spec = style.spec();
        let mut state = EditorState::new(image.clone());
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.05, 0.05, 0.06, 1.0));
        state.background_padding = padding;
        state.shadow_opacity = 0.45;
        state.background_corner_radius = 20.0;
        state.frame_style = style;
        state.border_thickness = spec.border_thickness;
        state.border_color = spec.border_color;
        let out = state.render_final_image().expect("final image");
        image::save_buffer(
            output.join(format!("glass-{name}.png")),
            &out,
            out.width(),
            out.height(),
            image::ColorType::Rgba8,
        )
        .expect("save");
    }

    // Transparent canvas: only the glass highlights should survive.
    let mut state = EditorState::new(image.clone());
    state.background_style = BackgroundStyle::None;
    state.background_corner_radius = 20.0;
    state.frame_style = FrameStyle::Liquid;
    state.border_thickness = spec.border_thickness;
    state.border_color = spec.border_color;
    let out = state.render_final_image().expect("final image");
    let mut flat =
        image::RgbaImage::from_pixel(out.width(), out.height(), image::Rgba([0, 0, 0, 255]));
    image::imageops::overlay(&mut flat, &out, 0, 0);
    image::save_buffer(
        output.join("glass-transparent.png"),
        &flat,
        flat.width(),
        flat.height(),
        image::ColorType::Rgba8,
    )
    .expect("save");
}

#[test]
fn final_image_background_noise_grains_the_fill_but_not_the_card() {
    let image = RgbaImage::from_pixel(200, 150, image::Rgba([90, 90, 90, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.08, 0.08, 0.08, 1.0));
    state.background_padding = 40.0;
    state.background_insert = 0.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;

    let flat = state.render_final_image().expect("final image");
    state.background_noise = 0.8;
    let grainy = state.render_final_image().expect("final image");

    let fill = image::Rgba([20, 20, 20, 255]);
    assert_eq!(
        *flat.get_pixel(2, 2),
        fill,
        "without noise the plain fill stays flat"
    );
    // A single pixel can land on a faint speckle, so scan the fill band: once
    // the slider is up, the background must not be uniform any more.
    let grained = (0..60).any(|x| *grainy.get_pixel(x, 2) != *flat.get_pixel(x, 2));
    assert!(grained, "the exported fill must carry visible grain");

    // The screenshot composites above the grain: the card stays clean, and the
    // grain must not shift the canvas size.
    assert_eq!(flat.dimensions(), grainy.dimensions());
    let card = (grainy.width() / 2, grainy.height() / 2);
    assert_eq!(
        *grainy.get_pixel(card.0, card.1),
        *flat.get_pixel(card.0, card.1)
    );
    assert_eq!(
        *grainy.get_pixel(card.0, card.1),
        image::Rgba([90, 90, 90, 255])
    );
}

#[test]
fn final_image_without_a_fill_never_grains_the_transparent_surround() {
    let image = RgbaImage::from_pixel(40, 30, image::Rgba([90, 90, 90, 255]));
    let mut state = EditorState::new(image);
    state.background_style = BackgroundStyle::None;
    state.background_corner_radius = 0.0;
    state.background_noise = 1.0;

    let out = state.render_final_image().expect("final image");

    assert_eq!(out.dimensions(), (40, 30));
    assert_eq!(*out.get_pixel(0, 0), image::Rgba([90, 90, 90, 255]));
}

#[test]
fn final_image_background_blur_softens_the_fill_and_keeps_grain_crisp() {
    // A hard-edged wallpaper makes the blur measurable.
    let path = std::env::temp_dir().join("apexshot-background-blur-fixture.png");
    let mut wallpaper = RgbaImage::new(140, 120);
    for y in 0..120 {
        for x in 0..140 {
            let value = if x < 70 { 0 } else { 255 };
            wallpaper.put_pixel(x, y, image::Rgba([value, value, value, 255]));
        }
    }
    wallpaper.save(&path).expect("fixture");

    let screenshot = RgbaImage::from_pixel(80, 60, image::Rgba([90, 90, 90, 255]));
    let mut state = EditorState::new(screenshot);
    state.background_style = BackgroundStyle::Wallpaper(path.clone());
    state.background_padding = 30.0;
    state.background_insert = 0.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;

    // Row 2 sits in the top padding band, so it is fill only.
    let row = |image: &RgbaImage| -> Vec<u8> {
        (0..image.width())
            .map(|x| image.get_pixel(x, 2)[0])
            .collect()
    };
    // Pixels between the two fill values: the width of the softened edge.
    let ramp = |values: &[u8]| {
        values
            .iter()
            .filter(|value| **value > 20 && **value < 235)
            .count()
    };
    let flat_run = |image: &RgbaImage| -> f64 {
        let values: Vec<f64> = (0..30)
            .map(|x| f64::from(image.get_pixel(x, 2)[0]))
            .collect();
        values
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .sum::<f64>()
            / (values.len() - 1) as f64
    };

    let sharp = state.render_final_image().expect("final image");
    state.background_blur = 1.0;
    let blurred = state.render_final_image().expect("final image");

    assert!(
        ramp(&row(&sharp)) <= 4,
        "the wallpaper edge stays hard without blur",
    );
    assert!(
        ramp(&row(&blurred)) > 12,
        "the Appearance blur must soften the fill's edge",
    );

    // The card composites above the blurred fill and is never softened.
    let card = (blurred.width() / 2, blurred.height() / 2);
    assert_eq!(
        *blurred.get_pixel(card.0, card.1),
        image::Rgba([90, 90, 90, 255])
    );

    // Grain is painted after the blur, so the fill keeps per-pixel speckle
    // instead of being smoothed into the blurred background.
    let blurred_flat = flat_run(&blurred);
    state.background_noise = 1.0;
    let grainy = state.render_final_image().expect("final image");
    let grainy_flat = flat_run(&grainy);

    assert!(
        blurred_flat < 2.0,
        "a blurred fill is smooth on its own, got {blurred_flat}",
    );
    assert!(
        grainy_flat > 4.0,
        "grain must stay crisp on top of the blur, got {grainy_flat}",
    );

    let _ = std::fs::remove_file(&path);
}

/// The static style carries the shared `VideoGradient` spec, so a custom
/// gradient exports as itself instead of falling back to a bundled preset
/// image (the bug this replaced).
#[test]
fn final_image_renders_a_gradient_background_from_its_spec() {
    use crate::recording::editor::model::{GradientStop, VideoGradient};

    let screenshot = RgbaImage::from_pixel(80, 60, image::Rgba([90, 90, 90, 255]));
    let mut state = EditorState::new(screenshot);
    state.background_style = BackgroundStyle::Gradient(VideoGradient {
        stops: vec![
            GradientStop::new(0.0, 255, 0, 0),
            GradientStop::new(1.0, 0, 0, 255),
        ],
        ..Default::default()
    });
    state.background_padding = 30.0;
    state.background_insert = 0.0;
    state.shadow_opacity = 0.0;
    state.background_corner_radius = 0.0;

    let out = state.render_final_image().expect("final image");
    // Row 2 is fill only (the top padding band). Angle 0 runs left-to-right,
    // so the band's left edge is the first stop and its right edge the last.
    let left = *out.get_pixel(1, 2);
    let right = *out.get_pixel(out.width() - 2, 2);
    assert!(
        left[0] > 200 && left[2] < 60,
        "the first stop should paint the left edge, got {left:?}",
    );
    assert!(
        right[2] > 200 && right[0] < 60,
        "the last stop should paint the right edge, got {right:?}",
    );
}

/// A Cast light layer survives the export snapshot with every field, and
/// the still export renders it, so the worker that owns the export sees the
/// same layer the editor does.
#[test]
fn scene_shadow_survives_the_export_snapshot() {
    use crate::recording::editor::model::{MotionSceneShadow, MotionSceneShadowPreset};

    let mut state = EditorState::new(RgbaImage::from_pixel(
        120,
        90,
        image::Rgba([200, 200, 200, 255]),
    ));
    state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
    state.background_padding = 30.0;
    state.shadow_opacity = 0.0;
    state.scene_shadow = MotionSceneShadow {
        preset: MotionSceneShadowPreset::Hug,
        opacity: 0.8,
        light: (0.3, 0.4),
    };

    let snapshot = state.export_snapshot()();
    assert_eq!(
        snapshot.scene_shadow, state.scene_shadow,
        "the export snapshot must carry the whole layer, not just the preset"
    );

    // The exported still shades its fill, so the layer is really painted and
    // not merely carried along.
    let out = state.render_final_image().expect("final image");
    let shaded =
        (0..out.height()).any(|y| (0..out.width()).any(|x| out.get_pixel(x, y).0[0] < 250));
    assert!(shaded, "the exported still must show the Cast light layer");
}

#[test]
fn centered_shadow_profiles_scale_with_the_card_and_follow_the_light() {
    use crate::recording::editor::model::{MotionSceneShadow, MotionSceneShadowPreset::*};
    for size in [200, 600] {
        let mut state = EditorState::new(RgbaImage::from_pixel(
            size,
            size,
            image::Rgba([0, 0, 0, 255]),
        ));
        state.background_style = BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
        state.background_padding = 120.0;
        state.background_insert = 0.0;
        for (preset, expected) in [(Spread, 0.15), (Hug, 0.0), (Adaptive, 0.10)] {
            state.scene_shadow = MotionSceneShadow {
                preset,
                opacity: 1.0,
                light: (0.0, 0.0),
            };
            state.sync_shadow_fields();
            let sample = |state: &EditorState| {
                let output = state.render_final_image().unwrap();
                let mid = output.height() / 2;
                let gap = (output.width() - size) / 2;
                let shade = |x| 1.0 - f64::from(output.get_pixel(x, mid)[0]) / 255.0;
                (
                    shade(gap - 1),
                    shade(output.width() - gap),
                    shade(gap - size * 15 / 100),
                )
            };
            let (left, right, tail) = sample(&state);
            assert!(
                (left - right).abs() < 0.015,
                "{preset:?} {size}: {left} vs {right}"
            );
            assert!((tail - expected).abs() < 0.04, "{preset:?} {size}: {tail}");
            state.scene_shadow.light = (1.0, 0.0);
            state.sync_shadow_fields();
            let (left, right, _) = sample(&state);
            assert!(
                left > right + 0.15,
                "{preset:?} must cast away from the light"
            );
        }
    }
}

/// Writes one PNG per shadow style and light position so the cast can be
/// judged on screen. Always passes; `APEXSHOT_SCENE_SHADOW_OUTPUT` changes the
/// directory.
#[test]
fn dump_scene_shadow_styles() {
    use crate::recording::editor::model::{MotionSceneShadow, MotionSceneShadowPreset};

    let output = std::env::var_os("APEXSHOT_SCENE_SHADOW_OUTPUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp/opencode"));
    std::fs::create_dir_all(&output).expect("sample output directory");

    let mut image = RgbaImage::new(1000, 600);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let t = x as f32 / 999.0;
        let u = y as f32 / 599.0;
        *pixel = image::Rgba([
            (120.0 + 110.0 * t) as u8,
            (60.0 + 60.0 * u) as u8,
            (30.0 + 40.0 * t) as u8,
            255,
        ]);
    }

    for preset in MotionSceneShadowPreset::ALL {
        for (name, light) in [
            ("center", (0.0, 0.0)),
            ("light-br", (0.7, 0.7)),
            ("light-tl", (-0.7, -0.7)),
        ] {
            let mut state = EditorState::new(image.clone());
            state.background_style = crate::capture::editor::types::BackgroundStyle::PlainColor(
                crate::capture::editor::types::DrawColor::new(0.98, 0.5, 0.16, 1.0),
            );
            state.background_padding = 40.0;
            state.background_corner_radius = 14.0;
            state.scene_shadow = MotionSceneShadow {
                preset,
                opacity: 1.0,
                light,
            };
            state.sync_shadow_fields();

            let still = state.render_final_image().expect("still renders");
            let label = format!("shadow-{:?}-{name}.png", preset).to_lowercase();
            still
                .save(output.join(label))
                .expect("shadow sample writes");
        }
    }
}

#[test]
fn a_pose_alone_still_carries_the_studio_preview_mark() {
    let mut state = EditorState::new(RgbaImage::new(320, 200));
    assert!(!state.needs_studio_preview_mark());

    // The export gates a moved or tilted card, so the preview must mark it
    // even with no frame, border, or shadow.
    state.static_image_transform.pos_x = -0.33;
    assert!(!state.uses_studio_style());
    assert!(state.needs_studio_preview_mark());
    assert!(state.studio_capabilities().static_presentation);
}
