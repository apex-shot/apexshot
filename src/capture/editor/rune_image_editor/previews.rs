//! Sidebar previews for frame styles, shadows and watermark finishes. Each one
//! is drawn by the same renderer as the export, so a tile cannot drift from
//! what picking it does.

use image::{imageops, Rgba, RgbaImage};
use rune::Pixels;

use crate::capture::editor::state::EditorState;
use crate::capture::editor::types::{BackgroundStyle, DrawColor, FrameStyle};
use crate::capture::editor::window::motion_render::{paint_canvas_watermark, MotionStage};
use crate::recording::editor::model::{
    GradientKind, GradientStop, MotionSceneShadowPreset, MotionWatermark, VideoGradient,
    WatermarkMode, WatermarkStyle,
};

/// Logical size of the artwork inside a style or shadow tile.
pub(super) const ART_WIDTH: f32 = 46.0;
pub(super) const ART_HEIGHT: f32 = 32.0;
const DENSITY: u32 = 3;

pub(super) struct Previews {
    /// In `FrameStyle::ALL` order.
    pub frames: Vec<Pixels>,
    /// In `MotionSceneShadowPreset::ALL` order.
    pub shadows: Vec<Pixels>,
    /// In `WATERMARK_STYLES` order, light ink then dark ink.
    pub marks: [Vec<Pixels>; 2],
}

pub(super) const WATERMARK_STYLES: [(WatermarkStyle, &str); 4] = [
    (WatermarkStyle::Default, "Plain"),
    (WatermarkStyle::Shadow, "Shadow"),
    (WatermarkStyle::Glass, "Glass"),
    (WatermarkStyle::Badge, "Badge"),
];

/// Large enough that the cropped corner is scaled down, never up.
const SAMPLE_WIDTH: u32 = 960;
const SAMPLE_HEIGHT: u32 = 680;
/// Width of the cropped corner, as a share of the sample's width. Smaller
/// magnifies the edge.
const CLOSE_UP: f64 = 0.17;

/// A plain light card, standing in for the screenshot.
fn sample() -> RgbaImage {
    RgbaImage::from_pixel(SAMPLE_WIDTH, SAMPLE_HEIGHT, Rgba([246, 247, 250, 255]))
}

fn editor(fill: BackgroundStyle) -> EditorState {
    let mut editor = EditorState::new(sample());
    editor.background_style = fill;
    editor.background_padding = 70.0;
    editor.background_corner_radius = 30.0;
    editor
}

/// A two-colour wash, so the glass edges have something to bend.
fn wash() -> BackgroundStyle {
    BackgroundStyle::Gradient(
        VideoGradient {
            kind: GradientKind::Points,
            stops: vec![
                GradientStop::point(0.1, 0.2, 86, 104, 156),
                GradientStop::point(0.3, 0.9, 150, 134, 178),
                GradientStop::point(0.95, 0.6, 78, 92, 124),
            ],
            angle_degrees: 0.0,
            reversed: false,
        }
        .normalized(),
    )
}

/// The card's lower left corner, cropped from a render of `editor`.
fn corner(editor: &EditorState) -> Pixels {
    corner_at(editor, false)
}

/// The lower left corner, or the lower right one where a sheet drops.
fn corner_at(editor: &EditorState, right: bool) -> Pixels {
    let (width, height) = (ART_WIDTH as u32 * DENSITY, ART_HEIGHT as u32 * DENSITY);
    let Ok(image) = editor.render_final_image() else {
        return Pixels::new();
    };
    let card = editor
        .background_layout_for(&editor.working_image)
        .image_rect;
    // The offset sheet needs room to read as its own shape.
    let crop_w = f64::from(SAMPLE_WIDTH) * if right { CLOSE_UP * 1.7 } else { CLOSE_UP };
    let crop_h = crop_w * f64::from(ART_HEIGHT) / f64::from(ART_WIDTH);
    let left = if right {
        (card.x + card.width - crop_w * 0.66).max(0.0) as u32
    } else {
        (card.x - crop_w * 0.34).max(0.0) as u32
    };
    let top = (card.y + card.height - crop_h * 0.64).max(0.0) as u32;
    let crop = imageops::crop_imm(&image, left, top, crop_w as u32, crop_h as u32).to_image();
    let scaled = imageops::resize(&crop, width, height, imageops::FilterType::CatmullRom);
    Pixels::from_rgba(width, height, scaled.into_raw())
}

fn frame(style: FrameStyle) -> Pixels {
    let spec = style.spec();
    let mut editor = editor(wash());
    // The bands take their colour from the picture, so give them one.
    if style.is_band() {
        let tinted = RgbaImage::from_fn(SAMPLE_WIDTH, SAMPLE_HEIGHT, |x, y| {
            let t = (x as f32 / SAMPLE_WIDTH as f32 * 4.0).min(1.0);
            let low = y as f32 / SAMPLE_HEIGHT as f32;
            Rgba([
                250,
                (170.0 + 60.0 * t - 20.0 * low) as u8,
                (190.0 + 50.0 * t - 80.0 * low) as u8,
                255,
            ])
        });
        editor.base_image = std::sync::Arc::new(tinted);
        editor.working_image = std::sync::Arc::clone(&editor.base_image);
    }
    editor.frame_style = style;
    editor.border_thickness = spec.border_thickness;
    editor.border_color = spec.border_color;
    // A light fill, so a dark sheet reads against it.
    let drops_right = spec
        .backing1
        .is_some_and(|sheet| sheet.rotation_deg == 0.0 && sheet.offset_x > 0.0);
    if drops_right {
        editor.background_style =
            BackgroundStyle::PlainColor(DrawColor::new(0.80, 0.78, 0.88, 1.0));
    }
    corner_at(&editor, drops_right)
}

fn shadow(preset: MotionSceneShadowPreset) -> Pixels {
    let mut editor = editor(BackgroundStyle::PlainColor(DrawColor::new(
        0.72, 0.73, 0.77, 1.0,
    )));
    editor.scene_shadow.select_preset(preset);
    editor.sync_shadow_fields();
    corner(&editor)
}

fn watermark(style: WatermarkStyle, dark: bool) -> Pixels {
    let (width, height) = (ART_WIDTH as i32 * 3, ART_HEIGHT as i32 * 3);
    let Ok(mut surface) = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height) else {
        return Pixels::new();
    };
    {
        let Ok(context) = cairo::Context::new(&surface) else {
            return Pixels::new();
        };
        let base = if dark { 0.80 } else { 0.24 };
        context.set_source_rgb(base, base, base);
        let _ = context.paint();
        let mark = MotionWatermark {
            enabled: true,
            canvas: true,
            style,
            dark,
            text: "Aa".to_string(),
            mode: WatermarkMode::Text,
            position: (0.5, 0.5),
            inset: 0.0,
            size: 0.44,
            ..Default::default()
        };
        // The middle of a canvas 2.4 times the tile, so the mark reads.
        context.translate(f64::from(width) * -0.7, f64::from(height) * -0.7);
        let stage = MotionStage::frame(f64::from(width) * 2.4, f64::from(height) * 2.4);
        paint_canvas_watermark(&context, stage, &mark, None);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let Ok(data) = surface.data() else {
        return Pixels::new();
    };
    // Cairo stores BGRA on little-endian; the surface is opaque.
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    for row in data.chunks_exact(stride).take(height as usize) {
        for pixel in row[..width as usize * 4].chunks_exact(4) {
            bytes.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
    }
    Pixels::from_rgba(width as u32, height as u32, bytes)
}

pub(super) fn load() -> Previews {
    let marks = |dark| {
        WATERMARK_STYLES
            .iter()
            .map(|&(style, _)| watermark(style, dark))
            .collect()
    };
    Previews {
        frames: FrameStyle::OFFERED
            .iter()
            .map(|&style| frame(style))
            .collect(),
        shadows: MotionSceneShadowPreset::ALL
            .iter()
            .map(|&preset| shadow(preset))
            .collect(),
        marks: [marks(false), marks(true)],
    }
}
