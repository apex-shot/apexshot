//! The editors' line icons, drawn as vectors.

use std::cell::RefCell;
use std::collections::HashMap;

use rune::{canvas, el, Color, El, LineCap, LineJoin, Pixels, Shape, StrokeStyle, SurfaceFit};

use crate::capture::editor::window::font_previews;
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
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Trim,
}

/// `kind` as Settings and History draw their icons: Lucide's line art (ISC, see
/// `data/icons/LICENSE-LUCIDE.txt`) with round ends on its 24-point grid.
pub(crate) fn icon(kind: Icon, size: f32, color: Color) -> El {
    // Stroke widths are screen points, whatever the view box.
    let width = (size * 0.09).clamp(1.2, 2.0);
    let style = StrokeStyle::new()
        .with_cap(LineCap::Round)
        .with_join(LineJoin::Round);
    let shape = paths(kind).iter().fold(Shape::new(), |shape, path| {
        shape.stroke_svg_styled(path, width, &style, color)
    });
    canvas(shape.view_box(24.0, 24.0)).size(size, size).inert()
}

fn paths(kind: Icon) -> &'static [&'static str] {
    match kind {
        Icon::Motion => &[
            "M17 5a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
            "M3 19a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
            "M5 17A12 12 0 0 1 17 5",
        ],
        Icon::Warning => &[
            "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3",
            "M12 9v4",
            "M12 17h.01",
        ],
        Icon::Success => &[
            "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z",
            "m9 12 2 2 4-4",
        ],
        Icon::Info => &[
            "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z",
            "M12 16v-4",
            "M12 8h.01",
        ],
        Icon::AlignLeft => &[
            "M21 5H3",
            "M15 12H3",
            "M17 19H3",
        ],
        Icon::AlignCenter => &[
            "M21 5H3",
            "M17 12H7",
            "M19 19H5",
        ],
        Icon::AlignRight => &[
            "M21 5H3",
            "M21 12H9",
            "M21 19H7",
        ],
        Icon::AlignStart => &[
            "M6 6h2a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-2a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2Z",
            "M16 6h2a2 2 0 0 1 2 2v5a2 2 0 0 1 -2 2h-2a2 2 0 0 1 -2 -2v-5a2 2 0 0 1 2 -2Z",
            "M22 2H2",
        ],
        Icon::Horizontal => &[
            "M2 12h20",
            "M10 16v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-4",
            "M10 8V4a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v4",
            "M20 16v1a2 2 0 0 1-2 2h-2a2 2 0 0 1-2-2v-1",
            "M14 8V7c0-1.1.9-2 2-2h2a2 2 0 0 1 2 2v1",
        ],
        Icon::AlignEnd => &[
            "M6 2h2a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-2a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2Z",
            "M16 9h2a2 2 0 0 1 2 2v5a2 2 0 0 1 -2 2h-2a2 2 0 0 1 -2 -2v-5a2 2 0 0 1 2 -2Z",
            "M22 22H2",
        ],
        Icon::TextEnter => &[
            "M17 22h-1a4 4 0 0 1-4-4V6a4 4 0 0 1 4-4h1",
            "M7 22h1a4 4 0 0 0 4-4v-1",
            "M7 2h1a4 4 0 0 1 4 4v1",
        ],
        Icon::Emphasis => &[
            "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2",
        ],
        Icon::TextExit => &[
            "m16 17 5-5-5-5",
            "M21 12H9",
            "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4",
        ],
        Icon::Italic => &[
            "M19 4L10 4",
            "M14 20L5 20",
            "M15 4L9 20",
        ],
        Icon::Shadow => &[
            "M14 16.5a.5.5 0 0 0 .5.5h.5a2 2 0 0 1 0 4H9a2 2 0 0 1 0-4h.5a.5.5 0 0 0 .5-.5v-9a.5.5 0 0 0-.5-.5h-3a.5.5 0 0 0-.5.5V8a2 2 0 0 1-4 0V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v3a2 2 0 0 1-4 0v-.5a.5.5 0 0 0-.5-.5h-3a.5.5 0 0 0-.5.5Z",
        ],
        Icon::Enter => &[
            "m16 17 5-5-5-5",
            "M21 12H9",
            "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4",
        ],
        Icon::Exit => &[
            "m10 17 5-5-5-5",
            "M15 12H3",
            "M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4",
        ],
        Icon::MotionText => &[
            "M12 4v16",
            "M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2",
            "M9 20h6",
        ],
        Icon::Canvas => &[
            "M22 6L2 6",
            "M22 18L2 18",
            "M6 2L6 22",
            "M18 2L18 22",
        ],
        Icon::Select => &[
            "M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435l-1.579 6.126a.5.5 0 0 1-.947.063z",
        ],
        Icon::Crop => &[
            "M6 2v14a2 2 0 0 0 2 2h14",
            "M18 22V8a2 2 0 0 0-2-2H2",
        ],
        Icon::Pencil => &[
            "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z",
            "m15 5 4 4",
        ],
        Icon::Marker => &[
            "m9 11-6 6v3h9l3-3",
            "m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4",
        ],
        Icon::Arrow => &[
            "M13 5H19V11",
            "M19 5L5 19",
        ],
        Icon::Line => &[
            "M22 2 2 22",
        ],
        Icon::Box => &[
            "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2Z",
        ],
        Icon::Circle => &[
            "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z",
        ],
        Icon::Text => &[
            "M12 4v16",
            "M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2",
            "M9 20h6",
        ],
        Icon::Number => &[
            "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z",
            "M10.5 9.5L12.5 8v8",
        ],
        Icon::Obfuscate => &[
            "M12 22a7 7 0 0 0 7-7c0-2-1-3.9-3-5.5s-3.5-4-4-6.5c-.5 2.5-2 4.9-4 6.5C6 11.1 5 13 5 15a7 7 0 0 0 7 7z",
        ],
        Icon::Focus => &[
            "M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M3 7V5a2 2 0 0 1 2-2h2",
            "M17 3h2a2 2 0 0 1 2 2v2",
            "M21 17v2a2 2 0 0 1-2 2h-2",
            "M7 21H5a2 2 0 0 1-2-2v-2",
        ],
        Icon::Background => &[
            "M12 17v4",
            "M8 21h8",
            "m9 17 6.1-6.1a2 2 0 0 1 2.81.01L22 15",
            "M6 9a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
            "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2Z",
        ],
        Icon::Undo => &[
            "M9 14 4 9l5-5",
            "M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11",
        ],
        Icon::Redo => &[
            "m15 14 5-5-5-5",
            "M20 9H9.5A5.5 5.5 0 0 0 4 14.5A5.5 5.5 0 0 0 9.5 20H13",
        ],
        Icon::Trash => &[
            "M10 11v6",
            "M14 11v6",
            "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6",
            "M3 6h18",
            "M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
        ],
        Icon::Share => &[
            "M12 3v12",
            "m17 8-5-5-5 5",
            "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4",
        ],
        Icon::Copy => &[
            "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2Z",
            "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
        ],
        Icon::Minimize => &[
            "M5 12h14",
        ],
        Icon::Maximize => &[
            "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2Z",
        ],
        Icon::Close => &[
            "M18 6 6 18",
            "m6 6 12 12",
        ],
        Icon::Reset => &[
            "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8",
            "M3 3v5h5",
        ],
        Icon::Check => &[
            "M20 6 9 17l-5-5",
        ],
        Icon::ChevronDown => &[
            "m6 9 6 6 6-6",
        ],
        Icon::ChevronUp => &[
            "m18 15-6-6-6 6",
        ],
        Icon::ChevronLeft => &[
            "m15 18-6-6 6-6",
        ],
        Icon::Plus => &[
            "M5 12h14",
            "M12 5v14",
        ],
        Icon::Minus => &[
            "M5 12h14",
        ],
        Icon::Zoom => &[
            "M3 11a8 8 0 1 0 16 0a8 8 0 1 0 -16 0Z",
            "M21 21L16.65 16.65",
            "M11 8L11 14",
            "M8 11L14 11",
        ],
        Icon::Tilt => &[
            "M16.466 7.5C15.643 4.237 13.952 2 12 2 9.239 2 7 6.477 7 12s2.239 10 5 10c.342 0 .677-.069 1-.2",
            "m15.194 13.707 3.814 1.86-1.86 3.814",
            "M19 15.57c-1.804.885-4.274 1.43-7 1.43-5.523 0-10-2.239-10-5s4.477-5 10-5c4.838 0 8.873 1.718 9.8 4",
        ],
        Icon::Export => &[
            "M12 2v13",
            "m16 6-4-4-4 4",
            "M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8",
        ],
        Icon::ShareNodes => &[
            "M15 5a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M3 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M15 19a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M8.59 13.51L15.42 17.49",
            "M15.41 6.51L8.59 10.49",
        ],
        Icon::CopyFilled => &[
            "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2Z",
            "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
        ],
        Icon::Eyedropper => &[
            "m12 9-8.414 8.414A2 2 0 0 0 3 18.828v1.344a2 2 0 0 1-.586 1.414A2 2 0 0 1 3.828 21h1.344a2 2 0 0 0 1.414-.586L15 12",
            "m18 9 .4.4a1 1 0 1 1-3 3l-3.8-3.8a1 1 0 1 1 3-3l.4.4 3.4-3.4a1 1 0 1 1 3 3z",
            "m2 22 .414-.414",
        ],
        Icon::TextField => &[
            "M12 20h-1a2 2 0 0 1-2-2 2 2 0 0 1-2 2H6",
            "M13 8h7a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2h-7",
            "M5 16H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2h1",
            "M6 4h1a2 2 0 0 1 2 2 2 2 0 0 1 2-2h1",
            "M9 6v12",
        ],
        Icon::Image => &[
            "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2Z",
            "M7 9a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
            "m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21",
        ],
        Icon::Duplicate => &[
            "M15 12L15 18",
            "M12 15L18 15",
            "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2Z",
            "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
        ],
        Icon::CopyClip => &[
            "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2Z",
            "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
        ],
        Icon::Cut => &[
            "M3 6a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M8.12 8.12 12 12",
            "M20 4 8.12 15.88",
            "M3 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M14.8 14.8 20 20",
        ],
        Icon::Paste => &[
            "M11 14h10",
            "M16 4h2a2 2 0 0 1 2 2v1.344",
            "m17 18 4-4-4-4",
            "M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 1.793-1.113",
            "M9 2h6a1 1 0 0 1 1 1v2a1 1 0 0 1 -1 1h-6a1 1 0 0 1 -1 -1v-2a1 1 0 0 1 1 -1Z",
        ],
        Icon::Eye => &[
            "M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0",
            "M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
        ],
        Icon::EyeOff => &[
            "M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49",
            "M14.084 14.158a3 3 0 0 1-4.242-4.242",
            "M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143",
            "m2 2 20 20",
        ],
        Icon::DrawMask => &[
            "M13 21h8",
            "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z",
        ],
        Icon::Search => &[
            "m21 21-4.34-4.34",
            "M3 11a8 8 0 1 0 16 0a8 8 0 1 0 -16 0Z",
        ],
        Icon::TextScan => &[
            "M3 7V5a2 2 0 0 1 2-2h2",
            "M17 3h2a2 2 0 0 1 2 2v2",
            "M21 17v2a2 2 0 0 1-2 2h-2",
            "M7 21H5a2 2 0 0 1-2-2v-2",
            "M7 8h8",
            "M7 12h10",
            "M7 16h6",
        ],
        Icon::Speaker => &[
            "M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z",
            "M16 9a5 5 0 0 1 0 6",
            "M19.364 18.364a9 9 0 0 0 0-12.728",
        ],
        Icon::SpeakerOff => &[
            "M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z",
            "M22 9L16 15",
            "M16 9L22 15",
        ],
        Icon::Play => &[
            "M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z",
        ],
        Icon::Pause => &[
            "M15 3h3a1 1 0 0 1 1 1v16a1 1 0 0 1 -1 1h-3a1 1 0 0 1 -1 -1v-16a1 1 0 0 1 1 -1Z",
            "M6 3h3a1 1 0 0 1 1 1v16a1 1 0 0 1 -1 1h-3a1 1 0 0 1 -1 -1v-16a1 1 0 0 1 1 -1Z",
        ],
        Icon::SkipBack => &[
            "M17.971 4.285A2 2 0 0 1 21 6v12a2 2 0 0 1-3.029 1.715l-9.997-5.998a2 2 0 0 1-.003-3.432z",
            "M3 20V4",
        ],
        Icon::SkipForward => &[
            "M21 4v16",
            "M6.029 4.285A2 2 0 0 0 3 6v12a2 2 0 0 0 3.029 1.715l9.997-5.998a2 2 0 0 0 .003-3.432z",
        ],
        Icon::Trim => &[
            "M3 6a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M8.12 8.12 12 12",
            "M20 4 8.12 15.88",
            "M3 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M14.8 14.8 20 20",
        ],
        Icon::Webcam => &[
            "M4 10a8 8 0 1 0 16 0a8 8 0 1 0 -16 0Z",
            "M9 10a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
            "M7 22h10",
            "M12 22v-4",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_drawn_from_paths() {
        for kind in [
            Icon::Motion,
            Icon::Warning,
            Icon::Success,
            Icon::Info,
            Icon::AlignLeft,
            Icon::AlignCenter,
            Icon::AlignRight,
            Icon::AlignStart,
            Icon::Horizontal,
            Icon::AlignEnd,
            Icon::TextEnter,
            Icon::Emphasis,
            Icon::TextExit,
            Icon::Italic,
            Icon::Shadow,
            Icon::Enter,
            Icon::Exit,
            Icon::MotionText,
            Icon::Canvas,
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
            Icon::Background,
            Icon::Undo,
            Icon::Redo,
            Icon::Trash,
            Icon::Share,
            Icon::Copy,
            Icon::Minimize,
            Icon::Maximize,
            Icon::Close,
            Icon::Reset,
            Icon::Check,
            Icon::ChevronDown,
            Icon::ChevronUp,
            Icon::ChevronLeft,
            Icon::Plus,
            Icon::Minus,
            Icon::Zoom,
            Icon::Tilt,
            Icon::Export,
            Icon::ShareNodes,
            Icon::CopyFilled,
            Icon::Eyedropper,
            Icon::TextField,
            Icon::Image,
            Icon::Duplicate,
            Icon::CopyClip,
            Icon::Cut,
            Icon::Paste,
            Icon::Eye,
            Icon::EyeOff,
            Icon::DrawMask,
            Icon::Search,
            Icon::TextScan,
            Icon::Speaker,
            Icon::SpeakerOff,
            Icon::Play,
            Icon::Pause,
            Icon::SkipBack,
            Icon::SkipForward,
            Icon::Trim,
        ] {
            assert!(!paths(kind).is_empty());
            assert!(paths(kind).iter().all(|path| path.starts_with(['M', 'm'])));
        }
    }
}
