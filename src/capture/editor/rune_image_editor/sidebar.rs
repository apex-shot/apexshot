//! Left Appearance panel and right Transform panel.

use crate::capture::editor::color::{DRAW_COLORS, OFFERED_TEXT_SIZES};
use crate::capture::editor::numbering_style::{NumberSize, NumberingStyle};
use crate::capture::editor::types::ObfuscateMethod;
use rune::{col, el, row, Color, El, SurfaceFit, Tx};

use super::icons::Icon;
use super::theme::Theme;
use super::widgets;
use super::RuneImageEditorState;

pub(super) fn appearance_sidebar(s: &RuneImageEditorState, t: &Theme) -> El {
    if s.tool_panel_visible() {
        return tool_sidebar(s, t);
    }
    let content = col()
        .key("appearance-content")
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .child(widgets::label("Appearance", 16.0, 600.0, t.text))
        .child(background_section(s, t))
        .child(wallpaper_section(s, t))
        .child(slider_section(s, t));
    widgets::sidebar(t)
        .key("left-sidebar")
        .child(widgets::sidebar_scroll(content))
}

fn tool_sidebar(s: &RuneImageEditorState, t: &Theme) -> El {
    let tool = s.active_tool();
    let mut content = col()
        .key("tool-content")
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .child(widgets::label(s.tool_title(), 16.0, 600.0, t.text));
    match tool {
        crate::capture::editor::types::Tool::Pen
        | crate::capture::editor::types::Tool::Highlighter
        | crate::capture::editor::types::Tool::Arrow
        | crate::capture::editor::types::Tool::Line
        | crate::capture::editor::types::Tool::Box
        | crate::capture::editor::types::Tool::Circle => {
            let stroke = s.stroke_size();
            content = content.child(widgets::slider_row(
                "stroke-size-slider",
                "Stroke size",
                stroke,
                1.0,
                64.0,
                format!("{stroke:.0}px"),
                t,
                RuneImageEditorState::set_stroke_size,
            ));
        }
        crate::capture::editor::types::Tool::Obfuscate => {
            let current = s.obfuscate_method();
            content = content.child(
                row()
                    .w_full()
                    .gap(6.0)
                    .child(
                        widgets::text_button(
                            "obfuscate-pixelate",
                            "Pixelate",
                            t,
                            current == ObfuscateMethod::Pixelate,
                        )
                        .grow(1.0)
                        .justify_center()
                        .on_press(
                            |s: &mut RuneImageEditorState, _: &mut Tx| {
                                s.set_obfuscate_method(ObfuscateMethod::Pixelate)
                            },
                        ),
                    )
                    .child(
                        widgets::text_button(
                            "obfuscate-blur",
                            "Blur",
                            t,
                            current == ObfuscateMethod::Blur,
                        )
                        .grow(1.0)
                        .justify_center()
                        .on_press(
                            |s: &mut RuneImageEditorState, _: &mut Tx| {
                                s.set_obfuscate_method(ObfuscateMethod::Blur)
                            },
                        ),
                    )
                    .child(
                        widgets::text_button(
                            "obfuscate-blackout",
                            "Blackout",
                            t,
                            current == ObfuscateMethod::Blackout,
                        )
                        .grow(1.0)
                        .justify_center()
                        .on_press(
                            |s: &mut RuneImageEditorState, _: &mut Tx| {
                                s.set_obfuscate_method(ObfuscateMethod::Blackout)
                            },
                        ),
                    ),
            );
        }
        crate::capture::editor::types::Tool::Focus => {
            let intensity = s.focus_intensity();
            content = content.child(widgets::slider_row(
                "focus-intensity-slider",
                "Focus intensity",
                intensity,
                0.0,
                1.0,
                format!("{:.0}%", intensity * 100.0),
                t,
                RuneImageEditorState::set_focus_intensity,
            ));
        }
        crate::capture::editor::types::Tool::Text => {
            let size = s.text_size();
            let family = s.text_font_family();
            let mut sizes = row().w_full().gap(6.0);
            for offered in OFFERED_TEXT_SIZES {
                let active = (size - offered as f32).abs() < 0.5;
                sizes = sizes.child(
                    widgets::text_button(
                        format!("text-size-{}", offered as i32),
                        format!("{}", offered as i32),
                        t,
                        active,
                    )
                    .grow(1.0)
                    .justify_center()
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_text_size(offered as f32)
                        },
                    ),
                );
            }
            let mut families = col().w_full().gap(6.0);
            for offered in super::super::window::TEXT_FONT_FAMILIES {
                families = families.child(
                    widgets::text_button(
                        format!("text-font-{offered}"),
                        offered,
                        t,
                        family == offered,
                    )
                    .w_full()
                    .justify_center()
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_text_font_family(offered)
                        },
                    ),
                );
            }
            content = content
                .child(widgets::label("Size", 12.0, 600.0, t.text_secondary))
                .child(sizes)
                .child(widgets::label("Font", 12.0, 600.0, t.text_secondary))
                .child(families);
        }
        crate::capture::editor::types::Tool::Number => {
            let current_style = s.active_numbering_style();
            let current_size = s.active_number_size();
            let start = s.active_number_start();
            let mut styles = col().w_full().gap(6.0);
            for style in NumberingStyle::ALL {
                styles = styles.child(
                    widgets::text_button(
                        format!("number-style-{}", style.index()),
                        style.label(),
                        t,
                        current_style == style,
                    )
                    .w_full()
                    .justify_center()
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_numbering_style(style)
                        },
                    ),
                );
            }
            let mut sizes = col().w_full().gap(6.0);
            for size in NumberSize::ALL {
                sizes = sizes.child(
                    widgets::text_button(
                        format!("number-size-{}", size.index()),
                        size.label(),
                        t,
                        current_size == size,
                    )
                    .w_full()
                    .justify_center()
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_number_size(size),
                    ),
                );
            }
            let start_row = row()
                .key("number-start")
                .w_full()
                .gap(6.0)
                .items_center()
                .child(widgets::label("Start with", 12.0, 600.0, t.text_secondary))
                .child(
                    widgets::text_button("number-start-dec", "-", t, false)
                        .justify_center()
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.step_number_start(-1)
                        }),
                )
                .child(widgets::label(
                    &current_style.format(start),
                    13.0,
                    600.0,
                    t.text,
                ))
                .child(
                    widgets::text_button("number-start-inc", "+", t, false)
                        .justify_center()
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.step_number_start(1)
                        }),
                );
            content = content
                .child(widgets::label("Style", 12.0, 600.0, t.text_secondary))
                .child(styles)
                .child(widgets::label("Size", 12.0, 600.0, t.text_secondary))
                .child(sizes)
                .child(start_row);
        }
        _ => {}
    }
    if tool == crate::capture::editor::types::Tool::Arrow {
        content = content.child(
            widgets::toggle_button(
                "arrow-reverse",
                "Reverse direction",
                s.inverse_arrow_direction(),
                t,
            )
            .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                s.toggle_inverse_arrow_direction()
            }),
        );
    }
    widgets::sidebar(t)
        .key("left-sidebar")
        .child(widgets::sidebar_scroll(content))
}

fn background_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let is_none = s.background_is_none();
    let is_color = s.background_is_color();
    let is_image = s.background_is_image();
    col()
        .key("background-section")
        .w_full()
        .gap(8.0)
        .child(widgets::label("Background", 12.0, 600.0, t.text_secondary))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(
                    background_card(
                        "background-none",
                        "None",
                        is_none,
                        t,
                        super::icons::icon(Icon::Background, 20.0, t.text_secondary),
                    )
                    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.background_none()),
                )
                .child(
                    background_card(
                        "background-color",
                        "Color",
                        is_color,
                        t,
                        el().size(18.0, 18.0)
                            .radius(9.0)
                            .fill(s.selected_color())
                            .border(1.0, t.swatch_ring),
                    )
                    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.apply_plain_color()),
                )
                .child(
                    background_card(
                        "background-image",
                        "Image",
                        is_image,
                        t,
                        super::icons::icon(Icon::Share, 20.0, t.text_secondary),
                    )
                    .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| {
                        s.choose_background_image(tx)
                    }),
                ),
        )
}

fn background_card(
    key: &'static str,
    label_text: &'static str,
    active: bool,
    t: &Theme,
    glyph: El,
) -> El {
    let ring = if active { t.accent } else { t.card_border };
    el().key(key)
        .role("button")
        .label(label_text)
        .focusable(true)
        .grow(1.0)
        .h(46.0)
        .radius(8.0)
        .fill(if active { t.selected } else { t.card })
        .border(1.0, ring)
        .hover(t.hover)
        .press(t.press)
        .center()
        .child(col().center().gap(4.0).child(glyph).child(widgets::label(
            label_text,
            11.0,
            500.0,
            if active { t.text } else { t.text_secondary },
        )))
}

fn wallpaper_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let mut grid = col().key("wallpaper-grid").w_full().gap(8.0);
    for (row_index, chunk) in s.wallpapers.chunks(4).enumerate() {
        let mut line = row().w_full().gap(8.0);
        for (col_index, wallpaper) in chunk.iter().enumerate() {
            let index = row_index * 4 + col_index;
            let active = s.wallpaper_selected(index);
            let ring = if active { t.accent } else { Color::TRANSPARENT };
            line = line.child(
                el().key(format!("wallpaper-{index}"))
                    .role("button")
                    .label(format!("Wallpaper {}", index + 1))
                    .help("Use this wallpaper")
                    .focusable(true)
                    .grow(1.0)
                    .h(42.0)
                    .radius(9.0)
                    .border(2.0, ring)
                    .padding(2.0)
                    .hover(t.hover)
                    .press(t.press)
                    .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                        s.apply_wallpaper(index)
                    })
                    .child(
                        el().w_full()
                            .h_full()
                            .radius(7.0)
                            .clip_rounded(7.0)
                            .pixels_fit(&wallpaper.pixels, SurfaceFit::Fill),
                    ),
            );
        }
        grid = grid.child(line);
    }
    col()
        .key("wallpaper-section")
        .w_full()
        .gap(8.0)
        .child(widgets::label("Wallpapers", 12.0, 600.0, t.text_secondary))
        .child(grid)
}

fn slider_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let (padding, blur, radius, noise) = s.background_values();
    col()
        .key("background-sliders")
        .w_full()
        .gap(12.0)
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
        .child(widgets::slider_row(
            "blur-slider",
            "Background blur",
            blur,
            0.0,
            1.0,
            format!("{:.0}%", blur * 100.0),
            t,
            RuneImageEditorState::set_background_blur,
        ))
        .child(widgets::slider_row(
            "radius-slider",
            "Corner radius",
            radius,
            0.0,
            100.0,
            format!("{radius:.0}%"),
            t,
            RuneImageEditorState::set_background_radius,
        ))
        .child(widgets::slider_row(
            "noise-slider",
            "Noise",
            noise,
            0.0,
            1.0,
            format!("{:.0}%", noise * 100.0),
            t,
            RuneImageEditorState::set_background_noise,
        ))
}

pub(super) fn transform_sidebar(s: &RuneImageEditorState, t: &Theme) -> El {
    let top = row()
        .key("sidebar-utility")
        .w_full()
        .px(16.0)
        .py(10.0)
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(color_status(s, t))
        .child(
            row()
                .items_center()
                .gap(4.0)
                .child(
                    widgets::text_button("export-button", "Export", t, true)
                        .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.export_dialog(tx)),
                )
                .child(
                    widgets::plain_icon_button("window-minimize", Icon::Minimize, "Minimize", t)
                        .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| tx.minimize()),
                )
                .child(
                    widgets::plain_icon_button("window-maximize", Icon::Maximize, "Maximize", t)
                        .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| {
                            tx.toggle_maximized()
                        }),
                )
                .child(
                    widgets::plain_icon_button("window-close", Icon::Close, "Close", t)
                        .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| tx.close_window()),
                ),
        );

    let transform = s.transform();
    let tab = s.transform_tab();
    let tabs = row()
        .key("transform-tabs")
        .w_full()
        .gap(6.0)
        .child(transform_tab_button(
            "tab-zoom",
            "Zoom",
            tab == super::TransformTab::Zoom,
            t,
        ))
        .child(transform_tab_button(
            "tab-tilt",
            "Tilt",
            tab == super::TransformTab::Tilt,
            t,
        ));

    let mut controls = col()
        .key("transform-controls")
        .w_full()
        .gap(12.0)
        .child(widgets::label("Transform", 16.0, 600.0, t.text))
        .child(tabs);
    if tab == super::TransformTab::Zoom {
        controls = controls.child(widgets::slider_row(
            "zoom-slider",
            "Zoom",
            transform.zoom as f32,
            1.0,
            4.0,
            format!("{:.0}%", transform.zoom * 100.0),
            t,
            RuneImageEditorState::set_transform_zoom,
        ));
    } else {
        controls = controls
            .child(widgets::slider_row(
                "rotation-slider",
                "Rotation",
                transform.roll as f32,
                -180.0,
                180.0,
                format!("{:.0}°", transform.roll),
                t,
                RuneImageEditorState::set_transform_roll,
            ))
            .child(widgets::slider_row(
                "perspective-slider",
                "Perspective",
                transform.perspective as f32,
                0.0,
                1.0,
                format!("{:.0}%", transform.perspective * 100.0),
                t,
                RuneImageEditorState::set_transform_perspective,
            ));
    }
    controls = controls
        .child(widgets::vdivider(t))
        .child(widgets::slider_row(
            "pos-x-slider",
            "Position X",
            transform.pos_x as f32,
            -1.0,
            1.0,
            format!("{:.0}", transform.pos_x * 1000.0),
            t,
            RuneImageEditorState::set_transform_pos_x,
        ))
        .child(widgets::slider_row(
            "pos-y-slider",
            "Position Y",
            transform.pos_y as f32,
            -1.0,
            1.0,
            format!("{:.0}", transform.pos_y * 1000.0),
            t,
            RuneImageEditorState::set_transform_pos_y,
        ))
        .child(
            widgets::text_button("reset-transform", "Reset transforms", t, false)
                .w_full()
                .justify_center()
                .disabled(transform.is_identity())
                .opacity(if transform.is_identity() { 0.45 } else { 1.0 })
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.reset_transform()),
        );

    let content = col().w_full().px(16.0).py(12.0).child(controls);
    let mut sidebar = widgets::sidebar(t)
        .key("right-sidebar")
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border)
        .child(top);
    if s.color_picker_open() {
        sidebar = sidebar.child(color_picker_section(s, t));
    }
    sidebar.child(widgets::sidebar_scroll(content))
}

fn color_picker_section(s: &RuneImageEditorState, t: &Theme) -> El {
    let selected = s
        .editor
        .as_ref()
        .map(|editor| editor.selected_color)
        .unwrap_or_else(|| DRAW_COLORS[0]);
    let mut grid = col().key("color-palette").w_full().gap(6.0);
    for (row_index, chunk) in DRAW_COLORS.chunks(6).enumerate() {
        let mut line = row().w_full().gap(6.0);
        for (col_index, color) in chunk.iter().enumerate() {
            let index = row_index * 6 + col_index;
            let active = *color == selected;
            line = line.child(
                el().key(format!("color-swatch-{index}"))
                    .role("button")
                    .label(format!("Color {}", index + 1))
                    .focusable(true)
                    .grow(1.0)
                    .h(28.0)
                    .radius(7.0)
                    .fill(Color::srgba_u8(
                        (color.r.clamp(0.0, 1.0) * 255.0) as u8,
                        (color.g.clamp(0.0, 1.0) * 255.0) as u8,
                        (color.b.clamp(0.0, 1.0) * 255.0) as u8,
                        (color.a.clamp(0.0, 1.0) * 255.0) as u8,
                    ))
                    .border(
                        if active { 2.0 } else { 1.0 },
                        if active { t.accent } else { t.swatch_ring },
                    )
                    .cursor(rune::Cursor::Pointer)
                    .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                        s.set_color_index(index)
                    }),
            );
        }
        grid = grid.child(line);
    }
    col()
        .key("color-picker")
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(widgets::label("Color", 12.0, 600.0, t.text_secondary))
        .child(grid)
}

fn color_status(s: &RuneImageEditorState, t: &Theme) -> El {
    let color = s.selected_color();
    row()
        .key("color-status")
        .role("button")
        .label("Colors")
        .focusable(true)
        .items_center()
        .gap(8.0)
        .cursor(rune::Cursor::Pointer)
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.toggle_color_picker())
        .child(
            el().size(14.0, 14.0)
                .radius(4.0)
                .fill(color)
                .border(1.0, t.swatch_ring),
        )
        .child(widgets::label(
            &s.selected_color_hex(),
            12.0,
            500.0,
            t.text_secondary,
        ))
}

fn transform_tab_button(
    key: &'static str,
    label_text: &'static str,
    active: bool,
    t: &Theme,
) -> El {
    let tab = if label_text == "Zoom" {
        super::TransformTab::Zoom
    } else {
        super::TransformTab::Tilt
    };
    el().key(key)
        .role("button")
        .label(label_text)
        .focusable(true)
        .grow(1.0)
        .h(28.0)
        .radius(6.0)
        .fill(if active {
            t.selected
        } else {
            Color::TRANSPARENT
        })
        .hover(if active { t.selected_hover } else { t.hover })
        .press(t.press)
        .center()
        .child(widgets::label(
            label_text,
            12.0,
            500.0,
            if active { t.text } else { t.text_secondary },
        ))
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_transform_tab(tab))
}
