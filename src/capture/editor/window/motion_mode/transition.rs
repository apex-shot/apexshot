use crate::capture::editor::ui_support::ui_px;
use gtk4::{
    prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, CheckButton, Image, Justification,
    Label, Orientation, Overlay, Stack,
};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::capture::editor::state::EditorState;
use crate::config::{load_config, save_config};
use crate::i18n::t;

use super::{MotionSession, APPEARANCE_PAGE, MOTION_PAGE, STATIC_PAGE, TEXT_PAGE};

pub(in crate::capture::editor::window) struct MotionModeChrome {
    pub mode_stack: Stack,
    pub canvas_stack: Stack,
    pub bottom_left_stack: Stack,
    pub motion_control: GtkBox,
    pub history_control: GtkBox,
    pub inspector_tabs: GtkBox,
    pub motion_tabs: GtkBox,
    pub inspector_stack: Stack,
    pub motion_tab_btn: Button,
    pub text_tab_btn: Button,
    pub appearance_tab_btn: Button,
}

pub(in crate::capture::editor::window) fn apply_editor_mode(
    chrome: &MotionModeChrome,
    motion: bool,
    last_inspector: &str,
) {
    let page = if motion { MOTION_PAGE } else { STATIC_PAGE };
    chrome.mode_stack.set_visible_child_name(page);
    chrome.canvas_stack.set_visible_child_name(page);
    chrome.bottom_left_stack.set_visible(!motion);
    chrome.motion_control.set_visible(!motion);
    chrome.history_control.set_visible(!motion);
    // Static docks Appearance directly; the old tab buttons are both hidden.
    chrome.inspector_tabs.set_visible(false);
    chrome.motion_tabs.set_visible(motion);
    if motion {
        chrome.inspector_stack.set_visible_child_name(MOTION_PAGE);
        chrome.motion_tab_btn.add_css_class("active-tool");
        chrome.text_tab_btn.remove_css_class("active-tool");
        chrome.appearance_tab_btn.remove_css_class("active-tool");
    } else {
        chrome
            .inspector_stack
            .set_visible_child_name(last_inspector);
    }
}

/// Show one Motion tool page and move the navigation highlight to its button.
///
/// Every path that reveals a page goes through here — the tab row and the
/// timeline selection that reveals Text — so the highlighted button and the
/// visible panel can never disagree.
pub(in crate::capture::editor::window) fn show_motion_tool_page(
    chrome: &MotionModeChrome,
    page: &str,
) {
    chrome.inspector_stack.set_visible_child_name(page);
    for (button, button_page) in [
        (&chrome.motion_tab_btn, MOTION_PAGE),
        (&chrome.text_tab_btn, TEXT_PAGE),
        (&chrome.appearance_tab_btn, APPEARANCE_PAGE),
    ] {
        if button_page == page {
            button.add_css_class("active-tool");
        } else {
            button.remove_css_class("active-tool");
        }
    }
}

pub(in crate::capture::editor::window) fn annotations_need_snapshot(state: &EditorState) -> bool {
    !state.actions.is_empty()
}

#[derive(Clone, Copy)]
enum ConfirmKind {
    ToMotion,
    ToStatic,
}

pub(in crate::capture::editor::window) fn request_enter_motion(
    window: &ApplicationWindow,
    confirm_overlay: &GtkBox,
    _session: &MotionSession,
    state: &Arc<Mutex<EditorState>>,
    empty_drop_zone: bool,
    enter: Rc<dyn Fn()>,
) {
    if empty_drop_zone {
        return;
    }
    let needs_confirm = {
        let guard = state.lock().unwrap();
        annotations_need_snapshot(&guard) && !load_config().skip_static_to_motion_confirm
    };
    if needs_confirm {
        show_confirm(window, confirm_overlay, ConfirmKind::ToMotion, enter);
        return;
    }
    enter();
}

pub(in crate::capture::editor::window) fn request_leave_motion(
    window: &ApplicationWindow,
    confirm_overlay: &GtkBox,
    session: &MotionSession,
    leave: Rc<dyn Fn()>,
) {
    if session.has_segments() && !load_config().skip_motion_to_static_confirm {
        show_confirm(window, confirm_overlay, ConfirmKind::ToStatic, leave);
        return;
    }
    leave();
}

fn show_confirm(
    _window: &ApplicationWindow,
    overlay: &GtkBox,
    kind: ConfirmKind,
    on_continue: Rc<dyn Fn()>,
) {
    while let Some(child) = overlay.first_child() {
        overlay.remove(&child);
    }

    let (title, body, skip_field) = match kind {
        ConfirmKind::ToMotion => (
            t("Switch to Motion?"),
            t("Motion uses a snapshot. Switch back to Static to edit annotations."),
            "static_to_motion",
        ),
        ConfirmKind::ToStatic => (
            t("Clear motion effects?"),
            t("Switching to Static removes all motion effects from this image."),
            "motion_to_static",
        ),
    };

    let card = GtkBox::new(Orientation::Vertical, 12);
    card.add_css_class("editor-motion-confirm-card");
    card.set_overflow(gtk4::Overflow::Hidden);
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    // Expand into the scrim so the Center alignment can place the card: a
    // child that does not expand is handed the wrapped labels' one-line width
    // and left at the top, which is what parked this dialog in the corner.
    card.set_hexpand(true);
    card.set_vexpand(true);

    let icon = match kind {
        ConfirmKind::ToStatic => {
            card.add_css_class("destructive");
            Image::from_icon_name("user-trash-symbolic")
        }
        ConfirmKind::ToMotion => Image::from_icon_name("dialog-warning-symbolic"),
    };
    icon.set_pixel_size(ui_px(32.0));
    icon.set_halign(Align::Center);
    icon.add_css_class("editor-motion-confirm-icon");

    let title_label = Label::new(Some(&title));
    title_label.add_css_class("editor-inspector-title");
    title_label.add_css_class("editor-motion-confirm-title");
    title_label.set_xalign(0.5);
    title_label.set_justify(Justification::Center);
    title_label.set_wrap(true);
    title_label.set_max_width_chars(28);

    let body_label = Label::new(Some(&body));
    body_label.add_css_class("editor-select-inspector-hint");
    body_label.add_css_class("editor-motion-confirm-body");
    body_label.set_xalign(0.5);
    body_label.set_justify(Justification::Center);
    body_label.set_wrap(true);
    body_label.set_max_width_chars(36);

    let skip = CheckButton::with_label(&t("Don't show this again"));
    skip.add_css_class("editor-motion-confirm-skip");
    skip.set_halign(Align::Center);

    let buttons = GtkBox::new(Orientation::Horizontal, 10);
    buttons.set_halign(Align::Fill);
    buttons.set_homogeneous(true);
    let cancel = Button::with_label(&t("Cancel"));
    cancel.set_has_frame(true);
    cancel.add_css_class("editor-sidebar-action-button");
    cancel.add_css_class("editor-motion-confirm-button");
    cancel.add_css_class("editor-motion-confirm-secondary");
    cancel.set_hexpand(true);
    let cont = Button::with_label(&t(match kind {
        ConfirmKind::ToMotion => "Continue",
        ConfirmKind::ToStatic => "Clear effects",
    }));
    cont.set_has_frame(true);
    cont.add_css_class("editor-done-button");
    cont.add_css_class("editor-motion-confirm-button");
    cont.add_css_class("editor-motion-confirm-primary");
    cont.set_hexpand(true);
    buttons.append(&cancel);
    buttons.append(&cont);

    card.append(&icon);
    card.append(&title_label);
    card.append(&body_label);
    card.append(&skip);
    card.append(&buttons);
    overlay.append(&crate::modal_clip::clip(&card, 12.0));
    overlay.set_visible(true);

    cancel.connect_clicked({
        let overlay = overlay.clone();
        move |_| overlay.set_visible(false)
    });
    cont.connect_clicked({
        let overlay = overlay.clone();
        let skip = skip.clone();
        let skip_field = skip_field.to_string();
        move |_| {
            if skip.is_active() && !skip_field.is_empty() {
                let mut config = load_config();
                match skip_field.as_str() {
                    "static_to_motion" => config.skip_static_to_motion_confirm = true,
                    _ => config.skip_motion_to_static_confirm = true,
                }
                let _ = save_config(&config);
            }
            overlay.set_visible(false);
            on_continue();
        }
    });
}

/// Ask before removing the motion clip whose settings page is open.
pub(in crate::capture::editor::window) fn confirm_delete_motion(
    overlay: &GtkBox,
    on_confirm: Rc<dyn Fn()>,
) {
    while let Some(child) = overlay.first_child() {
        overlay.remove(&child);
    }

    let card = GtkBox::new(Orientation::Vertical, 12);
    card.add_css_class("editor-motion-confirm-card");
    card.add_css_class("destructive");
    card.set_overflow(gtk4::Overflow::Hidden);
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    card.set_hexpand(true);
    card.set_vexpand(true);

    let icon = Image::from_icon_name("user-trash-symbolic");
    icon.set_pixel_size(ui_px(32.0));
    icon.set_halign(Align::Center);
    icon.add_css_class("editor-motion-confirm-icon");

    let title_label = Label::new(Some(&t("Delete motion clip?")));
    title_label.add_css_class("editor-inspector-title");
    title_label.add_css_class("editor-motion-confirm-title");
    title_label.set_xalign(0.5);
    title_label.set_justify(Justification::Center);
    title_label.set_wrap(true);
    title_label.set_max_width_chars(28);

    let body_label = Label::new(Some(&t(
        "This removes the selected motion clip from the timeline.",
    )));
    body_label.add_css_class("editor-select-inspector-hint");
    body_label.add_css_class("editor-motion-confirm-body");
    body_label.set_xalign(0.5);
    body_label.set_justify(Justification::Center);
    body_label.set_wrap(true);
    body_label.set_max_width_chars(36);

    let buttons = GtkBox::new(Orientation::Horizontal, 10);
    buttons.set_halign(Align::Fill);
    buttons.set_homogeneous(true);
    let cancel = Button::with_label(&t("Cancel"));
    cancel.set_has_frame(true);
    cancel.add_css_class("editor-sidebar-action-button");
    cancel.add_css_class("editor-motion-confirm-button");
    cancel.add_css_class("editor-motion-confirm-secondary");
    cancel.set_hexpand(true);
    let delete = Button::with_label(&t("Delete"));
    delete.set_has_frame(true);
    delete.add_css_class("editor-done-button");
    delete.add_css_class("editor-motion-confirm-button");
    delete.add_css_class("editor-motion-confirm-primary");
    delete.set_hexpand(true);
    buttons.append(&cancel);
    buttons.append(&delete);

    card.append(&icon);
    card.append(&title_label);
    card.append(&body_label);
    card.append(&buttons);
    overlay.append(&crate::modal_clip::clip(&card, 12.0));
    overlay.set_visible(true);

    cancel.connect_clicked({
        let overlay = overlay.clone();
        move |_| overlay.set_visible(false)
    });
    delete.connect_clicked({
        let overlay = overlay.clone();
        move |_| {
            overlay.set_visible(false);
            on_confirm();
        }
    });
}

/// Ask before removing the word-level style overrides from the selected words.
pub(in crate::capture::editor::window) fn confirm_clear_word_styles(
    overlay: &GtkBox,
    on_confirm: Rc<dyn Fn()>,
) {
    while let Some(child) = overlay.first_child() {
        overlay.remove(&child);
    }

    let card = GtkBox::new(Orientation::Vertical, 12);
    card.add_css_class("editor-motion-confirm-card");
    card.add_css_class("destructive");
    card.set_overflow(gtk4::Overflow::Hidden);
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    card.set_hexpand(true);
    card.set_vexpand(true);

    let icon = Image::from_icon_name("user-trash-symbolic");
    icon.set_pixel_size(ui_px(32.0));
    icon.set_halign(Align::Center);
    icon.add_css_class("editor-motion-confirm-icon");

    let title_label = Label::new(Some(&t("Clear word styling?")));
    title_label.add_css_class("editor-inspector-title");
    title_label.add_css_class("editor-motion-confirm-title");
    title_label.set_xalign(0.5);
    title_label.set_justify(Justification::Center);
    title_label.set_wrap(true);
    title_label.set_max_width_chars(28);

    let body_label = Label::new(Some(&t(
        "This removes the custom styling from the selected words.",
    )));
    body_label.add_css_class("editor-select-inspector-hint");
    body_label.add_css_class("editor-motion-confirm-body");
    body_label.set_xalign(0.5);
    body_label.set_justify(Justification::Center);
    body_label.set_wrap(true);
    body_label.set_max_width_chars(36);

    let buttons = GtkBox::new(Orientation::Horizontal, 10);
    buttons.set_halign(Align::Fill);
    buttons.set_homogeneous(true);
    let cancel = Button::with_label(&t("Cancel"));
    cancel.set_has_frame(true);
    cancel.add_css_class("editor-sidebar-action-button");
    cancel.add_css_class("editor-motion-confirm-button");
    cancel.add_css_class("editor-motion-confirm-secondary");
    cancel.set_hexpand(true);
    let clear = Button::with_label(&t("Clear"));
    clear.set_has_frame(true);
    clear.add_css_class("editor-done-button");
    clear.add_css_class("editor-motion-confirm-button");
    clear.add_css_class("editor-motion-confirm-primary");
    clear.set_hexpand(true);
    buttons.append(&cancel);
    buttons.append(&clear);

    card.append(&icon);
    card.append(&title_label);
    card.append(&body_label);
    card.append(&buttons);
    overlay.append(&crate::modal_clip::clip(&card, 12.0));
    overlay.set_visible(true);

    cancel.connect_clicked({
        let overlay = overlay.clone();
        move |_| overlay.set_visible(false)
    });
    clear.connect_clicked({
        let overlay = overlay.clone();
        move |_| {
            overlay.set_visible(false);
            on_confirm();
        }
    });
}

pub(in crate::capture::editor::window) fn install_confirm_overlay(
    root_overlay: &Overlay,
    confirm: &GtkBox,
) {
    root_overlay.add_overlay(confirm);
    root_overlay.set_clip_overlay(confirm, true);
}
