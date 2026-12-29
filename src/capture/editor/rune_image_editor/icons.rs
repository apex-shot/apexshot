//! Line icons drawn as vector shapes, so the Rune editor does not depend on
//! GTK's icon theme.

use rune::{canvas, Color, El, LineCap, Shape};

#[derive(Clone, Copy)]
pub(super) enum Icon {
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
    Plus,
    Minus,
}

pub(super) fn icon(kind: Icon, size: f32, color: Color) -> El {
    canvas(shape(kind, color)).size(size, size)
}

fn shape(kind: Icon, color: Color) -> Shape {
    let stroke = |d: &str| {
        Shape::new()
            .stroke_svg(d, 1.75, LineCap::Round, color)
            .view_box(24.0, 24.0)
    };
    let fill = |d: &str| Shape::new().fill_svg(d, color).view_box(24.0, 24.0);
    match kind {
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
        Icon::Plus => stroke("M12 5v14M5 12h14"),
        Icon::Minus => stroke("M5 12h14"),
    }
}
