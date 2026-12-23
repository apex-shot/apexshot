//! Daemon hooks used by the shared shortcut editor.
//!
//! Coordinate shortcut capture with the Windows shell's hotkey listener.

#[cfg(target_os = "windows")]
pub fn set_daemon_hotkey_suppressed(suppressed: bool) -> anyhow::Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_APP,
    };

    let class: Vec<u16> = "ApexShotGlobalHotkeys"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let window = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if window.is_null() {
        return Ok(());
    }
    let mut result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            window,
            WM_APP + 0x531,
            usize::from(suppressed),
            std::process::id() as isize,
            SMTO_ABORTIFHUNG,
            2000,
            &mut result,
        )
    };
    anyhow::ensure!(
        sent != 0 && result == 1,
        "could not pause the shortcut listener"
    );
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn set_daemon_hotkey_suppressed(_suppressed: bool) -> anyhow::Result<()> {
    Ok(())
}

/// Copy an exported capture to the clipboard per the configured behavior.
pub fn copy_screenshot_to_clipboard(path: &std::path::Path, config: &crate::config::AppConfig) {
    if !config.after_capture_copy_file_to_clipboard {
        return;
    }
    let mode = crate::utils::clipboard::ScreenshotClipboardMode::from_config_value(
        &config.adv_clipboard_mode,
    );
    if let Err(error) = crate::utils::clipboard::copy_screenshot_with_mode(path, mode) {
        eprintln!("[daemon] Failed to copy screenshot to clipboard: {error}");
    }
}

/// The Windows shell exposes no socket for showing an arbitrary saved image
/// as its Quick Access card; report handled so the shared export path does not
/// try to spawn a `preview` subcommand.
pub fn show_preview_via_daemon(_path: &std::path::Path) -> bool {
    true
}
