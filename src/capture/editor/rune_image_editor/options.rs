//! The bar under the tool rail with the active tool's options, the bottom frame
//! chip, and the dropdowns both of them open.

use crate::i18n;
use rune::{
    col, el, row, text_input, Align, Color, Cursor, El, LineCap, Phase, Shape, Side, TextEdit,
    TextStyle, Tx,
};

use super::icons::{self, Icon};
use super::theme::{self, Theme};
use super::widgets;
use super::RuneImageEditorState;
use crate::capture::editor::color::{
    clamp_focus_intensity, MAX_FOCUS_INTENSITY, MAX_OBFUSCATE_AMOUNT, MIN_FOCUS_INTENSITY,
    MIN_OBFUSCATE_AMOUNT, OFFERED_TEXT_SIZES,
};
use crate::capture::editor::numbering_style::{NumberSize, NumberingStyle};
use crate::capture::editor::pen_weight::{HighlighterMode, PenWeight};
use crate::capture::editor::state::EditorState;
use crate::capture::editor::types::{
    AnnotationAction, ArrowStyle, CropAspectRatio, DrawColor, ObfuscateMethod, Point,
    TextAlignment, TextShapeKind, Tool,
};

pub(super) const BAR_TOP: f32 = theme::TOOLBAR_TOP + 46.0 + 10.0;

/// The GTK editor's picker palette, in its two rows.
pub(super) const PALETTE: [u32; 21] = [
    0x121212, 0x777777, 0xf43d2b, 0xff963e, 0xffc83d, 0x5dce75, 0x57d0c4, 0x39a7ef, 0x8950f7,
    0xf13dae, 0xffffff, 0xaaaaaa, 0xd9d9d9, 0xffc4c4, 0xffd9b7, 0xffe9a8, 0xc6efcc, 0xbaf1eb,
    0xbce2ff, 0xdac7fa, 0xffc2e7,
];
const SHAPE_WIDTHS: [f64; 4] = [2.0, 4.0, 7.0, 12.0];
const FONTS: [&str; 5] = ["Sans", "Serif", "Monospace", "Fantasy", "Cursive"];
const CROP_RATIOS: [CropAspectRatio; 5] = [
    CropAspectRatio::Freeform,
    CropAspectRatio::Original,
    CropAspectRatio::Square,
    CropAspectRatio::FourThree,
    CropAspectRatio::SixteenNine,
];
const FRAME_RATIOS: [CropAspectRatio; 9] = [
    CropAspectRatio::SixteenNine,
    CropAspectRatio::ThreeTwo,
    CropAspectRatio::FourThree,
    CropAspectRatio::FiveFour,
    CropAspectRatio::Square,
    CropAspectRatio::FourFive,
    CropAspectRatio::ThreeFour,
    CropAspectRatio::TwoThree,
    CropAspectRatio::NineSixteen,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Menu {
    Color,
    Stroke,
    HighlighterMode,
    ArrowStyle,
    TextShape,
    Font,
    TextSize,
    Numbering,
    NumberSize,
    Obfuscate,
    CropRatio,
    Frame,
}

impl Menu {
    /// The key of the bar the dropdown is centred under.
    fn bar(self) -> &'static str {
        match self {
            Self::Frame => "frame-bar",
            _ => "tool-options",
        }
    }

    /// The key of the chip that opens the dropdown.
    fn anchor(self) -> &'static str {
        match self {
            Self::Color => "option-color",
            Self::Stroke => "option-stroke",
            Self::HighlighterMode => "option-highlighter-mode",
            Self::ArrowStyle => "option-arrow-style",
            Self::TextShape => "option-text-shape",
            Self::Font => "option-font",
            Self::TextSize => "option-text-size",
            Self::Numbering => "option-numbering",
            Self::NumberSize => "option-number-size",
            Self::Obfuscate => "option-obfuscate",
            Self::CropRatio => "option-crop-ratio",
            Self::Frame => "frame-ratio",
        }
    }
}

/// Which options apply: the armed tool, or under Select the selected object.
fn subject(editor: &EditorState) -> Tool {
    if editor.selected_tool != Tool::Select {
        return editor.selected_tool;
    }
    match editor.selected_action() {
        Some(AnnotationAction::Pen { .. }) => Tool::Pen,
        Some(AnnotationAction::Highlighter { .. }) => Tool::Highlighter,
        Some(AnnotationAction::Arrow { .. }) => Tool::Arrow,
        Some(AnnotationAction::Line { .. }) => Tool::Line,
        Some(AnnotationAction::Box { .. }) => Tool::Box,
        Some(AnnotationAction::Circle { .. }) => Tool::Circle,
        Some(AnnotationAction::Text { .. }) => Tool::Text,
        Some(AnnotationAction::Number { .. }) => Tool::Number,
        Some(AnnotationAction::Obfuscate { .. }) => Tool::Obfuscate,
        _ => Tool::Select,
    }
}

fn weight_width(tool: Tool, weight: PenWeight) -> f64 {
    match tool {
        Tool::Pen => weight.pen_stroke_width(),
        Tool::Highlighter => weight.highlighter_stroke_width(),
        _ => SHAPE_WIDTHS[weight.index()],
    }
}

impl RuneImageEditorState {
    pub(super) fn close_menu(&mut self) {
        self.menu = None;
        self.motion.close_fonts();
        self.picker = None;
        self.fill = None;
        self.close_clip_menu();
    }

    /// Bakes the slider's result into the picture when the drag ends.
    pub(super) fn commit_intensity(&mut self) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.finish_history_interaction();
        if std::mem::take(&mut self.effects_live) {
            editor.rebuild_effect_layer();
            self.refresh_preview();
        }
    }

    fn toggle_menu(&mut self, menu: Menu) {
        self.menu = (self.menu != Some(menu)).then_some(menu);
    }

    /// Applies a pick from a dropdown, then closes it.
    fn choose(&mut self, apply: impl FnOnce(&mut EditorState)) {
        if let Some(editor) = &mut self.editor {
            apply(editor);
        }
        self.menu = None;
        self.refresh_preview();
    }

    /// Applies the slider as it moves; a selected region is redrawn live.
    pub(super) fn set_tool_intensity(&mut self, fraction: f32) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let fraction = f64::from(fraction);
        let focus = subject(editor) == Tool::Focus;
        if focus {
            editor.focus_intensity = clamp_focus_intensity(
                MIN_FOCUS_INTENSITY + fraction * (MAX_FOCUS_INTENSITY - MIN_FOCUS_INTENSITY),
            );
        } else {
            editor.set_current_obfuscate_amount(
                MIN_OBFUSCATE_AMOUNT + fraction * (MAX_OBFUSCATE_AMOUNT - MIN_OBFUSCATE_AMOUNT),
            );
        }
        if editor.selected_action().is_none() {
            return;
        }
        // One undo step for the whole drag.
        editor.begin_history_interaction();
        let changed = if focus {
            let intensity = editor.current_focus_intensity();
            editor.set_selected_focus_action_intensity_without_rebuild(intensity)
        } else {
            let amount = editor.current_obfuscate_amount();
            editor.set_selected_obfuscate_action_amount_without_rebuild(amount)
        };
        if changed {
            self.effects_live = true;
            self.request_preview();
        }
    }
}

pub(crate) fn pill(t: &Theme) -> El {
    row()
        .gap(6.0)
        .px(6.0)
        .py(6.0)
        .items_center()
        .radius(10.0)
        .fill(t.panel)
}

/// A bar button that opens `menu`.
fn chip(s: &RuneImageEditorState, t: &Theme, menu: Menu, name: &str, face: El) -> El {
    dropdown(menu.anchor(), name, face, s.menu == Some(menu), t).on_press(
        move |s: &mut RuneImageEditorState, _: &mut Tx| {
            s.toggle_menu(menu);
            if menu == Menu::Frame {
                s.reset_frame_fields();
            }
        },
    )
}

pub(crate) fn dropdown(key: &'static str, name: &str, face: El, open: bool, t: &Theme) -> El {
    row()
        .key(key)
        .role("button")
        .label(name.to_string())
        .expanded(open)
        .focusable(true)
        .h(28.0)
        .px(9.0)
        .gap(6.0)
        .radius(6.0)
        .items_center()
        .fill(if open { t.hover } else { Color::TRANSPARENT })
        .hover(t.hover)
        .press(t.press)
        .cursor(Cursor::Pointer)
        .child(face)
        .child(icons::icon(Icon::ChevronDown, 14.0, t.text))
}

fn text_shape_name(kind: TextShapeKind) -> String {
    match kind {
        TextShapeKind::Plain => i18n::t("Plain"),
        TextShapeKind::Outline => i18n::t("Outline"),
        TextShapeKind::Label => i18n::t("Label"),
        TextShapeKind::Callout => i18n::t("Callout"),
    }
}

/// Bold, italic and the alignment of lines, which one button cycles.
fn text_toggles(s: &RuneImageEditorState, editor: &EditorState, t: &Theme) -> [El; 3] {
    let toggle = |key: &'static str, name: String, on: bool, face: El| {
        el().key(key)
            .role("button")
            .label(name.clone())
            .help(name)
            .checked(on)
            .focusable(true)
            .size(28.0, 28.0)
            .radius(6.0)
            .center()
            .fill(if on { t.selected } else { Color::TRANSPARENT })
            .hover(t.hover)
            .press(t.press)
            .cursor(Cursor::Pointer)
            .child(face)
    };
    let (bold, italic) = (s.text_style_is(true), s.text_style_is(false));
    let ink = t.text.alpha(0.86);
    let align = match editor.text_alignment {
        TextAlignment::Left => Icon::AlignLeft,
        TextAlignment::Center => Icon::AlignCenter,
        TextAlignment::Right => Icon::AlignRight,
    };
    [
        toggle(
            "option-text-bold",
            i18n::t("Bold"),
            bold,
            widgets::label("B", 13.0, 800.0, ink),
        )
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
            s.choose(|editor| {
                editor.toggle_text_bold();
            })
        }),
        toggle(
            "option-text-italic",
            i18n::t("Italic"),
            italic,
            icons::icon(Icon::Italic, 14.0, ink),
        )
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
            s.choose(|editor| {
                editor.toggle_text_italic();
            })
        }),
        toggle(
            "option-text-align",
            i18n::t("Alignment"),
            false,
            icons::icon(align, 14.0, ink),
        )
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
            s.choose(|editor| {
                editor.cycle_text_alignment();
            })
        }),
    ]
}

fn caption(text: &str, t: &Theme) -> El {
    widgets::label(text, 12.0, 500.0, t.text.alpha(0.86))
}

fn color_chip(s: &RuneImageEditorState, t: &Theme) -> El {
    let dot = el()
        .size(18.0, 18.0)
        .radius(9.0)
        .fill(widgets::draw_color(s.active_color()))
        .border(1.0, t.swatch_ring);
    chip(s, t, Menu::Color, &i18n::t("Color"), dot).fill(t.hover)
}

fn stroke_glyph(width: f32, color: Color, wavy: bool) -> El {
    let path = if wavy {
        "M3 16C7 4 11 4 11 12s4 8 10-4"
    } else {
        "M4 12H20"
    };
    rune::canvas(
        Shape::new()
            .stroke_svg(path, width, LineCap::Round, color)
            .view_box(24.0, 24.0),
    )
    .size(22.0, 18.0)
}

fn arrow_glyph(style: ArrowStyle, color: Color) -> El {
    let path = match style {
        ArrowStyle::Standard => "M4 19L19 5M11 5h8v8",
        ArrowStyle::Fancy => "M3 20L18 7M12 5l8 0-1 9",
        ArrowStyle::Curved => "M3 18C5 7 13 5 20 9M20 9l-1-6M20 9l-6 2",
        ArrowStyle::Double => "M4 17L19 6M12 5h8v7M4 10v8h8",
    };
    rune::canvas(
        Shape::new()
            .stroke_svg(path, 2.2, LineCap::Round, color)
            .view_box(24.0, 24.0),
    )
    .size(22.0, 18.0)
}

/// A thin track with an orange fill and knob.
pub(super) fn track(key: &'static str, name: &str, fraction: f32, width: f32, t: &Theme) -> El {
    let fraction = fraction.clamp(0.0, 1.0);
    let x = fraction * (width - 12.0);
    el().key(key)
        .role("slider")
        .label(name.to_string())
        .range_value(f64::from(fraction), 0.0, 1.0)
        .focusable(true)
        .size(width, 24.0)
        .cursor(Cursor::Pointer)
        .child(
            el().absolute(0.0, 10.5)
                .size(width, 3.0)
                .radius(1.5)
                .fill(t.control_track),
        )
        .child(
            el().absolute(0.0, 10.5)
                .size(x + 6.0, 3.0)
                .radius(1.5)
                .fill(t.accent),
        )
        .child(
            el().absolute(x, 6.0)
                .size(12.0, 12.0)
                .radius(6.0)
                .fill(t.accent)
                .border(2.0, Color::WHITE),
        )
}

/// The obfuscate or focus strength, under the region being drawn or selected.
pub(super) fn intensity(s: &RuneImageEditorState, t: &Theme) -> Option<El> {
    const WIDTH: f32 = 220.0;
    if s.motion.active() {
        return None;
    }
    let editor = s.editor.as_ref()?;
    let tool = subject(editor);
    let (name, fraction) = if tool == Tool::Focus {
        (
            i18n::t("Focus background intensity"),
            (editor.current_focus_intensity() - MIN_FOCUS_INTENSITY)
                / (MAX_FOCUS_INTENSITY - MIN_FOCUS_INTENSITY),
        )
    } else if tool == Tool::Obfuscate && editor.obfuscate_method != ObfuscateMethod::Blackout {
        (
            i18n::t("Obfuscate intensity"),
            (editor.current_obfuscate_amount() - MIN_OBFUSCATE_AMOUNT)
                / (MAX_OBFUSCATE_AMOUNT - MIN_OBFUSCATE_AMOUNT),
        )
    } else {
        return None;
    };
    let region = match editor
        .draft_action()
        .or_else(|| editor.selected_action().cloned())?
    {
        AnnotationAction::Obfuscate { rect, .. } | AnnotationAction::Focus { rect, .. } => rect,
        _ => return None,
    };
    let view = s.view_transform()?;
    let below = view.image_to_view(Point {
        x: f64::from(region.x) + f64::from(region.width) / 2.0,
        y: f64::from(region.y + region.height),
    });
    let x = (below.x as f32 - WIDTH / 2.0).clamp(8.0, (s.canvas_size[0] - WIDTH - 8.0).max(8.0));
    let y = (below.y as f32 + 12.0).min(s.canvas_size[1] - 52.0);
    Some(
        row()
            .key("intensity-pill")
            .absolute(theme::SIDEBAR_WIDTH + x, y)
            .w(WIDTH)
            .h(40.0)
            .px(16.0)
            .items_center()
            .radius(10.0)
            .fill(t.panel)
            .child(
                track("option-intensity", &name, fraction as f32, WIDTH - 32.0, t).on_drag(
                    |s: &mut RuneImageEditorState, d, _: &mut Tx| {
                        if d.w > 0.0 {
                            s.set_tool_intensity((d.x / d.w).clamp(0.0, 1.0));
                            if d.phase == Phase::Up {
                                s.commit_intensity();
                            }
                        }
                    },
                ),
            ),
    )
}

/// The active tool's options, or nothing for tools without any.
pub(super) fn bar(s: &RuneImageEditorState, t: &Theme) -> Option<El> {
    let editor = s.editor.as_ref()?;
    let tool = subject(editor);
    let ink = t.text.alpha(0.86);
    let weight = || {
        let wavy = matches!(tool, Tool::Pen | Tool::Highlighter);
        let face = row()
            .gap(6.0)
            .items_center()
            .child(stroke_glyph(2.6, ink, wavy))
            .child(caption(&i18n::t("Stroke"), t));
        chip(s, t, Menu::Stroke, &i18n::t("Stroke"), face)
    };
    let bar = pill(t).key("tool-options");
    let bar = match tool {
        Tool::Pen | Tool::Line | Tool::Box | Tool::Circle => {
            bar.child(color_chip(s, t)).child(weight())
        }
        Tool::Highlighter => {
            let mode = match editor.highlighter_mode {
                HighlighterMode::TextAware => i18n::t("Detect text"),
                HighlighterMode::Freehand => i18n::t("Freehand"),
            };
            bar.child(color_chip(s, t))
                .child(chip(
                    s,
                    t,
                    Menu::HighlighterMode,
                    &i18n::t("Highlighter mode"),
                    caption(&mode, t),
                ))
                .child(weight())
        }
        Tool::Arrow => {
            let face = row()
                .gap(6.0)
                .items_center()
                .child(arrow_glyph(editor.arrow_style, ink))
                .child(caption(&i18n::t("Arrow"), t));
            let reversed = editor.inverse_arrow_direction;
            bar.child(color_chip(s, t))
                .child(chip(s, t, Menu::ArrowStyle, &i18n::t("Arrow style"), face))
                .child(
                    widgets::text_button("option-arrow-reverse", i18n::t("Reverse"), t, false)
                        .checked(reversed)
                        .fill(if reversed {
                            t.selected
                        } else {
                            Color::TRANSPARENT
                        })
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.choose(|editor| {
                                if !editor.reverse_selected_arrow_action() {
                                    editor.inverse_arrow_direction =
                                        !editor.inverse_arrow_direction;
                                }
                            })
                        }),
                )
                .child(weight())
        }
        Tool::Text => bar
            .child(color_chip(s, t))
            .child(chip(
                s,
                t,
                Menu::TextShape,
                &i18n::t("Style"),
                caption(&text_shape_name(editor.text_shape), t),
            ))
            .child(chip(
                s,
                t,
                Menu::Font,
                &i18n::t("Font"),
                caption(&editor.text_font_family, t),
            ))
            .child(chip(
                s,
                t,
                Menu::TextSize,
                &i18n::t("Text size"),
                caption(&format!("{:.0}pt", editor.text_size), t),
            ))
            .children(text_toggles(s, editor, t)),
        Tool::Number => {
            let style = editor.active_numbering_style();
            let sample = format!(
                "{} {} {}",
                style.format(1),
                style.format(2),
                style.format(3)
            );
            let step = |key: &'static str, kind: Icon, name: &str, delta: i32| {
                widgets::plain_icon_button(key, kind, name, t).on_press(
                    move |s: &mut RuneImageEditorState, _: &mut Tx| s.step_number_start(delta),
                )
            };
            let pointer = editor.active_number_pointer();
            bar.child(color_chip(s, t))
                .child(
                    widgets::text_button("option-number-pointer", i18n::t("Pointer"), t, false)
                        .checked(pointer)
                        .fill(if pointer {
                            t.selected
                        } else {
                            Color::TRANSPARENT
                        })
                        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.choose(|editor| {
                                editor.set_number_pointer(!editor.active_number_pointer());
                            })
                        }),
                )
                .child(chip(
                    s,
                    t,
                    Menu::Numbering,
                    &i18n::t("Numbering"),
                    caption(&sample, t),
                ))
                .child(
                    row()
                        .h(28.0)
                        .w(120.0)
                        .radius(6.0)
                        .items_center()
                        .justify_between()
                        .fill(t.hover)
                        .child(step(
                            "number-start-minus",
                            Icon::Minus,
                            &i18n::t("Lower start"),
                            -1,
                        ))
                        // Shown in the chosen numbering, as the marker will read.
                        .child(caption(&style.format(editor.active_number_start()), t))
                        .child(step(
                            "number-start-plus",
                            Icon::Plus,
                            &i18n::t("Raise start"),
                            1,
                        )),
                )
                .child(chip(
                    s,
                    t,
                    Menu::NumberSize,
                    &i18n::t("Number size"),
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(icons::icon(Icon::Number, 16.0, ink))
                        .child(caption(&i18n::t("Size"), t)),
                ))
        }
        Tool::Obfuscate => {
            let face = caption(&i18n::t(editor.obfuscate_method.display_name()), t);
            bar.child(chip(
                s,
                t,
                Menu::Obfuscate,
                &i18n::t("Obfuscate method"),
                face,
            ))
        }
        Tool::Focus => bar.child(row().px(6.0).child(caption(&i18n::t("Focus"), t))),
        Tool::Crop => {
            let can_apply = s.can_apply_crop();
            bar.child(chip(
                s,
                t,
                Menu::CropRatio,
                &i18n::t("Crop ratio"),
                caption(&i18n::t(s.crop_ratio().label()), t),
            ))
            .child(caption(&s.crop_dimensions_label(), t))
            .child(
                widgets::text_button("crop-cancel", i18n::t("Cancel"), t, false)
                    .fill(Color::TRANSPARENT)
                    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.cancel_crop()),
            )
            .child(
                widgets::text_button("crop-apply", i18n::t("Apply"), t, true)
                    .disabled(!can_apply)
                    .opacity(if can_apply { 1.0 } else { 0.45 })
                    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.apply_crop()),
            )
        }
        Tool::Select | Tool::Background => return None,
    };
    Some(bar)
}

pub(crate) fn frame_face(ratio: &str, t: &Theme) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(
            el().size(18.0, 13.0)
                .radius(3.0)
                .fill(t.selected)
                .border(1.0, t.text_secondary),
        )
        .child(caption(ratio, t))
}

/// The bottom centre chip with the canvas ratio.
pub(super) fn frame_bar(s: &RuneImageEditorState, t: &Theme) -> El {
    let ratio = s
        .editor
        .as_ref()
        .map_or("4:3", |editor| editor.background_aspect_ratio.label());
    let face = frame_face(&i18n::t(ratio), t);
    let frame = chip(s, t, Menu::Frame, &i18n::t("Canvas ratio"), face).h(34.0);
    let motion = s.motion.active();
    let (key, name) = if motion {
        ("switch-static", "Static")
    } else {
        ("switch-motion", "Motion")
    };
    let name = i18n::t(name);
    let switch = row()
        .key(key)
        .role("button")
        .label(name.clone())
        .help(i18n::tfmt("Switch to {name}", &[("name", &name)]))
        .focusable(true)
        .h(34.0)
        .px(10.0)
        .radius(6.0)
        .items_center()
        .hover(t.hover)
        .press(t.press)
        .cursor(Cursor::Pointer)
        .child(widgets::label(&name, 13.0, 500.0, t.text))
        .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.switch_mode(tx));
    let bar = pill(t).key("frame-bar").gap(0.0);
    if motion {
        bar.child(switch).child(widgets::divider(t)).child(frame)
    } else {
        bar.child(frame).child(widgets::divider(t)).child(switch)
    }
}

fn sheet(t: &Theme) -> El {
    framed(col(), t)
}

/// A dropdown whose choices sit side by side.
fn strip(t: &Theme) -> El {
    framed(row(), t)
}

fn framed(base: El, t: &Theme) -> El {
    base.key("tool-menu")
        .px(6.0)
        .py(6.0)
        .gap(2.0)
        .radius(10.0)
        .fill(t.panel)
}

pub(crate) fn list_row(key: String, name: &str, selected: bool, t: &Theme) -> El {
    row()
        .key(key)
        .role("button")
        .label(name.to_string())
        .checked(selected)
        .focusable(true)
        .h(28.0)
        .min_w(96.0)
        .px(10.0)
        .gap(16.0)
        .radius(6.0)
        .items_center()
        .justify_between()
        .hover(t.hover)
        .press(t.press)
        .cursor(Cursor::Pointer)
        .child(caption(name, t))
        .child(if selected {
            icons::icon(Icon::Check, 12.0, t.text)
        } else {
            el().size(12.0, 12.0)
        })
}

fn glyph_option(key: String, name: &str, selected: bool, t: &Theme, face: El) -> El {
    el().key(key)
        .role("button")
        .label(name.to_string())
        .help(name.to_string())
        .checked(selected)
        .focusable(true)
        .size(36.0, 30.0)
        .radius(6.0)
        .center()
        .fill(if selected {
            t.selected
        } else {
            Color::TRANSPARENT
        })
        .hover(t.hover)
        .press(t.press)
        .cursor(Cursor::Pointer)
        .child(face)
}

fn palette(s: &RuneImageEditorState, t: &Theme) -> El {
    let current = widgets::draw_color(s.active_color());
    let swatch = |index: usize, rgb: u32| {
        let color = Color::srgb(rgb);
        let selected = color == current;
        el().key(format!("palette-{index}"))
            .role("button")
            .label(i18n::tfmt(
                "Color {number}",
                &[("number", &(index + 1).to_string())],
            ))
            .checked(selected)
            .focusable(true)
            .size(26.0, 26.0)
            .radius(13.0)
            .fill(color)
            .border(
                if selected { 2.0 } else { 1.0 },
                if selected { t.accent } else { t.swatch_ring },
            )
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                let channel = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
                s.apply_color(DrawColor::new(channel(16), channel(8), channel(0), 1.0));
                s.close_menu();
            })
    };
    let mut sheet = sheet(t).px(10.0).py(10.0).gap(6.0);
    for (row_index, chunk) in PALETTE.chunks(11).enumerate() {
        let mut line = row().gap(7.0);
        for (column, rgb) in chunk.iter().enumerate() {
            line = line.child(swatch(row_index * 11 + column, *rgb));
        }
        if row_index == 1 {
            // The last slot opens the full colour panel.
            line = line.child(
                el().key("palette-custom")
                    .role("button")
                    .label(i18n::t("Custom color"))
                    .help(i18n::t("Custom color"))
                    .focusable(true)
                    .size(26.0, 26.0)
                    .radius(13.0)
                    .center()
                    .fill(t.selected)
                    .cursor(Cursor::Pointer)
                    .child(icons::icon(Icon::Plus, 12.0, t.text))
                    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
                        let color = s.active_color();
                        s.close_menu();
                        s.picker = Some(super::picker::Picker::new(color));
                    }),
            );
        }
        sheet = sheet.child(line);
    }
    sheet
}

const PLATFORMS: [(&str, &[(&str, CropAspectRatio)]); 4] = [
    (
        "Instagram",
        &[
            ("Post", CropAspectRatio::Square),
            ("Portrait", CropAspectRatio::FourFive),
            ("Story", CropAspectRatio::NineSixteen),
        ],
    ),
    (
        "Twitter",
        &[
            ("Tweet", CropAspectRatio::SixteenNine),
            ("Cover", CropAspectRatio::ThreeOne),
        ],
    ),
    (
        "YouTube",
        &[
            ("Banner", CropAspectRatio::SixteenNine),
            ("Thumbnail", CropAspectRatio::SixteenNine),
            ("Video", CropAspectRatio::SixteenNine),
        ],
    ),
    (
        "Pinterest",
        &[
            ("Long", CropAspectRatio::TenTwentyOne),
            ("Optimal", CropAspectRatio::TwoThree),
            ("Square", CropAspectRatio::Square),
        ],
    ),
];

/// The still editor stores a ratio, so a typed size picks the closest one.
fn nearest_ratio(aspect: f64) -> CropAspectRatio {
    CropAspectRatio::ALL
        .into_iter()
        .filter_map(|ratio| {
            let target = match ratio {
                CropAspectRatio::Freeform | CropAspectRatio::Original => return None,
                _ => ratio.aspect_ratio(1, 1)?,
            };
            Some((ratio, (aspect - target).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(CropAspectRatio::FourThree, |(ratio, _)| ratio)
}

impl RuneImageEditorState {
    fn reset_frame_fields(&mut self) {
        let Some(editor) = &self.editor else {
            return;
        };
        let layout = editor.background_layout_for(&editor.working_image);
        self.frame_width.text = format!("{:.0}", layout.canvas_width);
        self.frame_height.text = format!("{:.0}", layout.canvas_height);
    }

    fn submit_frame_size(&mut self) {
        let parse = |field: &TextEdit| {
            field
                .text
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|v| (16..=7680).contains(v))
        };
        let (Some(width), Some(height)) = (parse(&self.frame_width), parse(&self.frame_height))
        else {
            return;
        };
        let ratio = nearest_ratio(f64::from(width) / f64::from(height));
        if let Some(editor) = &mut self.editor {
            editor.background_aspect_ratio = ratio;
        }
        self.refresh_preview();
        self.reset_frame_fields();
    }
}

fn frame_tile(
    key: String,
    ratio: CropAspectRatio,
    name: &str,
    detail: Option<&str>,
    selected: bool,
    t: &Theme,
) -> El {
    let aspect = ratio.aspect_ratio(1, 1).unwrap_or(1.0) as f32;
    ratio_tile(key, aspect, name, detail, selected, t).on_press(
        move |s: &mut RuneImageEditorState, _: &mut Tx| {
            s.choose(|editor| editor.background_aspect_ratio = ratio)
        },
    )
}

pub(crate) fn ratio_tile(
    key: String,
    aspect: f32,
    name: &str,
    detail: Option<&str>,
    selected: bool,
    t: &Theme,
) -> El {
    let (w, h) = if aspect >= 1.0 {
        (72.0, (72.0 / aspect).max(24.0))
    } else {
        (64.0 * aspect.max(0.6), 64.0)
    };
    let mut tile = col()
        .key(key)
        .role("button")
        .label(name.to_string())
        .checked(selected)
        .focusable(true)
        .w(76.0)
        .gap(5.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .child(el().w(76.0).h(70.0).center().child(
            el().size(w, h).radius(6.0).fill(t.hover).border(
                if selected { 2.0 } else { 1.0 },
                if selected { t.accent } else { t.border },
            ),
        ))
        .child(widgets::label(name, 11.0, 500.0, t.text));
    if let Some(detail) = detail {
        tile = tile.child(widgets::label(detail, 10.0, 400.0, t.text_muted));
    }
    tile
}

pub(crate) fn size_field<S: 'static>(
    key: &'static str,
    letter: &'static str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
    submit: fn(&mut S),
    t: &Theme,
) -> El {
    row()
        .w(123.0)
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .radius(8.0)
        .fill(t.hover)
        .items_center()
        .child(widgets::label(letter, 11.0, 600.0, t.text_muted))
        .child(
            text_input(value, TextStyle::new(13.0, 400.0))
                .key(key)
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .color(t.text)
                .on_edit(field)
                .on_submit(move |s: &mut S, _: &mut Tx| submit(s)),
        )
}

fn frame_grid(s: &RuneImageEditorState, t: &Theme) -> El {
    let current = s
        .editor
        .as_ref()
        .map(|editor| editor.background_aspect_ratio);
    let mut body = col().w_full().px(12.0).py(12.0).gap(10.0).child(
        row()
            .gap(6.0)
            .child(size_field(
                "frame-width",
                "W",
                &s.frame_width,
                |s: &mut RuneImageEditorState| &mut s.frame_width,
                RuneImageEditorState::submit_frame_size,
                t,
            ))
            .child(size_field(
                "frame-height",
                "H",
                &s.frame_height,
                |s: &mut RuneImageEditorState| &mut s.frame_height,
                RuneImageEditorState::submit_frame_size,
                t,
            )),
    );
    for (row_index, chunk) in FRAME_RATIOS.chunks(3).enumerate() {
        let mut line = row().w_full().justify_between();
        for (column, ratio) in chunk.iter().copied().enumerate() {
            line = line.child(frame_tile(
                format!("frame-{}", row_index * 3 + column),
                ratio,
                &i18n::t(ratio.label()),
                None,
                current == Some(ratio),
                t,
            ));
        }
        body = body.child(line);
    }
    for (platform, choices) in PLATFORMS {
        let mut line = row().w_full().gap(12.0);
        for (name, ratio) in choices {
            line = line.child(frame_tile(
                format!("frame-{platform}-{name}"),
                *ratio,
                &i18n::t(name),
                Some(&i18n::t(ratio.label())),
                false,
                t,
            ));
        }
        body = body
            .child(widgets::vdivider(t))
            .child(widgets::label(platform, 12.0, 700.0, t.text))
            .child(line);
    }
    frame_sheet::<RuneImageEditorState>(body, (s.canvas_size[1] - 90.0).clamp(240.0, 560.0), t)
}

pub(crate) fn frame_sheet<S: 'static>(body: El, height: f32, t: &Theme) -> El {
    col()
        .key("tool-menu")
        .w(276.0)
        .h(height)
        .radius(12.0)
        .fill(t.panel)
        .border(1.0, t.border)
        .clip_rounded(12.0)
        .on_press(|_: &mut S, _: &mut Tx| {})
        .child(
            col()
                .key("frame-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(body),
        )
}

/// The open dropdown, anchored to its chip from the root so nothing clips it.
pub(super) fn menu(s: &RuneImageEditorState, t: &Theme) -> Option<El> {
    let menu = s.menu?;
    let editor = s.editor.as_ref()?;
    let tool = subject(editor);
    let ink = t.text.alpha(0.86);
    let content = match menu {
        Menu::Color => palette(s, t),
        Menu::Frame => frame_grid(s, t),
        Menu::Stroke => {
            let current = editor
                .selected_action_stroke_size()
                .unwrap_or(editor.stroke_size);
            let mut line = strip(t);
            for (index, weight) in PenWeight::ALL.into_iter().enumerate() {
                let width = weight_width(tool, weight);
                let selected = (current - width).abs() < 0.5;
                let color = if selected { t.accent } else { ink };
                let glyph = stroke_glyph(
                    1.2 + index as f32 * 1.1,
                    color,
                    matches!(tool, Tool::Pen | Tool::Highlighter),
                );
                line = line.child(
                    glyph_option(
                        format!("stroke-{index}"),
                        &i18n::t(weight.label()),
                        selected,
                        t,
                        glyph,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.choose(|editor| {
                                if tool == Tool::Highlighter {
                                    editor.set_highlighter_weight(weight);
                                    editor.set_stroke_size(width);
                                } else {
                                    if tool == Tool::Pen {
                                        editor.set_pen_weight_and_apply(weight);
                                    }
                                    editor.set_active_size_without_rebuild(width);
                                }
                            })
                        },
                    ),
                );
            }
            line
        }
        Menu::ArrowStyle => {
            let mut line = strip(t);
            for (index, style) in ArrowStyle::ALL.into_iter().enumerate() {
                let selected = editor.arrow_style == style;
                let color = if selected { t.accent } else { ink };
                line = line.child(
                    glyph_option(
                        format!("arrow-style-{index}"),
                        &i18n::t(style.display_name()),
                        selected,
                        t,
                        arrow_glyph(style, color),
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.choose(|editor| {
                                editor.set_arrow_style(style);
                                editor.set_selected_arrow_style(style);
                            })
                        },
                    ),
                );
            }
            line
        }
        Menu::HighlighterMode => {
            let mut list = sheet(t);
            for (index, (mode, name)) in [
                (HighlighterMode::TextAware, i18n::t("Detect text")),
                (HighlighterMode::Freehand, i18n::t("Freehand")),
            ]
            .into_iter()
            .enumerate()
            {
                list = list.child(
                    list_row(
                        format!("highlighter-mode-{index}"),
                        &name,
                        editor.highlighter_mode == mode,
                        t,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.choose(|editor| {
                                editor.set_highlighter_mode_and_check(mode);
                            })
                        },
                    ),
                );
            }
            list
        }
        Menu::TextShape => {
            let mut list = sheet(t);
            for (index, kind) in TextShapeKind::ALL.into_iter().enumerate() {
                list = list.child(
                    list_row(
                        format!("text-shape-{index}"),
                        &text_shape_name(kind),
                        editor.text_shape == kind,
                        t,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.choose(|editor| {
                                editor.set_text_shape(kind);
                            })
                        },
                    ),
                );
            }
            list
        }
        Menu::Font => {
            let mut list = sheet(t);
            for (index, family) in FONTS.into_iter().enumerate() {
                list = list.child(
                    list_row(
                        format!("font-{index}"),
                        family,
                        editor.text_font_family == family,
                        t,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_text_font_family(family);
                            s.close_menu();
                        },
                    ),
                );
            }
            list
        }
        Menu::TextSize => {
            let mut list = sheet(t);
            for (index, size) in OFFERED_TEXT_SIZES.into_iter().enumerate() {
                list = list.child(
                    list_row(
                        format!("text-size-{index}"),
                        &format!("{size:.0}pt"),
                        (editor.text_size - size).abs() < 0.5,
                        t,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_text_size(size as f32);
                            s.close_menu();
                        },
                    ),
                );
            }
            list
        }
        Menu::Numbering => {
            let mut line = strip(t);
            for (index, style) in NumberingStyle::ALL.into_iter().enumerate() {
                let sample = format!(
                    "{} {} {}",
                    style.format(1),
                    style.format(2),
                    style.format(3)
                );
                let selected = editor.active_numbering_style() == style;
                let color = if selected { t.accent } else { ink };
                line = line.child(
                    glyph_option(
                        format!("numbering-{index}"),
                        &i18n::t(style.label()),
                        selected,
                        t,
                        widgets::label(&sample, 11.0, 600.0, color),
                    )
                    .w(52.0)
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_numbering_style(style);
                            s.close_menu();
                        },
                    ),
                );
            }
            line
        }
        Menu::NumberSize => {
            let mut list = sheet(t);
            for (index, size) in NumberSize::ALL.into_iter().enumerate() {
                list = list.child(
                    list_row(
                        format!("number-size-{index}"),
                        &i18n::t(size.label()),
                        editor.active_number_size() == size,
                        t,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_number_size(size);
                            s.close_menu();
                        },
                    ),
                );
            }
            list
        }
        Menu::Obfuscate => {
            let mut list = sheet(t);
            for (index, method) in [
                ObfuscateMethod::Pixelate,
                ObfuscateMethod::Blur,
                ObfuscateMethod::Blackout,
            ]
            .into_iter()
            .enumerate()
            {
                list = list.child(
                    list_row(
                        format!("obfuscate-{index}"),
                        &i18n::t(method.display_name()),
                        editor.obfuscate_method == method,
                        t,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.choose(|editor| editor.set_obfuscate_method(method))
                        },
                    ),
                );
            }
            list
        }
        Menu::CropRatio => {
            let mut list = sheet(t);
            for (index, ratio) in CROP_RATIOS.into_iter().enumerate() {
                list = list.child(
                    list_row(
                        format!("crop-ratio-{index}"),
                        &i18n::t(ratio.label()),
                        s.crop_ratio() == ratio,
                        t,
                    )
                    .on_press(
                        move |s: &mut RuneImageEditorState, _: &mut Tx| {
                            s.set_crop_ratio(ratio);
                            s.close_menu();
                        },
                    ),
                );
            }
            list
        }
    };
    let side = if menu == Menu::Frame && !s.motion.active() {
        Side::Top
    } else {
        Side::Bottom
    };
    Some(content.anchored(menu.bar(), side, Align::Center, 8.0))
}
