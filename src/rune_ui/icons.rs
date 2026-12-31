//! The line icons of the Rune Settings and History windows, from Lucide (ISC,
//! see `data/icons/LICENSE-LUCIDE.txt`), drawn as vectors on their 24-point
//! grid.

use rune::{canvas, Color, El, LineCap, LineJoin, Shape, StrokeStyle};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
// Each window draws its own part of the set.
#[allow(dead_code)]
pub(crate) enum Glyph {
    Settings,
    Keyboard,
    Lock,
    PictureInPicture2,
    Video,
    Camera,
    PenTool,
    Cloud,
    ChartColumn,
    Clapperboard,
    SlidersHorizontal,
    Info,
    Search,
    Minus,
    X,
    ChevronDown,
    Check,
    TriangleAlert,
    RefreshCw,
    ArrowUpRight,
    LifeBuoy,
    MessageSquare,
    Globe,
    Heart,
    /// The app mark without its colour, as `assets/logo.svg` draws it.
    ApexShot,
    Play,
    Copy,
    Trash2,
    FolderOpen,
    Upload,
    SquarePen,
    Image,
    Link,
    Spline,
    ExternalLink,
}

impl Glyph {
    fn paths(self) -> &'static [&'static str] {
        match self {
            Self::Settings => SETTINGS,
            Self::Keyboard => KEYBOARD,
            Self::Lock => LOCK,
            Self::PictureInPicture2 => PICTURE_IN_PICTURE_2,
            Self::Video => VIDEO,
            Self::Camera => CAMERA,
            Self::PenTool => PEN_TOOL,
            Self::Cloud => CLOUD,
            Self::ChartColumn => CHART_COLUMN,
            Self::Clapperboard => CLAPPERBOARD,
            Self::SlidersHorizontal => SLIDERS_HORIZONTAL,
            Self::Info => INFO,
            Self::Search => SEARCH,
            Self::Minus => MINUS,
            Self::X => X,
            Self::ChevronDown => CHEVRON_DOWN,
            Self::Check => CHECK,
            Self::TriangleAlert => TRIANGLE_ALERT,
            Self::RefreshCw => REFRESH_CW,
            Self::ArrowUpRight => ARROW_UP_RIGHT,
            Self::LifeBuoy => LIFE_BUOY,
            Self::MessageSquare => MESSAGE_SQUARE,
            Self::Globe => GLOBE,
            Self::Heart => HEART,
            Self::ApexShot => APEXSHOT,
            Self::Play => PLAY,
            Self::Copy => COPY,
            Self::Trash2 => TRASH_2,
            Self::FolderOpen => FOLDER_OPEN,
            Self::Upload => UPLOAD,
            Self::SquarePen => SQUARE_PEN,
            Self::Image => IMAGE,
            Self::Link => LINK,
            Self::Spline => SPLINE,
            Self::ExternalLink => EXTERNAL_LINK,
        }
    }
}

fn round() -> StrokeStyle {
    StrokeStyle::new()
        .with_cap(LineCap::Round)
        .with_join(LineJoin::Round)
}

pub(crate) fn glyph(kind: Glyph, size: f32, color: Color) -> El {
    // Stroke widths are screen points, whatever the view box.
    let width = (size * 0.09).clamp(1.2, 2.0);
    let style = round();
    let shape = kind.paths().iter().fold(Shape::new(), |shape, path| {
        shape.stroke_svg_styled(path, width, &style, color)
    });
    canvas(shape.view_box(24.0, 24.0)).size(size, size).inert()
}

/// The app's own icon, as `data/icons/apexshot.svg` draws it.
#[cfg_attr(not(feature = "rune-settings"), allow(dead_code))]
pub(crate) fn app_icon(size: f32) -> El {
    let arch = Shape::new()
        .stroke_svg_styled(
            "M16 88C32 88 40 12 56 12C72 12 80 88 96 88",
            size * 14.0 / 112.0,
            &round(),
            Color::WHITE,
        )
        .view_box(112.0, 112.0);
    rune::el()
        .size(size, size)
        .radius(size * 24.0 / 112.0)
        .fill(Color::srgb(0xE95420))
        .child(canvas(arch).size(size, size))
        .inert()
}

const SETTINGS: &[&str] = &[
    "M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915",
    "M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
];
const LOCK: &[&str] = &[
    "M5 11h14a2 2 0 0 1 2 2v7a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-7a2 2 0 0 1 2 -2Z",
    "M7 11V7a5 5 0 0 1 10 0v4",
];
const KEYBOARD: &[&str] = &[
    "M10 8h.01",
    "M12 12h.01",
    "M14 8h.01",
    "M16 12h.01",
    "M18 8h.01",
    "M6 8h.01",
    "M7 16h10",
    "M8 12h.01",
    "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2Z",
];
const PICTURE_IN_PICTURE_2: &[&str] = &[
    "M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10c0 1.1.9 2 2 2h4",
    "M14 13h6a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-6a2 2 0 0 1 -2 -2v-3a2 2 0 0 1 2 -2Z",
];
const VIDEO: &[&str] = &[
    "m16 13 5.223 3.482a.5.5 0 0 0 .777-.416V7.87a.5.5 0 0 0-.752-.432L16 10.5",
    "M4 6h10a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2Z",
];
const CAMERA: &[&str] = &[
    "M13.997 4a2 2 0 0 1 1.76 1.05l.486.9A2 2 0 0 0 18.003 7H20a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2h1.997a2 2 0 0 0 1.759-1.048l.489-.904A2 2 0 0 1 10.004 4z",
    "M9 13a3 3 0 1 0 6 0a3 3 0 1 0 -6 0Z",
];
const PEN_TOOL: &[&str] = &[
    "m18 13-.654-4.736a4 4 0 00-2.756-3.266l-9.163-2.9a2 2 0 00-2.017.493l-.82.819a2 2 0 00-.492 2.017l2.9 9.163a4 4 0 003.266 2.756L13 18",
    "M18.648 12.352a1.205 1.205 0 011.704 0l1.296 1.296a1.205 1.205 0 010 1.704l-6.296 6.296a1.205 1.205 0 01-1.704 0l-1.296-1.296a1.205 1.205 0 010-1.704z",
    "m3 3 6.586 6.586",
    "M9 11a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
];
const CLOUD: &[&str] = &["M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"];
const CHART_COLUMN: &[&str] = &[
    "M3 3v16a2 2 0 0 0 2 2h16",
    "M18 17V9",
    "M13 17V5",
    "M8 17v-3",
];
const CLAPPERBOARD: &[&str] = &[
    "m12.296 3.464 3.02 3.956",
    "M20.2 6 3 11l-.9-2.4c-.3-1.1.3-2.2 1.3-2.5l13.5-4c1.1-.3 2.2.3 2.5 1.3z",
    "M3 11h18v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
    "m6.18 5.276 3.1 3.899",
];
const SLIDERS_HORIZONTAL: &[&str] = &[
    "M10 5H3",
    "M12 19H3",
    "M14 3v4",
    "M16 17v4",
    "M21 12h-9",
    "M21 19h-5",
    "M21 5h-7",
    "M8 10v4",
    "M8 12H3",
];
const INFO: &[&str] = &[
    "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z",
    "M12 16v-4",
    "M12 8h.01",
];
const SEARCH: &[&str] = &["m21 21-4.34-4.34", "M3 11a8 8 0 1 0 16 0a8 8 0 1 0 -16 0Z"];
const MINUS: &[&str] = &["M5 12h14"];
const X: &[&str] = &["M18 6 6 18", "m6 6 12 12"];
const CHEVRON_DOWN: &[&str] = &["m6 9 6 6 6-6"];
const CHECK: &[&str] = &["M20 6 9 17l-5-5"];
const TRIANGLE_ALERT: &[&str] = &[
    "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3",
    "M12 9v4",
    "M12 17h.01",
];
const REFRESH_CW: &[&str] = &[
    "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8",
    "M21 3v5h-5",
    "M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16",
    "M8 16H3v5",
];
const ARROW_UP_RIGHT: &[&str] = &["M7 7h10v10", "M7 17 17 7"];
const LIFE_BUOY: &[&str] = &[
    "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z",
    "m4.93 4.93 4.24 4.24",
    "m14.83 9.17 4.24-4.24",
    "m14.83 14.83 4.24 4.24",
    "m9.17 14.83-4.24 4.24",
    "M8 12a4 4 0 1 0 8 0a4 4 0 1 0 -8 0Z",
];
const MESSAGE_SQUARE: &[&str] = &[
    "M22 17a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 21.286V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2z",
];
const GLOBE: &[&str] = &[
    "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0Z",
    "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20",
    "M2 12h20",
];
const HEART: &[&str] = &[
    "M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5",
];
const APEXSHOT: &[&str] = &["M2 21C6 21 8 2 12 2C16 2 18 21 22 21"];
const PLAY: &[&str] =
    &["M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z"];
const COPY: &[&str] = &[
    "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2Z",
    "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
];
const TRASH_2: &[&str] = &[
    "M10 11v6",
    "M14 11v6",
    "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6",
    "M3 6h18",
    "M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
];
const FOLDER_OPEN: &[&str] = &[
    "m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2",
];
const UPLOAD: &[&str] = &[
    "M12 3v12",
    "m17 8-5-5-5 5",
    "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4",
];
const SQUARE_PEN: &[&str] = &[
    "M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7",
    "M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z",
];
const IMAGE: &[&str] = &[
    "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2Z",
    "M7 9a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
    "m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21",
];
const LINK: &[&str] = &[
    "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71",
    "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71",
];
const SPLINE: &[&str] = &[
    "M17 5a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
    "M3 19a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z",
    "M5 17A12 12 0 0 1 17 5",
];
const EXTERNAL_LINK: &[&str] = &[
    "M15 3h6v6",
    "M10 14 21 3",
    "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6",
];
