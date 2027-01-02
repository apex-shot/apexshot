use super::types::ArrowStyle;
use gtk4::gdk;
use gtk4::{
    prelude::*, Box as GtkBox, Button, CssProvider, DrawingArea, Image, Orientation, Widget,
};
use std::cell::RefCell;
use std::rc::Rc;

pub const EDITOR_MIN_WINDOW_WIDTH: i32 = 980;

/// Reserved strip above the canvas for the floating toolbar + window drag.
/// The image viewport starts below this so zoomed content cannot cover the tools.
pub const EDITOR_TOP_CHROME_HEIGHT: i32 = 56;

/// Top margin of the first-run look chip over the static canvas: the chrome
/// strip plus the same gap a docked tool bar keeps from it.
pub const EDITOR_LOOK_CHIP_TOP: i32 = EDITOR_TOP_CHROME_HEIGHT + 8;

/// The scale the editor UI is authored against. GDK already applies the
/// monitor scale on Linux, so only Windows needs the explicit conversion.
pub fn ui_scale() -> f64 {
    #[cfg(all(target_os = "windows", not(test)))]
    {
        crate::platform::ui_scale()
    }
    #[cfg(any(not(target_os = "windows"), test))]
    {
        1.0
    }
}

/// Call before laying out Pango text that may run off the main thread: Windows
/// adds the bundled faces one thread at a time.
pub fn use_bundled_fonts() {
    crate::typography::register_bundled_fonts();
    #[cfg(all(target_os = "windows", not(test)))]
    crate::platform::register_thread_fonts();
}

/// Scale a logical length by an explicit scale factor.
pub fn scaled_px(value: f64, scale: f64) -> i32 {
    (value * scale).round() as i32
}

/// Logical length to device pixels.
pub fn ui_px(value: f64) -> i32 {
    scaled_px(value, ui_scale())
}

/// Logical floating-point length to device pixels.
pub fn ui_px_f(value: f64) -> f64 {
    value * ui_scale()
}

/// Logical integer length to device pixels.
pub fn ui_px_i(value: i32) -> i32 {
    scaled_px(f64::from(value), ui_scale())
}

fn is_text_input_type(widget_type: gtk4::glib::Type) -> bool {
    widget_type.is_a(gtk4::Editable::static_type())
        || widget_type.is_a(gtk4::TextView::static_type())
}

pub(crate) fn text_input_has_focus(widget: &impl IsA<Widget>) -> bool {
    widget
        .root()
        .and_then(|root| root.downcast::<gtk4::Window>().ok())
        .and_then(|window| gtk4::prelude::GtkWindowExt::focus(&window))
        .is_some_and(|focused| is_text_input_type(focused.type_()))
}

/// Vertical space docked tool bars have claimed above the canvas, in view pixels.
///
/// Docked bars reflow the canvas instead of floating over it: the layout sizing and
/// the draw transform both read this, so the image slides down when a bar appears and
/// returns to its place when the bar goes away.
///
/// Every bar keeps its own claim rather than writing one shared number — the bars tick
/// independently, so a hidden bar resetting a single value would wipe out the claim of
/// the bar that is actually showing. The canvas reserves the tallest claim.
#[derive(Clone, Default)]
pub struct DockedBarInset {
    claims: Rc<RefCell<Vec<(&'static str, f64)>>>,
}

impl DockedBarInset {
    pub fn new() -> Self {
        Self::default()
    }

    /// Claim the band `bar` needs, or release it with `0.0`. Returns whether the
    /// effective reserve changed, so the caller can repaint the canvas.
    pub fn set(&self, bar: &'static str, px: f64) -> bool {
        let before = self.px();
        {
            let mut claims = self.claims.borrow_mut();
            match claims.iter_mut().find(|(name, _)| *name == bar) {
                Some(claim) => claim.1 = px,
                None => claims.push((bar, px)),
            }
        }
        (self.px() - before).abs() >= 1.0
    }

    /// Tallest claim; what the canvas gives up.
    pub fn px(&self) -> f64 {
        self.claims
            .borrow()
            .iter()
            .map(|(_, px)| *px)
            .fold(0.0, f64::max)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorToolIcon {
    Named(String),
    ArrowStyle(ArrowStyle),
}

pub fn arrow_style_toolbar_icon(style: ArrowStyle) -> EditorToolIcon {
    EditorToolIcon::ArrowStyle(style)
}

pub fn toolbar_icon_size(icon: &EditorToolIcon) -> i32 {
    match icon {
        EditorToolIcon::Named(_) => ui_px(14.0),
        _ => ui_px(14.0),
    }
}

fn custom_toolbar_icon_inset(icon: &EditorToolIcon) -> f64 {
    match icon {
        EditorToolIcon::ArrowStyle(_) => ui_px_f(2.1),
        EditorToolIcon::Named(_) => 0.0,
    }
}

pub fn parse_env_bool(name: &str) -> Option<bool> {
    let value = std::env::var(name).ok()?.trim().to_ascii_lowercase();
    match value.as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn read_gsettings(schema: &str, key: &str) -> Option<String> {
    let source = gtk4::gio::SettingsSchemaSource::default()?;
    let schema_obj = source.lookup(schema, true)?;
    if !schema_obj.has_key(key) {
        return None;
    }
    let settings =
        gtk4::gio::Settings::new_full(&schema_obj, None::<&gtk4::gio::SettingsBackend>, None);
    let value = settings.value(key);
    if let Some(text) = value.str() {
        return Some(
            text.trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase(),
        );
    }
    value.get::<bool>().map(|flag| {
        if flag {
            "true".to_string()
        } else {
            "false".to_string()
        }
    })
}

#[cfg(target_os = "windows")]
pub fn read_gsettings(_schema: &str, _key: &str) -> Option<String> {
    None
}

pub fn read_gsettings_bool(schema: &str, key: &str) -> Option<bool> {
    match read_gsettings(schema, key)?.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn portal_prefers_dark_theme() -> Option<bool> {
    crate::utils::run_off_tokio(|| {
        let connection = zbus::blocking::connection::Builder::session()
            .ok()?
            .method_timeout(std::time::Duration::from_millis(500))
            .build()
            .ok()?;
        let reply = connection
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                "ReadOne",
                &("org.freedesktop.appearance", "color-scheme"),
            )
            .ok()?;
        let value = reply
            .body()
            .deserialize::<zbus::zvariant::OwnedValue>()
            .ok()?;
        match u32::try_from(value).ok()? {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    })
}

#[cfg(target_os = "windows")]
#[allow(dead_code)]
fn portal_prefers_dark_theme() -> Option<bool> {
    None
}

/// Align the platform widget theme with the theme the app resolved.
///
/// The editors paint their own surfaces, but stock widgets — dropdowns,
/// entries, popovers, menus, tooltips, scrollbars — keep the desktop theme.
/// On a desktop that prefers dark, every one of them stayed dark inside a
/// light-themed editor. A named dark theme also ignores the prefer-dark flag,
/// so its light sibling is selected by name.
pub fn apply_theme_to_gtk() {
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    let dark = prefers_dark_glass_theme();
    settings.set_property("gtk-application-prefer-dark-theme", dark);
    if dark {
        return;
    }
    let name = settings
        .property::<Option<String>>("gtk-theme-name")
        .unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    if lower.ends_with("-dark") {
        let light_name = name[..name.len() - "-dark".len()].to_string();
        settings.set_property("gtk-theme-name", light_name);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn prefers_dark_glass_theme() -> bool {
    // Settings → General → Theme wins over the desktop preference. Only
    // `system` falls through to the GTK / gsettings probes below.
    if let Some(forced_dark) = crate::config::load_config().forced_dark_theme() {
        return forced_dark;
    }

    if crate::app_identity::portal_only() {
        if let Some(dark) = portal_prefers_dark_theme() {
            return dark;
        }
    }

    if let Some(settings) = gtk4::Settings::default() {
        if settings.property::<bool>("gtk-application-prefer-dark-theme") {
            return true;
        }

        let theme_name = settings
            .property::<Option<String>>("gtk-theme-name")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if theme_name.contains("dark") {
            return true;
        }
        if theme_name.contains("light") {
            return false;
        }
    }

    if let Some(color_scheme) = read_gsettings("org.gnome.desktop.interface", "color-scheme") {
        if color_scheme.contains("prefer-dark") {
            return true;
        }
        if color_scheme.contains("prefer-light") || color_scheme == "default" {
            return false;
        }
    }

    true
}

#[cfg(target_os = "windows")]
pub fn prefers_dark_glass_theme() -> bool {
    match crate::config::load_config().ui_theme.as_str() {
        "dark" => true,
        "light" => false,
        _ => windows_system_prefers_dark()
            .or_else(|| {
                gtk4::Settings::default()
                    .map(|settings| settings.is_gtk_application_prefer_dark_theme())
            })
            .unwrap_or(true),
    }
}

#[cfg(target_os = "windows")]
fn windows_system_prefers_dark() -> Option<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let key: Vec<u16> = std::ffi::OsStr::new(THEME_KEY)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let value: Vec<u16> = std::ffi::OsStr::new("AppsUseLightTheme")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut light = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut light as *mut u32 as *mut std::ffi::c_void,
            &mut size,
        )
    };
    (result == ERROR_SUCCESS).then_some(light == 0)
}

#[cfg(not(target_os = "windows"))]
pub fn prefers_reduced_transparency() -> bool {
    if let Some(value) = parse_env_bool("APEXSHOT_REDUCED_TRANSPARENCY") {
        return value;
    }

    if let Some(settings) = gtk4::Settings::default() {
        let theme_name = settings
            .property::<Option<String>>("gtk-theme-name")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if theme_name.contains("highcontrast") {
            return true;
        }

        if !settings.property::<bool>("gtk-enable-animations") {
            return true;
        }
    }

    if read_gsettings_bool("org.gnome.desktop.a11y.interface", "high-contrast").unwrap_or(false) {
        return true;
    }

    if let Some(animations_enabled) =
        read_gsettings_bool("org.gnome.desktop.interface", "enable-animations")
    {
        return !animations_enabled;
    }

    false
}

#[cfg(target_os = "windows")]
pub fn prefers_reduced_transparency() -> bool {
    if let Some(value) = parse_env_bool("APEXSHOT_REDUCED_TRANSPARENCY") {
        return value;
    }
    if let Some(settings) = gtk4::Settings::default() {
        let theme_name = settings
            .property::<Option<String>>("gtk-theme-name")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if theme_name.contains("highcontrast") {
            return true;
        }
    }
    false
}

const EDITOR_CSS: &str = concat!(
    "@define-color recording-editor-surface #0f0f0f;\n",
    include_str!("css/01-shell-toolbar.css"),
    include_str!("css/02-crop-controls.css"),
    include_str!("css/03-tools.css"),
    include_str!("css/04-color-palette.css"),
    include_str!("css/05-color-picker.css"),
    include_str!("css/06-text-actions.css"),
    include_str!("css/07-footer-floating.css"),
    include_str!("css/08-zoom-popup.css"),
    include_str!("css/09-theme-overrides.css"),
    include_str!("css/10-canvas-inspector.css"),
    include_str!("css/11-background-sidebar.css"),
    include_str!("css/12-background-choices.css"),
    include_str!("css/13-text-modal.css"),
    include_str!("css/14-upscale-preview.css"),
    include_str!("css/15-toolbar-controls.css"),
    include_str!("css/17-type-scale.css"),
    include_str!("css/18-bg-redesign.css"),
    include_str!("css/16-menus.css"),
);

const EDITOR_CSS_FILES: &[&str] = &[
    "capture/editor/css/01-shell-toolbar.css",
    "capture/editor/css/02-crop-controls.css",
    "capture/editor/css/03-tools.css",
    "capture/editor/css/04-color-palette.css",
    "capture/editor/css/05-color-picker.css",
    "capture/editor/css/06-text-actions.css",
    "capture/editor/css/07-footer-floating.css",
    "capture/editor/css/08-zoom-popup.css",
    "capture/editor/css/09-theme-overrides.css",
    "capture/editor/css/10-canvas-inspector.css",
    "capture/editor/css/11-background-sidebar.css",
    "capture/editor/css/12-background-choices.css",
    "capture/editor/css/13-text-modal.css",
    "capture/editor/css/14-upscale-preview.css",
    "capture/editor/css/15-toolbar-controls.css",
    "capture/editor/css/17-type-scale.css",
    "capture/editor/css/18-bg-redesign.css",
    "capture/editor/css/16-menus.css",
];

/// The editor stylesheet. A development build can point
/// `APEXSHOT_EDITOR_CSS_DIR` at the repository's `src` folder to read the
/// CSS files from disk, so style tweaks only need an editor restart.
fn editor_css() -> String {
    if let Ok(root) = std::env::var("APEXSHOT_EDITOR_CSS_DIR") {
        let root = std::path::PathBuf::from(root);
        let mut css = String::from("@define-color recording-editor-surface #0f0f0f;\n");
        let mut loaded = true;
        for file in EDITOR_CSS_FILES {
            match std::fs::read_to_string(root.join(file)) {
                Ok(text) => css.push_str(&text),
                Err(_) => {
                    loaded = false;
                    break;
                }
            }
        }
        if loaded {
            return css;
        }
    }
    EDITOR_CSS.to_string()
}

pub fn install_editor_css() {
    if let Some(display) = gdk::Display::default() {
        let provider = CssProvider::new();
        let css = editor_css();
        #[cfg(target_os = "windows")]
        let scaled = crate::css_scale::scale_px_lengths(&css, ui_scale());
        #[cfg(target_os = "windows")]
        let css = scaled.as_str();
        #[cfg(not(target_os = "windows"))]
        let css = css.as_str();
        provider.load_from_data(css);
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
    }
}

fn icon_stroke_color(widget: &DrawingArea) -> gdk::RGBA {
    widget
        .style_context()
        .lookup_color("theme_fg_color")
        .unwrap_or_else(|| gdk::RGBA::new(1.0, 1.0, 1.0, 1.0))
}

fn draw_arrow_icon(context: &cairo::Context, width: f64, height: f64, style: ArrowStyle) {
    let start_x = width * 0.22;
    let start_y = height * 0.78;
    let end_x = width * 0.78;
    let end_y = height * 0.26;

    match style {
        ArrowStyle::Curved => {
            context.move_to(start_x, start_y);
            context.curve_to(
                width * 0.28,
                height * 0.24,
                width * 0.62,
                height * 0.82,
                end_x,
                end_y,
            );
            let _ = context.stroke();
            context.move_to(end_x - width * 0.18, end_y + height * 0.03);
            context.line_to(end_x, end_y);
            context.line_to(end_x - width * 0.05, end_y + height * 0.18);
        }
        ArrowStyle::Double => {
            context.move_to(start_x, start_y);
            context.line_to(end_x, end_y);
            let _ = context.stroke();
            context.move_to(start_x + width * 0.15, start_y - height * 0.01);
            context.line_to(start_x, start_y);
            context.line_to(start_x + width * 0.05, start_y - height * 0.16);
            context.move_to(end_x - width * 0.18, end_y + height * 0.03);
            context.line_to(end_x, end_y);
            context.line_to(end_x - width * 0.05, end_y + height * 0.18);
        }
        ArrowStyle::Fancy => {
            context.set_line_width(2.4);
            context.move_to(start_x, start_y);
            context.line_to(end_x - width * 0.08, end_y + height * 0.08);
            let _ = context.stroke();
            context.move_to(end_x - width * 0.22, end_y + height * 0.06);
            context.line_to(end_x, end_y);
            context.line_to(end_x - width * 0.08, end_y + height * 0.24);
        }
        ArrowStyle::Standard => {
            context.move_to(start_x, start_y);
            context.line_to(end_x, end_y);
            let _ = context.stroke();
            context.move_to(end_x - width * 0.18, end_y + height * 0.03);
            context.line_to(end_x, end_y);
            context.line_to(end_x - width * 0.05, end_y + height * 0.18);
        }
    }
}

fn custom_tool_icon_widget(icon: EditorToolIcon, size: i32) -> Widget {
    let area = DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_draw_func(move |widget, context, width, height| {
        let inset = custom_toolbar_icon_inset(&icon);
        let color = icon_stroke_color(widget);
        context.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            color.alpha() as f64,
        );
        context.set_line_width(ui_px_f(1.55));
        context.set_line_cap(cairo::LineCap::Round);
        context.set_line_join(cairo::LineJoin::Round);

        let width = (width as f64 - (inset * 2.0)).max(1.0);
        let height = (height as f64 - (inset * 2.0)).max(1.0);
        let _ = context.save();
        context.translate(inset, inset);

        match icon {
            EditorToolIcon::ArrowStyle(style) => {
                draw_arrow_icon(context, width, height, style);
                let _ = context.stroke();
            }
            EditorToolIcon::Named(_) => {}
        }
        let _ = context.restore();
    });
    area.upcast::<Widget>()
}

pub fn tool_icon_widget(icon: EditorToolIcon, size: i32) -> Widget {
    match icon {
        EditorToolIcon::Named(icon_name) => {
            let image = Image::from_icon_name(&icon_name);
            image.set_pixel_size(size);
            image.upcast::<Widget>()
        }
        _ => custom_tool_icon_widget(icon, size),
    }
}

pub fn set_button_tool_icon(button: &Button, icon: EditorToolIcon, size: i32) {
    let child = tool_icon_widget(icon, size);
    button.set_child(Some(&child));
}

pub fn icon_tool_button(icon_name: &str, tooltip: &str) -> Button {
    let image = tool_icon_widget(
        EditorToolIcon::Named(icon_name.to_owned()),
        toolbar_icon_size(&EditorToolIcon::Named(icon_name.to_owned())),
    );

    let button = Button::new();
    button.set_child(Some(&image));
    button.set_has_frame(false);
    // Keep focus on the canvas so Space continues to pan after tool clicks.
    button.set_focusable(false);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("editor-tool-button");
    button
}

pub fn color_swatch_button(color_class: &str, tooltip: &str) -> Button {
    let dot = GtkBox::new(Orientation::Horizontal, 0);
    dot.set_size_request(18, 18);
    dot.set_halign(gtk4::Align::Center);
    dot.set_valign(gtk4::Align::Center);
    dot.add_css_class("editor-color-dot");
    dot.add_css_class(color_class);

    let button = Button::new();
    button.set_child(Some(&dot));
    button.set_has_frame(false);
    button.set_focusable(false);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("editor-color-button");
    button
}

pub fn footer_icon_button(icon_name: &str, tooltip: &str) -> (Button, Image) {
    let image = Image::from_icon_name(icon_name);
    image.set_pixel_size(18);

    let button = Button::new();
    button.set_child(Some(&image));
    button.set_has_frame(false);
    button.set_focusable(false);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("editor-footer-icon-button");

    (button, image)
}

pub fn traffic_light_button(color_class: &str, tooltip: &str) -> Button {
    let icon_name = match color_class {
        "traffic-light-red" => "window-close-symbolic",
        "traffic-light-yellow" => "window-minimize-symbolic",
        "traffic-light-green" => "window-maximize-symbolic",
        _ => "window-close-symbolic",
    };

    let button = Button::builder()
        .icon_name(icon_name)
        .has_frame(false)
        .focusable(false)
        .tooltip_text(tooltip)
        .build();

    button.add_css_class("recent-captures-wm-btn");
    if color_class == "traffic-light-red" {
        button.add_css_class("recent-captures-wm-close");
        button.add_css_class("recording-editor-traffic-close");
    }
    if let Some(image) = button.child().and_downcast::<Image>() {
        image.set_pixel_size(16);
    }
    button.set_size_request(28, 28);

    button
}

/// The primary monitor's logical geometry, or a generous fallback when there
/// is no display to ask.
fn primary_monitor_size() -> (i32, i32) {
    if let Some(display) = gdk::Display::default() {
        let monitors = display.monitors();
        if monitors.n_items() > 0 {
            if let Some(obj) = monitors.item(0) {
                if let Ok(monitor) = obj.downcast::<gdk::Monitor>() {
                    let geometry = monitor.geometry();
                    return (geometry.width(), geometry.height());
                }
            }
        }
    }
    (1920, 1080)
}

/// Clamp a preferred editor window size to the space the primary monitor
/// leaves — at most 90% of its logical width and 85% of its height — so a
/// small or scaled display never opens a window the compositor has to stretch
/// to the screen.
pub fn clamp_editor_window_size(preferred_width: i32, preferred_height: i32) -> (i32, i32) {
    let (screen_width, screen_height) = primary_monitor_size();
    let max_width = ((screen_width as f64) * 0.90).round() as i32;
    let max_height = ((screen_height as f64) * 0.85).round() as i32;
    (
        preferred_width.min(max_width.max(1)),
        preferred_height.min(max_height.max(1)),
    )
}

pub fn recommended_window_size_with_extra_width(
    _image_width: i32,
    _image_height: i32,
    extra_width: i32,
) -> (i32, i32) {
    // Keep the editor window size stable. Do not auto-resize the window based on
    // the opened screenshot dimensions; users can manually resize the editor if
    // they want a larger or smaller workspace.
    let scale = ui_scale();
    let default_width = ((1280.0 + extra_width.max(0) as f64) * scale).round() as i32;
    // Kept identical to the recording editor's default height so switching
    // between the image and video editors doesn't resize the window.
    let default_height = (900.0 * scale).round() as i32;

    clamp_editor_window_size(default_width, default_height)
}

pub fn set_active_tool_button(buttons: &[Button], active_index: usize) {
    for (index, button) in buttons.iter().enumerate() {
        if index == active_index {
            button.add_css_class("active-tool");
        } else {
            button.remove_css_class("active-tool");
        }
    }
}

pub fn set_active_color_button(buttons: &[Button], active_index: usize) {
    for (index, button) in buttons.iter().enumerate() {
        if index == active_index {
            button.add_css_class("active-color");
        } else {
            button.remove_css_class("active-color");
        }
    }
}

#[allow(dead_code)]
pub fn set_crop_apply_button_state(button: &Button, crop_mode: bool, has_selection: bool) {
    if let Some(slot) = button
        .parent()
        .and_then(|parent| parent.downcast::<GtkBox>().ok())
    {
        if slot.has_css_class("crop-apply-slot") {
            slot.set_visible(crop_mode);
        }
    }
    button.set_visible(crop_mode);
    button.set_sensitive(crop_mode && has_selection);
}

const EDITOR_EDGE_RESIZE_MARGIN: f64 = 8.0;

fn edge_cursor_name(x: f64, y: f64, width: f64, height: f64) -> Option<&'static str> {
    let left = x <= EDITOR_EDGE_RESIZE_MARGIN;
    let right = x >= width - EDITOR_EDGE_RESIZE_MARGIN;
    let top = y <= EDITOR_EDGE_RESIZE_MARGIN;
    let bottom = y >= height - EDITOR_EDGE_RESIZE_MARGIN;

    match (left, right, top, bottom) {
        (true, false, true, false) => Some("nw-resize"),
        (false, true, true, false) => Some("ne-resize"),
        (true, false, false, true) => Some("sw-resize"),
        (false, true, false, true) => Some("se-resize"),
        (false, false, true, false) => Some("n-resize"),
        (false, false, false, true) => Some("s-resize"),
        (true, false, false, false) => Some("w-resize"),
        (false, true, false, false) => Some("e-resize"),
        _ => None,
    }
}

fn edge_for_resize(x: f64, y: f64, width: f64, height: f64) -> Option<gdk::SurfaceEdge> {
    let left = x <= EDITOR_EDGE_RESIZE_MARGIN;
    let right = x >= width - EDITOR_EDGE_RESIZE_MARGIN;
    let top = y <= EDITOR_EDGE_RESIZE_MARGIN;
    let bottom = y >= height - EDITOR_EDGE_RESIZE_MARGIN;

    match (left, right, top, bottom) {
        (true, false, true, false) => Some(gdk::SurfaceEdge::NorthWest),
        (false, true, true, false) => Some(gdk::SurfaceEdge::NorthEast),
        (true, false, false, true) => Some(gdk::SurfaceEdge::SouthWest),
        (false, true, false, true) => Some(gdk::SurfaceEdge::SouthEast),
        (false, false, true, false) => Some(gdk::SurfaceEdge::North),
        (false, false, false, true) => Some(gdk::SurfaceEdge::South),
        (true, false, false, false) => Some(gdk::SurfaceEdge::West),
        (false, true, false, false) => Some(gdk::SurfaceEdge::East),
        _ => None,
    }
}

pub fn install_edge_resize(root: &impl IsA<gtk4::Widget>, window: &gtk4::ApplicationWindow) {
    use gtk4::{EventControllerMotion, GestureClick};

    let resize_motion = EventControllerMotion::new();
    let window_resize_motion = window.downgrade();
    resize_motion.connect_motion(move |controller, x, y| {
        let Some(widget) = controller.widget() else {
            return;
        };
        let width = widget.allocated_width() as f64;
        let height = widget.allocated_height() as f64;
        let cursor = edge_cursor_name(x, y, width, height)
            .and_then(|name| gdk::Cursor::from_name(name, None));
        widget.set_cursor(cursor.as_ref());
        if cursor.is_none() {
            if let Some(window) = window_resize_motion.upgrade() {
                window.set_cursor(None);
            }
        }
    });

    let resize_motion_leave = EventControllerMotion::new();
    resize_motion_leave.connect_leave(move |controller| {
        if let Some(widget) = controller.widget() {
            widget.set_cursor(None);
        }
    });

    let resize_click = GestureClick::new();
    resize_click.set_button(1);
    let window_resize = window.downgrade();
    let resize_root = root.clone().upcast::<gtk4::Widget>();
    resize_click.connect_pressed(move |gesture, _, x, y| {
        let Some(window) = window_resize.upgrade() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Some(event) = gesture.current_event() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Some(device) = event.device() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let width = window.allocated_width() as f64;
        let height = window.allocated_height() as f64;
        let Some(edge) = edge_for_resize(x, y, width, height) else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Some(surface) = window.surface() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Some(point) =
            resize_root.compute_point(&window, &gtk4::graphene::Point::new(x as f32, y as f32))
        else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        toplevel.begin_resize(
            edge,
            Some(&device),
            gesture.current_button() as i32,
            point.x() as f64,
            point.y() as f64,
            event.time(),
        );
    });

    root.add_controller(resize_motion);
    root.add_controller(resize_motion_leave);
    root.add_controller(resize_click);
}

fn is_interactive_widget(widget: &gtk4::Widget, canvas_is_interactive: bool) -> bool {
    let mut current = Some(widget.clone());
    while let Some(widget) = current {
        // Canvas lives under the floating top bar after the redesign. Treat the
        // whole canvas subtree as interactive so the top-64px window-drag
        // handler does not call begin_move() over DrawingArea hits.
        if canvas_is_interactive
            && (widget.has_css_class("editor-canvas")
                || widget.has_css_class("editor-canvas-frame")
                || widget.has_css_class("editor-canvas-workspace")
                || widget.has_css_class("editor-floating-zoom")
                || widget.has_css_class("editor-floating-history"))
        {
            return true;
        }

        // The toolbar color chip and its floating picker card are controls:
        // dragging from them would fight the popover/card click.
        if widget.has_css_class("editor-toolbar-color-status")
            || widget.has_css_class("editor-color-floating-card")
        {
            return true;
        }

        if matches!(
            widget.type_().name(),
            "GtkButton"
                | "GtkToggleButton"
                | "GtkMenuButton"
                | "GtkEntry"
                | "GtkScale"
                | "GtkDropDown"
                | "GtkCheckButton"
                | "GtkPopover"
                | "GtkDrawingArea"
                | "GtkScrolledWindow"
                | "GtkViewport"
                | "GtkText"
                | "GtkTextView"
        ) {
            return true;
        }
        current = widget.parent();
    }
    false
}

fn install_window_drag_in_region(
    widget: &impl IsA<gtk4::Widget>,
    window: &gtk4::ApplicationWindow,
    max_y: Option<f64>,
    canvas_is_interactive: bool,
) {
    use gtk4::GestureClick;

    let drag_window_gesture = GestureClick::new();
    drag_window_gesture.set_button(1);
    let window_drag = window.downgrade();
    drag_window_gesture.connect_pressed(move |gesture, _, x, y| {
        if max_y.is_some_and(|max_y| y > max_y) {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        }

        let Some(widget) = gesture.widget() else {
            return;
        };
        let picked = widget.pick(x, y, gtk4::PickFlags::DEFAULT);
        if picked
            .as_ref()
            .is_some_and(|picked| is_interactive_widget(picked, canvas_is_interactive))
        {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        }

        let Some(window) = window_drag.upgrade() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Some(event) = gesture.current_event() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Some(device) = event.device() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        // `begin_move` expects surface coordinates, while the gesture
        // reports the press point in the handle widget's coordinates. A
        // handle away from the window origin would otherwise grab the window
        // at the wrong offset and make it jump on the first motion.
        let Some(point) =
            widget.compute_point(&window, &gtk4::graphene::Point::new(x as f32, y as f32))
        else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Some(surface) = window.surface() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() else {
            gesture.set_state(gtk4::EventSequenceState::Denied);
            return;
        };
        gesture.set_state(gtk4::EventSequenceState::Claimed);
        toplevel.begin_move(
            &device,
            gesture.current_button() as i32,
            point.x() as f64,
            point.y() as f64,
            event.time(),
        );
    });
    widget.add_controller(drag_window_gesture);
}

pub fn install_window_drag(toolbar: &impl IsA<gtk4::Widget>, window: &gtk4::ApplicationWindow) {
    install_window_drag_in_region(toolbar, window, None, true);
}

pub fn install_top_bar_window_drag(
    root: &impl IsA<gtk4::Widget>,
    window: &gtk4::ApplicationWindow,
) {
    install_window_drag_in_region(
        root,
        window,
        Some(f64::from(ui_px_i(EDITOR_TOP_CHROME_HEIGHT))),
        true,
    );
}

/// Let the empty editor shell drag the window from its canvas backdrop too.
///
/// The loading shell has no interactive canvas or top chrome yet, only the
/// empty-state card and its buttons, so the whole backdrop can move the window
/// while controls still take their own clicks.
pub fn install_empty_state_window_drag(
    root: &impl IsA<gtk4::Widget>,
    window: &gtk4::ApplicationWindow,
) {
    install_window_drag_in_region(root, window, None, false);
}

#[cfg(test)]
mod tests {
    #[test]
    fn sandbox_system_theme_reads_the_portal_before_local_preferences() {
        let source = include_str!("ui_support.rs");
        let resolution = source
            .split("pub fn prefers_dark_glass_theme() -> bool {")
            .nth(1)
            .unwrap()
            .split("pub fn prefers_reduced_transparency()")
            .next()
            .unwrap();
        let forced = resolution.find("forced_dark_theme()").unwrap();
        let portal = resolution.find("portal_prefers_dark_theme()").unwrap();
        let gtk = resolution.find("gtk4::Settings::default()").unwrap();
        assert!(forced < portal && portal < gtk);
        assert!(resolution.contains("crate::app_identity::portal_only()"));
        assert!(source.contains(".method_timeout(std::time::Duration::from_millis(500))"));
    }

    use super::{
        arrow_style_toolbar_icon, custom_toolbar_icon_inset, toolbar_icon_size, EditorToolIcon,
        EDITOR_CSS,
    };
    use crate::capture::editor::types::ArrowStyle;
    use gtk4::prelude::StaticType;

    #[test]
    fn windows_editor_root_gets_the_hairline_border() {
        let css = include_str!("css/01-shell-toolbar.css");
        assert!(
            css.contains(
                ".editor-root.editor-window-border,
            .editor-root.editor-window-border.editor-theme-dark {"
            ) && css.contains("border: 1px solid rgba(255, 255, 255, 0.12);")
                && css.contains(".editor-root.editor-window-border.editor-theme-light {")
                && css.contains("border: 1px solid rgba(17, 24, 39, 0.12);")
                && css.contains(
                    "window.fullscreen .editor-root.editor-window-border.editor-theme-dark,"
                )
                && css.contains(
                    "window.fullscreen .editor-root.editor-window-border.editor-theme-light {"
                ),
            "Windows editors need a visible hairline in both themes, including dark-theme specificity over 09-theme-overrides, with fullscreen clears"
        );
        let image = include_str!("window/mod.rs");
        assert_eq!(
            image.matches(
                "#[cfg(target_os = \"windows\")]\n    root_overlay.add_css_class(\"editor-window-border\");"
            )
            .count(),
            2,
            "both image editor roots must carry the Windows border class"
        );
        let video = include_str!("../../recording/editor/window/mod.rs");
        assert!(
            video.contains(
                "#[cfg(target_os = \"windows\")]\n    root.add_css_class(\"editor-window-border\");"
            ),
            "the video editor root must carry the Windows border class"
        );
    }

    #[test]
    fn editor_css_uses_the_bundled_inter_family() {
        assert!(EDITOR_CSS.contains("font-family: 'Inter'"));
        assert_eq!(crate::typography::UI_FONT_FAMILY, "Inter");
    }

    #[test]
    fn editor_window_transparency_does_not_leak_into_native_dialogs() {
        let window_style = EDITOR_CSS.split(".editor-root").next().unwrap();
        assert!(window_style.contains("window.editor-window"));
        assert!(!window_style.trim_start().starts_with("window,"));
    }

    #[test]
    fn editor_toolbar_inherits_the_root_surface_in_both_themes() {
        assert!(EDITOR_CSS.contains(
            ".editor-root.editor-theme-dark .editor-toolbar {\n                background-color: #0f0f0f;"
        ));
        assert!(EDITOR_CSS.contains(
            ".editor-root.editor-theme-light .editor-toolbar {\n                background-color: #eef0f5;"
        ));
    }

    #[test]
    fn window_drag_hands_begin_move_surface_coordinates() {
        let source = include_str!("ui_support.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        let start = production
            .find("fn install_window_drag_in_region(")
            .expect("the shared drag helper");
        let end = production[start..]
            .find("\npub fn install_window_drag(")
            .map(|at| start + at)
            .unwrap_or(production.len());
        let drag = &production[start..end];
        assert!(
            drag.contains("widget.compute_point(")
                && drag.contains("&gtk4::graphene::Point::new(x as f32, y as f32)")
                && !drag.contains("begin_move(&device, gesture.current_button() as i32, x, y"),
            "begin_move takes surface coordinates; the handle-local press point would make the window jump"
        );
        let resize_start = production
            .find("pub fn install_edge_resize(")
            .expect("the shared edge resize helper");
        let resize_end = production[resize_start..]
            .find("\nfn is_interactive_widget(")
            .map(|at| resize_start + at)
            .unwrap_or(production.len());
        let resize = &production[resize_start..resize_end];
        assert!(
            resize.contains("resize_root.compute_point("),
            "begin_resize takes surface coordinates too"
        );
    }

    #[test]
    fn window_drag_treats_color_chip_as_interactive() {
        let source = include_str!("ui_support.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("if widget.has_css_class(\"editor-toolbar-color-status\")")
                && production_source
                    .contains("|| widget.has_css_class(\"editor-color-floating-card\")"),
            "the color chip and its floating picker card must not begin_move() the window"
        );
    }

    #[test]
    fn window_drag_hit_test_treats_canvas_as_interactive() {
        let source = include_str!("ui_support.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("\"GtkDrawingArea\"")
                && production_source.contains("\"GtkScrolledWindow\"")
                && production_source.contains("editor-canvas-frame")
                && production_source.contains("editor-canvas-workspace")
                && production_source.contains("EDITOR_TOP_CHROME_HEIGHT")
                && super::EDITOR_CSS.contains(".editor-top-chrome"),
            "top-bar window drag must not begin_move over the canvas subtree"
        );
    }

    #[test]
    fn empty_state_window_drag_allows_the_canvas_backdrop() {
        let source = include_str!("ui_support.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("pub fn install_empty_state_window_drag(")
                && production_source
                    .contains("install_window_drag_in_region(root, window, None, false);"),
            "the empty loading shell must let its canvas backdrop move the window"
        );
    }

    #[test]
    fn arrow_style_toolbar_icon_maps_each_style_to_a_custom_preview() {
        for style in ArrowStyle::ALL {
            assert_eq!(
                arrow_style_toolbar_icon(style),
                EditorToolIcon::ArrowStyle(style)
            );
        }
    }

    #[test]
    fn windows_scale_multiplies_layout_metrics() {
        assert_eq!(super::scaled_px(242.0, 1.146), 277);
        assert_eq!(super::scaled_px(1400.0, 1.146), 1604);
        assert_eq!(super::scaled_px(900.0, 1.146), 1031);
        assert_eq!(super::scaled_px(980.0, 1.146), 1123);
    }

    #[test]
    fn toolbar_icon_size_uses_the_same_box_for_named_and_custom_icons() {
        assert_eq!(
            toolbar_icon_size(&EditorToolIcon::ArrowStyle(ArrowStyle::Curved)),
            14
        );
        assert_eq!(
            toolbar_icon_size(&EditorToolIcon::Named("fallback".to_owned())),
            14
        );
    }

    #[test]
    fn custom_toolbar_icons_use_internal_padding_to_match_stock_icon_optics() {
        assert!(custom_toolbar_icon_inset(&EditorToolIcon::ArrowStyle(ArrowStyle::Curved)) > 0.0);
        assert_eq!(
            custom_toolbar_icon_inset(&EditorToolIcon::Named("fallback".to_owned())),
            0.0
        );
    }

    #[test]
    fn text_input_types_keep_their_native_keyboard_handling() {
        for widget_type in [
            gtk4::Entry::static_type(),
            gtk4::Text::static_type(),
            gtk4::TextView::static_type(),
            gtk4::SpinButton::static_type(),
        ] {
            assert!(super::is_text_input_type(widget_type), "{widget_type}");
        }
        for widget_type in [
            gtk4::Button::static_type(),
            gtk4::DrawingArea::static_type(),
            gtk4::Box::static_type(),
        ] {
            assert!(!super::is_text_input_type(widget_type), "{widget_type}");
        }
    }

    #[test]
    fn motion_content_field_has_scoped_dark_and_light_styles() {
        let css = super::EDITOR_CSS;
        assert!(css.contains(".editor-motion-content-field {"));
        assert!(css.contains(".editor-motion-content-field:focus-within {"));
        assert!(css.contains("textview.editor-motion-content-text text {"));
        assert!(css.contains(".editor-theme-light .editor-motion-content-field"));
        assert!(css.contains(".editor-theme-light textview.editor-motion-content-text"));
    }

    #[test]
    fn secondary_toolbars_share_the_light_theme_surface() {
        let css = super::EDITOR_CSS;
        let light_surface = css
            .split(".editor-root.editor-theme-light .editor-text-floating-bar {")
            .nth(1)
            .expect("secondary toolbars need a light theme surface")
            .split('}')
            .next()
            .unwrap();
        assert!(light_surface.contains("background-color: #eef0f5;"));
        assert!(light_surface.contains("color: #1d2129;"));
        assert!(light_surface.contains("border-color: alpha(#111827, 0.10);"));

        assert!(include_str!("window/toolbar_controls.rs")
            .contains("add_css_class(\"editor-text-floating-bar\")"));
        for source in [
            include_str!("window/arrow_bar.rs"),
            include_str!("window/highlighter_bar.rs"),
            include_str!("window/number_bar.rs"),
            include_str!("window/text_bar.rs"),
            include_str!("window/stroke_bar.rs"),
            include_str!("window/obfuscate_bar.rs"),
            include_str!("window/focus_bar.rs"),
        ] {
            assert!(
                source.contains("add_css_class(\"editor-text-floating-bar\")")
                    || source.contains("sub_bar(")
            );
        }
    }

    #[test]
    fn secondary_toolbar_controls_and_popovers_have_light_theme_overrides() {
        let css = super::EDITOR_CSS;
        for selector in [
            ".editor-number-floating-bar .editor-number-bar-stepper",
            ".editor-obfuscate-intensity-slider trough",
            ".editor-obfuscate-intensity-slider highlight",
            "popover.editor-popover > contents",
            "button.editor-popover-list-item",
            "button.editor-popover-list-item:hover",
            "button.editor-popover-list-item:active",
        ] {
            assert!(
                css.contains(&format!(".editor-root.editor-theme-light {selector}")),
                "secondary toolbar control lacks a light theme override: {selector}"
            );
        }
    }

    #[test]
    fn editor_css_avoids_unsupported_gtk_properties() {
        let production_source = super::EDITOR_CSS;
        for property in [
            "align-items:",
            "text-align:",
            "\n                height:",
            "\n                width:",
            "max-width:",
            "overflow:",
            "\n                spacing:",
        ] {
            assert!(
                !production_source.contains(property),
                "editor CSS still contains unsupported GTK property {property}"
            );
        }
    }

    #[test]
    fn editor_toolbar_active_tool_uses_flat_white_alpha_matching_settings_nav() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("button.editor-tool-button.active-tool {")
                && production_source.contains("background-color: alpha(white, 0.14);")
                && production_source.contains("border: none;"),
            "selected annotate toolbar tools should use a flat alpha(white, 0.14) background matching settings-nav-item-selected pattern",
        );
    }

    #[test]
    fn inspector_scroller_matches_video_editor_scrollbar_chrome() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains(".editor-inspector-scroll,")
                && production_source.contains(".editor-inspector-scroll scrollbar.vertical {\n                min-width: 6px;")
                && production_source.contains(".editor-inspector-scroll scrollbar slider {\n                background-color: alpha(white, 0.18);\n                border-radius: 999px;"),
            "image-editor inspector scroll should use the same thin overlay scrollbar as the video editor",
        );
    }

    #[test]
    fn inspector_tabs_use_text_only_active_state_and_colors_panel_matches_background_width() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("button.editor-inspector-tab-button {\n                min-height: 20px;\n                padding: 0;\n                border-radius: 0;\n                border: none;\n                background: transparent;")
                && production_source.contains("button.editor-inspector-tab-button.active-inspector-tab {\n                background: transparent;\n                border: none;\n                color: #ff670d;")
                && production_source.contains(".editor-inspector-tabs {\n                margin-top: 16px;\n                margin-bottom: 12px;")
                && production_source.contains(".editor-right-inspector {\n                min-width: 210px;")
                && production_source.contains(".editor-inspector-placeholder-shell {\n                min-width: 210px;")
                && production_source.contains(".editor-colors-panel {\n                min-width: 210px;")
                && !production_source.contains(".editor-colors-panel {\n                min-width: 210px;\n                width: 210px;"),
            "inspector tabs should be text-only, with a fixed shell width but flexible inner panel surfaces",
        );
    }

    #[test]
    fn arrow_inspector_active_option_uses_subtle_surface_and_orange_tick() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("editor-arrow-inspector-option-active")
                && production_source.contains(".editor-arrow-inspector-check,\n            .editor-text-inspector-check,\n            .editor-obfuscate-inspector-check,\n            .editor-number-style-check,\n            .editor-number-size-check {\n                color: #ff670d;"),
            "Arrow inspector selection should use a subtle row surface plus an orange tick indicator",
        );
    }

    #[test]
    fn text_inspector_option_rows_match_arrow_visual_language_without_changing_panel_width() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("editor-text-inspector-option-active")
                && production_source.contains(".editor-arrow-inspector-check,\n            .editor-text-inspector-check,\n            .editor-obfuscate-inspector-check,\n            .editor-number-style-check,\n            .editor-number-size-check {\n                color: #ff670d;")
                && production_source.contains(".editor-right-inspector {\n                min-width: 210px;")
                && !production_source.contains("TEXT_SIDEBAR_WIDTH"),
            "Text inspector rows should mirror Arrow selection styling without introducing a new sidepanel width path",
        );
    }

    #[test]
    fn obfuscate_inspector_option_rows_match_migrated_tool_panels_without_new_width_path() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("editor-obfuscate-inspector-option-active")
                && production_source.contains(".editor-arrow-inspector-check,\n            .editor-text-inspector-check,\n            .editor-obfuscate-inspector-check,\n            .editor-number-style-check,\n            .editor-number-size-check {\n                color: #ff670d;")
                && production_source.contains(".editor-right-inspector {\n                min-width: 210px;")
                && !production_source.contains("OBFUSCATE_SIDEBAR_WIDTH"),
            "Obfuscate inspector rows should use the shared sidepanel language without introducing a new width path",
        );
    }

    #[test]
    fn number_inspector_rows_match_migrated_sidepanel_surface_language_without_new_width_path() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("editor-number-style-option-active")
                && production_source.contains("editor-number-size-option-active")
                && production_source.contains(".editor-arrow-inspector-check,\n            .editor-text-inspector-check,\n            .editor-obfuscate-inspector-check,\n            .editor-number-style-check,\n            .editor-number-size-check {\n                color: #ff670d;")
                && production_source.contains(".editor-right-inspector {\n                min-width: 210px;")
                && !production_source.contains("NUMBER_SIDEBAR_WIDTH"),
            "Number inspector rows should match the migrated sidepanel surface language without introducing a new width path",
        );
    }

    #[test]
    fn number_inspector_start_controls_use_sidebar_field_styling() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains(".editor-number-start-label {")
                && production_source.contains(".editor-number-start-entry {")
                && production_source.contains("button.editor-number-start-stepper {")
                && production_source.contains("min-width: 32px;")
                && production_source.contains("font-size: 16px;")
                && production_source.contains("border: 1px solid alpha(white, 0.16);"),
            "Number inspector start controls should be visible inspector-native sidebar fields",
        );
    }

    #[test]
    fn crop_inspector_option_and_dimensions_styles_use_existing_inspector_surface_language() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("editor-crop-inspector-option-active")
                && production_source.contains(".editor-crop-inspector-check {\n                color: #ff670d;")
                && production_source.contains(".editor-crop-dimensions-row {\n                padding: 12px 0;"),
            "Crop inspector should use the same restrained inspector surface language as the other side-panel tools",
        );
    }

    #[test]
    fn footer_zoom_popover_reuses_inspector_surface_language_without_sidebar_dimensions() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains(".editor-footer-zoom-popup {")
                && production_source.contains("background: #1a1a1a;")
                && production_source.contains("border-radius: 10px;")
                && production_source.contains(".editor-root.editor-theme-light .editor-footer-zoom-popup {")
                && production_source.contains(".editor-footer-zoom-popup.editor-theme-light {")
                && production_source.contains("background: #ffffff;")
                && production_source.contains(".editor-footer-zoom-popup.editor-theme-light .editor-footer-zoom-row {")
                && !production_source.contains(".editor-footer-zoom-popup {\n                min-height: 100%;")
                && !production_source.contains(".editor-footer-zoom-popup {\n                width: 210px;"),
            "Footer zoom popover should use flat dark/light surfaces matching the settings UI language without becoming a full-height or fixed-width sidebar",
        );
    }

    #[test]
    fn footer_zoom_rows_distinguish_actions_from_instructional_rows() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("button.editor-footer-zoom-action-btn {")
                && production_source.contains("button.editor-footer-zoom-action-btn:hover {")
                && production_source.contains(".editor-footer-zoom-row {"),
            "Footer zoom styling should keep action rows interactive and hint rows clearly non-interactive",
        );
    }

    #[test]
    fn add_to_colors_button_uses_orange_editor_accent() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains("button.editor-add-to-colors-button {")
                && production_source.contains("background: #ff670d;")
                && production_source.contains("button.editor-add-to-colors-button:hover {\n                background: #C66B4A;")
                && production_source.contains("button.editor-add-to-colors-button:active {\n                background: #8A4A2D;"),
            "Add to colors button should use the #ff670d editor accent states",
        );
    }

    #[test]
    fn toolbar_color_status_chip_has_swatch_and_hex_styles() {
        let production_source = super::EDITOR_CSS;
        assert!(
            production_source.contains(".editor-toolbar-color-status {")
                && production_source.contains(".editor-toolbar-color-status-swatch {")
                && production_source.contains(".editor-toolbar-color-status-label {"),
            "Toolbar color status chip should have dedicated swatch and label styles",
        );
    }

    #[test]
    fn editor_toolbar_slider_css_does_not_style_internal_slider_nodes() {
        let production_source = super::EDITOR_CSS;
        assert!(
            !production_source.contains(".editor-toolbar-size-slider trough")
                && !production_source.contains(".editor-toolbar-size-slider highlight")
                && !production_source.contains(".editor-toolbar-size-slider slider"),
            "editor toolbar slider CSS still styles internal GTK slider nodes"
        );
    }

    #[test]
    fn editor_opacity_slider_css_does_not_style_internal_slider_nodes() {
        let production_source = super::EDITOR_CSS;
        assert!(
            !production_source.contains(".editor-opacity-slider trough")
                && !production_source.contains(".editor-opacity-slider highlight")
                && !production_source.contains(".editor-opacity-slider slider"),
            "editor opacity slider CSS still styles internal GTK slider nodes"
        );
    }

    #[test]
    fn editor_scale_css_does_not_style_internal_slider_nodes() {
        let production_source = super::EDITOR_CSS;
        assert!(
            !production_source.contains("scale slider"),
            "editor CSS should not style GTK scale slider nodes"
        );
    }

    #[test]
    fn menu_stylesheet_is_the_last_include_and_covers_every_menu_popover() {
        let source = include_str!("ui_support.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        let includes: Vec<&str> = production_source
            .split("const EDITOR_CSS")
            .nth(1)
            .unwrap()
            .split(");")
            .next()
            .unwrap()
            .split("include_str!")
            .skip(1)
            .collect();
        assert!(
            includes
                .last()
                .is_some_and(|tail| tail.starts_with("(\"css/16-menus.css\")")),
            "16-menus.css must be the last include so its additive overrides win"
        );
        for selector in [
            "popover.editor-popover > contents",
            "popover.editor-subbar-popover > contents",
            "popover.recording-editor-dropdown-popover > contents",
            "popover.recording-editor-stage-aspect > contents",
            "popover.recording-editor-clip-menu-popover > contents",
            "button.recording-editor-clip-menu-row-danger:hover",
            ".editor-root.editor-theme-light popover.recording-editor-clip-menu-popover > contents",
        ] {
            assert!(
                super::EDITOR_CSS.contains(selector),
                "the shared menu stylesheet must cover {selector}"
            );
        }
    }

    #[test]
    fn menu_stylesheet_parses_without_errors() {
        let Some(errors) = crate::test_support::with_gtk(|| {
            let provider = gtk4::CssProvider::new();
            let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            {
                let errors = std::rc::Rc::clone(&errors);
                provider.connect_parsing_error(move |_, section, error| {
                    errors
                        .borrow_mut()
                        .push(format!("{}: {}", section.to_str(), error.message()));
                });
            }
            provider.load_from_data(include_str!("css/16-menus.css"));
            let result = errors.borrow().clone();
            result
        }) else {
            eprintln!("skipping: GTK unavailable");
            return;
        };
        assert!(
            errors.is_empty(),
            "16-menus.css raised parsing errors: {errors:?}"
        );
    }
}
