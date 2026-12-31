//! Shared motion and recording timeline chrome. Each editor supplies its own gestures.
use super::{
    theme::{Theme, SIDEBAR_WIDTH},
    widgets,
};
use rune::{el, row, Color, Cursor, El, Shape};

pub(crate) const RULER: f32 = 42.0;
pub(crate) const ROW: f32 = 46.0;
/// Clips of neighbouring tracks meet, parted only by the track line.
pub(crate) const CLIP: f32 = ROW - 1.0;
pub(crate) const FOOT: f32 = 14.0;
/// The track names line up with the sidebar above them.
pub(crate) const GUTTER: f32 = SIDEBAR_WIDTH;
const PLAYHEAD: u32 = 0x1a88ff;

pub(crate) fn clock(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}",
        hundredths / 6000,
        hundredths / 100 % 60,
        hundredths % 100
    )
}

pub(crate) fn filled(path: &'static str, size: f32, color: Color) -> El {
    rune::canvas(Shape::new().fill_svg(path, color).view_box(24.0, 24.0)).size(size, size)
}

pub(crate) fn button(key: impl Into<String>, name: &'static str, t: &Theme) -> El {
    el().key(key.into())
        .role("button")
        .label(name)
        .help(name)
        .focusable(true)
        .size(32.0, 32.0)
        .radius(7.0)
        .center()
        .hover(t.hover)
        .press(t.press)
        .cursor(Cursor::Pointer)
}

pub(crate) fn ruler(duration: f64, width: f32, t: &Theme) -> El {
    let duration = duration.max(0.001);
    let major = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0]
        .into_iter()
        .find(|step| duration / step <= 14.0)
        .unwrap_or_else(|| (duration / 600.0).ceil() * 60.0);
    let mut ruler = el().key("timeline-ruler").w_full().h(RULER);
    let minor = major / 5.0;
    for step in 0..=(duration / minor + 1e-6) as usize {
        let at = step as f64 * minor;
        let x = ((at / duration) as f32 * width).min(width - 1.0);
        let strong = step % 5 == 0;
        let height = if strong { 11.0 } else { 5.0 };
        ruler = ruler.child(
            el().absolute(x, RULER - height)
                .size(1.0, height)
                .fill(t.text.alpha(if strong { 0.22 } else { 0.12 })),
        );
        if strong && x + 48.0 < width {
            let seconds = at.round() as u64;
            ruler = ruler.child(row().absolute(x + 6.0, 13.0).child(widgets::label(
                &format!("{:02}:{:02}", seconds / 60, seconds % 60),
                12.0,
                500.0,
                t.text_secondary,
            )));
        }
    }
    ruler
}

pub(crate) fn playhead(tracks: El, x: f32, height: f32) -> El {
    tracks
        .child(
            el().key("timeline-playhead")
                .absolute(x - 1.0, 18.0)
                .size(2.0, height - 18.0)
                .fill(Color::srgb(PLAYHEAD))
                .inert(),
        )
        .child(
            rune::canvas(
                Shape::new()
                    .fill_svg(
                        "M2 0h7a2 2 0 012 2v7l-5.5 5L0 9V2a2 2 0 012-2z",
                        Color::srgb(PLAYHEAD),
                    )
                    .view_box(11.0, 14.0),
            )
            .key("timeline-head")
            .absolute(x - 7.0, 6.0)
            .size(14.0, 18.0)
            .inert(),
        )
}

/// A colour mixed toward white by `percent`.
fn whitened(color: u32, percent: u32) -> Color {
    let channel = |shift: u32| {
        let value = (color >> shift) & 0xff;
        value + (255 - value) * percent / 100
    };
    Color::srgb((channel(16) << 16) | (channel(8) << 8) | channel(0))
}

/// How a timeline clip of one hue is painted.
#[derive(Clone, Copy)]
pub(crate) struct Tone {
    pub fill: Color,
    /// The clip's name and grips.
    pub ink: Color,
    /// The selected outline.
    pub edge: Color,
}

/// The same hue at the mid lightness that carries white ink. The clip colours
/// are chosen deep for dark chrome, and read as black on light.
fn lifted(color: u32) -> u32 {
    let rgb = [16, 8, 0].map(|shift| (color >> shift) & 0xff);
    let luma = (299 * rgb[0] + 587 * rgb[1] + 114 * rgb[2]) / 1000;
    rgb.iter()
        .fold(0, |out, &v| (out << 8) | (v * 105 / luma.max(1)).min(255))
}

/// A solid clip behind white ink: the deep hue on dark chrome, the lifted one
/// on light.
pub(crate) fn tone(color: u32, t: &Theme) -> Tone {
    if t.is_light() {
        Tone {
            fill: Color::srgb(lifted(color)),
            ink: Color::WHITE,
            edge: Color::srgb(color),
        }
    } else {
        Tone {
            fill: Color::srgb(color),
            ink: Color::WHITE,
            edge: whitened(color, 55),
        }
    }
}

/// A clip that holds a waveform: on light it keeps a pale ground, so the
/// waveform stays the strongest colour in it.
pub(crate) fn wash(color: u32, t: &Theme) -> Tone {
    if t.is_light() {
        Tone {
            fill: whitened(lifted(color), 78),
            ink: Color::srgb(color),
            edge: Color::srgb(color),
        }
    } else {
        tone(color, t)
    }
}

/// The selected look of a timeline clip on either editor: an outline, and grips
/// when its ends can be dragged.
pub(crate) fn selection(width: f32, color: u32, grips: bool, t: &Theme) -> Vec<El> {
    let tone = tone(color, t);
    let mut layers = vec![el()
        .absolute(0.0, 0.0)
        .size(width, CLIP)
        .radius(4.0)
        .border(1.5, tone.edge)
        .inert()];
    if grips && width > 24.0 {
        for at in [2.0, width - 5.0] {
            layers.push(
                el().absolute(at, 6.0)
                    .size(3.0, CLIP - 12.0)
                    .radius(1.5)
                    .fill(tone.ink)
                    .inert(),
            );
        }
    }
    layers
}
