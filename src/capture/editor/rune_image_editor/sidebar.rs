//! Left Appearance panel and right Transform panel.

use rune::{col, row, El, Tx};

use super::icons::{self, Icon};
use super::theme::Theme;
use super::widgets;
use super::RuneImageEditorState;

pub(super) fn transform_sidebar(s: &RuneImageEditorState, t: &Theme) -> El {
    let top = row()
        .key("sidebar-utility")
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(10.0)
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(export_button(t))
        .child(
            row()
                .items_center()
                .gap(6.0)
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

    let content = col()
        .w_full()
        .px(16.0)
        .pt(18.0)
        .pb(12.0)
        .child(super::transform::transform_panel(s, t));
    let sidebar = widgets::sidebar(t)
        .key("right-sidebar")
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border)
        .child(top);
    sidebar.child(widgets::sidebar_scroll("right-sidebar-scroll", content))
}

fn export_button(t: &Theme) -> El {
    row()
        .key("export-button")
        .role("button")
        .label("Export")
        .focusable(true)
        .w(96.0)
        .h(28.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .justify_center()
        .fill(t.accent)
        .hover(t.accent_hover)
        .press(t.press)
        .cursor(rune::Cursor::Pointer)
        .child(icons::icon(Icon::Export, 16.0, t.accent_text))
        .child(widgets::label("Export", 13.0, 500.0, t.accent_text))
        .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.export_dialog(tx))
}
