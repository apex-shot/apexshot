//! Design tokens mirrored from the GTK editor's stylesheets.

use rune::Color;

pub(crate) const SIDEBAR_WIDTH: f32 = 265.0;
pub(super) const TOP_CHROME_HEIGHT: f32 = 56.0;
pub(super) const TOOLBAR_TOP: f32 = 8.0;
pub(super) const FLOAT_MARGIN: f32 = 16.0;

#[derive(Clone, Copy)]
pub(crate) struct Theme {
    pub bg: Color,
    pub panel: Color,
    pub sidebar: Color,
    pub card: Color,
    pub card_border: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_text: Color,
    pub border: Color,
    pub border_strong: Color,
    pub hover: Color,
    pub press: Color,
    pub selected: Color,
    pub selected_hover: Color,
    pub control_track: Color,
    pub checker_a: Color,
    pub checker_b: Color,
    pub danger: Color,
    pub shadow: Color,
    pub swatch_ring: Color,
}

impl Theme {
    pub(crate) fn is_light(&self) -> bool {
        self.bg == Color::srgb(0xFFFFFF)
    }
}

pub(crate) fn theme(dark: bool) -> Theme {
    if dark {
        Theme {
            bg: Color::srgb(0x141414),
            panel: Color::srgb(0x0f0f0f),
            sidebar: Color::srgb(0x101010),
            card: Color::srgb(0x1b1b1b),
            card_border: Color::WHITE.alpha(0.06),
            text: Color::srgb(0xF1F1F3),
            text_secondary: Color::WHITE.alpha(0.62),
            text_muted: Color::WHITE.alpha(0.46),
            accent: Color::srgb(0xFF670D),
            accent_hover: Color::srgb(0xFF7937),
            accent_text: Color::WHITE,
            border: Color::WHITE.alpha(0.08),
            border_strong: Color::WHITE.alpha(0.14),
            hover: Color::WHITE.alpha(0.06),
            press: Color::WHITE.alpha(0.10),
            selected: Color::WHITE.alpha(0.14),
            selected_hover: Color::WHITE.alpha(0.18),
            control_track: Color::WHITE.alpha(0.10),
            checker_a: Color::srgb(0x1b1b1b),
            checker_b: Color::srgb(0x252525),
            danger: Color::srgb(0xE64039),
            shadow: Color::BLACK.alpha(0.45),
            swatch_ring: Color::WHITE.alpha(0.24),
        }
    } else {
        Theme {
            bg: Color::srgb(0xFFFFFF),
            panel: Color::srgb(0xF5F6F8),
            sidebar: Color::srgb(0xF7F8FA),
            card: Color::srgb(0xFFFFFF),
            card_border: Color::srgb(0x111827).alpha(0.10),
            text: Color::srgb(0x1D2129),
            text_secondary: Color::srgb(0x111827).alpha(0.68),
            text_muted: Color::srgb(0x111827).alpha(0.46),
            accent: Color::srgb(0xFF670D),
            accent_hover: Color::srgb(0xFF7937),
            accent_text: Color::WHITE,
            border: Color::srgb(0x111827).alpha(0.10),
            border_strong: Color::srgb(0x111827).alpha(0.18),
            hover: Color::srgb(0x111827).alpha(0.06),
            press: Color::srgb(0x111827).alpha(0.10),
            selected: Color::srgb(0x111827).alpha(0.10),
            selected_hover: Color::srgb(0x111827).alpha(0.14),
            control_track: Color::srgb(0x111827).alpha(0.12),
            checker_a: Color::srgb(0xEEEEEE),
            checker_b: Color::srgb(0xF8F8F8),
            danger: Color::srgb(0xE64039),
            shadow: Color::BLACK.alpha(0.18),
            swatch_ring: Color::srgb(0x111827).alpha(0.28),
        }
    }
}
