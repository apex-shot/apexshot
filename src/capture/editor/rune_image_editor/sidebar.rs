//! Left Appearance panel and right Transform panel.

use crate::i18n;
use rune::{row, El, Tx};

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
        .child(export_button(
            s.exporting.load(std::sync::atomic::Ordering::Acquire),
            t,
        ))
        .child(
            row()
                .items_center()
                .gap(6.0)
                .child(
                    widgets::plain_icon_button(
                        "window-minimize",
                        Icon::Minimize,
                        &i18n::t("Minimize"),
                        t,
                    )
                    .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| tx.minimize()),
                )
                .child(
                    widgets::plain_icon_button(
                        "window-maximize",
                        Icon::Maximize,
                        &i18n::t("Maximize"),
                        t,
                    )
                    .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| tx.toggle_maximized()),
                )
                .child(
                    widgets::plain_icon_button("window-close", Icon::Close, &i18n::t("Close"), t)
                        .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| tx.close_window()),
                ),
        );

    let content = super::motion::right_page(s, t);
    let sidebar = widgets::sidebar(t)
        .key("right-sidebar")
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border)
        .child(top);
    sidebar.child(widgets::sidebar_scroll("right-sidebar-scroll", content))
}

/// `busy` while an enhanced export renders, which takes a while.
fn export_button(busy: bool, t: &Theme) -> El {
    let label = if busy {
        i18n::t("Exporting…")
    } else {
        i18n::t("Export")
    };
    row()
        .key("export-button")
        .role("button")
        .label(label.clone())
        .focusable(true)
        .min_w(96.0)
        .px(10.0)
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
        .child(widgets::label(&label, 13.0, 500.0, t.accent_text))
        .disabled(busy)
        .opacity(if busy { 0.6 } else { 1.0 })
        .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.export_dialog(tx))
}
