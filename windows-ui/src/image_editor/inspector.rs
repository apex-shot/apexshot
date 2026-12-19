//! The left-hand image-editor sidebar.
//!
//! Static mode docks the Appearance pages here: Background, Border, Style,
//! Shadow, Frame and Watermark. Motion swaps the same column to its own
//! navigation row (Motion, Text, Canvas) and tool pages, while the right
//! sidebar carries the still Transform preview or Motion's galleries.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DrawingArea, Label, Orientation, PolicyType, ScrolledWindow,
    Stack,
};

use super::motion_controls::MotionControls;
use super::motion_gallery::MotionGallery;
use super::sections;
use super::text_controls::TextControls;
use super::toolbar::Tool;
use super::ui_support::{px, INSPECTOR_WIDTH};
use super::watermark::Controls as WatermarkControls;
use crate::capture::editor::window::icon_names;
use crate::i18n::t;

pub(super) struct Inspector {
    pub root: GtkBox,
    scroller: ScrolledWindow,
    motion_stack: Stack,
    motion_tabs: GtkBox,
    nav_items: Vec<(Button, &'static str)>,
    motion_controls: MotionControls,
    text_controls: TextControls,
    pub gallery: MotionGallery,
    right_stack: RefCell<Option<Stack>>,
    motion_mode: Cell<bool>,
    pub watermark: WatermarkControls,
    background_sync: Rc<dyn Fn()>,
    set_appearance_motion: Rc<dyn Fn(bool)>,
    /// The left top Share / Copy row and the right top Export pill.
    pub copy_button: gtk4::Button,
    pub upload_button: gtk4::Button,
    pub export_button: gtk4::Button,
}

impl Inspector {
    pub(super) fn sync_background(&self) {
        (self.background_sync)();
    }

    /// Swap the sidebar for Motion or back. Static docks Appearance; Motion
    /// shows its Motion/Text/Canvas navigation and opens on Motion, the way
    /// the Linux sidebar applies its editor mode.
    pub(super) fn set_mode(&self, motion: bool) {
        self.motion_mode.set(motion);
        (self.set_appearance_motion)(motion);
        self.motion_tabs.set_visible(motion);
        self.show_motion_page(if motion {
            "motion"
        } else {
            "motion-appearance"
        });
        self.copy_button.set_tooltip_text(Some(&t(if motion {
            "Copy the current frame"
        } else {
            "Copy to clipboard"
        })));
        self.upload_button.set_tooltip_text(Some(&t(if motion {
            "Upload the Motion video"
        } else {
            "Upload to cloud"
        })));
        self.export_button.set_tooltip_text(Some(&t(if motion {
            "Export the Motion video"
        } else {
            "Save the annotated image"
        })));
    }

    /// Static tools all share the Appearance sidebar now; the Pages arrive
    /// with each tool's drawing backend.
    pub(super) fn show_tool(&self, _tool: Tool) {}

    /// Show one Motion tool page and move the navigation highlight to its
    /// button. The watermark moved into the Appearance page; legacy callers
    /// asking for it land there.
    pub(super) fn show_motion_page(&self, page: &str) {
        let page = if page == "motion-watermark" {
            "motion-appearance"
        } else {
            page
        };
        if self.motion_stack.child_by_name(page).is_none() {
            return;
        }
        self.motion_stack.set_visible_child_name(page);
        for (button, button_page) in &self.nav_items {
            if *button_page == page {
                button.add_css_class("active-tool");
            } else {
                button.remove_css_class("active-tool");
            }
        }
        self.scroller.vadjustment().set_value(0.0);
        self.sync_right_page();
    }

    /// Point the right sidebar at Transform in Static or the Motion gallery
    /// page that matches the open left tool.
    pub(super) fn set_right_stack(&self, stack: Stack) {
        *self.right_stack.borrow_mut() = Some(stack);
        self.sync_right_page();
    }

    fn sync_right_page(&self) {
        let Some(stack) = self.right_stack.borrow().clone() else {
            return;
        };
        let page = if !self.motion_mode.get() {
            "transform"
        } else {
            match self.motion_stack.visible_child_name().as_deref() {
                Some("motion-text") => "fonts",
                _ => "camera",
            }
        };
        stack.set_visible_child_name(page);
    }

    /// Hand the Composition slider to the Motion timeline so a drag resizes
    /// the composition.
    pub(super) fn set_motion_duration_listener(&self, listener: Rc<dyn Fn(f64)>) {
        self.motion_controls.duration.on_change(listener);
    }

    pub(super) fn bind_motion(&self, timeline: &Rc<super::timeline::Timeline>) {
        self.motion_controls.bind(timeline);
        self.text_controls.bind(timeline);
        self.gallery.bind(timeline);
        self.watermark.bind(timeline);
        self.motion_controls.sync(&timeline.motion_state());
        self.text_controls.sync(&timeline.motion_state());
        self.gallery.sync(&timeline.motion_state());
        self.watermark.sync(&timeline.motion_state());
    }

    pub(super) fn sync_motion(&self, state: &crate::recording::editor::model::MotionState) {
        self.motion_controls.sync(state);
        self.text_controls.sync(state);
        self.gallery.sync(state);
        self.watermark.sync(state);
    }

    pub(super) fn refresh_motion_thumbnail(&self) {
        self.motion_controls.refresh_thumbnail();
    }
}

#[derive(Clone, Copy)]
enum NavIcon {
    Motion,
    Text,
    Canvas,
}

pub(super) fn build(
    scale: f64,
    host: &Rc<super::annotate::EditorHost>,
    window: &gtk4::ApplicationWindow,
) -> Inspector {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.add_css_class("image-editor-inspector");
    root.add_css_class("image-editor-left-inspector");
    root.set_hexpand(false);
    root.set_size_request(px(INSPECTOR_WIDTH, scale), -1);

    // Share / Copy row pinned above the scrolling pages, mirroring the right
    // utility row.
    let copy_button = action_icon_button(
        scale,
        icon_names::custom::COPY_SYMBOLIC,
        &t("Copy to clipboard"),
    );
    copy_button.add_css_class("image-editor-transform-copy-icon");
    copy_button.set_sensitive(false);
    let upload_button = share_button(scale);
    upload_button.set_sensitive(false);
    let share_row = GtkBox::new(Orientation::Horizontal, 0);
    share_row.add_css_class("image-editor-transform-share-row");
    share_row.append(&upload_button);
    let share_spacer = GtkBox::new(Orientation::Horizontal, 0);
    share_spacer.set_hexpand(true);
    share_row.append(&share_spacer);
    share_row.append(&copy_button);
    root.append(&share_row);

    // Motion navigation row: Motion / Text / Canvas with line icons above
    // short captions. It hides in Static where Appearance owns the sidebar.
    let motion_tabs = GtkBox::new(Orientation::Horizontal, 2);
    motion_tabs.add_css_class("image-editor-motion-navigation");
    motion_tabs.set_hexpand(false);
    motion_tabs.set_halign(Align::Fill);
    motion_tabs.set_homogeneous(true);
    motion_tabs.set_visible(false);
    let mut nav_items = Vec::new();
    for (kind, caption, full_name, page) in [
        (NavIcon::Motion, "Motion", "Motion", "motion"),
        (NavIcon::Text, "Text", "Text", "motion-text"),
        (NavIcon::Canvas, "Canvas", "Appearance", "motion-appearance"),
    ] {
        let button = motion_nav_button(scale, kind, caption, full_name);
        motion_tabs.append(&button);
        nav_items.push((button, page));
    }
    root.append(&motion_tabs);

    let scroller = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .overlay_scrolling(true)
        .vexpand(true)
        .build();
    scroller.add_css_class("image-editor-inspector-scroll");
    scroller.set_propagate_natural_width(false);
    scroller.set_propagate_natural_height(false);
    scroller.set_hexpand(false);

    // Appearance is the left sidebar's page in Static and the Canvas page in
    // Motion; it shares one scrolling viewport.
    let (appearance_page, background_sync, set_appearance_motion) =
        sections::appearance_panel(scale, Some(host), &root, window);

    let motion_stack = Stack::new();
    motion_stack.set_hhomogeneous(true);
    motion_stack.set_vhomogeneous(false);
    motion_stack.add_named(&appearance_page, Some("motion-appearance"));

    let motion_controls = MotionControls::build(scale, host);
    motion_stack.add_named(&motion_controls.page, Some("motion"));

    let text_controls = TextControls::build(scale, &root);
    motion_stack.add_named(&text_controls.page, Some("motion-text"));

    let watermark = WatermarkControls::build(scale, window, host);
    appearance_page.append(&watermark.page);
    let gallery = MotionGallery::build(scale);

    motion_stack.set_visible_child_name("motion-appearance");
    scroller.set_child(Some(&motion_stack));
    root.append(&scroller);

    let export_button = action_export_button(scale);

    Inspector {
        root,
        scroller,
        motion_stack,
        motion_tabs,
        nav_items,
        motion_controls,
        text_controls,
        gallery,
        right_stack: RefCell::new(None),
        motion_mode: Cell::new(false),
        watermark,
        background_sync,
        set_appearance_motion,
        copy_button,
        upload_button,
        export_button,
    }
}

/// Wire the Motion navigation buttons once the Inspector is in an Rc.
pub(super) fn wire_navigation(inspector: &Rc<Inspector>) {
    for (button, page) in &inspector.nav_items {
        let inspector = Rc::downgrade(inspector);
        let page = *page;
        button.connect_clicked(move |_| {
            if let Some(inspector) = inspector.upgrade() {
                inspector.show_motion_page(page);
            }
        });
    }
}

/// A flat 18px icon button, the shape the Linux sidebar gives Copy.
fn action_icon_button(scale: f64, icon: &str, tooltip: &str) -> gtk4::Button {
    let image = gtk4::Image::from_icon_name(icon);
    image.set_pixel_size(px(18.0, scale));
    image.add_css_class("image-editor-action-icon-glyph");
    let button = gtk4::Button::builder()
        .has_frame(false)
        .focusable(false)
        .tooltip_text(tooltip)
        .child(&image)
        .sensitive(false)
        .build();
    button.add_css_class("image-editor-action-icon");
    button
}

/// The Share face in the left top row: cloud glyph plus caption, like the
/// Linux utility row's Share button.
fn share_button(scale: f64) -> gtk4::Button {
    let button = gtk4::Button::new();
    button.set_has_frame(false);
    button.set_focusable(false);
    button.set_tooltip_text(Some(&t("Upload to cloud")));
    button.add_css_class("image-editor-share-button");
    let image = gtk4::Image::from_icon_name(icon_names::custom::CLOUD_OUTLINE_THIN_SYMBOLIC);
    image.set_pixel_size(px(16.0, scale));
    image.set_valign(Align::Center);
    image.add_css_class("image-editor-action-icon-glyph");
    let label = Label::new(Some(&t("Share")));
    label.set_valign(Align::Center);
    let content = GtkBox::new(Orientation::Horizontal, px(6.0, scale));
    content.set_halign(Align::Center);
    content.append(&image);
    content.append(&label);
    button.set_child(Some(&content));
    button
}

/// Export is the right utility row's one accent pill, 28px high.
fn action_export_button(scale: f64) -> gtk4::Button {
    let export = gtk4::Button::with_label(&t("Export"));
    export.add_css_class("image-editor-export");
    export.add_css_class("image-editor-export-pill");
    export.set_has_frame(false);
    export.set_valign(Align::Center);
    export.set_size_request(-1, px(28.0, scale));
    export.set_sensitive(false);
    export.set_tooltip_text(Some(&t("Save the annotated image")));
    export
}

fn motion_nav_button(scale: f64, kind: NavIcon, caption: &str, full_name: &str) -> Button {
    let name = t(full_name);
    let button = Button::new();
    button.set_has_frame(false);
    button.set_can_target(true);
    button.add_css_class("image-editor-motion-nav-item");
    button.set_tooltip_text(Some(&name));
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    let content = GtkBox::new(Orientation::Vertical, 3);
    content.set_halign(Align::Center);
    content.set_valign(Align::Center);
    content.append(&panel_line_icon(scale, move |context, widget| {
        let color = widget.color();
        context.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        draw_motion_nav_icon(context, kind);
    }));
    let label = Label::new(Some(&t(caption)));
    label.add_css_class("image-editor-motion-nav-caption");
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_xalign(0.5);
    label.set_max_width_chars(9);
    content.append(&label);
    if matches!(kind, NavIcon::Motion | NavIcon::Text) {
        let badge = Label::new(Some(&t("Studio")));
        badge.add_css_class("image-editor-studio-badge");
        badge.set_halign(Align::Center);
        badge.set_visible(!crate::studio_entitlement::studio_unlocked());
        content.append(&badge);
    }
    button.set_child(Some(&content));
    button
}

fn panel_line_icon(
    scale: f64,
    draw: impl Fn(&gtk4::cairo::Context, &DrawingArea) + 'static,
) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(px(18.0, scale));
    area.set_content_height(px(18.0, scale));
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |widget, context, width, height| {
        let scale = (f64::from(width.min(height)) / 18.0).max(0.1);
        let _ = context.save();
        context.scale(scale, scale);
        context.set_line_width(1.5);
        context.set_line_cap(gtk4::cairo::LineCap::Round);
        context.set_line_join(gtk4::cairo::LineJoin::Round);
        draw(context, widget);
        let _ = context.stroke();
        let _ = context.restore();
    });
    area
}

fn draw_motion_nav_icon(context: &gtk4::cairo::Context, kind: NavIcon) {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    match kind {
        NavIcon::Motion => {
            context.new_sub_path();
            context.arc(4.0, 14.0, 2.0, 0.0, TAU);
            context.new_sub_path();
            context.arc(14.0, 4.0, 2.0, 0.0, TAU);
            context.move_to(5.4, 12.6);
            context.curve_to(11.0, 11.4, 7.0, 6.6, 12.6, 5.4);
        }
        NavIcon::Text => {
            context.move_to(3.0, 4.0);
            context.line_to(15.0, 4.0);
            context.move_to(3.0, 4.0);
            context.line_to(3.0, 6.4);
            context.move_to(15.0, 4.0);
            context.line_to(15.0, 6.4);
            context.move_to(9.0, 4.0);
            context.line_to(9.0, 14.0);
            context.move_to(6.2, 14.0);
            context.line_to(11.8, 14.0);
        }
        NavIcon::Canvas => {
            context.move_to(2.5, 10.5);
            context.line_to(2.5, 5.0);
            context.arc(5.0, 5.0, 2.5, PI, PI + FRAC_PI_2);
            context.line_to(11.5, 2.5);
            let (x, y, width, height, radius) = (5.5, 6.0, 10.0, 8.5, 2.0);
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
    }
}

// Keep the toggle button type referenced where tests inspect the navigation.
#[allow(dead_code)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::state::EditorState;
    use crate::capture::editor::types::FrameStyle;
    use image::RgbaImage;

    fn collect_class(widget: &gtk4::Widget, class: &str, found: &mut Vec<gtk4::Widget>) {
        if widget.has_css_class(class) {
            found.push(widget.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            collect_class(&current, class, found);
            child = current.next_sibling();
        }
    }

    #[test]
    fn the_background_tabs_never_widen_the_wallpaper_panel() {
        let Some(()) = crate::test_support::with_gtk(|| {
            super::super::ui_support::install_css();
            let window = gtk4::ApplicationWindow::new(&crate::test_support::test_app());
            let host = super::super::annotate::EditorHost::new(
                Rc::new(|| {}),
                Rc::new(|_| {}),
                Rc::new(|| (0.0, 0.0)),
            );
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(1903, 1006)));
            let scale = crate::platform::ui_scale();
            let inspector = build(scale, &host, &window);
            inspector.sync_background();
            let root: &gtk4::Widget = inspector.root.upcast_ref();
            let mut tabs = Vec::new();
            collect_class(root, "image-editor-bg-tabs", &mut tabs);
            let mut grids = Vec::new();
            collect_class(root, "image-editor-wallpaper-grid", &mut grids);
            let strip = tabs
                .iter()
                .find(|tab| !tab.has_css_class("image-editor-upscale-segmented"))
                .unwrap();
            let strip_width = strip.measure(Orientation::Horizontal, -1).0;
            let grid_width = grids[0].measure(Orientation::Horizontal, -1).0;
            assert!(
                strip_width <= grid_width,
                "tab strip {strip_width}px is wider than the wallpaper grid {grid_width}px"
            );
        }) else {
            return;
        };
    }

    #[test]
    fn static_appearance_shares_motion_tab_pages_and_keeps_one_width() {
        let Some(()) = crate::test_support::with_gtk(|| {
            super::super::ui_support::install_css();
            let app = gtk4::Application::new(None::<&str>, Default::default());
            app.register(None::<&gtk4::gio::Cancellable>).unwrap();
            let window = gtk4::ApplicationWindow::new(&app);
            let host = super::super::annotate::EditorHost::new(
                Rc::new(|| {}),
                Rc::new(|_| {}),
                Rc::new(|| (0.0, 0.0)),
            );
            *host.editor.borrow_mut() = Some(EditorState::new(RgbaImage::new(100, 80)));
            let inspector = Rc::new(build(1.0, &host, &window));
            wire_navigation(&inspector);
            inspector.sync_background();
            let page = inspector
                .motion_stack
                .child_by_name("motion-appearance")
                .unwrap();
            let mut styles = Vec::new();
            collect_class(&page, "image-editor-frame-tile", &mut styles);
            assert!(styles.len() > 1);
            let style = styles[1].clone().downcast::<gtk4::Button>().unwrap();
            style.emit_clicked();
            inspector.sync_background();
            assert_eq!(
                host.read(|state| state.background.frame_style),
                Some(FrameStyle::ALL[1])
            );
            assert!(style.has_css_class("selected-style"));
            assert!(!inspector.motion_tabs.is_visible());

            inspector.set_mode(true);
            inspector.show_motion_page("motion-appearance");
            assert_eq!(inspector.motion_stack.visible_child(), Some(page.clone()));
            assert!(inspector.motion_tabs.is_visible());
            styles[0]
                .clone()
                .downcast::<gtk4::Button>()
                .unwrap()
                .emit_clicked();
            inspector.sync_background();
            assert_eq!(
                host.read(|state| state.background.frame_style),
                Some(FrameStyle::ALL[0])
            );
            let width = inspector.root.measure(Orientation::Horizontal, -1);
            let appearance_width = page.measure(Orientation::Horizontal, -1).0;
            assert_eq!(width.0, appearance_width.max(px(INSPECTOR_WIDTH, 1.0)));
            for name in ["motion", "motion-text", "motion-appearance"] {
                inspector.show_motion_page(name);
                assert_eq!(inspector.root.measure(Orientation::Horizontal, -1), width);
            }
            let mut motion_state = crate::recording::editor::model::MotionState::default();
            motion_state.add_segment_at(0.0);
            inspector.sync_motion(&motion_state);
            for name in ["motion", "motion-text", "motion-appearance"] {
                inspector.show_motion_page(name);
                assert_eq!(inspector.root.measure(Orientation::Horizontal, -1), width);
            }
            assert!(inspector.scroller.is_visible());
            inspector.set_mode(false);
            assert!(inspector.scroller.is_visible());
            assert!(!inspector.motion_tabs.is_visible());
            assert!(styles[0].has_css_class("selected-style"));
        }) else {
            eprintln!("skipping: GTK unavailable");
            return;
        };
    }
}
