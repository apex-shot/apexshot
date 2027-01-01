//! The custom colour panel, floating beside the canvas on the side away from
//! the object being coloured.

use crate::i18n;
use rune::{
    col, el, row, text_input, Color, Cursor, El, Pixels, SurfaceFit, TextEdit, TextStyle, Tx,
};

use super::icons::{self, Icon};
use super::options::{self, BAR_TOP};
use super::theme::{Theme, SIDEBAR_WIDTH};
use super::widgets;
use super::RuneImageEditorState;
use crate::capture::editor::types::DrawColor;

const WIDTH: f32 = 264.0;
const FIELD: f32 = WIDTH - 16.0;
const SQUARE: f32 = 190.0;

pub(super) struct Picker {
    pub(super) hue: f32,
    pub(super) saturation: f32,
    pub(super) value: f32,
    alpha: f32,
    pub(super) hex: TextEdit,
    pub(super) square: Pixels,
    pub(super) spectrum: Pixels,
}

pub(super) fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let f = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

pub(super) fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    let hue = if delta <= f32::EPSILON {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    let saturation = if max <= 0.0 { 0.0 } else { delta / max };
    (hue / 6.0, saturation, max)
}

pub(super) fn raster(width: u32, height: u32, color: impl Fn(f32, f32) -> [f32; 3]) -> Pixels {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let rgb = color(
                x as f32 / (width - 1) as f32,
                y as f32 / (height - 1).max(1) as f32,
            );
            rgba.extend(rgb.map(|c| (c * 255.0).round() as u8));
            rgba.push(255);
        }
    }
    Pixels::from_rgba(width, height, rgba)
}

impl Picker {
    pub(super) fn new(color: DrawColor) -> Self {
        let (hue, saturation, value) = rgb_to_hsv(color.r as f32, color.g as f32, color.b as f32);
        let mut picker = Self {
            hue,
            saturation,
            value,
            alpha: color.a as f32,
            hex: TextEdit::default(),
            square: square(hue),
            spectrum: raster(180, 1, |x, _| hsv_to_rgb(x.min(0.999), 1.0, 1.0)),
        };
        picker.sync_hex();
        picker
    }

    pub(super) fn color(&self) -> DrawColor {
        let [r, g, b] = hsv_to_rgb(self.hue, self.saturation, self.value);
        DrawColor::new(r.into(), g.into(), b.into(), self.alpha.into())
    }

    pub(super) fn sync_hex(&mut self) {
        let [r, g, b] =
            hsv_to_rgb(self.hue, self.saturation, self.value).map(|c| (c * 255.0).round() as u8);
        self.hex.text = format!("#{r:02X}{g:02X}{b:02X}");
    }
}

pub(super) fn square(hue: f32) -> Pixels {
    raster(124, 96, |x, y| hsv_to_rgb(hue, x, 1.0 - y))
}

impl RuneImageEditorState {
    fn edit_picker(&mut self, edit: impl FnOnce(&mut Picker)) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let hue = picker.hue;
        edit(picker);
        if picker.hue != hue {
            picker.square = square(picker.hue);
        }
        picker.sync_hex();
        let color = picker.color();
        self.apply_color(color);
    }

    fn submit_hex(&mut self) {
        let Some(picker) = &self.picker else {
            return;
        };
        let text = picker.hex.text.trim().trim_start_matches('#').to_string();
        let parsed = (text.len() == 6)
            .then(|| u32::from_str_radix(&text, 16).ok())
            .flatten();
        self.edit_picker(|picker| {
            if let Some(rgb) = parsed {
                let channel = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.0;
                (picker.hue, picker.saturation, picker.value) =
                    rgb_to_hsv(channel(16), channel(8), channel(0));
            }
        });
    }

    /// Where the panel opens: the canvas edge farther from the edited object.
    fn picker_left(&self) -> f32 {
        let width = self.canvas_size[0];
        let edited = self.editor.as_ref().and_then(|editor| {
            editor
                .active_text_bounds
                .as_ref()
                .map(|bounds| bounds.rect)
                .or_else(|| {
                    crate::capture::editor::selection::action_bounds_with_padding(
                        editor.selected_action()?,
                        0.0,
                    )
                })
        });
        let on_left = edited.zip(self.view_transform()).is_some_and(|(rect, t)| {
            let center = t.image_to_view(crate::capture::editor::types::Point {
                x: f64::from(rect.x + rect.width / 2),
                y: f64::from(rect.y),
            });
            center.x < f64::from(width) * 0.5
        });
        if on_left {
            width - WIDTH - 24.0
        } else {
            24.0
        }
    }
}

/// The handle on a colour field, filled with its colour and held inside the
/// field so it never hangs off a corner.
pub(super) fn knob(x: f32, y: f32, field: [f32; 2], color: Color) -> El {
    let inside = |at: f32, extent: f32| {
        if extent >= 16.0 {
            at.clamp(8.0, extent - 8.0)
        } else {
            extent * 0.5
        }
    };
    el().absolute(inside(x, field[0]) - 8.0, inside(y, field[1]) - 8.0)
        .size(16.0, 16.0)
        .radius(8.0)
        .border(1.0, Color::BLACK.alpha(0.45))
        .inert()
        .child(
            el().absolute(1.0, 1.0)
                .size(14.0, 14.0)
                .radius(7.0)
                .fill(color)
                .border(2.0, Color::WHITE),
        )
}

pub(super) fn swatch_of(picker: &Picker) -> Color {
    let [r, g, b] =
        hsv_to_rgb(picker.hue, picker.saturation, picker.value).map(|c| (c * 255.0).round() as u8);
    Color::srgba_u8(r, g, b, 255)
}

pub(super) fn hue_color(hue: f32) -> Color {
    let [r, g, b] = hsv_to_rgb(hue.min(0.999), 1.0, 1.0).map(|c| (c * 255.0).round() as u8);
    Color::srgba_u8(r, g, b, 255)
}

pub(super) fn panel(s: &RuneImageEditorState, t: &Theme) -> Option<El> {
    let picker = s.picker.as_ref()?;
    let [r, g, b] =
        hsv_to_rgb(picker.hue, picker.saturation, picker.value).map(|c| (c * 255.0).round() as u8);
    let swatch = Color::srgba_u8(r, g, b, 255);
    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(widgets::label(
            &i18n::t("Custom color"),
            13.0,
            600.0,
            t.text,
        ))
        .child(
            widgets::plain_icon_button("picker-close", Icon::Close, &i18n::t("Close"), t)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.close_menu()),
        );
    let field = el()
        .key("picker-square")
        .role("slider")
        .label(i18n::t("Saturation and brightness"))
        .range_value(f64::from(picker.saturation), 0.0, 1.0)
        .focusable(true)
        .size(FIELD, SQUARE)
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if d.w > 0.0 && d.h > 0.0 {
                s.edit_picker(|picker| {
                    picker.saturation = (d.x / d.w).clamp(0.0, 1.0);
                    picker.value = 1.0 - (d.y / d.h).clamp(0.0, 1.0);
                });
            }
        })
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(8.0)
                .pixels_fit(&picker.square, SurfaceFit::Stretch)
                .inert(),
        )
        .child(knob(
            picker.saturation * FIELD,
            (1.0 - picker.value) * SQUARE,
            [FIELD, SQUARE],
            swatch_of(picker),
        ));
    let spectrum = el()
        .key("picker-hue")
        .role("slider")
        .label(i18n::t("Hue"))
        .range_value(f64::from(picker.hue), 0.0, 1.0)
        .focusable(true)
        .size(FIELD, 16.0)
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if d.w > 0.0 {
                s.edit_picker(|picker| picker.hue = (d.x / d.w).clamp(0.0, 0.999));
            }
        })
        .child(
            el().absolute(0.0, 3.0)
                .size(FIELD, 10.0)
                .radius(5.0)
                .pixels_fit(&picker.spectrum, SurfaceFit::Stretch)
                .inert(),
        )
        .child(knob(
            picker.hue * FIELD,
            8.0,
            [FIELD, 16.0],
            hue_color(picker.hue),
        ));
    let hex = row()
        .w_full()
        .h(34.0)
        .px(10.0)
        .gap(10.0)
        .radius(8.0)
        .fill(t.hover)
        .items_center()
        .child(el().size(20.0, 20.0).radius(6.0).fill(swatch))
        .child(
            text_input(&picker.hex, TextStyle::new(13.0, 400.0))
                .key("picker-hex")
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .color(t.text)
                .on_edit(|s: &mut RuneImageEditorState| {
                    &mut s
                        .picker
                        .get_or_insert_with(|| Picker::new(DrawColor::new(0.0, 0.0, 0.0, 1.0)))
                        .hex
                })
                .on_submit(|s: &mut RuneImageEditorState, _: &mut Tx| s.submit_hex()),
        );
    let opacity = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(widgets::label(
            &i18n::t("Opacity"),
            12.0,
            500.0,
            t.text_secondary,
        ))
        .child(
            options::track(
                "picker-opacity",
                &i18n::t("Opacity"),
                picker.alpha,
                130.0,
                t,
            )
            .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
                if d.w > 0.0 {
                    s.edit_picker(|picker| picker.alpha = (d.x / d.w).clamp(0.0, 1.0));
                }
            }),
        )
        .child(widgets::label(
            &format!("{:.0}%", picker.alpha * 100.0),
            12.0,
            500.0,
            t.text,
        ));
    let _ = icons::icon;
    Some(
        col()
            .key("color-picker")
            .absolute(SIDEBAR_WIDTH + s.picker_left(), BAR_TOP + 52.0)
            .w(WIDTH)
            .px(8.0)
            .py(8.0)
            .gap(8.0)
            .radius(10.0)
            .fill(t.panel)
            .border(1.0, t.border)
            // Presses on the panel stay on the panel.
            .on_press(|_: &mut RuneImageEditorState, _: &mut Tx| {})
            .child(header)
            .child(field)
            .child(spectrum)
            .child(hex)
            .child(opacity),
    )
}
