//! Left Appearance sidebar, matching the GTK editor's Background and Colors tabs.

use rune::{
    canvas, col, el, row, text_input, Color, Cursor, El, LineCap, Phase, Shape, SurfaceFit,
    TextStyle, Tx,
};

use crate::capture::editor::types::FrameStyle;
use crate::recording::editor::model::{MotionSceneShadowPreset, WatermarkMode, WatermarkStyle};

use super::icons::{self, Icon};
use super::theme::Theme;
use super::widgets;
use super::{AppearanceSection, RuneImageEditorState};

/// Four tiles and three 6px gaps across the 233px content column.
const WALLPAPER_WIDTH: f32 = 53.75;
const PAD_SIZE: f32 = 136.0;
const PAD_TRAVEL: f32 = 48.0;
const WATERMARK_PAD_WIDTH: f32 = 233.0;
const WATERMARK_PAD_HEIGHT: f32 = 110.0;
const WATERMARK_PAD_INSET: f32 = 10.0;

pub(super) fn appearance_sidebar(s: &RuneImageEditorState, t: &Theme) -> El {
    widgets::sidebar(t)
        .key("left-sidebar")
        .child(share_row(t))
        .child(widgets::sidebar_scroll(
            "left-sidebar-scroll",
            background_tab(s, t),
        ))
}

fn share_row(t: &Theme) -> El {
    let blue = Color::srgb(0x0A84FF);
    row()
        .key("share-row")
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(10.0)
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(
            row()
                .key("share-button")
                .role("button")
                .label("Share")
                .focusable(true)
                .w(92.0)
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
                .child(widgets::label("Share", 13.0, 500.0, Color::WHITE))
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.share_image()),
        )
        .child(
            el().key("copy-button")
                .role("button")
                .label("Copy")
                .help("Copy")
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
    let (padding, blur, radius, noise) = s.background_values();
    let none = s.background_is_none();
    let blurrable = s.background_is_blurrable();
    col()
        .key("appearance-content")
        .w_full()
        .px(16.0)
        .pt(16.0)
        .pb(16.0)
        .gap(14.0)
        .child(wallpapers_section(s, t))
        .child(
            col()
                .key("background-section")
                .w_full()
                .gap(8.0)
                .child(section_title("Background", t))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .child(background_choice(
                            "background-none",
                            "None",
                            none,
                            t,
                            icons::icon(
                                Icon::Checker,
                                22.0,
                                if none { t.text } else { t.text_secondary },
                            ),
                            |s: &mut RuneImageEditorState, _: &mut Tx| s.background_none(),
                        ))
                        .child(background_choice(
                            "background-color",
                            "Color",
                            s.background_is_color(),
                            t,
                            icons::icon(
                                Icon::Eyedropper,
                                22.0,
                                if s.background_is_color() {
                                    t.text
                                } else {
                                    t.text_secondary
                                },
                            ),
                            |s: &mut RuneImageEditorState, _: &mut Tx| {
                                s.toggle_fill(super::fill::FillKind::Color)
                            },
                        ))
                        .child(background_choice(
                            "background-image",
                            "Image",
                            s.background_is_image(),
                            t,
                            icons::icon(
                                Icon::Image,
                                22.0,
                                if s.background_is_image() {
                                    t.text
                                } else {
                                    t.text_secondary
                                },
                            ),
                            |s: &mut RuneImageEditorState, _: &mut Tx| {
                                s.toggle_fill(super::fill::FillKind::Image)
                            },
                        )),
                )
                .child(widgets::slider_row(
                    "padding-slider",
                    "Padding",
                    padding,
                    0.0,
                    200.0,
                    format!("{padding:.0}%"),
                    t,
                    RuneImageEditorState::set_background_padding,
                ))
                .child(widgets::slider_row_enabled(
                    "blur-slider",
                    "Background blur",
                    blur,
                    0.0,
                    1.0,
                    format!("{:.0}%", blur * 100.0),
                    t,
                    RuneImageEditorState::set_background_blur,
                    blurrable,
                ))
                .child(widgets::slider_row_enabled(
                    "noise-slider",
                    "Background noise",
                    noise,
                    0.0,
                    1.0,
                    format!("{:.0}%", noise * 100.0),
                    t,
                    RuneImageEditorState::set_background_noise,
                    !none,
                ))
                .children(
                    s.background_blur_hint()
                        .map(|hint| widgets::label(hint, 11.0, 400.0, t.text_secondary).wrap()),
                ),
        )
        .child(
            col()
                .key("appearance-tools")
                .w_full()
                .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Border,
                    "Border",
                    border_body(t, radius),
                ))
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Style,
                    "Style",
                    style_body(s, t),
                ))
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Shadow,
                    "Shadow",
                    shadow_body(s, t),
                ))
                .child(tool_row(
                    s,
                    t,
                    AppearanceSection::Watermark,
                    "Watermark",
                    watermark_body(s, t),
                )),
        )
}

fn section_title(title: &str, t: &Theme) -> El {
    widgets::label(title, 14.0, 700.0, t.text.alpha(0.66))
}

fn wallpapers_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let expanded = s.wallpaper_expanded();
    let len = s.wallpapers.len();
    let tile_count = if expanded { len } else { len.min(15) };
    let slots = if expanded {
        len + 1
    } else if len > 15 {
        16
    } else {
        len
    };
    let mut grid = col().key("wallpaper-grid").w_full().gap(6.0);
    let mut start = 0;
    while start < slots {
        let mut line = row().w_full().gap(6.0);
        for index in start..(start + 4).min(slots) {
            if index < tile_count {
                let wallpaper = &s.wallpapers[index];
                let active = s.wallpaper_selected(index);
                line = line.child(
                    el().key(format!("wallpaper-{index}"))
                        .role("button")
                        .label(format!("Wallpaper {}", index + 1))
                        .help("Use this wallpaper")
                        .focusable(true)
                        .w(WALLPAPER_WIDTH)
                        .h(42.0)
                        .radius(8.0)
                        .border(if active { 2.0 } else { 0.0 }, t.accent)
                        .hover(t.hover)
                        .press(t.press)
                        .cursor(Cursor::Pointer)
                        .pixels_fit(&wallpaper.pixels, SurfaceFit::Fill)
                        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.apply_wallpaper(index)
                        }),
                );
            } else {
                let mut stack = el().w_full().h_full();
                if let Some(wallpaper) = s.wallpapers.get(15) {
                    stack = stack.child(
                        el().absolute(0.0, 0.0)
                            .w_full()
                            .h_full()
                            .radius(8.0)
                            .pixels_fit(&wallpaper.pixels, SurfaceFit::Fill),
                    );
                }
                stack = stack.child(el().absolute(0.0, 0.0).w_full().h_full().center().child(
                    icons::icon(
                        if expanded {
                            Icon::ChevronUp
                        } else {
                            Icon::ChevronDown
                        },
                        18.0,
                        Color::WHITE.alpha(0.92),
                    ),
                ));
                line = line.child(
                    el().key("wallpaper-more")
                        .role("button")
                        .label(if expanded { "Show less" } else { "Show more" })
                        .checked(expanded)
                        .focusable(true)
                        .w(WALLPAPER_WIDTH)
                        .h(42.0)
                        .radius(8.0)
                        .fill(if expanded {
                            t.panel
                        } else {
                            Color::TRANSPARENT
                        })
                        .hover(Color::TRANSPARENT)
                        .press(t.press)
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.toggle_wallpaper_expanded()
                        })
                        .child(stack),
                );
            }
        }
        grid = grid.child(line);
        start += 4;
    }
    col()
        .key("wallpaper-section")
        .w_full()
        .gap(8.0)
        .child(section_title("Wallpapers", t))
        .child(grid)
}

fn background_choice(
    key: &'static str,
    title: &'static str,
    active: bool,
    t: &Theme,
    glyph: El,
    apply: impl Fn(&mut RuneImageEditorState, &mut Tx) + 'static,
) -> El {
    col()
        .grow(1.0)
        .items_center()
        .gap(6.0)
        .child(
            el().key(key)
                .role("button")
                .label(title)
                .checked(active)
                .focusable(true)
                .w_full()
                .h(42.0)
                .radius(12.0)
                .fill(t.card)
                .border(if active { 2.0 } else { 0.0 }, t.accent)
                .hover(t.hover)
                .press(t.press)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(apply)
                .child(glyph),
        )
        .child(widgets::label(
            title,
            12.0,
            600.0,
            if active {
                t.accent_hover
            } else {
                t.text_secondary
            },
        ))
}

fn tool_row(
    s: &RuneImageEditorState,
    t: &Theme,
    section: AppearanceSection,
    title: &'static str,
    body: El,
) -> El {
    let open = s.section_open(section);
    let key = section_key(section);
    col()
        .key(format!("appearance-section-{key}"))
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(
            el().key(format!("appearance-toggle-{key}"))
                .role("button")
                .label(title)
                .checked(open)
                .focusable(true)
                .w_full()
                .h(40.0)
                .items_center()
                .justify_between()
                .hover(Color::TRANSPARENT)
                .press(Color::TRANSPARENT)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.toggle_section(section))
                .child(widgets::label(title, 13.0, 600.0, t.text.alpha(0.9)))
                .child(widgets::label(
                    if open { "−" } else { "+" },
                    21.0,
                    400.0,
                    t.text.alpha(0.6),
                )),
        )
        .child(if open {
            col().w_full().pb(14.0).child(body)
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
    let mut corners = row().w_full().gap(7.0);
    for (label, value, path) in [
        ("Sharp", 0.0_f32, "M4 4H20V20"),
        ("Curved", 20.0_f32, "M4 4C14 4 20 10 20 20"),
        ("Round", 40.0_f32, "M4 4H10A10 10 0 0 1 20 14V20"),
    ] {
        let active = (radius - value).abs() < 0.5;
        let color = if active {
            t.accent_hover
        } else {
            t.text_secondary
        };
        corners = corners.child(
            col()
                .grow(1.0)
                .items_center()
                .gap(6.0)
                .child(
                    el().key(format!("corner-{}", label.to_lowercase()))
                        .role("button")
                        .label(label)
                        .checked(active)
                        .focusable(true)
                        .w_full()
                        .h(42.0)
                        .radius(10.0)
                        .fill(t.card)
                        .border(if active { 2.0 } else { 0.0 }, t.accent)
                        .hover(t.hover)
                        .press(t.press)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_background_radius(value)
                        })
                        .child(
                            canvas(
                                Shape::new()
                                    .stroke_svg(path, 1.8, LineCap::Round, color)
                                    .view_box(24.0, 24.0),
                            )
                            .size(28.0, 20.0),
                        ),
                )
                .child(widgets::label(label, 12.0, 600.0, color)),
        );
    }
    col()
        .key("border-body")
        .w_full()
        .gap(10.0)
        .child(corners)
        .child(widgets::slider_row(
            "radius-slider",
            "Radius",
            radius,
            0.0,
            40.0,
            format!("{radius:.0}"),
            t,
            RuneImageEditorState::set_background_radius,
        ))
}

fn style_body(s: &RuneImageEditorState, t: &Theme) -> El {
    let current = s.frame_style();
    let mut grid = col().key("frame-style-grid").w_full().gap(8.0);
    let styles = FrameStyle::ALL;
    for row_start in (0..styles.len()).step_by(3) {
        let mut line = row().w_full().gap(4.0);
        for index in row_start..(row_start + 3).min(styles.len()) {
            let style = styles[index];
            let active = style == current;
            let preview = if let Some(pixels) = s.frame_previews.get(index) {
                el().size(66.0, 51.0)
                    .radius(8.0)
                    .border(if active { 2.0 } else { 0.0 }, t.accent)
                    .pixels_fit(pixels, SurfaceFit::Fit)
            } else {
                el().size(66.0, 51.0)
                    .radius(8.0)
                    .fill(t.panel)
                    .border(if active { 2.0 } else { 1.0 }, t.accent)
            };
            line = line.child(
                col()
                    .grow(1.0)
                    .items_center()
                    .gap(6.0)
                    .child(
                        el().key(format!("frame-style-{}", style.label().to_lowercase()))
                            .role("button")
                            .label(style.label())
                            .checked(active)
                            .focusable(true)
                            .w_full()
                            .h(55.0)
                            .fill(Color::TRANSPARENT)
                            .hover(Color::TRANSPARENT)
                            .press(Color::TRANSPARENT)
                            .center()
                            .cursor(Cursor::Pointer)
                            .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                                s.set_frame_style(style)
                            })
                            .child(preview),
                    )
                    .child(widgets::label(
                        style.label(),
                        11.0,
                        if active { 600.0 } else { 500.0 },
                        if active { t.text } else { t.text_secondary },
                    )),
            );
        }
        grid = grid.child(line);
    }
    grid
}

fn shadow_body(s: &RuneImageEditorState, t: &Theme) -> El {
    let current = s.scene_shadow_preset();
    let opacity = s.scene_shadow_opacity();
    let (lx, ly) = s.scene_shadow_light();
    let mut presets = row().w_full().gap(2.0);
    for (index, preset) in MotionSceneShadowPreset::ALL.iter().enumerate() {
        let preset = *preset;
        let active = preset == current;
        let preview = if let Some(pixels) = s.shadow_previews.get(index) {
            el().size(50.0, 45.0)
                .radius(8.0)
                .border(if active { 2.0 } else { 0.0 }, t.accent)
                .pixels_fit(pixels, SurfaceFit::Fit)
        } else {
            el().size(50.0, 45.0)
                .radius(8.0)
                .fill(t.panel)
                .border(if active { 2.0 } else { 1.0 }, t.accent)
        };
        presets = presets.child(
            col()
                .grow(1.0)
                .items_center()
                .gap(4.0)
                .child(
                    el().key(format!("shadow-preset-{}", preset.label().to_lowercase()))
                        .role("button")
                        .label(preset.label())
                        .checked(active)
                        .focusable(true)
                        .w_full()
                        .h(49.0)
                        .fill(Color::TRANSPARENT)
                        .hover(Color::TRANSPARENT)
                        .press(Color::TRANSPARENT)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_shadow_preset(preset)
                        })
                        .child(preview),
                )
                .child(widgets::label(
                    preset.label(),
                    11.0,
                    if active { 600.0 } else { 500.0 },
                    if active { t.text } else { t.text_secondary },
                )),
        );
    }
    col()
        .key("shadow-body")
        .w_full()
        .gap(10.0)
        .child(presets)
        .child(widgets::slider_row(
            "shadow-opacity-slider",
            "Opacity",
            opacity,
            0.0,
            1.0,
            format!("{:.0}%", opacity * 100.0),
            t,
            RuneImageEditorState::set_shadow_opacity,
        ))
        .child(widgets::label(
            "Adjust Light",
            12.0,
            600.0,
            t.text_secondary,
        ))
        .child(row().w_full().justify_center().child(light_pad(lx, ly)))
}

fn light_pad(lx: f32, ly: f32) -> El {
    let dot = 18.0;
    let dot_x = PAD_SIZE * 0.5 + lx.clamp(-1.0, 1.0) * PAD_TRAVEL - dot * 0.5;
    let dot_y = PAD_SIZE * 0.5 + ly.clamp(-1.0, 1.0) * PAD_TRAVEL - dot * 0.5;
    el().key("shadow-light-pad")
        .role("slider")
        .label("Adjust light")
        .range_value(0.0, 0.0, 1.0)
        .focusable(true)
        .size(PAD_SIZE, PAD_SIZE)
        .radius(14.0)
        .fill(Color::srgb(0x3C3C3E))
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if matches!(d.phase, Phase::Down | Phase::Move) {
                let size = d.w.min(d.h).max(1.0);
                let travel = (size * 0.5 - size * 0.144).max(1.0);
                let x = ((d.x - size * 0.5) / travel).clamp(-1.0, 1.0);
                let y = ((d.y - size * 0.5) / travel).clamp(-1.0, 1.0);
                s.set_shadow_light(x, y);
            }
        })
        .child(
            el().absolute(dot_x, dot_y)
                .size(dot, dot)
                .radius(dot * 0.5)
                .fill(Color::srgb(0xDBDBE0))
                .border(1.0, Color::BLACK.alpha(0.35)),
        )
}

fn ink_color(t: &Theme) -> Color {
    if t.bg == Color::srgb(0xFFFFFF) {
        t.text
    } else {
        Color::WHITE
    }
}

fn watermark_body(s: &RuneImageEditorState, t: &Theme) -> El {
    let mode = s.watermark_mode();
    let style = s.watermark_style();
    let dark = s.watermark_dark();
    let size = s.watermark_size();
    let inset = s.watermark_inset();
    let has_image = s.watermark_image_name().is_some();
    let has_text = mode.uses_text() && !s.watermark_text.text.trim().is_empty();
    let details_visible = has_text || (mode.uses_image() && has_image);
    let appearance_visible =
        has_text || matches!(style, WatermarkStyle::Glass | WatermarkStyle::Badge);
    let ink = ink_color(t);
    let mut modes = row()
        .key("watermark-modes")
        .w_full()
        .padding(3.0)
        .radius(8.0)
        .fill(ink.alpha(0.06));
    for (mode_value, label) in [
        (WatermarkMode::Text, "Text"),
        (WatermarkMode::Image, "Image"),
        (WatermarkMode::ImageText, "Both"),
    ] {
        modes = modes.child(
            segment_button(
                format!("watermark-mode-{}", label.to_lowercase()),
                label,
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
    let mut content = col().w_full().gap(6.0);
    if mode.uses_text() {
        content = content.child(
            row()
                .key("watermark-text-row")
                .w_full()
                .h(40.0)
                .px(9.0)
                .gap(7.0)
                .radius(12.0)
                .fill(t.card)
                .items_center()
                .child(icons::icon(Icon::TextField, 16.0, t.text_secondary))
                .child(
                    text_input(&s.watermark_text, TextStyle::new(13.0, 400.0))
                        .key("watermark-text")
                        .grow(1.0)
                        .min_w(0.0)
                        .px(0.0)
                        .color(t.text)
                        .placeholder("Watermark", t.text_muted)
                        .on_edit(|s: &mut RuneImageEditorState| &mut s.watermark_text)
                        .on_input_change(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.sync_watermark_text()
                        }),
                ),
        );
    }
    if mode.uses_image() {
        let image_name = s.watermark_image_name();
        let picker_label = image_name
            .clone()
            .unwrap_or_else(|| "Choose image…".to_string());
        let picker = el()
            .key("watermark-image")
            .role("button")
            .label("Choose Watermark Image")
            .help("Choose Watermark Image")
            .focusable(true)
            .grow(1.0)
            .h(40.0)
            .px(9.0)
            .gap(7.0)
            .radius(12.0)
            .fill(t.card)
            .hover(t.hover)
            .press(t.press)
            .items_center()
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.choose_watermark_image(tx))
            .child(icons::icon(Icon::Image, 16.0, t.text_secondary))
            .child(widgets::label(&picker_label, 12.0, 500.0, t.text));
        let mut picker_row = row().w_full().gap(6.0).items_center().child(picker);
        if image_name.is_some() {
            picker_row = picker_row.child(
                el().key("watermark-clear-image")
                    .role("button")
                    .label("Remove the watermark image")
                    .help("Remove the watermark image")
                    .focusable(true)
                    .size(32.0, 32.0)
                    .radius(9.0)
                    .fill(t.danger.alpha(0.12))
                    .hover(t.danger.alpha(0.24))
                    .press(t.danger.alpha(0.3))
                    .center()
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.clear_watermark_image())
                    .child(icons::icon(Icon::Trash, 16.0, t.danger)),
            );
        }
        content = content.child(picker_row);
    }
    let mut body = col()
        .key("watermark-body")
        .w_full()
        .gap(10.0)
        .child(modes)
        .child(content);
    if details_visible {
        if appearance_visible {
            let mut tone = row().w_full().gap(8.0).items_center().child(
                row()
                    .grow(1.0)
                    .child(widgets::label("Tone", 12.0, 500.0, t.text_secondary)),
            );
            let mut tray = row()
                .key("watermark-tone")
                .padding(3.0)
                .radius(8.0)
                .fill(ink.alpha(0.06));
            tray = tray
                .child(
                    segment_button("watermark-tone-light", "Light", !dark, t)
                        .w(42.0)
                        .h(24.0)
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_watermark_dark(false)
                        }),
                )
                .child(
                    segment_button("watermark-tone-dark", "Dark", dark, t)
                        .w(42.0)
                        .h(24.0)
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_watermark_dark(true)
                        }),
                );
            tone = tone.child(tray);
            body = body.child(tone);
        }
        body = body.child(watermark_pad(s, t)).child(
            row()
                .key("watermark-dimensions")
                .w_full()
                .gap(8.0)
                .pb(10.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
                .child(percent_cell(
                    "watermark-size",
                    "Size",
                    size,
                    0.02,
                    0.8,
                    t,
                    RuneImageEditorState::set_watermark_size,
                ))
                .child(percent_cell(
                    "watermark-inset",
                    "Inset",
                    inset,
                    0.0,
                    0.45,
                    t,
                    RuneImageEditorState::set_watermark_inset,
                )),
        );
        let mut styles = col().key("watermark-styles").w_full().gap(6.0);
        for chunk in [
            (WatermarkStyle::Default, "Plain"),
            (WatermarkStyle::Shadow, "Shadow"),
            (WatermarkStyle::Glass, "Glass"),
            (WatermarkStyle::Badge, "Badge"),
        ]
        .chunks(2)
        {
            let mut line = row().w_full().gap(6.0);
            for (style_value, label) in chunk {
                line = line.child(watermark_style_tile(
                    *style_value,
                    label,
                    style == *style_value,
                    dark,
                    t,
                ));
            }
            styles = styles.child(line);
        }
        body = body.child(styles);
    }
    body
}

fn segment_button(key: impl Into<String>, title: &'static str, active: bool, t: &Theme) -> El {
    let ink = ink_color(t);
    el().key(key.into())
        .role("button")
        .label(title)
        .checked(active)
        .focusable(true)
        .h(30.0)
        .px(6.0)
        .radius(6.0)
        .fill(if active {
            ink.alpha(0.10)
        } else {
            Color::TRANSPARENT
        })
        .hover(if active {
            ink.alpha(0.10)
        } else {
            Color::TRANSPARENT
        })
        .press(ink.alpha(0.14))
        .center()
        .cursor(Cursor::Pointer)
        .child(widgets::label(
            title,
            11.0,
            500.0,
            ink.alpha(if active { 0.96 } else { 0.52 }),
        ))
}

fn watermark_style_tile(
    style: WatermarkStyle,
    label: &'static str,
    active: bool,
    dark: bool,
    t: &Theme,
) -> El {
    let base = if dark {
        Color::srgb(0xD6D6D6)
    } else {
        Color::srgb(0x363636)
    };
    let ink = if dark { Color::BLACK } else { Color::WHITE };
    let sample = match style {
        WatermarkStyle::Default => widgets::label(label, 11.0, 600.0, ink),
        WatermarkStyle::Shadow => el()
            .size(80.0, 16.0)
            .child(el().absolute(1.0, 1.0).child(widgets::label(
                label,
                11.0,
                600.0,
                Color::BLACK.alpha(0.55),
            )))
            .child(widgets::label(label, 11.0, 600.0, ink)),
        WatermarkStyle::Glass => row()
            .h(20.0)
            .px(8.0)
            .radius(10.0)
            .fill(if dark {
                Color::WHITE.alpha(0.62)
            } else {
                Color::BLACK.alpha(0.42)
            })
            .border(1.0, Color::WHITE.alpha(0.35))
            .center()
            .child(widgets::label(label, 11.0, 600.0, ink)),
        WatermarkStyle::Badge => row()
            .h(20.0)
            .px(8.0)
            .radius(10.0)
            .fill(if dark { Color::WHITE } else { Color::BLACK })
            .center()
            .child(widgets::label(label, 11.0, 600.0, ink)),
    };
    let mut tile = el()
        .key(format!("watermark-style-{}", label.to_lowercase()))
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .grow(1.0)
        .w_full()
        .h(40.0)
        .radius(8.0)
        .fill(base)
        .hover(t.hover)
        .press(t.press)
        .center()
        .opacity(if active { 1.0 } else { 0.82 })
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_watermark_style(style))
        .child(sample);
    if active {
        tile = tile.child(
            el().absolute(101.0, 5.0)
                .size(5.0, 5.0)
                .radius(2.5)
                .fill(t.accent),
        );
    }
    tile
}

fn percent_cell(
    key: &'static str,
    title: &'static str,
    value: f32,
    min: f32,
    max: f32,
    t: &Theme,
    apply: fn(&mut RuneImageEditorState, f32),
) -> El {
    row()
        .grow(1.0)
        .gap(5.0)
        .items_center()
        .child(
            row()
                .grow(1.0)
                .child(widgets::label(title, 11.0, 500.0, t.text_secondary)),
        )
        .child(
            el().key(key)
                .role("slider")
                .label(title)
                .focusable(true)
                .range_value(value as f64, min as f64, max as f64)
                .range_step(0.01)
                .w(58.0)
                .h(35.0)
                .radius(8.0)
                .fill(t.card)
                .hover(t.hover)
                .press(t.press)
                .cursor(Cursor::Pointer)
                .on_drag(move |s: &mut RuneImageEditorState, d, _: &mut Tx| {
                    if matches!(d.phase, Phase::Down | Phase::Move) {
                        let next = (value - d.dy * 0.002).clamp(min, max);
                        apply(s, next);
                    }
                })
                .on_step(move |s: &mut RuneImageEditorState, steps, _: &mut Tx| {
                    let next = (value + steps as f32 * 0.01).clamp(min, max);
                    apply(s, next);
                })
                .center()
                .child(
                    row()
                        .gap(2.0)
                        .items_center()
                        .child(widgets::label(
                            &format!("{:.0}", value * 100.0),
                            12.0,
                            500.0,
                            t.text,
                        ))
                        .child(widgets::label("%", 11.0, 500.0, t.text_muted)),
                ),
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

fn watermark_mark(
    text: &str,
    style: WatermarkStyle,
    dark: bool,
    with_image: bool,
    t: &Theme,
) -> El {
    let ink = if dark { Color::BLACK } else { Color::WHITE };
    let content = |color: Color| {
        let mut row = row().gap(4.0).items_center();
        if with_image {
            row = row.child(icons::icon(Icon::Share, 13.0, color));
        }
        row.child(widgets::label(text, 11.0, 600.0, color))
    };
    match style {
        WatermarkStyle::Default => content(ink),
        WatermarkStyle::Shadow => el()
            .size(150.0, 24.0)
            .child(
                el().absolute(1.0, 1.0)
                    .child(content(Color::BLACK.alpha(0.55))),
            )
            .child(content(ink)),
        WatermarkStyle::Glass => row()
            .h(24.0)
            .px(8.0)
            .radius(12.0)
            .fill(if dark {
                Color::WHITE.alpha(0.62)
            } else {
                Color::BLACK.alpha(0.42)
            })
            .border(1.0, Color::WHITE.alpha(0.35))
            .center()
            .child(content(ink)),
        WatermarkStyle::Badge => row()
            .h(24.0)
            .px(8.0)
            .radius(12.0)
            .fill(if dark { Color::WHITE } else { Color::BLACK })
            .center()
            .child(content(ink)),
    }
    .opacity(1.0)
    .cursor(Cursor::Crosshair)
    .hover(t.hover)
    .inert()
}

fn watermark_pad(s: &RuneImageEditorState, t: &Theme) -> El {
    let mode = s.watermark_mode();
    let style = s.watermark_style();
    let dark = s.watermark_dark();
    let (px, py) = s.watermark_position();
    let has_image = s.watermark_image_name().is_some();
    let text = s.watermark_text.text.trim().to_string();
    let has_text = mode.uses_text() && !text.is_empty();
    let base = if dark {
        Color::srgb(0xD9D9D9)
    } else {
        Color::srgb(0x2B2B2B)
    };
    let mut pad = el()
        .key("watermark-pad")
        .role("slider")
        .label("Watermark position")
        .range_value(0.0, 0.0, 1.0)
        .focusable(true)
        .w(WATERMARK_PAD_WIDTH)
        .h(WATERMARK_PAD_HEIGHT)
        .radius(9.0)
        .fill(base)
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if matches!(d.phase, Phase::Down | Phase::Move) {
                let w = d.w.max(1.0);
                let h = d.h.max(1.0);
                let tx = (w - 2.0 * WATERMARK_PAD_INSET).max(1.0);
                let ty = (h - 2.0 * WATERMARK_PAD_INSET).max(1.0);
                let x = snap(((d.x - WATERMARK_PAD_INSET) / tx).clamp(0.0, 1.0));
                let y = snap(((d.y - WATERMARK_PAD_INSET) / ty).clamp(0.0, 1.0));
                s.set_watermark_position(x, y);
            }
        });
    if has_text || (mode.uses_image() && has_image) {
        let label = if has_text { text } else { "Image".to_string() };
        let with_image = has_image && has_text;
        let mark_w = (label.chars().count() as f32 * 6.5 + if with_image { 24.0 } else { 0.0 })
            .clamp(36.0, 150.0);
        let mark_h = 24.0;
        let inner_w = WATERMARK_PAD_WIDTH - 2.0 * WATERMARK_PAD_INSET;
        let inner_h = WATERMARK_PAD_HEIGHT - 2.0 * WATERMARK_PAD_INSET;
        let center_x = WATERMARK_PAD_INSET + px.clamp(0.0, 1.0) * inner_w;
        let center_y = WATERMARK_PAD_INSET + py.clamp(0.0, 1.0) * inner_h;
        let x = (center_x - mark_w * 0.5).clamp(4.0, (WATERMARK_PAD_WIDTH - mark_w - 4.0).max(4.0));
        let y =
            (center_y - mark_h * 0.5).clamp(4.0, (WATERMARK_PAD_HEIGHT - mark_h - 4.0).max(4.0));
        pad = pad.child(
            el().absolute(x, y)
                .size(mark_w, mark_h)
                .center()
                .child(watermark_mark(&label, style, dark, with_image, t)),
        );
    }
    pad
}
