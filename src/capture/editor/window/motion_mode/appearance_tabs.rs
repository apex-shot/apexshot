//! The Appearance panel's three text tabs.
//!
//! The panel used to be one column: the Background tools, the export card and
//! a stack of collapsed rows for the Studio groups. Those rows sat at the
//! bottom of the sidebar, where nobody found them, so the groups now live
//! behind a row of text tabs at the top of the same panel: the wallpaper
//! library with the card's border, a Style page that keeps frame and shadow
//! together, and a Transform page for the pose and the export size.

use gtk4::cairo::{Context, LineCap, LineJoin};
use gtk4::{prelude::*, Box as GtkBox, DrawingArea, Label, Orientation, Stack, ToggleButton};
use std::cell::Cell;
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

    /// The short caption the tab shows. The fill library is named for what it
    /// fills rather than for the page's full name.
    fn caption(self) -> &'static str {
        match self {
            AppearanceTab::Background => "Fill",
            AppearanceTab::Style => "Style",
            AppearanceTab::Transform => "Transform",
        }
    }

    /// The tab's full name, for its tooltip and accessible name.
    fn full_name(self) -> &'static str {
        match self {
            AppearanceTab::Background => "Background",
            AppearanceTab::Style => "Style",
            AppearanceTab::Transform => "Transform",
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
    let tray = panel_text_tabs();

    let mut buttons: Vec<(AppearanceTab, ToggleButton)> = Vec::new();
    let mut first: Option<ToggleButton> = None;
    for tab in AppearanceTab::ALL {
        if tab == AppearanceTab::Transform && !show_transform {
            continue;
        }
        let button = panel_text_tab(tab.caption(), tab.full_name());
        if let Some(first) = &first {
            button.set_group(Some(first));
        } else {
            first = Some(button.clone());
        }
        button.connect_toggled({
            let stack = stack.clone();
            move |button| {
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

/// The text-only tab tray a tool page uses for its own sections.
pub(super) fn panel_text_tabs() -> GtkBox {
    let tray = GtkBox::new(Orientation::Horizontal, 0);
    tray.add_css_class("editor-secondary-tabs");
    tray.set_hexpand(true);
    tray.set_homogeneous(true);
    tray
}

/// One text-only tab. The caption is what it shows; the full name is its
/// tooltip and accessible name, so a short caption keeps its full meaning for
/// screen readers and for anyone on hover.
pub(super) fn panel_text_tab(caption: &str, full_name: &str) -> ToggleButton {
    let caption = t(caption);
    let full_name = t(full_name);
    let label = Label::new(Some(&caption));
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let button = ToggleButton::new();
    button.add_css_class("editor-secondary-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_child(Some(&label));
    button.set_tooltip_text(Some(&full_name));
    button.update_property(&[gtk4::accessible::Property::Label(&full_name)]);
    button
}

/// An 18px line icon that inherits its control's foreground colour.
pub(in crate::capture::editor::window) fn panel_line_icon(
    draw: impl Fn(&Context) + 'static,
) -> DrawingArea {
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
