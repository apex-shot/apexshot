//! Colours mirrored from the GTK onboarding stylesheet.
//!
//! The sheet writes most of them as translucent ink over the window. They are
//! resolved here to opaque colours, blended in sRGB as CSS does.

use rune::Color;

/// `over` at `alpha` on `base`, blended channel by channel in sRGB.
fn blend(base: u32, over: u32, alpha: f32) -> u32 {
    let channel = |shift: u32| {
        let under = ((base >> shift) & 0xff) as f32;
        let above = ((over >> shift) & 0xff) as f32;
        (under + (above - under) * alpha).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

/// A button's fill and ink at rest, hovered and pressed.
#[derive(Clone, Copy)]
pub(super) struct Tones {
    pub fill: Option<Color>,
    pub hover: Color,
    pub press: Color,
    pub ink: Color,
    pub hover_ink: Color,
}

#[derive(Clone, Copy)]
pub(super) struct Theme {
    pub dark: bool,
    pub bg: Color,
    pub text: Color,
    /// Supporting copy and row subtitles.
    pub muted: Color,
    pub note: Color,
    /// Feature-row icons, as sRGB because they are painted into pixels.
    pub badge_ink: u32,
    pub text_ink: u32,
    pub primary: Tones,
    pub primary_disabled: Color,
    pub primary_disabled_ink: Color,
    pub quiet: Tones,
    pub secondary: Tones,
    pub danger: Tones,
    pub control: Tones,
    pub close: Tones,
    pub pill: Color,
    pub pill_ink: Color,
    pub keycap: Color,
    pub plus: Color,
    pub frame: Color,
    pub link_ink: Color,
    pub error: Color,
    pub node_pending: u32,
    pub node_done: u32,
    pub ring_pending: Color,
    pub ring_done: Color,
    pub ring_active: Color,
    pub ring_active_fill: Color,
    pub connector: Color,
    pub connector_done: Color,
}

pub(super) fn theme(dark: bool) -> Theme {
    let (bg, ink) = if dark {
        (0x191919, 0xf3f0ec)
    } else {
        (0xf4f2ee, 0x25231f)
    };
    let pick = |on_dark: u32, on_light: u32| Color::srgb(if dark { on_dark } else { on_light });
    let amount = |on_dark: f32, on_light: f32| if dark { on_dark } else { on_light };
    let tint = |alpha: f32| Color::srgb(blend(bg, ink, alpha));
    let frame = if dark { 0x222222 } else { 0xe8e5df };
    // The controls and the secondary buttons are white washes on dark and
    // blue-black ones on light.
    let wash = if dark { 0xffffff } else { 0x111827 };
    let washed = |base: u32, alpha: f32| Color::srgb(blend(base, wash, alpha));

    let quiet_ink = pick(0xb9b4ad, 0x45413b);
    let secondary_fill = blend(frame, wash, amount(0.06, 0.035));
    let control_ink = washed(bg, amount(0.92, 0.82));

    Theme {
        dark,
        bg: Color::srgb(bg),
        text: Color::srgb(ink),
        muted: pick(0xa3a09c, 0x6c6861),
        note: Color::srgb(0x83807b),
        badge_ink: if dark { 0xb9b4ad } else { 0x6c6861 },
        text_ink: ink,
        primary: Tones {
            fill: Some(Color::srgb(0xff670d)),
            hover: Color::srgb(0xff792b),
            press: Color::srgb(0xe65c0a),
            ink: Color::WHITE,
            hover_ink: Color::WHITE,
        },
        primary_disabled: pick(0x67391f, blend(bg, 0xff670d, 0.32)),
        primary_disabled_ink: pick(0xb9a493, 0x8a4a1f),
        quiet: Tones {
            fill: None,
            hover: tint(0.06),
            press: tint(0.10),
            ink: quiet_ink,
            hover_ink: Color::srgb(ink),
        },
        secondary: Tones {
            fill: Some(Color::srgb(secondary_fill)),
            hover: washed(frame, amount(0.10, 0.06)),
            press: washed(frame, amount(0.14, 0.10)),
            ink: pick(blend(secondary_fill, 0xffffff, 0.78), 0x17202a),
            hover_ink: pick(blend(secondary_fill, 0xffffff, 0.78), 0x17202a),
        },
        danger: Tones {
            fill: Some(Color::srgb(blend(bg, 0xe34a4a, amount(0.18, 0.12)))),
            hover: Color::srgb(blend(bg, 0xe34a4a, amount(0.28, 0.20))),
            press: Color::srgb(blend(bg, 0xe34a4a, amount(0.28, 0.20))),
            ink: pick(0xffb3ad, 0x8a2822),
            hover_ink: pick(0xffc9c4, 0x8a2822),
        },
        control: Tones {
            fill: None,
            hover: washed(bg, amount(0.08, 0.10)),
            press: washed(bg, amount(0.08, 0.14)),
            ink: control_ink,
            hover_ink: washed(bg, amount(1.0, 0.85)),
        },
        // The light sheet's generic control hover outranks the red close
        // hover, so only the dark theme shows red.
        close: Tones {
            fill: None,
            hover: pick(0xe81123, blend(bg, wash, 0.10)),
            press: pick(0xc50f1f, blend(bg, wash, 0.14)),
            ink: control_ink,
            hover_ink: pick(0xffffff, blend(bg, wash, 0.85)),
        },
        pill: Color::srgb(blend(
            bg,
            if dark { 0xff7c2f } else { 0xff670d },
            amount(0.14, 0.12),
        )),
        pill_ink: pick(0xff8a4c, 0xcf530b),
        keycap: pick(0x2b2b2b, 0xe8e5df),
        plus: tint(amount(0.42, 0.40)),
        frame: Color::srgb(frame),
        link_ink: pick(0xb9b4ad, 0x25231f),
        error: pick(0xe8786d, 0xb3261e),
        node_pending: blend(bg, ink, amount(0.30, 0.35)),
        node_done: blend(bg, ink, 0.65),
        ring_pending: tint(amount(0.14, 0.15)),
        ring_done: tint(amount(0.24, 0.28)),
        ring_active: tint(0.65),
        ring_active_fill: tint(0.65 * 0.11),
        connector: tint(amount(0.12, 0.15)),
        connector_done: tint(amount(0.24, 0.28)),
    }
}

#[cfg(test)]
mod tests {
    use super::blend;

    #[test]
    fn blend_mixes_each_channel_in_srgb() {
        assert_eq!(blend(0x222222, 0xffffff, 0.06), 0x2f2f2f);
        assert_eq!(blend(0x000000, 0xff8000, 1.0), 0xff8000);
        assert_eq!(blend(0x123456, 0xffffff, 0.0), 0x123456);
    }
}
