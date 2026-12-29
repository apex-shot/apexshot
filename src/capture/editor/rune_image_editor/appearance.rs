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
use super::{AppearanceSection, LeftTab, RuneImageEditorState};

const PAD_SIZE: f32 = 136.0;
const PAD_TRAVEL: f32 = 48.0;
const WATERMARK_PAD_WIDTH: f32 = 233.0;
const WATERMARK_PAD_HEIGHT: f32 = 110.0;
const WATERMARK_PAD_INSET: f32 = 10.0;

pub(super) fn appearance_sidebar(s: &RuneImageEditorState, t: &Theme) -> El {
    let content = match s.left_tab() {
        LeftTab::Background => background_tab(s, t),
        LeftTab::Colors => super::colors::colors_panel(s, t),
    };
    widgets::sidebar(t)
        .key("left-sidebar")
        .child(left_tabs(s, t))
        .child(widgets::sidebar_scroll(content))
}

fn left_tabs(s: &RuneImageEditorState, t: &Theme) -> El {
    let active = s.left_tab();
    row()
        .key("inspector-tabs")
        .w_full()
        .px(16.0)
        .pt(16.0)
        .pb(12.0)
        .gap(8.0)
        .child(
            tab_button(
                "tab-background",
                "Background",
                active == LeftTab::Background,
                t,
            )
            .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                s.set_left_tab(LeftTab::Background)
            }),
        )
        .child(
            tab_button("tab-colors", "Colors", active == LeftTab::Colors, t).on_press(
                |s: &mut RuneImageEditorState, _: &mut Tx| s.set_left_tab(LeftTab::Colors),
            ),
        )
}

fn tab_button(key: &'static str, title: &'static str, active: bool, t: &Theme) -> El {
    el().key(key)
        .role("tab")
        .label(title)
        .checked(active)
        .focusable(true)
        .grow(1.0)
        .h(30.0)
        .radius(6.0)
        .fill(Color::TRANSPARENT)
        .hover(t.hover)
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .child(widgets::label(
            title,
            13.0,
            if active { 600.0 } else { 500.0 },
            if active { t.accent } else { t.text_secondary },
        ))
}

fn background_tab(s: &RuneImageEditorState, t: &Theme) -> El {
    let (padding, blur, radius, noise) = s.background_values();
    let none = s.background_is_none();
    let blurrable = s.background_is_blurrable();
    col()
        .key("appearance-content")
        .w_full()
        .px(16.0)
        .pt(4.0)
        .pb(16.0)
        .gap(14.0)
        .child(wallpapers_section(s, t))
        .child(
            col()
                .key("background-section")
                .w_full()
                .gap(10.0)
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
                                Icon::Background,
                                24.0,
                                if none { t.text } else { t.text_secondary },
                            ),
                            |s: &mut RuneImageEditorState, _: &mut Tx| s.background_none(),
                        ))
                        .child(background_choice(
                            "background-color",
                            "Color",
                            s.background_is_color(),
                            t,
                            el().size(24.0, 24.0)
                                .radius(12.0)
                                .fill(widgets::draw_color(s.active_color()))
                                .border(1.0, t.swatch_ring),
                            |s: &mut RuneImageEditorState, _: &mut Tx| s.apply_plain_color(),
                        ))
                        .child(background_choice(
                            "background-image",
                            "Image",
                            s.background_is_image(),
                            t,
                            icons::icon(
                                Icon::Share,
                                24.0,
                                if s.background_is_image() {
                                    t.text
                                } else {
                                    t.text_secondary
                                },
                            ),
                            |s: &mut RuneImageEditorState, tx: &mut Tx| {
                                s.choose_background_image(tx)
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
                .child(if let Some(hint) = s.background_blur_hint() {
                    widgets::label(hint, 11.0, 400.0, t.text_secondary).wrap()
                } else {
                    el()
                }),
        )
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
        ))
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
                        .grow(1.0)
                        .h(42.0)
                        .radius(8.0)
                        .border(2.0, if active { t.accent } else { Color::TRANSPARENT })
                        .padding(2.0)
                        .hover(t.hover)
                        .press(t.press)
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.apply_wallpaper(index)
                        })
                        .child(
                            el().w_full()
                                .h_full()
                                .radius(6.0)
                                .clip_rounded(6.0)
                                .pixels_fit(&wallpaper.pixels, SurfaceFit::Fill),
                        ),
                );
            } else {
                line = line.child(
                    el().key("wallpaper-more")
                        .role("button")
                        .label(if expanded { "Show less" } else { "Show more" })
                        .checked(expanded)
                        .focusable(true)
                        .grow(1.0)
                        .h(42.0)
                        .radius(8.0)
                        .fill(if expanded { t.selected } else { t.card })
                        .border(1.0, t.card_border)
                        .hover(t.hover)
                        .press(t.press)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.toggle_wallpaper_expanded()
                        })
                        .child(icons::icon(
                            if expanded { Icon::Minus } else { Icon::Plus },
                            20.0,
                            t.text_secondary,
                        )),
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
                .h(50.0)
                .items_center()
                .justify_between()
                .hover(Color::TRANSPARENT)
                .press(Color::TRANSPARENT)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.toggle_section(section))
                .child(widgets::label(title, 14.0, 500.0, t.text.alpha(0.68)))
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
            el().key(format!("corner-{}", label.to_lowercase()))
                .role("button")
                .label(label)
                .checked(active)
                .focusable(true)
                .grow(1.0)
                .h(48.0)
                .radius(10.0)
                .fill(Color::TRANSPARENT)
                .hover(t.hover)
                .press(t.press)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                    s.set_background_radius(value)
                })
                .child(
                    col()
                        .items_center()
                        .gap(3.0)
                        .child(
                            canvas(
                                Shape::new()
                                    .stroke_svg(path, 1.8, LineCap::Round, color)
                                    .view_box(24.0, 24.0),
                            )
                            .size(28.0, 20.0),
                        )
                        .child(widgets::label(label, 12.0, 600.0, color)),
                ),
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
    for chunk in styles.chunks(3) {
        let mut line = row().w_full().gap(4.0);
        for style in chunk {
            let style = *style;
            let active = style == current;
            let spec = style.spec();
            line = line.child(
                col()
                    .grow(1.0)
                    .items_center()
                    .gap(4.0)
                    .child(
                        el().key(format!("frame-style-{}", style.label().to_lowercase()))
                            .role("button")
                            .label(style.label())
                            .checked(active)
                            .focusable(true)
                            .w_full()
                            .h(42.0)
                            .radius(10.0)
                            .fill(Color::TRANSPARENT)
                            .hover(t.hover)
                            .press(t.press)
                            .center()
                            .cursor(Cursor::Pointer)
                            .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                                s.set_frame_style(style)
                            })
                            .child(el().size(28.0, 20.0).radius(5.0).fill(t.panel).border(
                                if active { 2.0 } else { 1.0 },
                                if active {
                                    t.accent
                                } else {
                                    widgets::draw_color(spec.border_color)
                                },
                            )),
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
    for preset in MotionSceneShadowPreset::ALL {
        let active = preset == current;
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
                        .h(42.0)
                        .radius(10.0)
                        .fill(Color::TRANSPARENT)
                        .hover(t.hover)
                        .press(t.press)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_shadow_preset(preset)
                        })
                        .child(
                            el().size(24.0, 17.0)
                                .radius(4.0)
                                .fill(t.panel)
                                .border(
                                    if active { 2.0 } else { 1.0 },
                                    if active { t.accent } else { t.border_strong },
                                )
                                .shadow(
                                    if preset == MotionSceneShadowPreset::None {
                                        0.0
                                    } else {
                                        6.0
                                    },
                                    8.0,
                                    if preset == MotionSceneShadowPreset::None {
                                        Color::TRANSPARENT
                                    } else {
                                        Color::BLACK.alpha(0.5)
                                    },
                                ),
                        ),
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

fn watermark_body(s: &RuneImageEditorState, t: &Theme) -> El {
    let mode = s.watermark_mode();
    let style = s.watermark_style();
    let dark = s.watermark_dark();
    let (px, py) = s.watermark_position();
    let size = s.watermark_size();
    let inset = s.watermark_inset();
    let mut modes = row().w_full().gap(4.0);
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
            text_input(&s.watermark_text, TextStyle::new(13.0, 400.0))
                .key("watermark-text")
                .w_full()
                .h(40.0)
                .px(9.0)
                .radius(8.0)
                .fill(t.card)
                .border(1.0, t.border)
                .color(t.text)
                .placeholder("Watermark", t.text_muted)
                .on_edit(|s: &mut RuneImageEditorState| &mut s.watermark_text)
                .on_input_change(|s: &mut RuneImageEditorState, _: &mut Tx| {
                    s.sync_watermark_text()
                }),
        );
    }
    if mode.uses_image() {
        let image_name = s.watermark_image_name();
        let picker_label = image_name
            .clone()
            .unwrap_or_else(|| "Choose image".to_string());
        let mut picker = row().w_full().gap(6.0).items_center().child(
            widgets::text_button("watermark-image", picker_label, t, false)
                .grow(1.0)
                .w_full()
                .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.choose_watermark_image(tx)),
        );
        if image_name.is_some() {
            picker = picker.child(
                widgets::plain_icon_button(
                    "watermark-clear-image",
                    Icon::Close,
                    "Clear watermark image",
                    t,
                )
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.clear_watermark_image()),
            );
        }
        content = content.child(picker);
    }
    let mut styles = col().w_full().gap(6.0);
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
            line = line.child(
                segment_button(
                    format!("watermark-style-{}", label.to_lowercase()),
                    label,
                    style == *style_value,
                    t,
                )
                .grow(1.0)
                .w_full()
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                    s.set_watermark_style(*style_value)
                }),
            );
        }
        styles = styles.child(line);
    }
    let tone = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            row()
                .grow(1.0)
                .child(widgets::label("Tone", 12.0, 600.0, t.text_secondary)),
        )
        .child(
            segment_button("watermark-tone-light", "Light", !dark, t)
                .w(52.0)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.set_watermark_dark(false)),
        )
        .child(
            segment_button("watermark-tone-dark", "Dark", dark, t)
                .w(52.0)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.set_watermark_dark(true)),
        );
    let pad = watermark_pad(t, px, py);
    col()
        .key("watermark-body")
        .w_full()
        .gap(10.0)
        .child(modes)
        .child(content)
        .child(styles)
        .child(tone)
        .child(pad)
        .child(widgets::slider_row(
            "watermark-size-slider",
            "Size",
            size,
            0.02,
            0.8,
            format!("{:.0}%", size * 100.0),
            t,
            RuneImageEditorState::set_watermark_size,
        ))
        .child(widgets::slider_row(
            "watermark-inset-slider",
            "Inset",
            inset,
            0.0,
            0.45,
            format!("{:.0}%", inset * 100.0),
            t,
            RuneImageEditorState::set_watermark_inset,
        ))
}

fn segment_button(key: impl Into<String>, title: &'static str, active: bool, t: &Theme) -> El {
    el().key(key.into())
        .role("button")
        .label(title)
        .checked(active)
        .focusable(true)
        .h(30.0)
        .px(8.0)
        .radius(6.0)
        .fill(if active { t.selected } else { t.card })
        .border(1.0, if active { t.accent } else { t.border })
        .hover(t.hover)
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .child(widgets::label(
            title,
            12.0,
            500.0,
            if active { t.text } else { t.text_secondary },
        ))
}

fn snap(v: f32) -> f32 {
    for target in [0.0, 0.5, 1.0] {
        if (v - target).abs() < 0.06 {
            return target;
        }
    }
    v
}

fn watermark_pad(t: &Theme, px: f32, py: f32) -> El {
    let dot = 14.0;
    let travel_x = WATERMARK_PAD_WIDTH - 2.0 * WATERMARK_PAD_INSET;
    let travel_y = WATERMARK_PAD_HEIGHT - 2.0 * WATERMARK_PAD_INSET;
    let dot_x = WATERMARK_PAD_INSET + px.clamp(0.0, 1.0) * travel_x - dot * 0.5;
    let dot_y = WATERMARK_PAD_INSET + py.clamp(0.0, 1.0) * travel_y - dot * 0.5;
    el().key("watermark-pad")
        .role("slider")
        .label("Watermark position")
        .range_value(0.0, 0.0, 1.0)
        .focusable(true)
        .w(WATERMARK_PAD_WIDTH)
        .h(WATERMARK_PAD_HEIGHT)
        .radius(12.0)
        .fill(t.card)
        .border(1.0, t.border)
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
        })
        .child(
            el().absolute(dot_x, dot_y)
                .size(dot, dot)
                .radius(dot * 0.5)
                .fill(t.text)
                .border(2.0, t.accent),
        )
}
