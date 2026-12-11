//! The Appearance panel's three icon tabs.
//!
//! The panel used to be one column: the Background tools, the export card and
//! a stack of collapsed rows for the Studio groups. Those rows sat at the
//! bottom of the sidebar, where nobody found them, so the groups now live
//! behind icon tabs at the top of the same panel: the wallpaper library with
//! the card's border, a Style page that keeps frame and shadow together, and a
//! Transform page for the pose and the export size. The tray reuses the fill
//! tabs' pill look; only the icon and the page being shown differ.

use gtk4::cairo::{Context, LineCap, LineJoin};
use gtk4::{prelude::*, Box as GtkBox, DrawingArea, Orientation, Stack, ToggleButton};
use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;

use crate::i18n::t;

/// One page of the Appearance panel, in tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::capture::editor::window) enum AppearanceTab {
    Background,
    Style,
    Transform,
}

impl AppearanceTab {
    /// The tabs left to right.
    pub(in crate::capture::editor::window) const ALL: [AppearanceTab; 3] = [
        AppearanceTab::Background,
        AppearanceTab::Style,
        AppearanceTab::Transform,
    ];

    /// The stack page this tab shows.
    pub(in crate::capture::editor::window) fn page_name(self) -> &'static str {
        match self {
            AppearanceTab::Background => "background",
            AppearanceTab::Style => "style",
            AppearanceTab::Transform => "transform",
        }
    }

    /// The tab's tooltip, and the section it names.
    fn tooltip(self) -> String {
        match self {
            AppearanceTab::Background => t("Background"),
            AppearanceTab::Style => t("Style"),
            AppearanceTab::Transform => t("Transform"),
        }
    }
}

thread_local! {
    /// The tab the panel was last left on. The inspector is rebuilt after a
    /// look or a mode change, so the panel reopens where the user left it
    /// instead of falling back to Background.
    static LAST_TAB: Cell<AppearanceTab> = Cell::new(AppearanceTab::Background);
}

/// The tab a look should open: Style if it changed the frame style or the
/// shadow, otherwise Transform for a pose. A look that changed nothing leaves
/// the panel where it is.
pub(in crate::capture::editor::window) fn tab_for_look(
    style: bool,
    shadow: bool,
    transform: bool,
) -> Option<AppearanceTab> {
    if style || shadow {
        Some(AppearanceTab::Style)
    } else if transform {
        Some(AppearanceTab::Transform)
    } else {
        None
    }
}

/// Build the three-tab tray over the panel's stack, returning the tray and the
/// switch the look listener uses to land on a tab. The switch goes through the
/// buttons, so the checked state, the visible page and the remembered tab can
/// never disagree.
pub(in crate::capture::editor::window) fn appearance_tab_strip(
    stack: &Stack,
    show_transform: bool,
) -> (GtkBox, Rc<dyn Fn(AppearanceTab)>) {
    let tray = panel_icon_tabs();

    let mut buttons: Vec<(AppearanceTab, ToggleButton)> = Vec::new();
    let mut first: Option<ToggleButton> = None;
    for tab in AppearanceTab::ALL {
        if tab == AppearanceTab::Transform && !show_transform {
            continue;
        }
        let icon = panel_line_icon(move |context| draw_tab_icon(context, tab));
        let button = panel_icon_tab(&tab.tooltip(), &icon);
        if let Some(first) = &first {
            button.set_group(Some(first));
        } else {
            first = Some(button.clone());
        }
        button.connect_toggled({
            let stack = stack.clone();
            let icon = icon.clone();
            move |button| {
                icon.queue_draw();
                if button.is_active() {
                    LAST_TAB.with(|last| last.set(tab));
                    stack.set_visible_child_name(tab.page_name());
                }
            }
        });
        tray.append(&button);
        buttons.push((tab, button));
    }

    let buttons = Rc::new(buttons);
    let select: Rc<dyn Fn(AppearanceTab)> = Rc::new(move |tab| {
        if let Some((_, button)) = buttons.iter().find(|(candidate, _)| *candidate == tab) {
            button.set_active(true);
        }
    });
    let initial = LAST_TAB.with(|last| last.get());
    select(if initial == AppearanceTab::Transform && !show_transform {
        AppearanceTab::Background
    } else {
        initial
    });
    (tray, select)
}

/// The Background panel's top tab tray.
pub(super) fn panel_icon_tabs() -> GtkBox {
    let tray = GtkBox::new(Orientation::Horizontal, 0);
    tray.add_css_class("recording-editor-bg-tabs");
    tray.add_css_class("editor-appearance-tabs");
    tray.set_hexpand(true);
    tray.set_homogeneous(true);
    tray
}

/// A tab using the Background panel's styling.
pub(super) fn panel_icon_tab(label: &str, content: &impl IsA<gtk4::Widget>) -> ToggleButton {
    let button = ToggleButton::new();
    button.add_css_class("recording-editor-bg-tab");
    button.add_css_class("editor-appearance-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_child(Some(content));
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk4::accessible::Property::Label(label)]);
    button
}

/// An 18px line icon that inherits its control's foreground colour.
pub(super) fn panel_line_icon(draw: impl Fn(&Context) + 'static) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(18);
    area.set_content_height(18);
    area.set_halign(gtk4::Align::Center);
    area.set_valign(gtk4::Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |widget, context, width, height| {
        let color = widget.color();
        context.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        context.set_line_cap(LineCap::Round);
        context.set_line_join(LineJoin::Round);
        let scale = (f64::from(width.min(height)) / 18.0).max(0.1);
        let _ = context.save();
        context.scale(scale, scale);
        context.set_line_width(1.5);
        draw(context);
        let _ = context.stroke();
        let _ = context.restore();
    });
    area
}

fn draw_tab_icon(context: &Context, tab: AppearanceTab) {
    match tab {
        AppearanceTab::Background => {
            rounded_rectangle(context, 2.5, 4.0, 13.0, 10.0, 2.0);
            context.new_sub_path();
            context.arc(6.3, 7.6, 1.35, 0.0, TAU);
            context.move_to(3.2, 13.2);
            context.line_to(6.8, 9.2);
            context.line_to(9.6, 11.8);
            context.line_to(11.8, 9.8);
            context.line_to(14.8, 12.8);
        }
        AppearanceTab::Style => {
            rounded_rectangle(context, 2.5, 2.5, 13.0, 13.0, 3.0);
            rounded_rectangle(context, 6.8, 6.8, 4.4, 4.4, 1.4);
        }
        AppearanceTab::Transform => {
            context.move_to(4.0, 5.5);
            context.line_to(14.5, 3.5);
            context.line_to(14.5, 12.5);
            context.line_to(4.0, 14.5);
            context.close_path();
            context.move_to(3.5, 16.5);
            context.line_to(15.0, 16.5);
        }
    }
}

fn rounded_rectangle(context: &Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    context.new_sub_path();
    context.move_to(x + radius, y);
    context.line_to(x + width - radius, y);
    context.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    context.line_to(x + width, y + height - radius);
    context.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        FRAC_PI_2,
    );
    context.line_to(x + radius, y + height);
    context.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
    context.line_to(x, y + radius);
    context.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
    context.close_path();
}

#[cfg(test)]
mod tests {
    use super::{tab_for_look, AppearanceTab};

    /// A look lands on one page. The priority is fixed: Style owns the frame,
    /// border and shadow, so a look that changed either the style or the
    /// shadow lands there; a pose-only look still has to show where the pose
    /// lives.
    #[test]
    fn a_look_opens_the_most_specific_tab_it_changed() {
        let cases = [
            ((false, false, false), None),
            ((false, false, true), Some(AppearanceTab::Transform)),
            ((false, true, false), Some(AppearanceTab::Style)),
            ((false, true, true), Some(AppearanceTab::Style)),
            ((true, false, false), Some(AppearanceTab::Style)),
            ((true, false, true), Some(AppearanceTab::Style)),
            ((true, true, false), Some(AppearanceTab::Style)),
            ((true, true, true), Some(AppearanceTab::Style)),
        ];
        for ((style, shadow, transform), expected) in cases {
            assert_eq!(
                tab_for_look(style, shadow, transform),
                expected,
                "style={style} shadow={shadow} transform={transform}",
            );
        }
    }

    #[test]
    fn tabs_run_background_style_shadow_layout() {
        assert_eq!(
            AppearanceTab::ALL,
            [
                AppearanceTab::Background,
                AppearanceTab::Style,
                AppearanceTab::Transform,
            ],
        );
    }
}
