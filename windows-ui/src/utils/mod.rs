//! Shared helpers the settings pages import from `crate::utils`.

/// Check whether two paths identify the same file, including hard links.
pub(crate) fn paths_alias(left: &std::path::Path, right: &std::path::Path) -> bool {
    if left == right {
        return true;
    }

    if let (Some(left), Some(right)) = (resolved_path(left), resolved_path(right)) {
        if left == right {
            return true;
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if let (Ok(left), Ok(right)) = (std::fs::metadata(left), std::fs::metadata(right)) {
            return left.dev() == right.dev() && left.ino() == right.ino();
        }
    }
    #[cfg(windows)]
    {
        if let (Some(left), Some(right)) = (file_identity(left), file_identity(right)) {
            return left == right;
        }
    }

    false
}

#[cfg(windows)]
fn file_identity(path: &std::path::Path) -> Option<(u32, u32, u32)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let file = std::fs::File::open(path).ok()?;
    let mut info = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
    (ok != 0).then_some((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn resolved_path(path: &std::path::Path) -> Option<std::path::PathBuf> {
    if let Ok(path) = path.canonicalize() {
        return Some(path);
    }

    let file_name = path.file_name()?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    Some(parent.canonicalize().ok()?.join(file_name))
}

pub mod clipboard {
    use gtk4::prelude::*;
    use std::path::Path;

    /// `CF_UNICODETEXT`, `CF_DIB`, and `CF_HDROP`, the clipboard formats
    /// written here without GTK.
    #[cfg(target_os = "windows")]
    const CF_UNICODETEXT: u32 = 13;
    #[cfg(target_os = "windows")]
    const CF_DIB: u32 = 8;
    #[cfg(target_os = "windows")]
    const CF_HDROP: u32 = 15;

    /// Put every format on the clipboard in one go, straight through Win32.
    #[cfg(target_os = "windows")]
    fn set_windows_clipboard(formats: &[(u32, &[u8])]) -> Result<(), String> {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };

        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return Err("the clipboard is owned by another app".to_string());
            }
            let _ = EmptyClipboard();
            for &(format, bytes) in formats {
                let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
                if handle.is_null() {
                    let _ = CloseClipboard();
                    return Err("could not allocate clipboard memory".to_string());
                }
                let pointer = GlobalLock(handle);
                if pointer.is_null() {
                    let _ = GlobalFree(handle);
                    let _ = CloseClipboard();
                    return Err("could not lock clipboard memory".to_string());
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer as *mut u8, bytes.len());
                let _ = GlobalUnlock(handle);
                if SetClipboardData(format, handle).is_null() {
                    let _ = GlobalFree(handle);
                    let _ = CloseClipboard();
                    return Err("could not write to the clipboard".to_string());
                }
            }
            let _ = CloseClipboard();
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn utf16_bytes(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    /// Copy text without a GTK display: for the short-lived upload helper,
    /// which exits before a GTK main loop could serve it, and for the Rune
    /// windows, which run none.
    #[cfg(target_os = "windows")]
    pub fn copy_text_via_windows_clipboard(text: &str) -> Result<(), String> {
        set_windows_clipboard(&[(CF_UNICODETEXT, &utf16_bytes(text))])
    }

    #[cfg(not(target_os = "windows"))]
    pub fn copy_text_via_windows_clipboard(_text: &str) -> Result<(), String> {
        Err("the Windows clipboard helper is only available on Windows".to_string())
    }

    /// Copy a file itself, as Explorer's Copy does, without a GTK display.
    #[cfg(target_os = "windows")]
    pub fn copy_file_via_windows_clipboard(path: &Path) -> Result<(), String> {
        /// `DROPFILES`: the offset of the list, a drop point, and two flags.
        const HEADER: u32 = 20;
        let mut bytes = Vec::new();
        for field in [HEADER, 0, 0, 0, 1] {
            bytes.extend_from_slice(&field.to_le_bytes());
        }
        bytes.extend(utf16_bytes(&path.to_string_lossy()));
        // A second terminator ends the list.
        bytes.extend_from_slice(&[0, 0]);
        set_windows_clipboard(&[(CF_HDROP, &bytes)])
    }

    pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
        // GDK may only be asked from the thread that started GTK.
        #[cfg(target_os = "windows")]
        if !gtk4::is_initialized_main_thread() {
            return copy_text_via_windows_clipboard(text);
        }
        let Some(display) = gtk4::gdk::Display::default() else {
            return Err("no display".to_string());
        };
        display.clipboard().set_text(text);
        Ok(())
    }

    /// The name the shared onboarding helpers call.
    pub fn copy_text_to_gtk_clipboard(text: &str) -> Result<(), String> {
        copy_text_to_clipboard(text)
    }

    /// Copy text once `window` holds keyboard focus, or immediately when it
    /// already does.
    pub fn copy_text_when_window_active(window: &gtk4::Window, text: &str) -> bool {
        copy_text_when_window_active_then(window, text, || {})
    }

    /// Like [`copy_text_when_window_active`], but runs `after` once a deferred
    /// copy lands.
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
        let after: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(after);
        let handler: std::rc::Rc<std::cell::RefCell<Option<gtk4::glib::SignalHandlerId>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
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

    /// BMP-encode a frame for the Windows clipboard. GTK's Win32 backend maps
    /// `image/bmp` onto the native `CF_DIB` family, which most Windows apps paste
    /// from; a texture alone only advertises PNG/JPEG/TIFF.
    fn bmp_bytes(image: &image::RgbaImage) -> Result<Vec<u8>, String> {
        const FILE_HEADER: usize = 14;
        const INFO_HEADER: usize = 40;
        let (width, height) = image.dimensions();
        let row = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| "image is too wide to copy".to_string())?;
        let pixels = row
            .checked_mul(height as usize)
            .ok_or_else(|| "image is too large to copy".to_string())?;
        let file_size = FILE_HEADER + INFO_HEADER + pixels;
        let file_size =
            u32::try_from(file_size).map_err(|_| "image is too large to copy".to_string())?;
        let pixels = u32::try_from(pixels).map_err(|_| "image is too large to copy".to_string())?;

        let mut bytes = Vec::with_capacity(file_size as usize);
        bytes.extend_from_slice(b"BM");
        bytes.extend_from_slice(&file_size.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&((FILE_HEADER + INFO_HEADER) as u32).to_le_bytes());
        bytes.extend_from_slice(&(INFO_HEADER as u32).to_le_bytes());
        bytes.extend_from_slice(&(width as i32).to_le_bytes());
        bytes.extend_from_slice(&(height as i32).to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&pixels.to_le_bytes());
        bytes.extend_from_slice(&2835i32.to_le_bytes());
        bytes.extend_from_slice(&2835i32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for y in (0..height).rev() {
            for x in 0..width {
                let pixel = image.get_pixel(x, y);
                bytes.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        Ok(bytes)
    }

    /// Copy an image file to the clipboard as BMP and PNG bytes.
    pub fn copy_image_only_to_clipboard(path: &Path) -> Result<(), String> {
        let image = image::open(path)
            .map_err(|error| format!("Failed to read image file: {error}"))?
            .to_rgba8();

        let mut png = Vec::new();
        crate::utils::png_io::encode(
            &mut png,
            image.as_raw(),
            image.width(),
            image.height(),
            image::ColorType::Rgba8,
        )
        .map_err(|error| format!("Failed to encode image as PNG: {error}"))?;
        let bmp = bmp_bytes(&image)?;

        #[cfg(target_os = "windows")]
        if !gtk4::is_initialized_main_thread() {
            use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;
            let name: Vec<u16> = "PNG\0".encode_utf16().collect();
            // SAFETY: `name` is a terminated UTF-16 string.
            let png_format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
            // A DIB is the bitmap without the 14-byte file header.
            return set_windows_clipboard(&[(CF_DIB, &bmp[14..]), (png_format, &png)]);
        }

        let bmp = gtk4::glib::Bytes::from_owned(bmp);
        let png = gtk4::glib::Bytes::from_owned(png);
        let provider = gtk4::gdk::ContentProvider::new_union(&[
            gtk4::gdk::ContentProvider::for_bytes("image/bmp", &bmp),
            gtk4::gdk::ContentProvider::for_bytes("image/png", &png),
        ]);
        let display = gtk4::gdk::Display::default()
            .ok_or_else(|| "No GTK display is available for clipboard access".to_string())?;
        display
            .clipboard()
            .set_content(Some(&provider))
            .map_err(|_| "Failed to set clipboard content".to_string())?;
        Ok(())
    }

    /// Copy a file path to the clipboard as its `file://` URI.
    pub fn copy_uri_to_clipboard(path: &Path) -> Result<(), String> {
        let uri = gtk4::gio::File::for_path(path).uri();
        copy_text_to_clipboard(uri.as_str())
    }

    /// Copy a screenshot according to the configured clipboard mode.
    pub fn copy_screenshot_with_mode(
        path: &Path,
        mode: ScreenshotClipboardMode,
    ) -> Result<(), String> {
        match mode {
            ScreenshotClipboardMode::ImageOnly | ScreenshotClipboardMode::Both => {
                copy_image_only_to_clipboard(path)
            }
            ScreenshotClipboardMode::FilePathOnly => copy_uri_to_clipboard(path),
        }
    }
}

pub mod notify;
pub mod unique_name;

/// A command for a console program started from this GUI app.
///
/// Windows gives every child process of a windowed program a console of its
/// own unless it is told not to, which is why launching Settings used to flash
/// terminal windows before the app appeared. Every console tool this app runs
/// goes through here.
pub fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

pub mod open {
    use std::path::Path;

    /// Open a URL with the default Windows handler.
    pub fn open_url(url: &str) -> Result<(), String> {
        shell_open(url.as_ref())
    }

    /// Open a local path with the default Windows handler.
    pub fn open_path(path: &Path) -> Result<(), String> {
        shell_open(path.as_os_str())
    }

    /// Hand `target` to the shell itself. Going through `cmd /C start` reads an
    /// `&` in a link's query as another command and cuts the link there.
    #[cfg(target_os = "windows")]
    fn shell_open(target: &std::ffi::OsStr) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let target: Vec<u16> = target.encode_wide().chain(Some(0)).collect();
        // SAFETY: an all-zero SHELLEXECUTEINFOW is its documented empty value.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        // Callers are often threads that end right after this.
        info.fMask = SEE_MASK_NOASYNC;
        info.lpFile = target.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        // SAFETY: `target` outlives the call, and COM is released only if this
        // call took it; a thread already in another mode keeps its own.
        unsafe {
            let com = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            let opened = ShellExecuteExW(&mut info);
            let error = std::io::Error::last_os_error();
            if com >= 0 {
                CoUninitialize();
            }
            if opened == 0 {
                return Err(error.to_string());
            }
        }
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    fn shell_open(_target: &std::ffi::OsStr) -> Result<(), String> {
        Err("opening with the Windows shell is only available on Windows".to_string())
    }

    /// Show `path` in Explorer with the file itself selected. Explorer reports
    /// a failure exit code even when it succeeds, so only the spawn counts.
    pub fn reveal_in_file_manager(path: &Path) -> anyhow::Result<()> {
        crate::utils::hidden_command("explorer.exe")
            .arg("/select,")
            .arg(path)
            .spawn()?;
        Ok(())
    }
}

#[path = "../../../src/utils/png_io.rs"]
pub mod png_io;
