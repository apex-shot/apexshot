//! Empty-editor drop zone and same-window image load path (PR 10.14).
//!
//! Owns the empty-state overlay, open dialog, drop target, supported-file
//! checks, loading banner, and reload-into-same-window flow. Session reuse
//! controller cleanup stays in setup.

use crate::capture::editor::ui_support::ui_px;
use gtk4::gdk;
use gtk4::gio;
use gtk4::{
    glib, prelude::*, Align, Application, ApplicationWindow, Box as GtkBox, Button,
    FileChooserAction, FileChooserNative, FileFilter, Image, Label, Orientation, Overlay,
    ResponseType, Revealer, Root, Spinner,
};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use crate::i18n::t;

fn is_supported_image_path(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .as_deref(),
        Some("png") | Some("jpg") | Some("jpeg") | Some("webp")
    )
}

/// Validate + decode the image on a background thread (showing the loading
/// banner, like the video editor's async video load), then rebuild the
/// editor in the SAME window with the file loaded.
#[allow(clippy::too_many_arguments)]
fn load_image_into_editor(
    app: &Application,
    window: &ApplicationWindow,
    path: PathBuf,
    loading_revealer: &Revealer,
    loading_spinner: &Spinner,
    loading: Rc<Cell<bool>>,
    open_button: &Button,
) {
    if loading.get() {
        return;
    }
    loading.set(true);
    loading_revealer.set_reveal_child(true);
    loading_spinner.set_visible(true);
    loading_spinner.start();
    open_button.set_sensitive(false);

    let (sender, receiver) = mpsc::channel::<Result<image::RgbaImage, String>>();
    let path_thread = path.clone();
    std::thread::spawn(move || {
        let result = super::load_editor_image(&path_thread);
        let _ = sender.send(result);
    });

    let app = app.clone();
    let window = window.clone();
    let loading_revealer = loading_revealer.clone();
    let loading_spinner = loading_spinner.clone();
    let open_button = open_button.clone();
    // Keep the loading shell responsive and show a decoded image on the next
    // display frame instead of adding a fixed tenth-of-a-second delay.
    glib::timeout_add_local(Duration::from_millis(16), move || {
        let stop_loading = || {
            loading.set(false);
            loading_revealer.set_reveal_child(false);
            loading_spinner.stop();
            loading_spinner.set_visible(false);
            open_button.set_sensitive(true);
        };
        match receiver.try_recv() {
            Ok(Ok(image)) => {
                stop_loading();
                // Rebuild the editor UI with the image, reusing this window.
                super::setup_editor_window_full(
                    &app,
                    path.clone(),
                    false,
                    Some(window.clone()),
                    Some(image),
                );
                glib::ControlFlow::Break
            }
            Ok(Err(err)) => {
                stop_loading();
                eprintln!("[editor] Failed to load image: {err}");
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                stop_loading();
                glib::ControlFlow::Break
            }
        }
    });
}

/// The one open-image chooser the empty editor may have up at a time.
#[derive(Clone, Default)]
struct OpenImageChooser(Rc<RefCell<OpenImageChooserState>>);

#[derive(Default)]
struct OpenImageChooserState {
    active: bool,
    chooser: Option<FileChooserNative>,
}

impl OpenImageChooser {
    fn claim(&self) -> bool {
        let mut state = self.0.borrow_mut();
        if state.active {
            return false;
        }
        state.active = true;
        true
    }

    fn retain(&self, chooser: &FileChooserNative) {
        self.0.borrow_mut().chooser = Some(chooser.clone());
    }

    fn release(&self) {
        let mut state = self.0.borrow_mut();
        state.active = false;
        state.chooser.take();
    }
}

#[allow(clippy::too_many_arguments)]
fn show_open_image_dialog(
    app: &Application,
    parent: &ApplicationWindow,
    loading_revealer: &Revealer,
    loading_spinner: &Spinner,
    loading: Rc<Cell<bool>>,
    open_button: &Button,
    open_image_chooser: OpenImageChooser,
) {
    let chooser = FileChooserNative::new(
        Some("Open image"),
        Some(parent),
        FileChooserAction::Open,
        Some("Open"),
        Some("Cancel"),
    );

    let filter = FileFilter::new();
    filter.set_name(Some("Image files"));
    filter.add_mime_type("image/png");
    filter.add_mime_type("image/jpeg");
    filter.add_mime_type("image/webp");
    filter.add_pattern("*.png");
    filter.add_pattern("*.jpg");
    filter.add_pattern("*.jpeg");
    filter.add_pattern("*.webp");
    chooser.add_filter(&filter);

    let app_ref = app.downgrade();
    let parent_ref = parent.downgrade();
    let revealer_ref = loading_revealer.downgrade();
    let spinner_ref = loading_spinner.downgrade();
    let open_button_ref = open_button.downgrade();
    let chooser_slot = Rc::downgrade(&open_image_chooser.0);
    chooser.connect_response(move |dialog, response| {
        let selected_path = (response == ResponseType::Accept)
            .then(|| dialog.file())
            .flatten()
            .and_then(|file| file.path());
        dialog.hide();
        let Some(chooser_slot) = chooser_slot.upgrade() else {
            return;
        };
        OpenImageChooser(chooser_slot).release();
        let Some(path) = selected_path else {
            return;
        };
        if !is_supported_image_path(&path) {
            return;
        }
        let (Some(app), Some(parent), Some(revealer), Some(spinner), Some(open_button)) = (
            app_ref.upgrade(),
            parent_ref.upgrade(),
            revealer_ref.upgrade(),
            spinner_ref.upgrade(),
            open_button_ref.upgrade(),
        ) else {
            return;
        };
        if open_button.root().as_ref() != Some(parent.upcast_ref::<Root>()) {
            return;
        }
        load_image_into_editor(
            &app,
            &parent,
            path.to_path_buf(),
            &revealer,
            &spinner,
            loading.clone(),
            &open_button,
        );
    });
    open_image_chooser.retain(&chooser);
    chooser.show();
}

/// Install empty-editor drop overlay, open button, loading banner, and drop target.
pub(super) fn install_empty_drop_zone(
    app: &Application,
    window: &ApplicationWindow,
    canvas_with_toolbar: &Overlay,
    root_overlay: &Overlay,
    initial_image_path: Option<PathBuf>,
) {
    // Reuse the video editor's button / banner styles so the empty
    // states look identical.
    crate::recording::editor::ui_support::install_recording_editor_css();

    let drop_center = GtkBox::new(Orientation::Vertical, 14);
    drop_center.set_halign(Align::Center);
    drop_center.set_valign(Align::Center);
    drop_center.set_can_target(true);

    let drop_icon = Image::from_icon_name("image-x-generic-symbolic");
    drop_icon.add_css_class("recording-editor-empty-icon");
    drop_icon.set_pixel_size(ui_px(42.0));
    drop_icon.set_halign(Align::Center);

    let drop_title = Label::new(Some(&t("Drop an image here")));
    drop_title.add_css_class("recording-editor-empty-title");
    drop_title.set_halign(Align::Center);

    let drop_hint = Label::new(Some(&t("PNG, JPEG, or WebP")));
    drop_hint.add_css_class("recording-editor-empty-hint");
    drop_hint.set_halign(Align::Center);

    let open_btn = Button::with_label(&t("Open Folder"));
    open_btn.set_has_frame(false);
    open_btn.add_css_class("recording-editor-primary-button");
    open_btn.add_css_class("recording-editor-empty-open-button");
    open_btn.set_halign(Align::Center);

    drop_center.append(&drop_icon);
    drop_center.append(&drop_title);
    drop_center.append(&drop_hint);
    drop_center.append(&open_btn);

    // A direct launch already has a file on its way to the worker.  Avoid
    // flashing an empty-state prompt beneath the loading banner.
    if initial_image_path.is_some() {
        drop_center.set_visible(false);
    }

    // Keep the empty state centered in the canvas pane, excluding the inspector.
    canvas_with_toolbar.add_overlay(&drop_center);

    // Loading banner (same as the video editor's "Loading video…").
    let loading_box = GtkBox::new(Orientation::Horizontal, 8);
    loading_box.add_css_class("recording-editor-drop-banner");
    loading_box.set_can_target(false);
    loading_box.set_halign(Align::Center);
    let loading_spinner = Spinner::new();
    loading_spinner.set_size_request(ui_px(16.0), ui_px(16.0));
    loading_spinner.set_can_target(false);
    let loading_label = Label::new(Some(&t("Loading image…")));
    loading_label.add_css_class("recording-editor-drop-label");
    loading_label.set_can_target(false);
    loading_box.append(&loading_spinner);
    loading_box.append(&loading_label);
    let loading_revealer = Revealer::new();
    loading_revealer.set_can_target(false);
    loading_revealer.set_halign(Align::Center);
    loading_revealer.set_valign(Align::Start);
    loading_revealer.set_margin_top(ui_px(12.0));
    loading_revealer.set_child(Some(&loading_box));
    loading_revealer.set_transition_type(gtk4::RevealerTransitionType::SlideDown);
    loading_revealer.set_reveal_child(false);
    root_overlay.add_overlay(&loading_revealer);

    let loading = Rc::new(Cell::new(false));
    let open_image_chooser = OpenImageChooser::default();

    let app_open = app.downgrade();
    let window_open = window.downgrade();
    let revealer_open = loading_revealer.downgrade();
    let spinner_open = loading_spinner.downgrade();
    let loading_open = loading.clone();
    let chooser_open = open_image_chooser.clone();
    open_btn.connect_clicked(move |button| {
        let (Some(app), Some(window), Some(revealer), Some(spinner)) = (
            app_open.upgrade(),
            window_open.upgrade(),
            revealer_open.upgrade(),
            spinner_open.upgrade(),
        ) else {
            return;
        };
        if !chooser_open.claim() {
            return;
        }
        show_open_image_dialog(
            &app,
            &window,
            &revealer,
            &spinner,
            loading_open.clone(),
            button,
            chooser_open.clone(),
        );
    });

    let drop_target = gtk4::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    let app_drop = app.downgrade();
    let window_drop = window.downgrade();
    let revealer_drop = loading_revealer.downgrade();
    let spinner_drop = loading_spinner.downgrade();
    let loading_drop = loading.clone();
    let open_btn_drop = open_btn.downgrade();
    drop_target.connect_drop(move |_, value, _x, _y| {
        if loading_drop.get() {
            return false;
        }
        let (Some(app), Some(window), Some(revealer), Some(spinner), Some(open_button)) = (
            app_drop.upgrade(),
            window_drop.upgrade(),
            revealer_drop.upgrade(),
            spinner_drop.upgrade(),
            open_btn_drop.upgrade(),
        ) else {
            return false;
        };
        if open_button.root().as_ref() != Some(window.upcast_ref::<Root>()) {
            return false;
        }
        let Ok(file) = value.get::<gio::File>() else {
            return false;
        };
        let Some(path) = file.path() else {
            return false;
        };
        if !is_supported_image_path(&path) {
            return false;
        }
        // Load into the SAME window (no close/reopen), like the video
        // editor does.
        load_image_into_editor(
            &app,
            &window,
            path.to_path_buf(),
            &revealer,
            &spinner,
            loading_drop.clone(),
            &open_button,
        );
        true
    });
    root_overlay.add_controller(drop_target);

    // Direct editor launches share the same shell as the manual picker, but
    // start their decode immediately. The window can therefore appear before
    // a large PNG/JPEG/WebP has been read and converted on the worker thread.
    if let Some(path) = initial_image_path {
        load_image_into_editor(
            app,
            window,
            path,
            &loading_revealer,
            &loading_spinner,
            loading,
            &open_btn,
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn empty_drop_zone_checks_supported_files_and_reuses_window() {
        let source = include_str!("empty_state.rs");
        assert!(
            source.contains("fn is_supported_image_path")
                && source
                    .contains("Some(\"png\") | Some(\"jpg\") | Some(\"jpeg\") | Some(\"webp\")")
                && source.contains("Some(window.clone()),\n                    Some(image),")
                && source.contains("Drop an image here")
                && source.contains("Loading image…")
                && source.contains("loading_revealer.set_margin_top")
                && source.contains("initial_image_path: Option<PathBuf>")
                && source.contains("root_overlay.add_controller(drop_target)"),
            "empty state must validate image types and reload into the same window"
        );
    }

    #[test]
    fn the_empty_open_button_lets_only_one_chooser_through() {
        let chooser = super::OpenImageChooser::default();
        assert!(chooser.claim(), "the first click must raise a chooser");
        assert!(
            !chooser.claim(),
            "a click while one is up must not raise a second chooser"
        );
        chooser.release();
        assert!(
            chooser.claim(),
            "the slot must free once the chooser's response has landed"
        );
    }

    #[test]
    fn the_open_click_claims_the_slot_before_it_shows_a_chooser() {
        let source = include_str!("empty_state.rs");
        let production = &source[..source.find("\n#[cfg(test)]").expect("tests module")];
        let click_start = production
            .find("open_btn.connect_clicked")
            .expect("the empty state's open button");
        let click = &production[click_start..];
        let claim = click
            .find("if !chooser_open.claim()")
            .expect("the click must claim the chooser slot");
        let show = click
            .find("show_open_image_dialog(")
            .expect("the click must show a chooser");
        assert!(
            claim < show,
            "the slot must be claimed before the chooser is built"
        );
        assert!(
            click.find("app_open.upgrade()").expect("the weak app")
                < click.find("chooser_open.claim()").expect("the claim"),
            "the click must resolve its owner before it claims the chooser slot"
        );
        assert!(
            production.contains("open_btn.connect_clicked(move |button|")
                && production.contains("let app_open = app.downgrade();")
                && production.contains("let window_open = window.downgrade();")
                && production.contains("let window_drop = window.downgrade();")
                && production.contains("let open_btn_drop = open_btn.downgrade();"),
            "the empty state's handlers must not retain their own widgets or window"
        );
        assert!(
            !production.contains("let open_btn_ref = open_btn.clone();")
                && !production.contains("let window_open = window.clone();")
                && !production.contains("let open_btn_drop = open_btn.clone();"),
            "the click and drop handlers must borrow the clicked widget or a weak reference"
        );
        assert!(
            production.contains("OpenImageChooser(chooser_slot).release()")
                && production.contains("open_image_chooser.retain(&chooser)"),
            "the chooser's response must free the slot for the next click"
        );
        assert!(
            production.contains("Rc::downgrade(&open_image_chooser.0)"),
            "the chooser must be retained without a response-closure cycle"
        );
        let dialog_start = production
            .find("fn show_open_image_dialog(")
            .expect("the empty state's open dialog");
        let dialog_end = production[dialog_start..]
            .find("fn install_empty_drop_zone(")
            .expect("the drop zone follows the dialog");
        let dialog = &production[dialog_start..dialog_start + dialog_end];
        let slot_gate = dialog
            .find("let Some(chooser_slot) = chooser_slot.upgrade() else {")
            .expect("the response must require its empty UI");
        let release = dialog
            .find("OpenImageChooser(chooser_slot).release()")
            .expect("the response must release the slot");
        let root_gate = dialog
            .find("open_button.root().as_ref() != Some(parent.upcast_ref::<Root>())")
            .expect("the response must require the button to still belong to its window");
        let load = dialog
            .find("load_image_into_editor(")
            .expect("the response must load the chosen image");
        assert!(
            slot_gate < release && release < root_gate && root_gate < load,
            "a late response must free the slot and stop before loading into a replaced UI"
        );
    }
}
