//! Left Appearance sidebar, laid out as an inspector: divided sections, a muted
//! label column, and compact filled fields.

use crate::i18n;
use rune::{
    canvas, col, el, row, text_input, Color, Cursor, El, LineCap, Phase, Pixels, Shape, SurfaceFit,
    TextStyle, Tx,
};

use crate::capture::editor::types::{BackgroundStyle, DrawColor, FrameStyle};
use crate::recording::editor::model::background_render::render_gradient;
use crate::recording::editor::model::{MotionSceneShadowPreset, WatermarkMode};

use super::icons::{self, Icon};
use super::previews::{self, WATERMARK_STYLES};
use super::theme::Theme;
use super::widgets;
use super::{AppearanceSection, RuneImageEditorState};

/// Horizontal padding of the header and every section.
use super::widgets::{FIELD_HEIGHT, FIELD_RADIUS, INSET};
/// Sidebar width less its border and both insets.
const CONTENT_WIDTH: f32 = 232.0;
const WALLPAPER_COLUMNS: usize = 5;
/// Five tiles and four 6px gaps across the content column.
const WALLPAPER_WIDTH: f32 = (CONTENT_WIDTH - 24.0) / WALLPAPER_COLUMNS as f32;
const WALLPAPER_HEIGHT: f32 = 32.0;
const PAD_SIZE: f32 = 112.0;
const PAD_TRAVEL: f32 = 40.0;

pub(super) fn appearance_sidebar(s: &RuneImageEditorState, t: &Theme) -> El {
    let sharing = s.share_busy.load(std::sync::atomic::Ordering::Acquire);
    let mut sidebar = widgets::sidebar(t)
        .key("left-sidebar")
        .child(share_row(sharing, t));
    if s.motion.active() {
        sidebar = sidebar.child(super::motion::navigation(s, t));
        if let Some(page) = super::motion::left_page(s, t) {
            return sidebar.child(page);
        }
    }
    sidebar.child(widgets::sidebar_scroll(
        "left-sidebar-scroll",
        background_tab(s, t),
    ))
}

/// `busy` while the upload runs; a video is encoded first, which takes a while.
fn share_row(busy: bool, t: &Theme) -> El {
    let blue = Color::srgb(0x0A84FF);
    let label = if busy {
        i18n::t("Sharing…")
    } else {
        i18n::t("Share")
    };
    row()
        .key("share-row")
        .w_full()
        .px(INSET)
        .pt(12.0)
        .pb(10.0)
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(
            row()
                .key("share-button")
                .role("button")
                .label(label.clone())
                .focusable(true)
                .min_w(92.0)
                .px(10.0)
                .disabled(busy)
                .opacity(if busy { 0.6 } else { 1.0 })
                .h(30.0)
                .gap(6.0)
                .radius(8.0)
                .items_center()
                .justify_center()
                .fill(blue)
                .hover(Color::srgb(0x0070E0))
                .press(t.press)
                .cursor(Cursor::Pointer)
                .child(icons::icon(Icon::ShareNodes, 16.0, Color::WHITE))
                .child(widgets::label(&label, 13.0, 500.0, Color::WHITE))
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.share_image()),
        )
        .child(
            el().key("copy-button")
                .role("button")
                .label(i18n::t("Copy"))
                .help(i18n::t("Copy"))
                .focusable(true)
                .size(30.0, 30.0)
                .radius(8.0)
                .fill(t.hover)
                .hover(t.press)
                .press(t.press)
                .center()
                .cursor(Cursor::Pointer)
                .child(icons::icon(Icon::CopyFilled, 17.0, t.text))
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.copy_image()),
        )
}

fn background_tab(s: &RuneImageEditorState, t: &Theme) -> El {
    let (_, _, radius, _) = s.background_values();
    col()
        .key("appearance-content")
        .w_full()
        .child(wallpapers_section(s, t))
        .child(background_section(s, t))
        .child(
            col()
                .key("appearance-tools")
                .w_full()
                .child(widgets::group_divider(t))
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Border,
                    &i18n::t("Border"),
                    border_body(t, radius),
                ))
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Style,
                    &i18n::t("Style"),
                    style_body(s, t),
                ))
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Shadow,
                    &i18n::t("Shadow"),
                    shadow_body(s, t),
                ))
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Watermark,
                    &i18n::t("Watermark"),
                    watermark_body(s, t),
                )),
        )
}

fn background_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let (padding, blur, _, noise) = s.background_values();
    let none = s.background_is_none();
    widgets::panel_section("background-section", t)
        .pb(12.0)
        .gap(8.0)
        .child(widgets::section_header(&i18n::t("Background"), t).h(32.0))
        .child(color_row(s, t))
        .child(image_row(s, t))
        .child(widgets::field_slider(
            "padding-slider",
            &i18n::t("Padding"),
            padding,
            0.0,
            200.0,
            format!("{padding:.0}%"),
            t,
            RuneImageEditorState::set_background_padding,
            true,
            false,
        ))
        .child(widgets::field_slider(
            "blur-slider",
            &i18n::t("Blur"),
            blur,
            0.0,
            1.0,
            format!("{:.0}%", blur * 100.0),
            t,
            RuneImageEditorState::set_background_blur,
            s.background_is_blurrable(),
            false,
        ))
        .child(widgets::field_slider(
            "noise-slider",
            &i18n::t("Noise"),
            noise,
            0.0,
            1.0,
            format!("{:.0}%", noise * 100.0),
            t,
            RuneImageEditorState::set_background_noise,
            !none,
            false,
        ))
        .children(
            s.background_blur_hint()
                .map(|hint| widgets::label(&i18n::t(hint), 11.0, 400.0, t.text_muted).wrap()),
        )
}

fn color_row(s: &RuneImageEditorState, t: &Theme) -> El {
    let style = s.editor.as_ref().map(|editor| &editor.background_style);
    let chosen = match style {
        Some(BackgroundStyle::PlainColor(color)) => {
            let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let (r, g, b) = (byte(color.r), byte(color.g), byte(color.b));
            Some((
                swatch().fill(widgets::draw_color(*color)),
                format!("#{r:02X}{g:02X}{b:02X}"),
            ))
        }
        Some(BackgroundStyle::Gradient(gradient)) => {
            let bitmap = render_gradient(gradient, 36, 36);
            let rgba = bitmap
                .pixels
                .chunks_exact(3)
                .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 255])
                .collect();
            let pixels = Pixels::from_rgba(bitmap.width, bitmap.height, rgba);
            Some((
                swatch().pixels_fit(&pixels, SurfaceFit::Fill),
                i18n::t("Gradient"),
            ))
        }
        _ => None,
    };
    source_row(
        "background-color",
        &i18n::t("Color"),
        chosen,
        &i18n::t("Choose color"),
        t,
        super::fill::FillKind::Color,
    )
}

fn image_row(s: &RuneImageEditorState, t: &Theme) -> El {
    let style = s.editor.as_ref().map(|editor| &editor.background_style);
    let chosen = match style {
        Some(BackgroundStyle::Wallpaper(path)) => {
            let bundled = s.wallpapers.iter().position(|w| &w.path == path);
            let pixels = match bundled {
                Some(index) => Some(&s.wallpapers[index].pixels),
                None => s
                    .image_thumb
                    .as_ref()
                    .filter(|(thumb, _)| thumb == path)
                    .map(|(_, pixels)| pixels),
            };
            let name = match bundled {
                Some(index) => wallpaper_name(index),
                None => short_name(path),
            };
            let thumb = match pixels {
                Some(pixels) => swatch().pixels_fit(pixels, SurfaceFit::Fill),
                None => swatch().fill(t.hover),
            };
            Some((thumb, name))
        }
        Some(BackgroundStyle::Blurred(_)) => Some((swatch().fill(t.hover), i18n::t("Blurred"))),
        _ => None,
    };
    source_row(
        "background-image",
        &i18n::t("Image"),
        chosen,
        &i18n::t("Choose image"),
        t,
        super::fill::FillKind::Image,
    )
}

fn wallpaper_name(index: usize) -> String {
    i18n::tfmt(
        "Wallpaper {number}",
        &[("number", &(index + 1).to_string())],
    )
}

fn swatch() -> El {
    el().size(18.0, 18.0).radius(4.0)
}

pub(crate) fn short_name(path: &std::path::Path) -> String {
    const LIMIT: usize = 18;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.chars().count() <= LIMIT {
        return name;
    }
    let head: String = name.chars().take(LIMIT - 1).collect();
    format!("{head}…")
}

/// A background source: it opens its popover, and × removes the background.
fn source_row(
    key: &'static str,
    title: &str,
    chosen: Option<(El, String)>,
    empty: &str,
    t: &Theme,
    kind: super::fill::FillKind,
) -> El {
    let field = picker_field(
        key,
        title,
        chosen,
        empty,
        "background-none",
        t,
        move |s: &mut RuneImageEditorState, _| s.toggle_fill(kind),
        |s| s.background_none(),
    );
    widgets::property_row(title, field, t)
}

/// A field showing what is picked, with × to clear it.
pub(crate) fn picker_field<S: 'static>(
    key: &'static str,
    title: &str,
    chosen: Option<(El, String)>,
    empty: &str,
    clear_key: &'static str,
    t: &Theme,
    open: impl Fn(&mut S, &mut Tx) + 'static,
    clear: fn(&mut S),
) -> El {
    let active = chosen.is_some();
    let (thumb, text, color) = match chosen {
        Some((thumb, text)) => (thumb, text, t.text),
        None => (
            swatch()
                .border(1.0, t.border_strong)
                .center()
                .child(icons::icon(Icon::Plus, 11.0, t.text_muted)),
            empty.to_string(),
            t.text_muted,
        ),
    };
    let ink = widgets::ink_color(t);
    // Popovers hang off the whole field, which keeps its width when × appears.
    let mut field = row()
        .key(format!("{key}-field"))
        .w_full()
        .h(FIELD_HEIGHT)
        .radius(FIELD_RADIUS)
        .fill(if active {
            ink.alpha(0.11)
        } else {
            widgets::field_fill(t)
        })
        .child(
            row()
                .key(key)
                .role("button")
                .label(title.to_string())
                .checked(active)
                .focusable(true)
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .px(5.0)
                .gap(8.0)
                .radius(FIELD_RADIUS)
                .items_center()
                .hover(t.hover)
                .press(t.press)
                .cursor(Cursor::Pointer)
                .on_press(open)
                .child(thumb)
                .child(widgets::label(&text, 12.0, 500.0, color)),
        );
    if active {
        field = field.child(
            el().key(clear_key)
                .role("button")
                .label(i18n::t("Remove"))
                .help(i18n::t("Remove"))
                .focusable(true)
                .size(FIELD_HEIGHT, FIELD_HEIGHT)
                .radius(FIELD_RADIUS)
                .center()
                .hover(t.hover)
                .press(t.press)
                .cursor(Cursor::Pointer)
                .child(icons::icon(Icon::Close, 11.0, t.text_secondary))
                .on_press(move |s: &mut S, _: &mut Tx| clear(s)),
        );
    }
    field
}

/// The square icon action at the right of a section header.
fn header_glyph(kind: Icon, t: &Theme) -> El {
    el().size(22.0, 22.0)
        .radius(FIELD_RADIUS)
        .center()
        .child(icons::icon(kind, 14.0, t.text_secondary))
}

fn wallpapers_section(s: &RuneImageEditorState, t: &Theme) -> El {
    wallpaper_grid(
        &s.wallpapers,
        s.wallpaper_expanded(),
        |i| s.wallpaper_selected(i),
        RuneImageEditorState::toggle_wallpaper_expanded,
        RuneImageEditorState::apply_wallpaper,
        t,
    )
}

pub(crate) fn wallpaper_grid<S: 'static>(
    wallpapers: &[super::Wallpaper],
    expanded: bool,
    selected: impl Fn(usize) -> bool,
    toggle: fn(&mut S),
    apply: fn(&mut S, usize),
    t: &Theme,
) -> El {
    let len = wallpapers.len();
    let shown = if expanded {
        len
    } else {
        len.min(super::SCREEN_WALLPAPERS)
    };
    let mut header = widgets::section_header(&i18n::t("Wallpapers"), t);
    if len > super::SCREEN_WALLPAPERS {
        let title = if expanded {
            i18n::t("Show less")
        } else {
            i18n::t("Show more")
        };
        header = header.child(
            header_glyph(
                if expanded {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                },
                t,
            )
            .key("wallpaper-more")
            .role("button")
            .label(title.clone())
            .help(title)
            .checked(expanded)
            .focusable(true)
            .hover(t.hover)
            .press(t.press)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut S, _: &mut Tx| toggle(s)),
        );
    }
    let mut grid = col().key("wallpaper-grid").w_full().gap(6.0);
    for start in (0..shown).step_by(WALLPAPER_COLUMNS) {
        let mut line = row().w_full().gap(6.0);
        for index in start..(start + WALLPAPER_COLUMNS).min(shown) {
            let wallpaper = &wallpapers[index];
            let active = selected(index);
            line = line.child(
                el().key(format!("wallpaper-{index}"))
                    .role("button")
                    .label(wallpaper_name(index))
                    .help(i18n::t("Use this wallpaper"))
                    .focusable(true)
                    .w(WALLPAPER_WIDTH)
                    .h(WALLPAPER_HEIGHT)
                    .radius(FIELD_RADIUS)
                    .border(if active { 2.0 } else { 0.0 }, t.accent)
                    .hover(t.hover)
                    .press(t.press)
                    .cursor(Cursor::Pointer)
                    .pixels_fit(&wallpaper.pixels, SurfaceFit::Fill)
                    .on_press(move |s: &mut S, _: &mut Tx| apply(s, index)),
            );
        }
        grid = grid.child(line);
    }
    widgets::panel_section("wallpaper-section", t)
        .pb(12.0)
        .child(header)
        .child(grid)
}

fn tool_row(
    s: &RuneImageEditorState,
    t: &Theme,
    kind: AppearanceSection,
    title: &str,
    body: El,
) -> El {
    let open = s.section_open(kind);
    let key = section_key(kind);
    widgets::panel_section(format!("appearance-section-{key}"), t)
        .child(
            widgets::section_header(title, t)
                .key(format!("appearance-toggle-{key}"))
                .role("button")
                .label(title.to_string())
                .checked(open)
                .focusable(true)
                .hover(Color::TRANSPARENT)
                .press(Color::TRANSPARENT)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.toggle_section(kind))
                .child(header_glyph(if open { Icon::Minus } else { Icon::Plus }, t)),
        )
        .child(if open {
            col().w_full().pb(12.0).child(body)
        } else {
            el()
        })
}

fn section_key(section: AppearanceSection) -> &'static str {
    match section {
        AppearanceSection::Border => "border",
        AppearanceSection::Style => "style",
        AppearanceSection::Shadow => "shadow",
        AppearanceSection::Watermark => "watermark",
    }
}

fn border_body(t: &Theme, radius: f32) -> El {
    corner_controls(t, radius, RuneImageEditorState::set_background_radius)
}

pub(crate) fn corner_controls<S: 'static>(t: &Theme, radius: f32, set: fn(&mut S, f32)) -> El {
    let mut corners = widgets::segment_tray("corner-presets", t);
    for (label, value, path) in [
        ("Sharp", 0.0_f32, "M4 4H20V20"),
        ("Curved", 20.0_f32, "M4 4C14 4 20 10 20 20"),
        ("Round", 40.0_f32, "M4 4H10A10 10 0 0 1 20 14V20"),
    ] {
        let active = (radius - value).abs() < 0.5;
        let color = if active { t.text } else { t.text_muted };
        corners = corners.child(
            widgets::segment(
                format!("corner-{}", label.to_lowercase()),
                &i18n::t(label),
                active,
                t,
            )
            .help(i18n::t(label))
            .grow(1.0)
            .w_full()
            .on_press(move |s: &mut S, _: &mut Tx| set(s, value))
            .child(
                canvas(
                    Shape::new()
                        .stroke_svg(path, 2.0, LineCap::Round, color)
                        .view_box(24.0, 24.0),
                )
                .size(14.0, 14.0),
            ),
        );
    }
    col()
        .key("border-body")
        .w_full()
        .gap(8.0)
        .child(widgets::property_row(&i18n::t("Corners"), corners, t))
        .child(widgets::property_row(
            &i18n::t("Radius"),
            widgets::value_field(
                "radius-slider",
                &i18n::t("Radius"),
                radius,
                0.0,
                40.0,
                format!("{radius:.0}"),
                t,
                true,
                move |s: &mut S, v, _| set(s, v),
            ),
            t,
        ))
}

const TILE_COLUMNS: usize = 4;
/// Four tiles and three 6px gaps across the content column.
const TILE_WIDTH: f32 = (CONTENT_WIDTH - 18.0) / TILE_COLUMNS as f32;

/// A preview with its name underneath, ringed when picked.
fn preview_tile(
    key: String,
    title: &str,
    active: bool,
    pixels: Option<&Pixels>,
    t: &Theme,
    pick: impl Fn(&mut RuneImageEditorState) + 'static,
) -> El {
    let mut art = el()
        .key(key)
        .role("button")
        .label(title.to_string())
        .checked(active)
        .focusable(true)
        .size(
            TILE_WIDTH,
            TILE_WIDTH * previews::ART_HEIGHT / previews::ART_WIDTH,
        )
        .radius(FIELD_RADIUS)
        .border(
            if active { 2.0 } else { 0.0 },
            if active { t.text } else { Color::TRANSPARENT },
        )
        .hover(t.hover)
        .press(t.press)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| pick(s));
    if let Some(pixels) = pixels {
        art = art.pixels_fit(pixels, SurfaceFit::Fill);
    }
    col()
        .w(TILE_WIDTH)
        .items_center()
        .gap(4.0)
        .child(art)
        .child(widgets::label(
            title,
            10.0,
            if active { 600.0 } else { 400.0 },
            if active { t.accent } else { t.text_muted },
        ))
}

fn style_body(s: &RuneImageEditorState, t: &Theme) -> El {
    let current = s.frame_style();
    let mut grid = col().key("frame-style-grid").w_full().gap(8.0);
    let styles = FrameStyle::OFFERED;
    for start in (0..styles.len()).step_by(TILE_COLUMNS) {
        let mut line = row().w_full().gap(6.0);
        for index in start..(start + TILE_COLUMNS).min(styles.len()) {
            let style = styles[index];
            line = line.child(preview_tile(
                format!("frame-style-{}", style.label().to_lowercase()),
                &i18n::t(style.label()),
                style == current,
                s.previews.frames.get(index),
                t,
                move |s| s.pick_frame_style(style),
            ));
        }
        grid = grid.child(line);
    }
    if current == FrameStyle::LiquidMetal {
        grid = grid.child(metal_row(s, t));
    }
    grid
}

const METALS: [(&str, u32); 4] = [
    ("Chrome", 0xe9ecf0),
    ("Gold", 0xf3c56b),
    ("Rose gold", 0xf2b7a2),
    ("Gunmetal", 0x8d949e),
];

/// The ready metals, and a swatch that opens the colour popover.
fn metal_row(s: &RuneImageEditorState, t: &Theme) -> El {
    let tint = s.frame_tint();
    let swatch = |key: &'static str, name: String, chosen: bool| {
        el().key(key)
            .role("button")
            .label(name.clone())
            .help(name)
            .checked(chosen)
            .focusable(true)
            .size(26.0, 26.0)
            .radius(13.0)
            .center()
            .cursor(Cursor::Pointer)
            .border(2.0, if chosen { t.accent } else { Color::TRANSPARENT })
    };
    let mut line = row().key("metal-row").w_full().gap(8.0).items_center();
    for (name, rgb) in METALS {
        let channel = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
        let color = DrawColor::new(channel(16), channel(8), channel(0), 1.0);
        let chosen =
            (tint.r - color.r).abs() + (tint.g - color.g).abs() + (tint.b - color.b).abs() < 0.01;
        line = line.child(
            swatch(name, i18n::t(name), chosen)
                .fill(widgets::draw_color(color))
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_frame_tint(color)),
        );
    }
    line.child(
        swatch("metal-custom", i18n::t("Custom colour"), false)
            .fill(t.selected)
            .child(icons::icon(Icon::Plus, 12.0, t.text))
            .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.open_frame_fill()),
    )
}

fn shadow_body(s: &RuneImageEditorState, t: &Theme) -> El {
    let current = s.scene_shadow_preset();
    let opacity = s.scene_shadow_opacity();
    let (lx, ly) = s.scene_shadow_light();
    let mut presets = row().w_full().gap(6.0);
    for (index, preset) in MotionSceneShadowPreset::ALL.iter().enumerate() {
        let preset = *preset;
        presets = presets.child(preview_tile(
            format!("shadow-preset-{}", preset.label().to_lowercase()),
            &i18n::t(preset.label()),
            preset == current,
            s.previews.shadows.get(index),
            t,
            move |s| s.set_shadow_preset(preset),
        ));
    }
    col()
        .key("shadow-body")
        .w_full()
        .gap(8.0)
        .child(presets)
        .child(widgets::field_slider(
            "shadow-opacity-slider",
            &i18n::t("Opacity"),
            opacity,
            0.0,
            1.0,
            format!("{:.0}%", opacity * 100.0),
            t,
            RuneImageEditorState::set_shadow_opacity,
            true,
            false,
        ))
        .child(
            row()
                .w_full()
                .child(widgets::property_label(&i18n::t("Light"), t))
                .child(light_pad(lx, ly, t)),
        )
}

fn light_pad(lx: f32, ly: f32, t: &Theme) -> El {
    let dot = 14.0;
    let centre = PAD_SIZE * 0.5;
    let dot_x = centre + lx.clamp(-1.0, 1.0) * PAD_TRAVEL - dot * 0.5;
    let dot_y = centre + ly.clamp(-1.0, 1.0) * PAD_TRAVEL - dot * 0.5;
    let guide = widgets::ink_color(t).alpha(0.10);
    el().key("shadow-light-pad")
        .role("slider")
        .label(i18n::t("Adjust light"))
        .range_value(0.0, 0.0, 1.0)
        .focusable(true)
        .size(PAD_SIZE, PAD_SIZE)
        .radius(FIELD_RADIUS + 2.0)
        .fill(widgets::field_fill(t))
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if matches!(d.phase, Phase::Down | Phase::Move) {
                let size = d.w.min(d.h).max(1.0);
                let travel = (size * PAD_TRAVEL / PAD_SIZE).max(1.0);
                let x = ((d.x - size * 0.5) / travel).clamp(-1.0, 1.0);
                let y = ((d.y - size * 0.5) / travel).clamp(-1.0, 1.0);
                s.set_shadow_light(x, y);
            }
        })
        .child(
            el().absolute(centre - 0.5, centre - PAD_TRAVEL)
                .size(1.0, PAD_TRAVEL * 2.0)
                .fill(guide)
                .inert(),
        )
        .child(
            el().absolute(centre - PAD_TRAVEL, centre - 0.5)
                .size(PAD_TRAVEL * 2.0, 1.0)
                .fill(guide)
                .inert(),
        )
        .child(
            el().absolute(dot_x, dot_y)
                .size(dot, dot)
                .radius(dot * 0.5)
                .fill(t.accent)
                .border(2.0, Color::WHITE),
        )
}

fn watermark_body(s: &RuneImageEditorState, t: &Theme) -> El {
    let mode = s.watermark_mode();
    let style = s.watermark_style();
    let dark = s.watermark_dark();
    let size = s.watermark_size();
    let inset = s.watermark_inset();

    let mut modes = widgets::segment_tray("watermark-modes", t);
    for (mode_value, label) in [
        (WatermarkMode::Text, "Text"),
        (WatermarkMode::Image, "Image"),
        (WatermarkMode::ImageText, "Both"),
    ] {
        modes = modes.child(
            widgets::segment_button(
                format!("watermark-mode-{}", label.to_lowercase()),
                &i18n::t(label),
                mode == mode_value,
                t,
            )
            .grow(1.0)
            .w_full()
            .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                s.set_watermark_mode(mode_value)
            }),
        );
    }
    let text_field = row()
        .key("watermark-text-row")
        .w_full()
        .h(FIELD_HEIGHT)
        .px(9.0)
        .gap(8.0)
        .radius(FIELD_RADIUS)
        .fill(widgets::field_fill(t))
        .items_center()
        .child(icons::icon(Icon::TextField, 14.0, t.text_muted))
        .child(
            text_input(&s.watermark_text, TextStyle::new(12.0, 400.0))
                .key("watermark-text")
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .color(t.text)
                .placeholder(i18n::t("Watermark"), t.text_muted)
                .on_edit(|s: &mut RuneImageEditorState| &mut s.watermark_text)
                .on_input_change(|s: &mut RuneImageEditorState, _: &mut Tx| {
                    s.sync_watermark_text()
                }),
        );
    let chosen = s.watermark_image_name().map(|name| {
        let thumb = match &s.watermark_thumb {
            Some((_, pixels)) => swatch().pixels_fit(pixels, SurfaceFit::Fit),
            None => swatch().fill(t.hover),
        };
        (thumb, short_name(std::path::Path::new(&name)))
    });
    let image_field = picker_field(
        "watermark-image",
        &i18n::t("Choose Watermark Image"),
        chosen,
        &i18n::t("Choose image"),
        "watermark-clear-image",
        t,
        |s: &mut RuneImageEditorState, tx| s.choose_watermark_image(tx),
        |s| s.clear_watermark_image(),
    );

    let mut finishes = row().key("watermark-styles").w_full().gap(6.0);
    for (index, &(value, label)) in WATERMARK_STYLES.iter().enumerate() {
        finishes = finishes.child(preview_tile(
            format!("watermark-style-{}", label.to_lowercase()),
            &i18n::t(label),
            style == value,
            s.previews.marks[usize::from(dark)].get(index),
            t,
            move |s| s.set_watermark_style(value),
        ));
    }

    let tone = widgets::segment_tray("watermark-tone", t)
        .child(
            widgets::segment_button("watermark-tone-light", &i18n::t("Light"), !dark, t)
                .grow(1.0)
                .w_full()
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.set_watermark_dark(false)),
        )
        .child(
            widgets::segment_button("watermark-tone-dark", &i18n::t("Dark"), dark, t)
                .grow(1.0)
                .w_full()
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.set_watermark_dark(true)),
        );

    col()
        .key("watermark-body")
        .w_full()
        .gap(8.0)
        .child(widgets::property_row(&i18n::t("Show"), modes, t))
        .child(widgets::property_row(&i18n::t("Text"), text_field, t))
        .child(widgets::property_row(&i18n::t("Image"), image_field, t))
        .child(finishes)
        .child(widgets::property_row(&i18n::t("Tone"), tone, t))
        .child(
            row()
                .w_full()
                .child(widgets::property_label(&i18n::t("Position"), t))
                .child(watermark_pad(s, t)),
        )
        .child(widgets::field_slider(
            "watermark-size",
            &i18n::t("Size"),
            size,
            0.02,
            0.8,
            format!("{:.0}%", size * 100.0),
            t,
            RuneImageEditorState::set_watermark_size,
            true,
            false,
        ))
        .child(widgets::field_slider(
            "watermark-inset",
            &i18n::t("Inset"),
            inset,
            0.0,
            0.45,
            format!("{:.0}%", inset * 100.0),
            t,
            RuneImageEditorState::set_watermark_inset,
            true,
            false,
        ))
}

/// The mark's place on the canvas, on the same kind of pad as the light.
fn watermark_pad(s: &RuneImageEditorState, t: &Theme) -> El {
    const DOT: f32 = 14.0;
    const EDGE: f32 = 8.0;
    let (x, y) = s.watermark_position();
    let (width, height) = (PAD_SIZE, PAD_SIZE * 0.64);
    let (travel_x, travel_y) = (width - 2.0 * EDGE - DOT, height - 2.0 * EDGE - DOT);
    let guide = widgets::ink_color(t).alpha(0.10);
    el().key("watermark-pad")
        .role("slider")
        .label(i18n::t("Watermark position"))
        .range_value(0.0, 0.0, 1.0)
        .focusable(true)
        .size(width, height)
        .radius(FIELD_RADIUS + 2.0)
        .fill(widgets::field_fill(t))
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if matches!(d.phase, Phase::Down | Phase::Move) {
                let inset = EDGE + DOT * 0.5;
                let x = (d.x - inset) / (d.w - 2.0 * inset).max(1.0);
                let y = (d.y - inset) / (d.h - 2.0 * inset).max(1.0);
                s.set_watermark_position(snap(x.clamp(0.0, 1.0)), snap(y.clamp(0.0, 1.0)));
            }
        })
        .child(
            el().absolute(width * 0.5 - 0.5, EDGE)
                .size(1.0, height - 2.0 * EDGE)
                .fill(guide)
                .inert(),
        )
        .child(
            el().absolute(EDGE, height * 0.5 - 0.5)
                .size(width - 2.0 * EDGE, 1.0)
                .fill(guide)
                .inert(),
        )
        .child(
            el().absolute(
                EDGE + x.clamp(0.0, 1.0) * travel_x,
                EDGE + y.clamp(0.0, 1.0) * travel_y,
            )
            .size(DOT, DOT)
            .radius(DOT * 0.5)
            .fill(t.accent)
            .border(2.0, Color::WHITE)
            .inert(),
        )
}

fn snap(v: f32) -> f32 {
    for target in [0.0, 0.5, 1.0] {
        if (v - target).abs() < 0.06 {
            return target;
        }
    }
    v
}
