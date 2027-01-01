//! Line icons drawn as vector shapes, so the Rune editor does not depend on
//! GTK's icon theme.

use std::cell::RefCell;
use std::collections::HashMap;

use gtk4::{gdk_pixbuf, gio, glib, prelude::*};
use rune::{canvas, el, Color, El, LineCap, Pixels, Shape, SurfaceFit};

use crate::capture::editor::window::{font_previews, icon_names};
use crate::recording::editor::model::MotionTextAnimation;

pub(super) fn effect(effect: MotionTextAnimation, t: &super::theme::Theme) -> El {
    thread_local! {
        static GLYPHS: RefCell<HashMap<(u8, bool), Pixels>> = RefCell::default();
    }
    let light = t.bg == Color::WHITE;
    let key = (effect as u8, light);
    let pixels = GLYPHS.with(|cache| {
        if let Some(pixels) = cache.borrow().get(&key) {
            return Some(pixels.clone());
        }
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 48, 48).ok()?;
        let cr = cairo::Context::new(&surface).ok()?;
        cr.scale(2.0, 2.0);
        let ink = if light { 0.14 } else { 0.94 };
        font_previews::paint_text_effect_glyph(
            &cr,
            effect,
            12.0,
            12.0,
            22.0,
            gtk4::gdk::RGBA::new(ink, ink, ink, 1.0),
        );
        drop(cr);
        let stride = surface.stride() as usize;
        let image = crate::capture::editor::render::cairo_argb_to_rgba_image(
            48,
            48,
            stride,
            surface.data().ok()?.as_ref(),
        );
        let pixels = Pixels::from_rgba(48, 48, image.into_raw());
        cache.borrow_mut().insert(key, pixels.clone());
        Some(pixels)
    });
    match pixels {
        Some(pixels) => el()
            .size(24.0, 24.0)
            .pixels_fit(&pixels, SurfaceFit::Fit)
            .inert(),
        None => icon(Icon::Motion, 24.0, t.text),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Icon {
    Motion,
    Warning,
    Success,
    Info,
    AlignLeft,
    AlignCenter,
    AlignRight,
    AlignStart,
    Horizontal,
    AlignEnd,
    TextEnter,
    Emphasis,
    TextExit,
    Italic,
    Shadow,
    Enter,
    Exit,
    MotionText,
    Canvas,
    Select,
    Crop,
    Pencil,
    Marker,
    Arrow,
    Line,
    Box,
    Circle,
    Text,
    Number,
    Obfuscate,
    Focus,
    Background,
    Undo,
    Redo,
    Trash,
    Share,
    Copy,
    Minimize,
    Maximize,
    Close,
    Reset,
    Check,
    ChevronDown,
    ChevronUp,
    ChevronLeft,
    Plus,
    Minus,
    Zoom,
    Tilt,
    Export,
    ShareNodes,
    CopyFilled,
    Eyedropper,
    TextField,
    Image,
    Duplicate,
    CopyClip,
    Cut,
    Paste,
    Eye,
    EyeOff,
    DrawMask,
    Search,
    TextScan,
    Speaker,
    SpeakerOff,
    Webcam,
}

/// The icon the GTK editor uses for the same control, where it packages one.
fn packaged(kind: Icon) -> Option<&'static str> {
    use icon_names::custom;
    Some(match kind {
        Icon::Select => custom::SELECT_MODE_SYMBOLIC,
        Icon::Crop => custom::CROP_SYMBOLIC,
        Icon::Pencil => custom::PENCIL_SYMBOLIC,
        Icon::Marker => custom::MARKER_SYMBOLIC,
        Icon::Arrow => custom::ARROW2_TOP_RIGHT_SYMBOLIC,
        Icon::Line => custom::FUNCTION_LINEAR_SYMBOLIC,
        Icon::Box => custom::SQUARE_OUTLINE_THIN_SYMBOLIC,
        Icon::Circle => custom::CIRCLE_OUTLINE_THIN_SYMBOLIC,
        Icon::Text => custom::FONT_X_GENERIC_SYMBOLIC,
        Icon::Number => icon_names::NUMBER_CIRCLE_1_REGULAR,
        Icon::Obfuscate => custom::BLUR_ALT_SYMBOLIC,
        Icon::Focus => custom::BACKGROUND_APP_RECTANGULAR_SYMBOLIC,
        Icon::Undo => custom::EDIT_UNDO_SYMBOLIC,
        Icon::Redo => custom::EDIT_UNDO_RTL_SYMBOLIC,
        Icon::Trash => custom::USER_TRASH_SYMBOLIC,
        Icon::CopyFilled => custom::COPY_SYMBOLIC,
        Icon::Eyedropper => custom::PIPETTE_SYMBOLIC,
        Icon::Check => custom::CHECK_SYMBOLIC,
        Icon::ChevronDown => icon_names::CHEVRON_DOWN_REGULAR,
        Icon::Close => icon_names::DISMISS_REGULAR,
        Icon::Duplicate => icon_names::shipped::COPY_ARROW_RIGHT_REGULAR,
        Icon::CopyClip => icon_names::shipped::COPY_REGULAR,
        Icon::Cut => icon_names::shipped::CUT_REGULAR,
        Icon::Paste => icon_names::shipped::CLIPBOARD_PASTE_REGULAR,
        Icon::Eye => icon_names::shipped::EYE_REGULAR,
        Icon::EyeOff => icon_names::shipped::EYE_OFF_REGULAR,
        Icon::DrawMask => icon_names::DRAW_LINE,
        Icon::Search => custom::SEARCH,
        Icon::TextScan => icon_names::TEXT_T_REGULAR,
        _ => return None,
    })
}

/// Device pixels per logical point in the rasterized icons.
const DENSITY: f32 = 2.0;

/// Finds `name` in the icon bundle compiled into the app.
fn bundled_svg(name: &str) -> Option<glib::Bytes> {
    thread_local! {
        static FILES: HashMap<String, String> = {
            let mut files = HashMap::new();
            let data = glib::Bytes::from_static(icon_names::GRESOURCE_BYTES);
            if let Ok(resource) = gio::Resource::from_data(&data) {
                gio::resources_register(&resource);
            }
            let mut folders = vec![icon_names::RESOURCE_PREFIX.to_string()];
            while let Some(folder) = folders.pop() {
                let Ok(children) =
                    gio::resources_enumerate_children(&folder, gio::ResourceLookupFlags::NONE)
                else {
                    continue;
                };
                for child in children {
                    let path = format!("{}/{child}", folder.trim_end_matches('/'));
                    match child.strip_suffix('/') {
                        Some(_) => folders.push(path),
                        None => {
                            let stem = child.trim_end_matches(".svg");
                            files.insert(stem.to_string(), path);
                        }
                    }
                }
            }
            files
        };
    }
    let path = FILES.with(|files| {
        files
            .get(name)
            .or_else(|| files.get(&format!("{name}-symbolic")))
            .cloned()
    })?;
    gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE).ok()
}

/// A symbolic icon painted in one colour: the SVG supplies only its coverage.
fn rasterize(name: &str, edge: i32, color: [u8; 4]) -> Option<Pixels> {
    let svg = bundled_svg(name)?;
    let loader = gdk_pixbuf::PixbufLoader::new();
    loader.set_size(edge, edge);
    loader.write(&svg).ok()?;
    loader.close().ok()?;
    let pixbuf = loader.pixbuf()?;
    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let (stride, channels) = (pixbuf.rowstride() as usize, pixbuf.n_channels() as usize);
    let bytes = pixbuf.read_pixel_bytes();
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let coverage = if channels == 4 {
                bytes[y * stride + x * channels + 3]
            } else {
                255
            };
            let alpha = u16::from(coverage) * u16::from(color[3]) / 255;
            rgba.extend_from_slice(&[color[0], color[1], color[2], alpha as u8]);
        }
    }
    Some(Pixels::from_rgba(width as u32, height as u32, rgba))
}

fn raster(name: &'static str, size: f32, color: Color) -> Option<Pixels> {
    type Key = (&'static str, i32, [u8; 4]);
    thread_local! {
        static CACHE: RefCell<HashMap<Key, Pixels>> = RefCell::default();
    }
    let edge = (size * DENSITY).round() as i32;
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    // Rune colours are linear light; pixels are stored sRGB-encoded.
    let encode = |v: f32| {
        byte(if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        })
    };
    let color = [
        encode(color.r),
        encode(color.g),
        encode(color.b),
        byte(color.a),
    ];
    let key = (name, edge, color);
    if let Some(pixels) = CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Some(pixels);
    }
    let pixels = rasterize(name, edge, color)?;
    CACHE.with(|cache| cache.borrow_mut().insert(key, pixels.clone()));
    Some(pixels)
}

pub(crate) fn icon(kind: Icon, size: f32, color: Color) -> El {
    match packaged(kind).and_then(|name| raster(name, size, color)) {
        Some(pixels) => el()
            .size(size, size)
            .pixels_fit(&pixels, SurfaceFit::Fit)
            .inert(),
        None => canvas(shape(kind, color)).size(size, size),
    }
}

fn shape(kind: Icon, color: Color) -> Shape {
    let stroke = |d: &str| {
        Shape::new()
            .stroke_svg(d, 1.75, LineCap::Round, color)
            .view_box(24.0, 24.0)
    };
    let fill = |d: &str| Shape::new().fill_svg(d, color).view_box(24.0, 24.0);
    match kind {
        Icon::Motion => stroke("M8 18.5a2.7 2.7 0 1 1-5.4 0 2.7 2.7 0 1 1 5.4 0M21.4 5.4a2.7 2.7 0 1 1-5.4 0 2.7 2.7 0 1 1 5.4 0M7.2 16.8C14.7 15.2 9.3 8.8 16.8 7.2"),
        Icon::TextEnter => stroke("M3 8V5H15V8M9 5V19M6 19H12M19 3V21M17 3H21M17 21H21"),
        Icon::Emphasis => stroke("M1.5 12H6.7L10 4L14 20L17.3 12H22.5"),
        Icon::TextExit => stroke("M10.7 4H4V20H10.7M8.7 12H21M16.7 7.3L21.3 12L16.7 16.7"),
        Icon::AlignLeft => stroke("M3 5H21M3 10H15M3 15H21M3 20H12"),
        Icon::AlignCenter => stroke("M3 5H21M6 10H18M3 15H21M7 20H17"),
        Icon::AlignRight => stroke("M3 5H21M9 10H21M3 15H21M12 20H21"),
        Icon::AlignStart => stroke("M2 5H22M6 9V16M12 9V19M18 9V14"),
        Icon::Horizontal => stroke("M5 8H19M5 12H19M8 16H16"),
        Icon::AlignEnd => stroke("M2 19H22M6 15V8M12 15V5M18 15V10"),
        Icon::Italic => stroke("M10 4h9M5 20h9M15 4L9 20"),
        Icon::Shadow => stroke("M3 17L9 4l6 13M5 13h8M12 20h9L15 7"),
        Icon::Enter => stroke("M10 3.3H2.7V20.7H10M8.7 12H22M17.3 7.3L22 12L17.3 16.7"),
        Icon::Exit => stroke("M14 3.3H21.3V20.7H14M2 12H15.3M10.6 7.3L15.3 12L10.6 16.7"),
        Icon::MotionText => stroke("M4 8.5V5.3H20V8.5M12 5.3V18.7M8.3 18.7H15.7"),
        Icon::Canvas => stroke("M3.3 14V6.7Q3.3 3.3 6.7 3.3H15.3M10 8H18Q20.7 8 20.7 10.7V16.7Q20.7 19.4 18 19.4H10Q7.3 19.4 7.3 16.7V10.7Q7.3 8 10 8Z"),
        Icon::Warning => stroke("M12 3l10 18H2zM12 10v5M12 18h.01"),
        Icon::Success => stroke("M12 3a9 9 0 100 18 9 9 0 000-18zM8 12l3 3 5-6"),
        Icon::Info => stroke("M12 3a9 9 0 100 18 9 9 0 000-18zM12 11v6M12 7h.01"),
        Icon::Select => fill("M5 3l14 8-6 1.5L10 20z"),
        Icon::Crop => stroke("M6 2v16h16M2 6h16v16"),
        Icon::Pencil => stroke("M4 20l4-1 11-11-3-3L5 16zM14 5l3 3"),
        Icon::Marker => stroke("M9 15l-4 4h4l9-9-3-3-6 6zM13 7l3 3M4 21h16"),
        Icon::Arrow => stroke("M5 19L19 5M11 5h8v8"),
        Icon::Line => stroke("M5 19L19 5"),
        Icon::Box => stroke("M4 5h16v14H4z"),
        Icon::Circle => stroke("M12 3a9 9 0 100 18 9 9 0 000-18z"),
        Icon::Text => stroke("M6 19L12 5l6 14M9 14h6"),
        Icon::Number => stroke("M12 3a9 9 0 100 18 9 9 0 000-18zM12 8v8M10 10l2-2"),
        Icon::Obfuscate => {
            stroke("M4 12c2-3 5-4 8-4s6 1 8 4c-2 3-5 4-8 4s-6-1-8-4zM12 9a3 3 0 100 6 3 3 0 000-6z")
        }
        Icon::Focus => {
            stroke("M4 8V4h4M16 4h4v4M20 16v4h-4M8 20H4v-4M12 8a4 4 0 100 8 4 4 0 000-8z")
        }
        Icon::Background => stroke("M4 5h16v14H4zM4 15l5-5 4 4 3-3 4 4"),
        Icon::Undo => stroke("M9 14L4 9l5-5M4 9h10a6 6 0 010 12h-3"),
        Icon::Redo => stroke("M15 14l5-5-5-5M20 9H10a6 6 0 000 12h3"),
        Icon::Trash => stroke("M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6"),
        Icon::Share => stroke("M12 16V4M7 9l5-5 5 5M5 20h14"),
        Icon::Copy => stroke("M8 8h11v11H8zM5 16V5h11"),
        Icon::Minimize => stroke("M5 12h14"),
        Icon::Maximize => stroke("M6 6h12v12H6z"),
        Icon::Close => stroke("M6 6l12 12M18 6L6 18"),
        Icon::Reset => stroke("M4 12a8 8 0 111.8 5M4 12V7M4 12h5"),
        Icon::Check => stroke("M5 12l5 5L20 7"),
        Icon::ChevronDown => stroke("M6 9l6 6 6-6"),
        Icon::ChevronUp => stroke("M6 15l6-6 6 6"),
        Icon::ChevronLeft => stroke("M15 6l-6 6 6 6"),
        Icon::Plus => stroke("M12 5v14M5 12h14"),
        Icon::Minus => stroke("M5 12h14"),
        Icon::Export => stroke("M12 15V3M8 7l4-4 4 4M7 10H5v11h14V10h-2"),
        Icon::ShareNodes => stroke(
            "M5 9a3 3 0 100 6 3 3 0 000-6zM18 2a3 3 0 100 6 3 3 0 000-6zM18 16a3 3 0 100 6 3 3 0 000-6zM8 11l7-4M8 13l7 4",
        ),
        Icon::CopyFilled => fill(
            "M5 3h9a2 2 0 012 2v1H9a3 3 0 00-3 3v7H5a2 2 0 01-2-2V5a2 2 0 012-2zM10 8h9a2 2 0 012 2v9a2 2 0 01-2 2h-9a2 2 0 01-2-2v-9a2 2 0 012-2z",
        ),
        Icon::Eyedropper => stroke(
            "M13 7l4 4M15 9l-9 9-3 3 1-4 9-10M14 6l3-3a2.8 2.8 0 014 4l-3 3",
        ),
        Icon::TextField => stroke("M3 19L8.5 5 14 19M5 14h7M20 4v16"),
        Icon::Image => stroke("M5 4h14a2 2 0 012 2v12a2 2 0 01-2 2H5a2 2 0 01-2-2V6a2 2 0 012-2zM4 18l6-6 4 4 3-3 4 4M15.5 8.5h.01"),
        Icon::Webcam => stroke("M12 3a7 7 0 100 14 7 7 0 000-14zM12 7.5a2.5 2.5 0 100 5 2.5 2.5 0 000-5zM6 21h12M12 17v4"),
        Icon::Zoom => stroke("M10 2a8 8 0 100 16 8 8 0 000-16zM16 16l6 6M7 10h6M10 7v6"),
        Icon::Tilt => stroke(
            "M12 2a10 10 0 100 20 10 10 0 000-20zM12 2c-5 4-5 16 0 20M2 12c5 3.5 15 3.5 20 0",
        ),
        Icon::Duplicate => stroke("M8 8h11v11H8zM5 16V5h11M13.5 11v5M11 13.5h5"),
        Icon::CopyClip => stroke("M8 8h11v11H8zM5 16V5h11"),
        Icon::Cut => stroke("M6 4l12 13M18 4L6 17M6 17a2 2 0 100 4 2 2 0 000-4zM18 17a2 2 0 100 4 2 2 0 000-4z"),
        Icon::Paste => stroke("M9 4h6v3H9zM9 5H6v15h12V5h-3"),
        Icon::Eye => stroke("M2 12c3-5 6-6 10-6s7 1 10 6c-3 5-6 6-10 6s-7-1-10-6zM12 9a3 3 0 100 6 3 3 0 000-6z"),
        Icon::EyeOff => stroke("M2 12c3-5 6-6 10-6s7 1 10 6c-3 5-6 6-10 6s-7-1-10-6zM4 4l16 16"),
        Icon::DrawMask => stroke("M4 20l4-1 11-11-3-3L5 16zM4 22h16"),
        Icon::Search => stroke("M10 2a8 8 0 100 16 8 8 0 000-16zM16 16l6 6"),
        Icon::TextScan => stroke("M5 6V4h14v2M12 4v16M9 20h6"),
        // Desktop themes supply these two in the other editor.
        Icon::Speaker => stroke("M4 9v6h4l5 4V5L8 9zM16.5 9a4 4 0 010 6M19 6.5a8 8 0 010 11"),
        Icon::SpeakerOff => stroke("M4 9v6h4l5 4V5L8 9zM16.5 9.5l5 5M21.5 9.5l-5 5"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_packaged_icon_rasterizes_from_the_app_bundle() {
        for kind in [
            Icon::Select,
            Icon::Crop,
            Icon::Pencil,
            Icon::Marker,
            Icon::Arrow,
            Icon::Line,
            Icon::Box,
            Icon::Circle,
            Icon::Text,
            Icon::Number,
            Icon::Obfuscate,
            Icon::Focus,
            Icon::Undo,
            Icon::Redo,
            Icon::Trash,
            Icon::CopyFilled,
            Icon::Eyedropper,
            Icon::Check,
            Icon::ChevronDown,
            Icon::Close,
        ] {
            let name = packaged(kind).expect("a packaged icon");
            let pixels = rasterize(name, 32, [255; 4]).unwrap_or_else(|| panic!("{name}"));
            let (_, _, rgba) = pixels.to_rgba().expect("pixels");
            assert!(rgba.chunks(4).any(|pixel| pixel[3] > 0), "{name} is blank");
        }
    }
}
