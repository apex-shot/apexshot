//! The floating annotation toolbar.

use crate::capture::editor::types::Tool;
use rune::{row, El, Tx};

use super::icons::Icon;
use super::theme::Theme;
use super::widgets;
use super::RuneImageEditorState;

pub(super) fn toolbar(s: &RuneImageEditorState, t: &Theme) -> El {
    let active = s.active_tool();
    let tool = |key: &'static str, kind: Icon, label: &'static str, tool: Tool| {
        let button = widgets::icon_button(key, kind, label, active == tool, t);
        button.on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.select_tool(tool))
    };
    let color = s.selected_color();
    row()
        .key("toolbar")
        .gap(2.0)
        .px(12.0)
        .py(6.0)
        .items_center()
        .radius(9.0)
        .fill(t.panel)
        .border(1.0, t.border)
        .shadow(8.0, 24.0, t.shadow)
        .child(tool("tool-select", Icon::Select, "Select", Tool::Select))
        .child(tool("tool-crop", Icon::Crop, "Crop", Tool::Crop))
        .child(widgets::divider(t))
        .child(tool("tool-pen", Icon::Pencil, "Pen", Tool::Pen))
        .child(tool(
            "tool-highlighter",
            Icon::Marker,
            "Highlighter",
            Tool::Highlighter,
        ))
        .child(widgets::divider(t))
        .child(tool("tool-arrow", Icon::Arrow, "Arrow", Tool::Arrow))
        .child(tool("tool-line", Icon::Line, "Line", Tool::Line))
        .child(tool("tool-box", Icon::Box, "Box", Tool::Box))
        .child(tool("tool-circle", Icon::Circle, "Circle", Tool::Circle))
        .child(widgets::divider(t))
        .child(tool("tool-text", Icon::Text, "Text", Tool::Text))
        .child(tool("tool-number", Icon::Number, "Number", Tool::Number))
        .child(widgets::divider(t))
        .child(tool(
            "tool-obfuscate",
            Icon::Obfuscate,
            "Obfuscate",
            Tool::Obfuscate,
        ))
        .child(tool("tool-focus", Icon::Focus, "Focus", Tool::Focus))
        .child(widgets::divider(t))
        .child(
            widgets::icon_button(
                "tool-background",
                Icon::Background,
                "Background",
                active == Tool::Background,
                t,
            )
            .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.select_tool(Tool::Background)),
        )
        .child(
            rune::el()
                .key("toolbar-color")
                .role("button")
                .label("Use selected color as the background")
                .help("Use selected color as the background")
                .focusable(true)
                .size(28.0, 28.0)
                .center()
                .radius(6.0)
                .hover(t.hover)
                .press(t.press)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.apply_plain_color())
                .child(
                    rune::el()
                        .size(18.0, 18.0)
                        .radius(9.0)
                        .fill(color)
                        .border(1.0, t.swatch_ring),
                ),
        )
}
