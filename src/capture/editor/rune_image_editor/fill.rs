//! Background and Motion text fills share the compact colour picker and canvas sampler.

use crate::i18n;
use rune::{
    col, el, row, text_input, Align, Color, Cursor, El, Pixels, Side, SurfaceFit, TextStyle, Tx,
};

use super::icons::{self, Icon};
use super::options;
use super::picker::{self, hsv_to_rgb, knob, rgb_to_hsv, Picker};
use super::theme::Theme;
use super::widgets;
use super::RuneImageEditorState;
use crate::capture::editor::types::{BackgroundStyle, DrawColor};
use crate::recording::editor::model::background_render::render_gradient;
use crate::recording::editor::model::{
    GradientKind, GradientStop, VideoGradient, MAX_GRADIENT_POINTS, MIN_GRADIENT_STOPS,
};
use crate::recording::editor::window::custom_wallpaper_popover::point_gradient::{
    companion_color, free_spot, shuffled_points, tint_mix, tint_split,
};

const WIDTH: f32 = 210.0;
const FIELD: f32 = WIDTH - 18.0;
const SQUARE: f32 = 150.0;
/// From a background field to the popover, clear of the sidebar.
const GAP: f32 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FillKind {
    Text,
    Color,
    Image,
    /// The tint of the metal frame.
    Frame,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Color,
    Gradient,
}

pub(crate) struct Fill {
    kind: FillKind,
    tab: Tab,
    /// Holds the colour field and hex box for whichever colour is being edited.
    picker: Picker,
    /// The gradient point the colour controls edit.
    point: usize,
    plane: Pixels,
    /// The next canvas press reads a colour; the popover hides meanwhile.
    sampling: bool,
    /// The colour under the pointer while sampling.
    hovered: Option<(u8, u8, u8)>,
}

pub(crate) fn draw_color((r, g, b): (u8, u8, u8)) -> DrawColor {
    let channel = |v: u8| f64::from(v) / 255.0;
    DrawColor::new(channel(r), channel(g), channel(b), 1.0)
}

pub(crate) fn bytes(color: DrawColor) -> (u8, u8, u8) {
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    (byte(color.r), byte(color.g), byte(color.b))
}

fn swatch((r, g, b): (u8, u8, u8)) -> Color {
    Color::srgba_u8(r, g, b, 255)
}

/// The gradient darkened, as the editing plane shows it.
fn plane_pixels(gradient: &VideoGradient) -> Pixels {
    let bitmap = render_gradient(gradient, 64, 50);
    let rgba = bitmap
        .pixels
        .chunks_exact(3)
        .flat_map(|rgb| {
            let dim = |v: u8| (f32::from(v) * 0.64) as u8;
            [dim(rgb[0]), dim(rgb[1]), dim(rgb[2]), 255]
        })
        .collect();
    Pixels::from_rgba(bitmap.width, bitmap.height, rgba)
}

/// The document's gradient as colour points, starting one from its plain colour.
fn gradient_of(style: &BackgroundStyle) -> VideoGradient {
    match style {
        BackgroundStyle::Gradient(gradient) if gradient.kind == GradientKind::Points => {
            gradient.normalized()
        }
        other => {
            let color = match other {
                BackgroundStyle::PlainColor(color) => bytes(*color),
                _ => (0, 0, 0),
            };
            let companion = companion_color(color);
            VideoGradient {
                kind: GradientKind::Points,
                stops: vec![
                    GradientStop::point(0.62, 0.3, color.0, color.1, color.2),
                    GradientStop::point(0.82, 0.32, companion.0, companion.1, companion.2),
                ],
                angle_degrees: 0.0,
                reversed: false,
            }
            .normalized()
        }
    }
}

/// Both editors use the same picker, but own their preview and document writes.
pub(crate) trait FillHost: Sized + 'static {
    const SAMPLER: bool;
    fn fill_state(&self) -> &Option<Fill>;
    fn fill_mut(&mut self) -> &mut Option<Fill>;
    fn fill_style(&self) -> BackgroundStyle;
    fn write_fill(&mut self, style: BackgroundStyle);
    fn choose_fill_image(&mut self, tx: &mut Tx);
    fn drop_fill_image(&mut self, paths: &[std::path::PathBuf]);
    fn write_text_color(&mut self, _color: DrawColor) {}
    fn write_frame_color(&mut self, _color: DrawColor) {}
    fn close_fill(&mut self) {
        *self.fill_mut() = None;
    }
}

impl FillHost for RuneImageEditorState {
    const SAMPLER: bool = true;
    fn fill_state(&self) -> &Option<Fill> {
        &self.fill
    }
    fn fill_mut(&mut self) -> &mut Option<Fill> {
        &mut self.fill
    }
    fn close_fill(&mut self) {
        self.close_menu();
    }
    fn write_text_color(&mut self, c: DrawColor) {
        self.motion.apply_text_color([c.r, c.g, c.b]);
    }
    fn write_frame_color(&mut self, color: DrawColor) {
        self.tint_frame(color);
    }
    fn choose_fill_image(&mut self, tx: &mut Tx) {
        self.close_menu();
        self.choose_background_image(tx);
    }
    fn fill_style(&self) -> BackgroundStyle {
        self.editor
            .as_ref()
            .map_or(BackgroundStyle::None, |editor| {
                editor.background_style.clone()
            })
    }

    fn write_fill(&mut self, style: BackgroundStyle) {
        self.set_background_style(style);
    }

    fn drop_fill_image(&mut self, paths: &[std::path::PathBuf]) {
        if let Some(path) = paths.iter().find(|path| super::is_supported_image(path)) {
            self.set_wallpaper_path(path.clone());
            self.close_menu();
        }
    }
}

impl RuneImageEditorState {
    pub(super) fn toggle_fill(&mut self, kind: FillKind) {
        let open = self.fill.as_ref().is_some_and(|fill| fill.kind == kind);
        self.close_menu();
        if open {
            return;
        }
        if matches!(kind, FillKind::Text | FillKind::Frame) {
            let color = match kind {
                FillKind::Frame => Some(self.frame_tint()),
                _ => self.motion.text_color(),
            };
            let Some(color) = color else {
                return;
            };
            self.fill = Some(Fill {
                kind,
                tab: Tab::Color,
                picker: Picker::new(color),
                point: 0,
                plane: Pixels::new(),
                sampling: false,
                hovered: None,
            });
            return;
        }
        open_background(self, kind);
    }

    /// Opens the metal's colour, leaving it open if it already is.
    pub(super) fn open_frame_fill(&mut self) {
        if !self
            .fill
            .as_ref()
            .is_some_and(|fill| fill.kind == FillKind::Frame)
        {
            self.toggle_fill(FillKind::Frame);
        }
    }

    /// Shows a tint chosen elsewhere in the open colour popover.
    pub(super) fn sync_frame_fill(&mut self) {
        let tint = self.frame_tint();
        if let Some(fill) = self
            .fill
            .as_mut()
            .filter(|fill| fill.kind == FillKind::Frame)
        {
            fill.picker = Picker::new(tint);
        }
    }

    #[cfg(test)]
    pub(super) fn open_fill_kind(&self) -> Option<FillKind> {
        self.fill.as_ref().map(|fill| fill.kind)
    }

    #[cfg(test)]
    pub(super) fn choose_fill_color(&mut self, color: DrawColor) {
        self.set_fill_color(bytes(color));
    }
}

pub(crate) fn open_background(s: &mut impl FillHost, kind: FillKind) {
    let style = s.fill_style();
    let color = match &style {
        BackgroundStyle::PlainColor(color) => *color,
        _ => DrawColor::new(0.0, 0.0, 0.0, 1.0),
    };
    let tab = match style {
        BackgroundStyle::Gradient(_) => Tab::Gradient,
        _ => Tab::Color,
    };
    *s.fill_mut() = Some(Fill {
        kind,
        tab,
        picker: Picker::new(color),
        point: 0,
        plane: plane_pixels(&gradient_of(&style)),
        sampling: false,
        hovered: None,
    });
    if tab == Tab::Gradient {
        s.show_point(0);
    }
}

impl<S: FillHost> FillActions for S {}
trait FillActions: FillHost {
    fn set_fill_tab(&mut self, tab: Tab) {
        let Some(fill) = self.fill_mut() else {
            return;
        };
        fill.tab = tab;
        fill.sampling = false;
        // Opening Gradient turns the current fill into one, as in GTK.
        if tab == Tab::Gradient {
            self.edit_gradient(|_| {});
            self.show_point(0);
        } else {
            let color = match self.fill_style() {
                BackgroundStyle::PlainColor(color) => color,
                _ => DrawColor::new(0.0, 0.0, 0.0, 1.0),
            };
            if let Some(fill) = self.fill_mut() {
                fill.picker = Picker::new(color);
            }
        }
    }

    fn edit_gradient(&mut self, edit: impl FnOnce(&mut VideoGradient)) {
        let mut gradient = gradient_of(&self.fill_style());
        edit(&mut gradient);
        let gradient = gradient.normalized();
        if let Some(fill) = self.fill_mut() {
            fill.point = fill.point.min(gradient.stops.len() - 1);
            fill.plane = plane_pixels(&gradient);
        }
        self.write_fill(BackgroundStyle::Gradient(gradient));
    }

    /// Selects a gradient point and shows its colour in the hex box.
    fn show_point(&mut self, index: usize) {
        let gradient = gradient_of(&self.fill_style());
        let index = index.min(gradient.stops.len() - 1);
        let stop = gradient.stops[index];
        if let Some(fill) = self.fill_mut() {
            fill.point = index;
            fill.picker = Picker::new(draw_color((stop.r, stop.g, stop.b)));
        }
    }

    /// Writes a colour to the fill, or to the selected gradient point.
    fn set_fill_color(&mut self, color: (u8, u8, u8)) {
        let Some(fill) = self.fill_state() else {
            return;
        };
        if fill.kind == FillKind::Text {
            let c = draw_color(color);
            self.write_text_color(c);
        } else if fill.kind == FillKind::Frame {
            self.write_frame_color(draw_color(color));
        } else if fill.tab == Tab::Gradient {
            let index = fill.point;
            self.edit_gradient(|gradient| {
                if let Some(stop) = gradient.stops.get_mut(index) {
                    (stop.r, stop.g, stop.b) = color;
                }
            });
            self.show_point(index);
        } else {
            self.write_fill(BackgroundStyle::PlainColor(draw_color(color)));
        }
    }

    fn drag_fill_field(&mut self, edit: impl FnOnce(&mut Picker)) {
        let Some(fill) = self.fill_mut() else {
            return;
        };
        let picker = &mut fill.picker;
        let hue = picker.hue;
        edit(picker);
        if picker.hue != hue {
            picker.square = picker::square(picker.hue);
        }
        picker.sync_hex();
        let color = bytes(picker.color());
        self.set_fill_color(color);
    }

    fn submit_fill_hex(&mut self) {
        let Some(fill) = self.fill_state() else {
            return;
        };
        let text = fill.picker.hex.text.trim().trim_start_matches('#');
        let Some(rgb) = (text.len() == 6)
            .then(|| u32::from_str_radix(text, 16).ok())
            .flatten()
        else {
            return;
        };
        let [_, r, g, b] = rgb.to_be_bytes();
        if let Some(fill) = self.fill_mut() {
            fill.picker = Picker::new(draw_color((r, g, b)));
        }
        self.set_fill_color((r, g, b));
    }
}
impl RuneImageEditorState {
    pub(super) fn sampling_fill(&self) -> bool {
        self.fill.as_ref().is_some_and(|fill| fill.sampling)
    }

    /// The shown colour at a canvas point: the picture, with the annotation
    /// layer over it.
    fn color_at(&self, x: f32, y: f32) -> Option<(u8, u8, u8)> {
        let (left, top, width, height) = self.image_rect()?;
        if x < left || y < top || x >= left + width || y >= top + height {
            return None;
        }
        let read = |pixels: &Pixels, fx: f32, fy: f32| {
            pixels.with_rgba(|columns, rows, rgba| {
                let px = ((fx * columns as f32) as u32).min(columns.checked_sub(1)?);
                let py = ((fy * rows as f32) as u32).min(rows.checked_sub(1)?);
                let offset = ((py * columns + px) * 4) as usize;
                let pixel = rgba.get(offset..offset + 4)?;
                Some([pixel[0], pixel[1], pixel[2], pixel[3]])
            })?
        };
        let (fx, fy) = ((x - left) / width, (y - top) / height);
        let mut color = read(&self.pixels, fx, fy)?;
        // A layered canvas shows the fill through the card layer's gaps.
        if let Some(under) = self.layered.then(|| read(&self.backdrop, fx, fy)).flatten() {
            let a = u16::from(color[3]);
            for channel in 0..3 {
                color[channel] = ((u16::from(color[channel]) * a
                    + u16::from(under[channel]) * (255 - a))
                    / 255) as u8;
            }
        }
        let over = read(
            &self.overlay,
            x / self.canvas_size[0],
            y / self.canvas_size[1],
        );
        // The empty frame's faint tint is editor chrome, not part of the picture.
        if let Some([r, g, b, a]) = over.filter(|pixel| pixel[3] > 16) {
            let mix = |top: u8, under: u8| {
                ((u16::from(top) * u16::from(a) + u16::from(under) * u16::from(255 - a)) / 255)
                    as u8
            };
            color = [
                mix(r, color[0]),
                mix(g, color[1]),
                mix(b, color[2]),
                color[3],
            ];
        }
        Some((color[0], color[1], color[2]))
    }

    /// Updates the readout. True while the eyedropper needs a redraw.
    pub(super) fn track_sample(&mut self, x: f32, y: f32) -> bool {
        if !self.sampling_fill() {
            return false;
        }
        let color = self.color_at(x, y);
        if let Some(fill) = &mut self.fill {
            fill.hovered = color;
        }
        true
    }

    /// The colour under the eyedropper and its nearest name.
    pub(super) fn sampled(&self) -> Option<((u8, u8, u8), &'static str)> {
        let fill = self.fill.as_ref().filter(|fill| fill.sampling)?;
        let color = fill.hovered?;
        Some((color, color_name(color)))
    }

    /// Puts the eyedropper down and brings the popover back.
    pub(super) fn stop_sampling(&mut self) -> bool {
        let Some(fill) = self.fill.as_mut().filter(|fill| fill.sampling) else {
            return false;
        };
        fill.sampling = false;
        fill.hovered = None;
        true
    }

    /// Reads the colour under the pointer when the eyedropper is armed.
    pub(super) fn sample_fill_color(&mut self, x: f32, y: f32) -> bool {
        if !self.sampling_fill() {
            return false;
        }
        let color = self.color_at(x, y);
        self.stop_sampling();
        if let Some(color) = color {
            if let Some(fill) = &mut self.fill {
                fill.picker = Picker::new(draw_color(color));
            }
            self.set_fill_color(color);
        }
        true
    }
}

fn sheet<S: FillHost>(t: &Theme) -> El {
    col()
        .key("fill-popover")
        .w(WIDTH)
        .px(9.0)
        .py(9.0)
        .gap(10.0)
        .radius(12.0)
        .fill(t.panel)
        .border(1.0, t.border)
        .on_press(|_: &mut S, _: &mut Tx| {})
}

fn tab_button<S: FillHost>(key: &'static str, name: &str, tab: Tab, current: Tab, t: &Theme) -> El {
    let active = tab == current;
    el().key(key)
        .role("button")
        .label(name.to_string())
        .checked(active)
        .focusable(true)
        .grow(1.0)
        .h(28.0)
        .radius(6.0)
        .center()
        .fill(if active {
            t.selected
        } else {
            Color::TRANSPARENT
        })
        .cursor(Cursor::Pointer)
        .child(widgets::label(
            name,
            13.0,
            500.0,
            if active { t.text } else { t.text_muted },
        ))
        .on_press(move |s: &mut S, _: &mut Tx| s.set_fill_tab(tab))
}

fn hex_row<S: FillHost>(fill: &Fill, t: &Theme) -> El {
    let hex = row()
        .key("fill-hex-row")
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            row()
                .grow(1.0)
                .h(36.0)
                .px(12.0)
                .radius(8.0)
                .fill(t.hover)
                .items_center()
                .child(
                    text_input(&fill.picker.hex, TextStyle::new(13.0, 400.0))
                        .key("fill-hex")
                        .label(i18n::t("Hex colour"))
                        .grow(1.0)
                        .min_w(0.0)
                        .px(0.0)
                        .color(t.text)
                        .on_edit(|s: &mut S| {
                            // The field is only mounted while the popover is.
                            &mut s
                                .fill_mut()
                                .as_mut()
                                .expect("the fill popover is open")
                                .picker
                                .hex
                        })
                        .on_submit(|s: &mut S, _: &mut Tx| s.submit_fill_hex()),
                ),
        );
    if !S::SAMPLER {
        return hex;
    }
    hex.child(
        widgets::icon_button(
            "fill-eyedropper",
            Icon::Eyedropper,
            &i18n::t("Pick from the picture"),
            fill.sampling,
            t,
        )
        .on_press(|s: &mut S, _: &mut Tx| {
            if let Some(fill) = s.fill_mut() {
                fill.sampling = !fill.sampling;
            }
        }),
    )
}

fn color_page<S: FillHost>(fill: &Fill) -> [El; 2] {
    let picker = &fill.picker;
    let field = el()
        .key("fill-square")
        .role("slider")
        .label(i18n::t("Saturation and brightness"))
        .range_value(f64::from(picker.saturation), 0.0, 1.0)
        .focusable(true)
        .size(FIELD, SQUARE)
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut S, d, _: &mut Tx| {
            if d.w > 0.0 && d.h > 0.0 {
                s.drag_fill_field(|picker| {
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
            picker::swatch_of(picker),
        ));
    let spectrum = el()
        .key("fill-hue")
        .role("slider")
        .label(i18n::t("Hue"))
        .range_value(f64::from(picker.hue), 0.0, 1.0)
        .focusable(true)
        .size(FIELD, 16.0)
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut S, d, _: &mut Tx| {
            if d.w > 0.0 {
                s.drag_fill_field(|picker| picker.hue = (d.x / d.w).clamp(0.0, 0.999));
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
            picker::hue_color(picker.hue),
        ));
    [field, spectrum]
}

fn control(key: &'static str, kind: Icon, name: &str, on: bool, t: &Theme) -> El {
    widgets::plain_icon_button(key, kind, name, t)
        .disabled(!on)
        .opacity(if on { 1.0 } else { 0.32 })
}

fn gradient_page<S: FillHost>(s: &S, fill: &Fill, t: &Theme) -> [El; 2] {
    let gradient = gradient_of(&s.fill_style());
    let count = gradient.stops.len();
    let mut plane = el()
        .key("gradient-plane")
        .role("slider")
        .label(i18n::t("Gradient points"))
        .range_value(fill.point as f64, 0.0, count as f64)
        .focusable(true)
        .size(FIELD, SQUARE)
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut S, d, _: &mut Tx| {
            if d.w <= 0.0 || d.h <= 0.0 {
                return;
            }
            let at = (
                f64::from(d.x / d.w).clamp(0.0, 1.0),
                f64::from(d.y / d.h).clamp(0.0, 1.0),
            );
            if d.phase == rune::Phase::Down {
                let gradient = gradient_of(&s.fill_style());
                let nearest = gradient
                    .stops
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i, (p.position - at.0).hypot(p.y - at.1)))
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                // Grab the nearest point; a press far from all moves nothing.
                d.data = match nearest {
                    Some((index, distance)) if distance < 0.12 => {
                        s.show_point(index);
                        1.0
                    }
                    _ => 0.0,
                };
            } else if d.data == 1.0 {
                let Some(index) = s.fill_state().as_ref().map(|fill| fill.point) else {
                    return;
                };
                s.edit_gradient(|gradient| {
                    if let Some(stop) = gradient.stops.get_mut(index) {
                        (stop.position, stop.y) = at;
                    }
                });
            }
        })
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(8.0)
                .pixels_fit(&fill.plane, SurfaceFit::Stretch)
                .inert(),
        );
    for (index, stop) in gradient.stops.iter().enumerate() {
        let radius = if index == fill.point { 10.0 } else { 6.0 };
        plane = plane.child(
            el().absolute(
                (stop.position as f32 * FIELD - radius).clamp(0.0, FIELD - radius * 2.0),
                (stop.y as f32 * SQUARE - radius).clamp(0.0, SQUARE - radius * 2.0),
            )
            .size(radius * 2.0, radius * 2.0)
            .radius(radius)
            .fill(swatch((stop.r, stop.g, stop.b)))
            .border(2.0, Color::WHITE)
            .inert(),
        );
    }
    let controls = row()
        .pin(Some(0.0), None, Some(0.0), Some(6.0))
        .justify_center()
        .gap(2.0)
        .child(
            control(
                "gradient-remove",
                Icon::Minus,
                &i18n::t("Remove point"),
                count > MIN_GRADIENT_STOPS,
                t,
            )
            .on_press(|s: &mut S, _: &mut Tx| {
                let Some(index) = s.fill_state().as_ref().map(|fill| fill.point) else {
                    return;
                };
                s.edit_gradient(|gradient| {
                    if index < gradient.stops.len() {
                        gradient.stops.remove(index);
                    }
                });
                s.show_point(index.saturating_sub(1));
            }),
        )
        .child(
            control(
                "gradient-add",
                Icon::Plus,
                &i18n::t("Add point"),
                count < MAX_GRADIENT_POINTS,
                t,
            )
            .on_press(move |s: &mut S, _: &mut Tx| {
                let Some(index) = s.fill_state().as_ref().map(|fill| fill.point) else {
                    return;
                };
                s.edit_gradient(|gradient| {
                    let source = gradient.stops[index.min(gradient.stops.len() - 1)];
                    let (hue, saturation, value) = rgb_to_hsv(
                        f32::from(source.r) / 255.0,
                        f32::from(source.g) / 255.0,
                        f32::from(source.b) / 255.0,
                    );
                    let [r, g, b] =
                        hsv_to_rgb((hue + 0.09).rem_euclid(1.0), saturation.max(0.3), value)
                            .map(|c| (c * 255.0).round() as u8);
                    let (x, y) = free_spot(gradient);
                    gradient.stops.push(GradientStop::point(x, y, r, g, b));
                });
                s.show_point(count);
            }),
        )
        .child(
            control("gradient-shuffle", Icon::Redo, &i18n::t("Shuffle"), true, t).on_press(
                move |s: &mut S, _: &mut Tx| {
                    let fresh = shuffled_points(count);
                    s.edit_gradient(|gradient| gradient.stops = fresh);
                    s.show_point(0);
                },
            ),
        );
    let plane = el().size(FIELD, SQUARE).child(plane).child(controls);

    // Washes the selected point towards white.
    let stop = gradient.stops[fill.point.min(count - 1)];
    let (base, amount) = tint_split((stop.r, stop.g, stop.b));
    let ramp: Vec<u8> = (0..64)
        .flat_map(|x| {
            let (r, g, b) = tint_mix(base, f64::from(x) / 63.0);
            [r, g, b, 255]
        })
        .collect();
    let tint = el()
        .key("gradient-tint")
        .role("slider")
        .label(i18n::t("Tint"))
        .range_value(amount, 0.0, 1.0)
        .focusable(true)
        .size(FIELD, 16.0)
        .cursor(Cursor::Pointer)
        .on_drag(move |s: &mut S, d, _: &mut Tx| {
            if d.w > 0.0 {
                s.set_fill_color(tint_mix(base, f64::from(d.x / d.w).clamp(0.0, 1.0)));
            }
        })
        .child(
            el().absolute(0.0, 3.0)
                .size(FIELD, 10.0)
                .radius(5.0)
                .pixels_fit(&Pixels::from_rgba(64, 1, ramp), SurfaceFit::Stretch)
                .inert(),
        )
        .child(knob(
            amount as f32 * FIELD,
            8.0,
            [FIELD, 16.0],
            swatch((stop.r, stop.g, stop.b)),
        ));
    [plane, tint]
}

fn image_card<S: FillHost>(t: &Theme) -> El {
    sheet::<S>(t)
        .child(widgets::label(
            &i18n::t("Custom Image"),
            13.0,
            600.0,
            t.text,
        ))
        .child(
            col()
                .key("fill-choose-image")
                .role("button")
                .label(i18n::t("Choose image"))
                .focusable(true)
                .w_full()
                .h(150.0)
                .gap(8.0)
                .radius(10.0)
                .fill(t.hover)
                .hover(t.press)
                .center()
                .cursor(Cursor::Pointer)
                .accepts_files(super::is_supported_image)
                .on_drop_files(|s: &mut S, paths, _: &mut Tx| s.drop_fill_image(paths))
                .on_press(|s: &mut S, tx: &mut Tx| {
                    s.choose_fill_image(tx);
                })
                .child(
                    el().size(20.0, 20.0)
                        .radius(10.0)
                        .fill(t.text)
                        .center()
                        .child(icons::icon(Icon::Plus, 14.0, t.panel)),
                )
                .child(widgets::label(
                    &i18n::t("Choose image"),
                    14.0,
                    700.0,
                    t.text,
                ))
                .child(widgets::label(
                    &i18n::t("Or drop it here"),
                    12.0,
                    400.0,
                    t.text_muted,
                )),
        )
}

const COLOR_NAMES: [(&str, u32); 40] = [
    ("Black", 0x000000),
    ("Charcoal", 0x222222),
    ("Dark gray", 0x444444),
    ("Gray", 0x808080),
    ("Silver", 0xc0c0c0),
    ("Light gray", 0xdddddd),
    ("White", 0xffffff),
    ("Maroon", 0x800000),
    ("Crimson", 0xb0203a),
    ("Red", 0xff0000),
    ("Coral", 0xf46a5e),
    ("Salmon", 0xfa9a8a),
    ("Rose", 0xb45b69),
    ("Pink", 0xf13dae),
    ("Light pink", 0xffc2e7),
    ("Brown", 0x8b4513),
    ("Tan", 0xd2b48c),
    ("Beige", 0xf5f0dc),
    ("Orange", 0xff8c1a),
    ("Peach", 0xffc9a0),
    ("Gold", 0xd4af37),
    ("Yellow", 0xffe135),
    ("Cream", 0xfff6c8),
    ("Olive", 0x808000),
    ("Lime", 0x80e000),
    ("Green", 0x2ea043),
    ("Dark green", 0x0b5a32),
    ("Mint", 0xc6efcc),
    ("Teal", 0x008b8b),
    ("Turquoise", 0x57d0c4),
    ("Cyan", 0x00d8ff),
    ("Sky blue", 0x87c8f0),
    ("Blue", 0x0a84ff),
    ("Royal blue", 0x3a55d9),
    ("Navy", 0x0a1a5c),
    ("Indigo", 0x3f2a8c),
    ("Purple", 0x8950f7),
    ("Violet", 0xb47cf0),
    ("Lavender", 0xdac7fa),
    ("Plum", 0x6e2a5a),
];

/// The closest everyday name, weighted the way the eye separates channels.
fn color_name((r, g, b): (u8, u8, u8)) -> &'static str {
    let distance = |rgb: u32| {
        let [_, nr, ng, nb] = rgb.to_be_bytes();
        let delta = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        2 * delta(r, nr) + 4 * delta(g, ng) + 3 * delta(b, nb)
    };
    COLOR_NAMES
        .iter()
        .min_by_key(|(_, rgb)| distance(*rgb))
        .map_or("", |(name, _)| name)
}

/// The colour, its hex code and name, beside the pointer.
pub(super) fn loupe(s: &RuneImageEditorState, t: &Theme) -> Option<El> {
    const WIDTH: f32 = 168.0;
    const HEIGHT: f32 = 56.0;
    let ((r, g, b), name) = s.sampled()?;
    let [x, y] = s.pointer;
    // Below and right of the pointer, flipping inside the canvas.
    let left = if x + 20.0 + WIDTH > s.canvas_size[0] {
        x - 20.0 - WIDTH
    } else {
        x + 20.0
    };
    let top = if y + 20.0 + HEIGHT > s.canvas_size[1] {
        y - 20.0 - HEIGHT
    } else {
        y + 20.0
    };
    Some(
        row()
            .key("eyedropper-loupe")
            .absolute(super::theme::SIDEBAR_WIDTH + left, top)
            .size(WIDTH, HEIGHT)
            .px(10.0)
            .gap(10.0)
            .items_center()
            .radius(12.0)
            .fill(t.panel)
            .border(1.0, t.border)
            .inert()
            .child(
                el().size(36.0, 36.0)
                    .radius(18.0)
                    .fill(swatch((r, g, b)))
                    .border(2.0, Color::WHITE),
            )
            .child(
                col()
                    .gap(2.0)
                    .child(widgets::label(&i18n::t(name), 13.0, 600.0, t.text))
                    .child(widgets::label(
                        &format!("#{r:02X}{g:02X}{b:02X}"),
                        12.0,
                        500.0,
                        t.text_secondary,
                    )),
            ),
    )
}

/// The popover, beside the sidebar and level with its tile.
pub(crate) fn popover<S: FillHost>(s: &S, t: &Theme) -> Option<El> {
    // The eyedropper needs the picture uncovered.
    let fill = s.fill_state().as_ref().filter(|fill| !fill.sampling)?;
    let _ = options::track;
    let (content, anchor, gap) = match fill.kind {
        FillKind::Text => {
            let popup = sheet::<S>(t)
                .key("motion-color-popover")
                .fill(t.card)
                .children(color_page::<S>(fill))
                .child(hex_row::<S>(fill, t))
                .anchored("motion-custom-color", Side::Left, Align::Center, 24.0);
            return Some(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .on_press(|s: &mut S, _: &mut Tx| s.close_fill())
                    .child(popup),
            );
        }
        FillKind::Image => (image_card::<S>(t), "background-image-field", GAP),
        FillKind::Frame => {
            let content = sheet::<S>(t)
                .children(color_page::<S>(fill))
                .child(hex_row::<S>(fill, t));
            (content, "metal-row", GAP)
        }
        FillKind::Color => {
            let tabs = row()
                .key("fill-tabs")
                .w_full()
                .px(3.0)
                .py(3.0)
                .radius(8.0)
                .fill(t.hover)
                .child(tab_button::<S>(
                    "fill-tab-color",
                    &i18n::t("Color"),
                    Tab::Color,
                    fill.tab,
                    t,
                ))
                .child(tab_button::<S>(
                    "fill-tab-gradient",
                    &i18n::t("Gradient"),
                    Tab::Gradient,
                    fill.tab,
                    t,
                ));
            let page = match fill.tab {
                Tab::Color => color_page::<S>(fill),
                Tab::Gradient => gradient_page(s, fill, t),
            };
            let content = sheet::<S>(t)
                .child(tabs)
                .children(page)
                .child(hex_row::<S>(fill, t));
            (content, "background-color-field", GAP)
        }
    };
    Some(content.anchored(anchor, Side::Right, Align::Start, gap))
}
