//! Shared clipboard utilities for Wayland and X11.
//!
//! Provides consistent clipboard operations across all capture modes
//! (area, fullscreen, crosshair, OCR, preview overlay, editor).

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::glib::prelude::{ObjectExt, ToValue};
use gtk4::prelude::{DisplayExt, GtkWindowExt};

/// True only on the thread running the GTK main loop. GDK is not thread-safe:
/// calling clipboard APIs from a worker thread (e.g. the daemon's capture or
/// upload threads) can silently no-op while reporting success, which then
/// masks the `wl-copy`/`xclip` fallback and nothing lands on the clipboard.
fn on_gtk_main_thread() -> bool {
    gtk4::glib::MainContext::default().is_owner()
}

/// Put `provider` on GDK's own clipboard, on the GTK main thread.
///
/// This is the native path for GUI copies — what file managers, screenshot
/// tools, and the GNOME tutorial do. The running app owns the selection
/// in-process: no helper process or stray window, and GDK converts to
/// whichever MIME type the paste target asks for (image/png, image/bmp,
/// text/uri-list, …) instead of offering a single frozen format.
///
/// Returns false when there is no display, when called off the main thread, or
/// when GDK refuses the content, so callers fall back to external helpers.
fn gtk_clipboard_set_provider(provider: &gtk4::gdk::ContentProvider) -> bool {
    if !on_gtk_main_thread() {
        return false;
    }
    let Some(display) = gtk4::gdk::Display::default() else {
        return false;
    };
    let clipboard = display.clipboard();
    if clipboard.set_content(Some(provider)).is_err() {
        return false;
    }
    store_clipboard_for_exit(&clipboard);
    true
}

/// Put `text` on GDK's own clipboard, on the GTK main thread.
fn gtk_clipboard_set_text(text: &str) -> bool {
    if !on_gtk_main_thread() {
        return false;
    }
    let Some(display) = gtk4::gdk::Display::default() else {
        return false;
    };
    let clipboard = display.clipboard();
    clipboard.set_text(text);
    store_clipboard_for_exit(&clipboard);
    true
}

/// Ask the compositor's clipboard manager to take ownership so the content
/// survives this process exiting (a no-op where none is running).
fn store_clipboard_for_exit(clipboard: &gtk4::gdk::Clipboard) {
    clipboard.store_async(
        gtk4::glib::Priority::DEFAULT,
        gtk4::gio::Cancellable::NONE,
        |_| {},
    );
}

/// `text/uri-list` (+ `GdkFileList`) provider so file managers and any app
/// that accepts dropped files can paste the capture as a file reference.
fn gdk_file_provider(path: &Path) -> gtk4::gdk::ContentProvider {
    let file = gtk4::gio::File::for_path(path);
    let list = gtk4::gdk::FileList::from_array(&[file]);
    gtk4::gdk::ContentProvider::for_value(&list.to_value())
}

/// Pipe bytes to `wl-copy` (Wayland). The helper daemonizes to serve paste
/// requests, so waiting for the parent to exit is safe and the content
/// survives after our process exits. Its stdio is detached so the daemonized
/// grandchild does not keep our stdout/stderr pipes open for callers that
/// capture output (e.g. tests, subprocess pipelines).
fn pipe_to_wl_copy(mime_type: &str, data: &[u8]) -> Result<(), String> {
    let mut child = std::process::Command::new("wl-copy")
        .arg("--type")
        .arg(mime_type)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "Clipboard tool not found (install wl-clipboard)".to_string()
            } else {
                format!("Clipboard command failed: {e}")
            }
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(data)
            .map_err(|e| format!("Clipboard command failed: {e}"))?;
    }

    if child
        .wait()
        .map_err(|e| format!("Clipboard command failed: {e}"))?
        .success()
    {
        Ok(())
    } else {
        Err("Clipboard command failed".to_string())
    }
}

/// Pipe bytes to `xclip` (X11). Unlike `wl-copy`, `xclip` stays running to
/// serve the selection, so we must NOT `wait()` on it — that would hang the
/// caller forever. Spawn success + full stdin write means the copy landed.
fn pipe_to_xclip(args: &[&str], data: &[u8]) -> Result<(), String> {
    let mut child = std::process::Command::new("xclip")
        .args(args)
        .stdin(std::process::Stdio::piped())
        // Detach: the child outlives us to serve paste requests.
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "Clipboard tool not found (install xclip)".to_string()
            } else {
                format!("Clipboard command failed: {e}")
            }
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(data)
            .map_err(|e| format!("Clipboard command failed: {e}"))?;
    }
    // Intentionally no `child.wait()` here: xclip keeps running to own the
    // selection, so waiting would hang the caller. Reap in the background to
    // avoid zombies once xclip exits (e.g. selection replaced).
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn on_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

/// Whether `copy_bytes_via_external` should offer through `wl-copy` first.
///
/// On Wayland `wl-copy` negotiates the offered MIME types through the
/// compositor, so requests for types it does not hold are refused cleanly.
/// `xclip` answers every requested target with its single stored type, which
/// breaks consumers that validate the reply: OpenCode's TUI rejects a
/// `text/uri-list` property returned for an `image/png` request and fails the
/// paste with "X11 clipboard property transfer failed". Use `xclip` on X11
/// sessions and as the Wayland fallback when `wl-copy` is unavailable.
///
/// A GNOME session is the exception even on Wayland: it has no
/// data-control protocol, so `wl-copy` can only take the selection by
/// mapping a window that asks for focus, and the desktop announces that
/// window as "wl-clipboard is ready". XWayland's selection bridge needs
/// no focus at all, so `xclip` goes first there and `wl-copy` stays the
/// fallback for a missing `xclip` or a session without an X display.
fn prefer_wl_copy(wayland: bool, has_x11_display: bool, gnome: bool) -> bool {
    if gnome && has_x11_display {
        return false;
    }
    wayland || !has_x11_display
}

/// Offer bytes on the system clipboard via external helpers.
///
/// Helpers keep serving after the spawning process exits, unlike in-process
/// handles. On Wayland `wl-copy` forks quickly enough to wait on (verified on
/// GNOME without wlr-data-control), so the caller still learns about failures.
fn copy_bytes_via_external(
    mime_type: &str,
    data: &[u8],
    xclip_args: &[&str],
) -> Result<(), String> {
    let has_display = std::env::var_os("DISPLAY").is_some();

    let gnome = crate::gnome_extension::is_gnome_session();
    if prefer_wl_copy(on_wayland_session(), has_display, gnome) {
        return match pipe_to_wl_copy(mime_type, data) {
            Ok(()) => Ok(()),
            Err(wl_err) if has_display => pipe_to_xclip(xclip_args, data).map_err(|_| wl_err),
            Err(wl_err) => Err(wl_err),
        };
    }

    if has_display {
        match pipe_to_xclip(xclip_args, data) {
            Ok(()) => return Ok(()),
            Err(xclip_err) => return pipe_to_wl_copy(mime_type, data).map_err(|_| xclip_err),
        }
    }

    pipe_to_wl_copy(mime_type, data)
}

/// Copy a file URI to the clipboard as `text/uri-list`.
///
/// GUI callers (GTK main thread) use GDK's in-process clipboard; background
/// callers fall back to bundled or system `xclip`/`wl-copy` clients.
pub fn copy_uri_to_clipboard(path: &Path) -> Result<(), String> {
    let uri = url::Url::from_file_path(path)
        .map(|u| u.to_string())
        .map_err(|_| "Failed to convert path to file URI".to_string())?;

    if gtk_clipboard_set_provider(&gdk_file_provider(path)) {
        return Ok(());
    }

    let payload = format!("{uri}\r\n");
    copy_bytes_via_external(
        "text/uri-list",
        payload.as_bytes(),
        &["-selection", "clipboard", "-t", "text/uri-list", "-i"],
    )
}

/// Whether the clipboard currently offers exactly `path` as its file
/// reference, read back through the same `wl-paste`/`xclip` clients the
/// background copies use. False when the clipboard holds anything else, when
/// it offers no `text/uri-list`, or when no client can read it.
pub fn clipboard_lists_file(path: &Path) -> bool {
    let Ok(uri) = url::Url::from_file_path(path) else {
        return false;
    };
    let read = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let has_display = std::env::var_os("DISPLAY").is_some();
    let listed = if prefer_wl_copy(
        on_wayland_session(),
        has_display,
        crate::gnome_extension::is_gnome_session(),
    ) {
        read("wl-paste", &["--no-newline", "--type", "text/uri-list"]).or_else(|| {
            has_display
                .then(|| {
                    read(
                        "xclip",
                        &["-selection", "clipboard", "-t", "text/uri-list", "-o"],
                    )
                })
                .flatten()
        })
    } else {
        read(
            "xclip",
            &["-selection", "clipboard", "-t", "text/uri-list", "-o"],
        )
        .or_else(|| read("wl-paste", &["--no-newline", "--type", "text/uri-list"]))
    };
    listed.is_some_and(|listed| uri_list_is_only(&listed, uri.as_str()))
}

/// Whether a `text/uri-list` payload names exactly one file, `uri`. Comment
/// lines and blank lines are ignored, as the format allows.
fn uri_list_is_only(listed: &str, uri: &str) -> bool {
    let mut entries = listed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    entries.next() == Some(uri) && entries.next().is_none()
}

/// Copy text to the system clipboard.
///
/// GUI callers (GTK main thread) use GDK's in-process clipboard; background
/// callers fall back to `xclip`/`wl-copy` and then arboard.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    if gtk_clipboard_set_text(text) {
        return Ok(());
    }

    let mime_type = "text/plain;charset=utf-8";
    // `xclip` stores exactly one target, so it has to be the one offered here:
    // without `-t` it claims UTF8_STRING and a reader asking for the MIME type
    // finds nothing.
    if copy_bytes_via_external(
        mime_type,
        text.as_bytes(),
        &["-selection", "clipboard", "-t", mime_type, "-i"],
    )
    .is_ok()
    {
        return Ok(());
    }

    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("Failed to access clipboard: {e}"))?;

    clipboard
        .set_text(text)
        .map_err(|e| format!("Failed to set clipboard text: {e}"))?;

    Ok(())
}

/// Copy text through an external helper that keeps serving after this process
/// exits.
///
/// A GDK or arboard selection dies with its owner, so a window that may close
/// before the user pastes must use this instead. The caller learns whether a
/// helper took the copy; there is no in-process fallback that would report
/// success and then lose the text.
pub fn copy_text_via_persistent_helper(text: &str) -> Result<(), String> {
    let mime_type = "text/plain;charset=utf-8";
    // `xclip` stores exactly one target, so it has to be the one offered here:
    // without `-t` it claims UTF8_STRING and a reader asking for the MIME type
    // finds nothing.
    copy_bytes_via_external(
        mime_type,
        text.as_bytes(),
        &["-selection", "clipboard", "-t", mime_type, "-i"],
    )?;
    // `xclip` reports success once it has read stdin, not once it owns the
    // selection. Read the text back so a copy that never landed is reported as
    // a failure instead of a success the card cannot honour.
    // xclip is still starting on the first check: give it a few hundred
    // milliseconds to take the selection before calling the copy failed.
    for _ in 0..8 {
        if clipboard_text_matches(text) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err("The clipboard helper did not take the link".to_string())
}

/// Read `program`'s clipboard text, giving up instead of blocking forever on a
/// clipboard owner that never answers.
fn read_clipboard_text(program: &str, args: &[&str]) -> Option<String> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut bytes = Vec::new();
                stdout.read_to_end(&mut bytes).ok()?;
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Whether the clipboard currently holds exactly `text`, read through the same
/// helper the copy used.
fn clipboard_text_matches(text: &str) -> bool {
    let mime_type = "text/plain;charset=utf-8";
    let has_display = std::env::var_os("DISPLAY").is_some();
    let xclip_args = ["-selection", "clipboard", "-t", mime_type, "-o"];
    let wl_args = ["--no-newline", "--type", mime_type];
    let prefer_wl = prefer_wl_copy(
        on_wayland_session(),
        has_display,
        crate::gnome_extension::is_gnome_session(),
    );
    let listed = if prefer_wl {
        read_clipboard_text("wl-paste", &wl_args).or_else(|| {
            has_display
                .then(|| read_clipboard_text("xclip", &xclip_args))
                .flatten()
        })
    } else {
        read_clipboard_text("xclip", &xclip_args)
            .or_else(|| read_clipboard_text("wl-paste", &wl_args))
    };
    listed.is_some_and(|listed| listed == text || listed.trim_end_matches(['\r', '\n']) == text)
}

/// Copy text through GTK's clipboard on its main thread.
///
/// This is the non-command path the editors use so a successful upload never
/// launches a visible `wl-copy` helper notification.
pub fn copy_text_to_gtk_clipboard(text: &str) -> Result<(), String> {
    let display = gtk4::gdk::Display::default()
        .ok_or_else(|| "No GTK display is available for clipboard access".to_string())?;
    display.clipboard().set_text(text);
    Ok(())
}

/// Copy text once `window` holds keyboard focus, or immediately when it already
/// does.
///
/// A Wayland compositor only accepts a clipboard selection from the client
/// whose window is focused, so a copy issued while the user is in another app
/// is dropped even though GDK reports success. Deferring the copy until the
/// window becomes active keeps a share link that arrives after a long
/// background upload instead of losing it. Returns true when the text was
/// copied immediately.
pub fn copy_text_when_window_active(window: &gtk4::Window, text: &str) -> bool {
    copy_text_when_window_active_then(window, text, || {})
}

/// Like [`copy_text_when_window_active`], but runs `after` once a deferred copy
/// lands. `after` does not run when the text is copied immediately.
pub fn copy_text_when_window_active_then(
    window: &gtk4::Window,
    text: &str,
    after: impl Fn() + 'static,
) -> bool {
    if window.is_active() {
        let _ = copy_text_to_gtk_clipboard(text);
        return true;
    }

    let text = text.to_string();
    let after: Rc<dyn Fn()> = Rc::new(after);
    let handler: Rc<RefCell<Option<gtk4::glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
    let connection = {
        let handler = handler.clone();
        window.connect_is_active_notify(move |window| {
            if !window.is_active() {
                return;
            }
            let _ = copy_text_to_gtk_clipboard(&text);
            if let Some(id) = handler.borrow_mut().take() {
                window.disconnect(id);
            }
            after();
        })
    };
    *handler.borrow_mut() = Some(connection);
    false
}

/// Normalize image bytes to PNG: screenshots may be saved as JPEG/WebP, but
/// the clipboard offer is `image/png` — pasting mislabeled bytes shows a
/// broken image. PNG input passes through untouched.
fn normalize_to_png_bytes(image_data: &[u8]) -> Vec<u8> {
    const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
    if image_data.starts_with(PNG_MAGIC) {
        return image_data.to_vec();
    }
    let Ok(img) = image::load_from_memory(image_data) else {
        return image_data.to_vec();
    };
    let mut png = Vec::new();
    if crate::utils::png_io::encode_image(std::io::Cursor::new(&mut png), &img).is_ok() {
        png
    } else {
        image_data.to_vec()
    }
}

/// True when the in-process GDK clipboard is usable: on the GTK main thread
/// with a display, including inside Flatpak.
pub fn gdk_clipboard_available() -> bool {
    on_gtk_main_thread() && gtk4::gdk::Display::default().is_some()
}

/// Copy an image file to the clipboard as a PNG image.
///
/// GUI callers get an image + file-reference union on GDK's clipboard, so both
/// image editors and file managers can paste it. Background callers use
/// bundled or system `xclip`/`wl-copy` clients.
pub fn copy_image_to_clipboard(path: &Path) -> Result<(), String> {
    copy_image_to_clipboard_inner(path, true)
}

/// Copy an image file as `image/png` only, with no file reference attached so
/// paste targets cannot pick the URI instead of the bitmap.
pub fn copy_image_only_to_clipboard(path: &Path) -> Result<(), String> {
    copy_image_to_clipboard_inner(path, false)
}

fn copy_image_to_clipboard_inner(path: &Path, include_file_reference: bool) -> Result<(), String> {
    let image_data = std::fs::read(path).map_err(|e| format!("Failed to read image file: {e}"))?;

    let png_data = normalize_to_png_bytes(&image_data);

    if gdk_clipboard_available() {
        let image_provider =
            gtk4::gdk::ContentProvider::for_bytes("image/png", &gtk4::glib::Bytes::from(&png_data));
        let provider = if include_file_reference {
            // Union with the file reference: pasting into an image editor yields
            // the bitmap, pasting into a file manager yields the file.
            gtk4::gdk::ContentProvider::new_union(&[image_provider, gdk_file_provider(path)])
        } else {
            image_provider
        };
        if gtk_clipboard_set_provider(&provider) {
            return Ok(());
        }
    }

    copy_bytes_via_external(
        "image/png",
        &png_data,
        &["-selection", "clipboard", "-t", "image/png", "-i"],
    )
}

/// Settings → Screenshots → "Clipboard copy behavior".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotClipboardMode {
    ImageOnly,
    FilePathOnly,
    Both,
}

impl ScreenshotClipboardMode {
    pub fn from_config_value(value: &str) -> Self {
        match value {
            "Image Only" => Self::ImageOnly,
            "File Path Only" => Self::FilePathOnly,
            _ => Self::Both,
        }
    }

    /// True when the mode puts the bitmap on the clipboard.
    pub fn includes_image(self) -> bool {
        matches!(self, Self::ImageOnly | Self::Both)
    }

    /// Mode for a capture that only lives in app-owned temporary storage: the
    /// bitmap alone, because a `file://` URI would point at a file the app
    /// cleans up later.
    pub fn for_unsaved_capture(self) -> Self {
        match self {
            Self::Both => Self::ImageOnly,
            other => other,
        }
    }
}

/// Copy a screenshot according to the configured clipboard mode.
///
/// "File & Image" offers both formats when GDK owns the selection in-process
/// (the image provider is unioned with the file list). `xclip`/`wl-copy` can
/// only own one format each, so only the image is offered on the
/// selection: pasting the bitmap is the point of the mode, and "File Path
/// Only" remains available when a file reference is wanted.
pub fn copy_screenshot_with_mode(path: &Path, mode: ScreenshotClipboardMode) -> Result<(), String> {
    match mode {
        ScreenshotClipboardMode::ImageOnly => copy_image_only_to_clipboard(path),
        ScreenshotClipboardMode::FilePathOnly => copy_uri_to_clipboard(path),
        ScreenshotClipboardMode::Both => {
            if gdk_clipboard_available() {
                // GDK's image provider already unions in the file reference.
                copy_image_to_clipboard(path)
            } else {
                // Single-format helpers must not compete for ownership.
                copy_image_only_to_clipboard(path)
            }
        }
    }
}

/// What a Quick Access card puts on the clipboard itself after a capture.
///
/// The card copies on its own GTK main thread so the clipboard selection is
/// owned by a focused window; the value also travels to the card subprocess
/// through [`crate::preview_launch::PREVIEW_COPY_ENV`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardCopy {
    ImageOnly,
    ImageAndFile,
}

impl CardCopy {
    pub fn to_env_value(self) -> &'static str {
        match self {
            Self::ImageOnly => "image",
            Self::ImageAndFile => "image-and-file",
        }
    }

    pub fn from_env_value(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::ImageOnly),
            "image-and-file" => Some(Self::ImageAndFile),
            _ => None,
        }
    }
}

/// The copy a Quick Access card should make itself after a capture, if any.
///
/// Only a GNOME Wayland session needs the card to own the copy: every other
/// session takes the daemon's external-helper path without stealing focus from
/// the card. A card that leaves the image off the clipboard is no copy at all,
/// so "File Path Only" returns `None` and the daemon keeps its own copy.
pub fn card_copy_kind(
    config: &crate::config::AppConfig,
    unsaved_capture: bool,
) -> Option<CardCopy> {
    card_copy_kind_for(
        config,
        on_wayland_session(),
        crate::gnome_extension::is_gnome_session(),
        unsaved_capture,
    )
}

/// [`card_copy_kind`] with the session facts passed in, so the mapping is a
/// pure function of its inputs.
pub fn card_copy_kind_for(
    config: &crate::config::AppConfig,
    wayland: bool,
    gnome: bool,
    unsaved_capture: bool,
) -> Option<CardCopy> {
    if !wayland || !gnome || !config.after_capture_copy_file_to_clipboard {
        return None;
    }
    if crate::cloud::upload::should_defer_text_clipboard_to_share_url(config) {
        return Some(CardCopy::ImageAndFile);
    }
    let mut mode = ScreenshotClipboardMode::from_config_value(&config.adv_clipboard_mode);
    if unsaved_capture {
        mode = mode.for_unsaved_capture();
    }
    match mode {
        ScreenshotClipboardMode::Both => Some(CardCopy::ImageAndFile),
        ScreenshotClipboardMode::ImageOnly => Some(CardCopy::ImageOnly),
        ScreenshotClipboardMode::FilePathOnly => None,
    }
}

fn uri_list_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let uri = url::Url::from_file_path(path)
        .map_err(|_| "Failed to convert path to file URI".to_string())?;
    Ok(format!("{uri}\r\n").into_bytes())
}

/// Read from the original handle even if the organizer has moved the file.
fn read_card_png(file: Option<std::fs::File>, path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut file = match file {
        Some(file) => file,
        None => std::fs::File::open(path).map_err(|e| format!("Failed to open image: {e}"))?,
    };
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("Failed to read image: {e}"))?;
    Ok(normalize_to_png_bytes(&bytes))
}

pub fn copy_card_capture_to_clipboard(path: &Path, kind: CardCopy) -> Result<(), String> {
    offer_card_png(path, kind, &read_card_png(None, path)?)
}

/// Offer the PNG first, then the current URI when both formats are wanted.
fn offer_card_png(path: &Path, kind: CardCopy, png_data: &[u8]) -> Result<(), String> {
    let image =
        gtk4::gdk::ContentProvider::for_bytes("image/png", &gtk4::glib::Bytes::from(png_data));
    let provider = match kind {
        CardCopy::ImageOnly => image,
        CardCopy::ImageAndFile => {
            let uri_list = uri_list_bytes(path)?;
            let file = gtk4::gdk::ContentProvider::for_bytes(
                "text/uri-list",
                &gtk4::glib::Bytes::from(&uri_list),
            );
            gtk4::gdk::ContentProvider::new_union(&[image, file])
        }
    };
    if gtk_clipboard_set_provider(&provider) {
        Ok(())
    } else {
        Err("The GTK clipboard is not available".to_string())
    }
}

/// A single-format helper cannot own both targets. Sending the URI first
/// races the image and may publish a stale path when a rename wins.
pub fn copy_card_capture_via_external(path: &Path, _kind: CardCopy) -> Result<(), String> {
    offer_external_png(&read_card_png(None, path)?)
}

fn offer_external_png(png: &[u8]) -> Result<(), String> {
    copy_bytes_via_external(
        "image/png",
        png,
        &["-selection", "clipboard", "-t", "image/png", "-i"],
    )
}

/// Copy a capture from the card once its window holds keyboard focus.
///
/// A Wayland compositor only accepts a selection from the focused client, so
/// the copy waits for the window to become active. `done` is set when the copy
/// lands, so a later rename knows the card still owns the selection. If the
/// window is not focused within two seconds the copy goes through the external
/// helpers instead, so the capture still reaches the clipboard. `path` is the
/// card's live path: naming can rename the file before either copy happens.
pub fn copy_card_capture_when_window_active(
    window: &gtk4::Window,
    path: Rc<RefCell<PathBuf>>,
    kind: CardCopy,
    done: Rc<Cell<bool>>,
) {
    // Hold the actual file, not just its name. The daemon keeps the
    // original name until the first frame, but focus can arrive later.
    let source = RefCell::new(std::fs::File::open(&*path.borrow()).ok());
    let copy = move |active| {
        let current = path.borrow().clone();
        let png = read_card_png(source.borrow_mut().take(), &current)?;
        if active {
            offer_card_png(&current, kind, &png)
        } else {
            offer_external_png(&png)
        }
    };
    let copy = Rc::new(copy);
    let handler: Rc<RefCell<Option<gtk4::glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));

    let copy_now: Rc<dyn Fn(&gtk4::Window)> = {
        let copy = copy.clone();
        let done = done.clone();
        let handler = handler.clone();
        Rc::new(move |window| {
            if done.get() {
                return;
            }
            if let Some(id) = handler.borrow_mut().take() {
                window.disconnect(id);
            }
            match copy(true) {
                Ok(()) => done.set(true),
                Err(err) => eprintln!("Preview clipboard warning: {err}"),
            }
        })
    };

    if window.is_active() {
        copy_now(window);
        if done.get() {
            return;
        }
    }

    let connection = {
        let copy_now = copy_now.clone();
        window.connect_is_active_notify(move |window| {
            if window.is_active() {
                copy_now(window);
            }
        })
    };
    *handler.borrow_mut() = Some(connection);

    let window_weak = window.downgrade();
    let fallback_done = done.clone();
    gtk4::glib::timeout_add_seconds_local(2, move || {
        if fallback_done.get() {
            return gtk4::glib::ControlFlow::Break;
        }
        if let Some(window) = window_weak.upgrade() {
            if let Some(id) = handler.borrow_mut().take() {
                window.disconnect(id);
            }
        }
        match copy(false) {
            Ok(()) => fallback_done.set(true),
            Err(err) => eprintln!("Preview clipboard warning: {err}"),
        }
        gtk4::glib::ControlFlow::Break
    });
}

/// Put the capture back on the clipboard after the daemon renamed it.
///
/// Only worth calling while the card still owns the selection. GDK owns it
/// when the card was focused, and the external helper owns it otherwise; the
/// copy has to repeat through the same one or the selection would move to a
/// client the compositor never focused.
pub fn recopy_card_capture(path: &Path, kind: CardCopy, owned_by_gdk: bool) -> Result<(), String> {
    if owned_by_gdk {
        copy_card_capture_to_clipboard(path, kind)
    } else {
        copy_card_capture_via_external(path, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_card_copy_survives_the_organizer_renaming_its_file() {
        let old = std::env::temp_dir().join(format!("apexshot-card-{}.png", std::process::id()));
        let new = old.with_extension("renamed.png");
        let original = b"\x89PNG\r\n\x1a\noriginal";
        std::fs::write(&old, original).unwrap();
        let file = std::fs::File::open(&old).unwrap();
        std::fs::rename(&old, &new).unwrap();
        std::fs::write(&old, b"\x89PNG\r\n\x1a\nnext").unwrap();
        assert_eq!(read_card_png(Some(file), &old).unwrap(), original);
        let _ = std::fs::remove_file(old);
        let _ = std::fs::remove_file(new);
    }

    #[test]
    fn a_uri_list_matches_only_its_one_file() {
        let uri = "file:///home/me/Pictures/ApexShot-1.png";
        assert!(uri_list_is_only(&format!("{uri}\r\n"), uri));
        assert!(uri_list_is_only(&format!("# copied\r\n{uri}"), uri));
        assert!(!uri_list_is_only(
            "file:///home/me/Pictures/other.png\r\n",
            uri
        ));
        assert!(!uri_list_is_only(
            &format!("{uri}\r\nfile:///tmp/b.png"),
            uri
        ));
        assert!(!uri_list_is_only("", uri));
    }

    #[test]
    fn png_bytes_pass_through_untouched() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0u8; 32]);
        assert_eq!(normalize_to_png_bytes(&png), png);
    }

    #[test]
    fn jpeg_bytes_are_reencoded_as_png() {
        // 1x1 red JPEG built in-memory (no fixture files).
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let out = normalize_to_png_bytes(&jpeg);
        assert!(out.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(image::load_from_memory(&out).is_ok());
    }

    #[test]
    fn screenshot_clipboard_mode_maps_settings_values() {
        use ScreenshotClipboardMode::{Both, FilePathOnly, ImageOnly};
        for (value, expected) in [
            ("Image Only", ImageOnly),
            ("File Path Only", FilePathOnly),
            ("File & Image (default)", Both),
            ("unexpected", Both),
        ] {
            assert_eq!(
                ScreenshotClipboardMode::from_config_value(value),
                expected,
                "config value {value:?}"
            );
        }
        assert!(ImageOnly.includes_image() && Both.includes_image());
        assert!(!FilePathOnly.includes_image());
    }

    #[test]
    fn unsaved_captures_keep_only_the_bitmap_on_the_clipboard() {
        use ScreenshotClipboardMode::{Both, FilePathOnly, ImageOnly};

        assert_eq!(Both.for_unsaved_capture(), ImageOnly);
        assert_eq!(ImageOnly.for_unsaved_capture(), ImageOnly);
        assert_eq!(FilePathOnly.for_unsaved_capture(), FilePathOnly);
    }

    #[test]
    fn gtk_fast_path_is_never_taken_off_the_main_thread() {
        // The daemon initializes GTK on its own thread (so a Display exists
        // process-wide) but copies from worker threads, where GDK calls
        // silently no-op and mask the wl-copy/xclip fallback. Reproduce that
        // shape here: with GTK up and a display present, a spawned thread must
        // not take the GTK path.
        //
        // This test must not call `gtk4::init()` itself: gtk4-rs panics when a
        // second thread initializes GTK, so the test binary keeps GTK on one
        // shared thread (see `crate::test_support`).
        let display_present = crate::test_support::with_gtk(|| {
            // Positive control: the shared GTK thread is exactly the thread the
            // fast path accepts, so this test would notice a guard that refuses
            // every thread.
            assert!(
                on_gtk_main_thread(),
                "the GTK thread does not own the default main context"
            );
            gtk4::gdk::Display::default().is_some()
        });
        let (owns_context, took_gtk_path) =
            std::thread::spawn(|| (on_gtk_main_thread(), gtk_clipboard_set_text("x")))
                .join()
                .unwrap();
        assert!(
            !owns_context,
            "worker thread claims the GTK main context (display present: {display_present:?})"
        );
        assert!(
            !took_gtk_path,
            "worker thread took GTK clipboard path (display present: {display_present:?})"
        );
    }

    #[test]
    fn wayland_sessions_prefer_wl_copy_for_external_copies() {
        // xclip on Wayland answers every target with its single stored MIME
        // type, which makes image paste fail in type-checking consumers.
        assert!(prefer_wl_copy(true, true, false), "Wayland with XWayland");
        assert!(prefer_wl_copy(true, false, false), "Wayland session");
        assert!(!prefer_wl_copy(false, true, false), "X11-only session");
        assert!(prefer_wl_copy(false, false, false), "no display");
        // GNOME's XWayland bridge takes the selection without a focus
        // window, so `wl-copy` never maps the window it announces.
        assert!(!prefer_wl_copy(true, true, true), "GNOME with XWayland");
        assert!(prefer_wl_copy(true, false, true), "GNOME without a display");
        assert!(!prefer_wl_copy(false, true, true), "GNOME X11 session");
    }

    #[test]
    fn external_helper_round_trips_text_and_image() {
        // History copies from the GTK main thread; this asserts the external
        // helper path actually lands on the clipboard. Text and image live in
        // one test because the clipboard is global: parallel tests would
        // clobber each other's selection.
        //
        // The session's own clipboard is only there on request: the GTK test
        // harness points the process at a private display and clears
        // `DISPLAY`/`WAYLAND_DISPLAY`, so a copy started before that and read
        // after it would answer from different displays.
        if std::env::var_os("APEXSHOT_TEST_USE_DESKTOP").is_none() {
            return;
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        let has_display = std::env::var_os("DISPLAY").is_some();
        let gnome = crate::gnome_extension::is_gnome_session();
        if gnome && !has_display {
            // No XWayland to take the selection without focus, and `wl-copy`
            // needs a focus window this test cannot give it.
            return;
        }
        // Read back through whichever helper this session's copy uses: a GNOME
        // session puts the selection on the X11 clipboard through XWayland,
        // where `wl-paste` waits for a focus offer that never arrives.
        let prefers_wl_copy = prefer_wl_copy(on_wayland_session(), has_display, gnome);
        let read = |mime: &str| -> Vec<u8> {
            if prefers_wl_copy {
                std::process::Command::new("wl-paste")
                    .args(["--type", mime])
                    .output()
                    .expect("wl-paste")
                    .stdout
            } else {
                std::process::Command::new("xclip")
                    .args(["-selection", "clipboard", "-t", mime, "-o"])
                    .output()
                    .expect("xclip")
                    .stdout
            }
        };
        // A helper from an earlier run can still own the selection when this
        // one starts, and ownership moves asynchronously, so wait for the bytes
        // this copy wrote instead of whatever the previous owner offers.
        let wait_for = |mime: &str, expected: &[u8], matches: fn(&[u8], &[u8]) -> bool| {
            for _ in 0..50 {
                if matches(&read(mime), expected) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            false
        };
        let text_matches = |read_back: &[u8], expected: &[u8]| {
            read_back == expected || {
                String::from_utf8_lossy(read_back).trim() == String::from_utf8_lossy(expected)
            }
        };

        // Unique payloads: identical bytes from a stale owner would pass
        // without this copy ever reaching the clipboard.
        let payload = format!("apexshot-clipboard-roundtrip-{}", std::process::id());
        copy_text_to_clipboard(&payload).expect("copy text");
        assert!(
            wait_for("text/plain;charset=utf-8", payload.as_bytes(), text_matches),
            "clipboard text mismatch"
        );

        // The user-facing regression: copying an image from the History UI must
        // land actual PNG bytes on the clipboard, not an empty selection.
        let path = std::env::temp_dir().join(format!(
            "apexshot-clipboard-image-{}.png",
            std::process::id()
        ));
        let tint = (std::process::id() % 256) as u8;
        let source = image::RgbaImage::from_pixel(2, 2, image::Rgba([tint, 0, 0, 255]));
        let mut png = Vec::new();
        source
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, &png).unwrap();

        let result = copy_image_to_clipboard(&path);
        let _ = std::fs::remove_file(&path);
        result.expect("copy image");

        assert!(
            wait_for("image/png", &png, |read_back, expected| read_back
                == expected),
            "clipboard image bytes mismatch"
        );
    }

    #[test]
    fn card_copy_kind_follows_the_configured_mode() {
        use CardCopy::{ImageAndFile, ImageOnly};

        let config = |mode: &str| {
            let mut config = crate::config::AppConfig {
                after_capture_copy_file_to_clipboard: true,
                adv_clipboard_mode: mode.to_string(),
                ..crate::config::AppConfig::default()
            };
            config.cloud_api_token.clear();
            config.cloud_auto_upload_after_capture = false;
            config
        };

        let both = config("File & Image (default)");
        assert_eq!(
            card_copy_kind_for(&both, true, true, false),
            Some(ImageAndFile)
        );
        assert_eq!(card_copy_kind_for(&both, true, true, true), Some(ImageOnly));
        assert_eq!(card_copy_kind_for(&both, false, true, false), None);
        assert_eq!(card_copy_kind_for(&both, true, false, false), None);

        let mut copy_off = config("File & Image (default)");
        copy_off.after_capture_copy_file_to_clipboard = false;
        assert_eq!(card_copy_kind_for(&copy_off, true, true, false), None);

        let image_only = config("Image Only");
        assert_eq!(
            card_copy_kind_for(&image_only, true, true, false),
            Some(ImageOnly)
        );
        assert_eq!(
            card_copy_kind_for(&image_only, true, true, true),
            Some(ImageOnly)
        );

        let file_only = config("File Path Only");
        assert_eq!(card_copy_kind_for(&file_only, true, true, false), None);
        assert_eq!(card_copy_kind_for(&file_only, true, true, true), None);
    }

    #[test]
    fn card_copy_env_values_round_trip() {
        for kind in [CardCopy::ImageOnly, CardCopy::ImageAndFile] {
            assert_eq!(CardCopy::from_env_value(kind.to_env_value()), Some(kind));
        }
        assert_eq!(CardCopy::from_env_value(""), None);
        assert_eq!(CardCopy::from_env_value("both"), None);
    }
}
