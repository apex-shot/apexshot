//! The History window shell: a sibling of Settings that shares its chrome,
//! sidebar, and stylesheet.
//!
//! The construction here mirrors `settings::build_settings_window` closely so
//! the two windows are visually indistinguishable: same undecorated glass
//! frame, same traffic-light controls, same drag/resize gestures, same toast.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Once;
use std::time::Duration;

use gtk4::{
    glib, prelude::*, Align, Application, ApplicationWindow, Box as GtkBox, Button, Entry, Label,
    Orientation, Overlay as GtkOverlay,
};
#[cfg(not(target_os = "windows"))]
use gtk4::{Image, ScrolledWindow};

use crate::i18n::t;
use crate::settings::ui_support::{
    install_settings_css, window_control_button, WindowControl, TITLE_BAR_HEIGHT,
};
use crate::settings::windowing::{
    install_edge_resize, install_window_drag, prefers_dark_glass_theme,
    prefers_reduced_transparency,
};

#[cfg(not(target_os = "windows"))]
use super::cloud_page::build_cloud_page;
#[cfg(not(target_os = "windows"))]
use super::edits::EditsKind;
#[cfg(not(target_os = "windows"))]
use super::edits_page::build_edits_page;
use super::local_page::build_local_page;
use super::scan::MediaKind;

/// Toast severity, matching the Settings toast palette.
#[derive(Clone, Copy)]
pub enum ToastKind {
    Neutral,
    Success,
    Error,
}

/// A cloneable handle to the window's shared toast label. Pages call
/// [`HistoryToast::show`] to report outcomes exactly as Settings does.
#[derive(Clone)]
pub struct HistoryToast {
    label: Label,
    generation: Rc<Cell<u32>>,
}

impl HistoryToast {
    /// Show `text` with a severity; `auto_hide` fades it out after the delay.
    ///
    /// Mirrors `settings::show_settings_toast`: the label stays mapped and is
    /// toggled via opacity so the first reveal always paints, and a fresh show
    /// cancels any in-flight hide from a previous message.
    pub fn show(&self, text: &str, kind: ToastKind, auto_hide: Option<Duration>) {
        self.label.remove_css_class("settings-toast-success");
        self.label.remove_css_class("settings-toast-error");
        match kind {
            ToastKind::Neutral => {}
            ToastKind::Success => self.label.add_css_class("settings-toast-success"),
            ToastKind::Error => self.label.add_css_class("settings-toast-error"),
        }
        self.label.set_text(text);
        self.label.set_opacity(1.0);
        self.label.queue_draw();

        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);

        if let Some(delay) = auto_hide {
            let label = self.label.clone();
            let gen_cell = Rc::clone(&self.generation);
            glib::timeout_add_local_once(delay, move || {
                if gen_cell.get() == generation {
                    label.set_opacity(0.0);
                    label.remove_css_class("settings-toast-success");
                    label.remove_css_class("settings-toast-error");
                }
            });
        }
    }

    /// Hide the toast immediately, cancelling any pending auto-hide.
    pub fn hide(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.label.set_opacity(0.0);
        self.label.remove_css_class("settings-toast-success");
        self.label.remove_css_class("settings-toast-error");
    }
}

/// Build the History `ApplicationWindow`, following the Settings shell exactly.
pub fn build_history_window(app: &Application, on_cloud: bool) {
    static INIT_ICONS: Once = Once::new();
    INIT_ICONS.call_once(|| {
        relm4_icons::initialize_icons(
            crate::capture::editor::window::icon_names::GRESOURCE_BYTES,
            crate::capture::editor::window::icon_names::RESOURCE_PREFIX,
        );
    });

    install_settings_css();
    super::install_platform_window_css();

    let prefers_dark = prefers_dark_glass_theme();
    let reduced_transparency = prefers_reduced_transparency();
    let ui_scale = super::window_scale();
    // Same convention as Settings: the shell draws type and spacing at
    // logical size, so a scaled display earns a roomier frame without
    // zooming the interface.
    #[cfg(target_os = "windows")]
    let text_scale = ui_scale.min(1.0);

    let window = ApplicationWindow::builder()
        .application(app)
        .title(t("ApexShot History"))
        .icon_name(crate::app_identity::icon_name())
        .default_width((940.0 * ui_scale).round() as i32)
        .default_height((680.0 * ui_scale).round() as i32)
        .build();

    #[cfg(target_os = "linux")]
    crate::recording::editor::window::release_grabs_for_capture(&window);
    window.set_decorated(false);
    window.add_css_class("editor-window");

    let root_box = GtkBox::new(Orientation::Vertical, 0);
    root_box.add_css_class("editor-root");
    // Shared borderless chrome (header, full-height sidebar) with Settings.
    root_box.add_css_class("settings-shell");
    root_box.add_css_class("history-root");
    if !prefers_dark {
        root_box.add_css_class("editor-theme-light");
        #[cfg(target_os = "windows")]
        window.add_css_class("editor-theme-light");
    }
    if reduced_transparency {
        root_box.add_css_class("editor-reduced-transparency");
    }

    // Clicking a new area first releases the previous widget's focus. The
    // clicked entry/button/nav row can then take focus during normal event
    // handling, so only one History control keeps its selected treatment.
    let focus_reset = gtk4::GestureClick::new();
    focus_reset.set_button(gtk4::gdk::BUTTON_PRIMARY);
    focus_reset.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let window = window.clone();
        focus_reset.connect_pressed(move |_, _, _, _| {
            gtk4::prelude::RootExt::set_focus(&window, None::<&gtk4::Widget>);
        });
    }
    root_box.add_controller(focus_reset);

    // --- TOOLBAR ---
    // GNOME-style borderless header bar: the shared search entry sits at the
    // far left and the refresh button immediately left of the window controls
    // (GNOME Settings / Files), with the drag handle filling the space between.
    let toolbar = GtkBox::new(Orientation::Horizontal, 0);
    toolbar.add_css_class("settings-window-controls");
    toolbar.set_size_request(-1, (TITLE_BAR_HEIGHT * ui_scale).round() as i32);

    // Expanding spacers on both sides center the search entry in the header
    // bar, Files-style.
    let left_spacer = GtkBox::new(Orientation::Horizontal, 0);
    left_spacer.set_hexpand(true);
    left_spacer.set_halign(Align::Fill);
    toolbar.append(&left_spacer);

    let search = Entry::new();
    search.add_css_class("history-header-search");
    search.set_primary_icon_name(Some("system-search-symbolic"));
    search.set_valign(Align::Center);
    toolbar.append(&search);

    let right_spacer = GtkBox::new(Orientation::Horizontal, 0);
    right_spacer.set_hexpand(true);
    right_spacer.set_halign(Align::Fill);
    toolbar.append(&right_spacer);

    let refresh_btn = Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.add_css_class("history-header-refresh");
    refresh_btn.set_tooltip_text(Some(&t("Refresh")));
    refresh_btn.set_valign(Align::Center);
    toolbar.append(&refresh_btn);

    let close_btn = window_control_button(WindowControl::Close, &t("Close"), ui_scale);
    let win_clone = window.clone();
    close_btn.connect_clicked(move |_| win_clone.close());

    let min_btn = window_control_button(WindowControl::Minimize, &t("Minimize"), ui_scale);
    let win_clone = window.clone();
    min_btn.connect_clicked(move |_| win_clone.minimize());

    let right_box = GtkBox::new(Orientation::Horizontal, 0);
    right_box.set_halign(Align::End);
    right_box.set_valign(Align::Fill);
    right_box.append(&min_btn);
    right_box.append(&close_btn);
    toolbar.append(&right_box);

    // Toast: kept mapped at opacity 0 so the first reveal allocates correctly.
    let toast_label = Label::new(Some(""));
    toast_label.add_css_class("settings-toast");
    toast_label.set_halign(Align::Center);
    toast_label.set_valign(Align::Start);
    // On Windows the toast clears the caption bar exactly like the Settings
    // toast does; the other platforms keep their tighter offset.
    toast_label.set_margin_top(if cfg!(target_os = "windows") {
        (52.0 * ui_scale).round() as i32
    } else {
        18
    });
    toast_label.set_opacity(0.0);
    toast_label.set_visible(true);
    toast_label.set_can_target(false);

    let toast = HistoryToast {
        label: toast_label.clone(),
        generation: Rc::new(Cell::new(0u32)),
    };

    let window_overlay = GtkOverlay::new();
    if !prefers_dark {
        window_overlay.add_css_class("editor-theme-light");
    }
    if reduced_transparency {
        window_overlay.add_css_class("editor-reduced-transparency");
    }
    window_overlay.set_child(Some(&root_box));
    window_overlay.add_overlay(&toast_label);

    // --- WINDOW GESTURES ---
    // The whole header bar drags the window, like the editors' top bars; the
    // search entry and the buttons keep their own presses.
    install_window_drag(&toolbar, &window);
    install_edge_resize(&root_box, &window);

    // --- LAYOUT SPLIT ---
    let content_split = GtkBox::new(Orientation::Horizontal, 0);
    content_split.set_vexpand(true);
    content_split.set_hexpand(true);

    use crate::capture::editor::window::icon_names::custom;
    // The nav uses the same icon set as the Settings sidebar: the regular
    // bundled glyphs with a light-theme variant, not the thin symbolics.
    let themed = |dark: &'static str, light: &'static str| {
        if prefers_dark {
            dark
        } else {
            light
        }
    };
    let labels = [
        (
            t("Screenshots"),
            themed(custom::CAMERA, custom::CAMERA_LIGHT),
        ),
        (t("Recordings"), themed(custom::VIDEO, custom::VIDEO_LIGHT)),
        (
            t("Motion Edits"),
            themed(custom::SPLINE, custom::SPLINE_LIGHT),
        ),
        (
            t("Video Edits"),
            themed(custom::CLAPPERBOARD, custom::CLAPPERBOARD_LIGHT),
        ),
        (t("Cloud"), themed(custom::CLOUD, custom::CLOUD_LIGHT)),
    ];

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    stack.set_vexpand(true);

    // --- SIDEBAR ---
    // The Windows sidebar is the Settings one verbatim: an empty drag strip
    // for a head, the same row metrics, and selection that follows the stack.
    // The other platforms keep their titled sidebar and paint the selection
    // themselves through `nav_items`.
    #[cfg(target_os = "windows")]
    let (sidebar_wrapper, sidebar_head, nav_items) = {
        let sidebar = crate::settings::shell::build_sidebar(
            text_scale,
            TITLE_BAR_HEIGHT * ui_scale,
            &labels,
            &stack,
        );
        // Selection painting is owned by the Settings sidebar, so the window
        // keeps an empty row list — the type stays for the shared notify hook.
        (
            sidebar.wrapper,
            sidebar.head,
            Vec::<(GtkBox, gtk4::Image, Label)>::new(),
        )
    };
    #[cfg(not(target_os = "windows"))]
    let (sidebar_wrapper, sidebar_head, nav_items) = build_native_sidebar(&labels, &stack);

    // The same toggle and Beta badge Settings puts in its sidebar head. The
    // toggle moves the row into the title bar while the column is hidden.
    #[cfg(target_os = "windows")]
    let (shell_controls, sidebar_drag) = {
        let controls = crate::settings::shell::build_shell_controls();
        sidebar_head.append(&controls.row);
        // The drag lives on the empty part of the head, not the head itself:
        // a drag gesture on the parent claims the press before the toggle can
        // see it, which is what made the first click do nothing.
        let strip = GtkBox::new(Orientation::Horizontal, 0);
        strip.set_hexpand(true);
        strip.set_halign(Align::Fill);
        sidebar_head.append(&strip);
        (controls, strip)
    };

    #[cfg(target_os = "windows")]
    install_window_drag(&sidebar_drag, &window);
    #[cfg(not(target_os = "windows"))]
    install_window_drag(&sidebar_head, &window);

    let sidebar_revealer = gtk4::Revealer::new();
    sidebar_revealer.set_transition_type(gtk4::RevealerTransitionType::SlideRight);
    sidebar_revealer.set_transition_duration(180);
    sidebar_revealer.set_vexpand(true);
    sidebar_revealer.set_hexpand(false);
    sidebar_revealer.set_child(Some(&sidebar_wrapper));
    sidebar_revealer.set_reveal_child(true);
    content_split.append(&sidebar_revealer);

    // --- BODY (STACK) ---
    // Windows draws the Settings content card *behind* the stack: the pages'
    // scrollers run to the window edge so their scrollbars land in the gutter
    // beside the card instead of inside it. The selected sidebar row already
    // names the page, so the card carries no heading. The other platforms
    // keep the stack directly under the header bar.
    #[cfg(target_os = "windows")]
    let (body_frame, content_card): (gtk4::Widget, GtkBox) = {
        let card = GtkBox::new(Orientation::Vertical, 0);
        card.add_css_class("settings-content-card");
        let inset = (crate::settings::shell::CARD_INSET * text_scale).round() as i32;
        card.set_margin_end(inset);
        card.set_margin_top(inset);
        card.set_margin_bottom(inset);

        let overlay = GtkOverlay::new();
        overlay.set_vexpand(true);
        overlay.set_hexpand(true);
        overlay.set_child(Some(&card));
        overlay.add_overlay(&stack);
        overlay.set_measure_overlay(&stack, false);
        (overlay.upcast(), card)
    };
    #[cfg(not(target_os = "windows"))]
    let body_frame: gtk4::Widget = {
        let frame = GtkBox::new(Orientation::Vertical, 0);
        frame.set_vexpand(true);
        frame.set_hexpand(true);
        frame.append(&stack);
        frame.upcast()
    };

    #[allow(unused_mut, clippy::useless_vec)]
    let mut pages = vec![
        build_local_page(MediaKind::Image, toast.clone(), &search),
        build_local_page(MediaKind::Video, toast.clone(), &search),
    ];
    #[cfg(target_os = "windows")]
    pages.extend(super::windows_history_pages(toast.clone(), &search));
    #[cfg(not(target_os = "windows"))]
    pages.extend([
        build_edits_page(EditsKind::Motion, toast.clone(), &search),
        build_edits_page(EditsKind::Video, toast.clone(), &search),
        build_cloud_page(toast.clone()),
    ]);

    // Hooks the header bar drives: refresh reloads the visible page, and the
    // shared search entry takes each page's placeholder and sensitivity.
    let refresh_hooks: Rc<Vec<Rc<dyn Fn()>>> =
        Rc::new(pages.iter().map(|page| Rc::clone(&page.refresh)).collect());
    let search_meta: Vec<(bool, String)> = pages
        .iter()
        .map(|page| (page.searchable, page.search_placeholder.clone()))
        .collect();

    // Attach only the first page before the window is presented; the rest are
    // attached after the first present so mapping styles and lays out one page.
    let mut deferred_pages: Vec<(gtk4::Widget, String, String)> = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        let name = index.to_string();
        if index == 0 {
            stack.add_titled(&page.widget, Some(&name), &labels[index].0);
        } else {
            deferred_pages.push((page.widget.clone(), name, labels[index].0.clone()));
        }
    }

    {
        let stack = stack.clone();
        let refresh_hooks = Rc::clone(&refresh_hooks);
        refresh_btn.connect_clicked(move |_| {
            if let Some(name) = stack.visible_child_name() {
                if let Ok(idx) = name.parse::<usize>() {
                    if let Some(reload) = refresh_hooks.get(idx) {
                        reload();
                    }
                }
            }
        });
    }

    // Keep the sidebar's page indicator and the header-bar search in sync
    // when the visible page changes.
    let nav_items_clone = nav_items.clone();
    let search_for_switch = search.clone();
    stack.connect_visible_child_name_notify(move |s| {
        if let Some(name) = s.visible_child_name() {
            if let Ok(idx) = name.parse::<usize>() {
                if let Some((searchable, placeholder)) = search_meta.get(idx) {
                    search_for_switch.set_sensitive(*searchable);
                    search_for_switch.set_placeholder_text(Some(placeholder));
                }
                for (i, (item, icon, label)) in nav_items_clone.iter().enumerate() {
                    if i == idx {
                        item.add_css_class("settings-nav-item-selected");
                        icon.add_css_class("settings-nav-icon-selected");
                        label.add_css_class("settings-nav-label-selected");
                    } else {
                        item.remove_css_class("settings-nav-item-selected");
                        icon.remove_css_class("settings-nav-icon-selected");
                        label.remove_css_class("settings-nav-label-selected");
                    }
                }
            }
        }
    });
    stack.set_visible_child_name("0");

    // Right column: the header bar sits above the page stack so the sidebar
    // beside it can run the full window height.
    let right_col = GtkBox::new(Orientation::Vertical, 0);
    right_col.set_vexpand(true);
    right_col.set_hexpand(true);
    right_col.append(&toolbar);
    right_col.append(&body_frame);
    #[cfg(target_os = "windows")]
    crate::settings::shell::wire_sidebar_toggle(
        &shell_controls,
        &sidebar_revealer,
        &sidebar_head,
        &toolbar,
        &content_card,
        text_scale,
    );
    content_split.append(&right_col);

    root_box.append(&content_split);
    window.set_child(Some(&window_overlay));

    #[cfg(target_os = "windows")]
    {
        // The updater closes this window through its own close handler and
        // reopens it after the install.
        crate::update::open_windows::register_history();
        window.connect_close_request(|_| {
            crate::update::open_windows::unregister();
            gtk4::glib::Propagation::Proceed
        });
    }

    #[cfg(target_os = "windows")]
    crate::platform::center_on_pointer_screen(&window);
    window.present();
    let first_page = on_cloud
        .then(|| labels.iter().position(|(name, _)| *name == t("Cloud")))
        .flatten();
    if !deferred_pages.is_empty() {
        let stack = stack.clone();
        gtk4::glib::idle_add_local_once(move || {
            for (widget, name, title) in deferred_pages {
                stack.add_titled(&widget, Some(&name), &title);
            }
            if let Some(index) = first_page {
                stack.set_visible_child_name(&index.to_string());
            }
        });
    }
    crate::update_ui::present_if_needed(&window_overlay);
}

/// The non-Windows sidebar: a titled head level with the taller native chrome
/// and the shared nav rows. The Windows build uses the Settings sidebar
/// itself instead; this returns the pieces the window needs to place (the
/// wrapper and its drag head) plus the rows it paints the selection on.
#[cfg(not(target_os = "windows"))]
fn build_native_sidebar(
    labels: &[(String, &'static str)],
    stack: &gtk4::Stack,
) -> (GtkBox, GtkBox, Vec<(GtkBox, Image, Label)>) {
    let sidebar_scroller = ScrolledWindow::new();
    sidebar_scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    // The sidebar's width comes from the wrapper's CSS `min-width`. A
    // ScrolledWindow whose horizontal policy is `Never` measures its child
    // directly and ignores min/max-content-width, so pinning those here does
    // nothing — that was why earlier width changes appeared to have no effect.

    let nav_strip = GtkBox::new(Orientation::Vertical, 4);
    nav_strip.add_css_class("settings-sidebar");
    nav_strip.set_halign(Align::Fill);
    nav_strip.set_valign(Align::Fill);
    nav_strip.set_hexpand(false);
    nav_strip.set_vexpand(true);

    sidebar_scroller.set_child(Some(&nav_strip));

    // The sidebar runs the full window height (GNOME Files-style): its own
    // header zone sits level with the content header bar and holds the title.
    let sidebar_wrapper = GtkBox::new(Orientation::Vertical, 0);
    sidebar_wrapper.add_css_class("settings-sidebar-wrapper");
    sidebar_wrapper.set_vexpand(true);
    sidebar_wrapper.set_hexpand(false);

    let sidebar_head = GtkBox::new(Orientation::Horizontal, 0);
    sidebar_head.set_size_request(
        -1,
        (TITLE_BAR_HEIGHT * super::window_scale()).round() as i32,
    );

    let sidebar_title = Label::new(Some(&t("History")));
    sidebar_title.add_css_class("settings-sidebar-title");
    sidebar_title.set_halign(Align::Start);
    sidebar_title.set_valign(Align::Center);
    sidebar_title.set_hexpand(true);
    sidebar_head.append(&sidebar_title);

    sidebar_wrapper.append(&sidebar_head);
    sidebar_wrapper.append(&sidebar_scroller);

    let mut nav_items = Vec::new();

    for (i, (label_text, icon_name)) in labels.iter().enumerate() {
        let item = GtkBox::new(Orientation::Horizontal, 8);
        item.add_css_class("settings-nav-item");
        item.set_halign(Align::Fill);
        item.set_valign(Align::Center);

        let icon = Image::from_icon_name(icon_name);
        icon.add_css_class("settings-nav-icon");
        icon.set_pixel_size(16);
        icon.set_halign(Align::Start);

        let label = Label::new(Some(label_text));
        label.add_css_class("settings-nav-label");
        label.set_halign(Align::Start);

        item.append(&icon);
        item.append(&label);

        // The selected row marks which page is visible — it stays painted no
        // matter where focus moves afterwards.
        if i == 0 {
            item.add_css_class("settings-nav-item-selected");
            icon.add_css_class("settings-nav-icon-selected");
            label.add_css_class("settings-nav-label-selected");
        }

        let motion = gtk4::EventControllerMotion::new();
        {
            let item = item.clone();
            let icon = icon.clone();
            let label = label.clone();
            motion.connect_enter(move |_, _, _| {
                item.add_css_class("settings-nav-item-hover");
                icon.add_css_class("settings-nav-icon-hover");
                label.add_css_class("settings-nav-label-hover");
            });
        }
        {
            let item = item.clone();
            let icon = icon.clone();
            let label = label.clone();
            motion.connect_leave(move |_| {
                item.remove_css_class("settings-nav-item-hover");
                icon.remove_css_class("settings-nav-icon-hover");
                label.remove_css_class("settings-nav-label-hover");
            });
        }
        item.add_controller(motion);

        let s_clone = stack.clone();
        let idx_str = i.to_string();
        let click = gtk4::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            s_clone.set_visible_child_name(&idx_str);
        });
        item.add_controller(click);

        nav_strip.append(&item);
        nav_items.push((item, icon, label));
    }

    (sidebar_wrapper, sidebar_head, nav_items)
}
