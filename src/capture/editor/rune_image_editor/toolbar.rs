//! The floating annotation toolbar.

use crate::capture::editor::types::Tool;
use rune::{el, row, Color, Cursor, El, Tx};

use super::icons::{self, Icon};
use super::theme::Theme;
use super::RuneImageEditorState;

pub(super) fn toolbar(s: &RuneImageEditorState, t: &Theme) -> El {
    let active = s.active_tool();
    let tool = |key: &'static str, kind: Icon, label: &'static str, tool: Tool| {
        let on = active == tool;
        el().key(key)
            .role("button")
            .label(label)
            .help(label)
            .checked(on)
            .focusable(true)
            .size(34.0, 34.0)
            .radius(6.0)
            .fill(if on { t.selected } else { Color::TRANSPARENT })
            .hover(if on { t.selected_hover } else { t.hover })
            .press(t.press)
            .center()
            .cursor(Cursor::Pointer)
            .child(icons::icon(
                kind,
                16.0,
                if on { t.text } else { t.text.alpha(0.82) },
            ))
            .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.select_tool(tool))
    };
    let divider = || el().w(1.0).h(26.0).mx(11.0).fill(t.border);
    row()
        .key("toolbar")
        .gap(1.0)
        .px(12.0)
        .py(6.0)
        .items_center()
        .radius(9.0)
        .fill(t.panel)
        .child(tool("tool-select", Icon::Select, "Select", Tool::Select))
        .child(tool("tool-crop", Icon::Crop, "Crop", Tool::Crop))
        .child(divider())
        .child(tool("tool-pen", Icon::Pencil, "Pen", Tool::Pen))
        .child(tool(
            "tool-highlighter",
            Icon::Marker,
            "Highlighter",
            Tool::Highlighter,
        ))
        .child(divider())
        .child(tool("tool-arrow", Icon::Arrow, "Arrow", Tool::Arrow))
        .child(tool("tool-line", Icon::Line, "Line", Tool::Line))
        .child(tool("tool-box", Icon::Box, "Box", Tool::Box))
        .child(tool("tool-circle", Icon::Circle, "Circle", Tool::Circle))
        .child(divider())
        .child(tool("tool-text", Icon::Text, "Text", Tool::Text))
        .child(tool("tool-number", Icon::Number, "Number", Tool::Number))
        .child(divider())
        .child(tool(
            "tool-obfuscate",
            Icon::Obfuscate,
            "Obfuscate",
            Tool::Obfuscate,
        ))
        .child(tool("tool-focus", Icon::Focus, "Focus", Tool::Focus))
}
