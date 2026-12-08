use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    backend::kde_screenshot,
    capture::{show_capture_preview_overlay, show_capture_preview_overlay_on_display},
    capture_overlay::CaptureDisplay,
    utils::clipboard::CardCopy,
};

const PREVIEW_TIMING_ENV: &str = "APEXSHOT_PREVIEW_TIMING";
const PREVIEW_PARENT_START_ENV: &str = "APEXSHOT_PREVIEW_PARENT_START_MS";
const GSK_RENDERER_ENV: &str = "GSK_RENDERER";

/// Set on a preview subprocess that will receive the capture's final path over
/// stdin, and report on stdout when its card was used before that path came.
pub const PREVIEW_RENAMES_ENV: &str = "APEXSHOT_PREVIEW_RENAMES";

/// Set on a preview subprocess that should put the capture's clipboard copy
/// down itself, once its window is focused: `image` or `image-and-file`.
pub const PREVIEW_COPY_ENV: &str = "APEXSHOT_PREVIEW_COPY";

/// Set on a card whose daemon will post the upload result notification. The
/// card closes shortly after a successful upload, and the notification server
/// drops a notification when the process that posted it exits, so the result
/// travels to the long-lived daemon instead.
pub const PREVIEW_NOTICE_ENV: &str = "APEXSHOT_PREVIEW_DAEMON_NOTICE";

/// A line the preview prints when the card's actions ran before the final path
/// arrived, so the capture keeps the name its card already shows.
pub const PREVIEW_USED_SIGNAL: &str = "apexshot-preview:used";

/// `apexshot-preview:upload-notice\t<json>`: a finished upload's result for the
/// daemon to post as its notification. The JSON carries the share link, so the
/// line only ever goes to the daemon over the pipe, never through a process
/// argument or a log.
pub const PREVIEW_UPLOAD_NOTICE_SIGNAL: &str = "apexshot-preview:upload-notice";

/// Card state lines: `apexshot-preview:pinned\t0|1`,
/// `apexshot-preview:uploading\t0|1`, and the bare
/// `apexshot-preview:suspended` acknowledgement.
pub const PREVIEW_PINNED_SIGNAL: &str = "apexshot-preview:pinned";
pub const PREVIEW_UPLOADING_SIGNAL: &str = "apexshot-preview:uploading";
pub const PREVIEW_SUSPENDED_SIGNAL: &str = "apexshot-preview:suspended";

/// The card's window closed. The process can outlive it while a sign-in card
/// or an upload finishes, so the stack must not wait for the process to exit.
pub const PREVIEW_CLOSED_SIGNAL: &str = "apexshot-preview:closed";

/// A line the preview prints once the compositor has presented its first
/// frame. A card spawned during a capture shows itself hundreds of
/// milliseconds after the others resume, so the stack waits for this line
/// before bringing the older cards back.
pub const PREVIEW_SHOWN_SIGNAL: &str = "apexshot-preview:shown";

/// `apexshot-preview:room\t<n>`: how many cards fit on the card's display, as
/// the card measures it, for stacks whose display the daemon does not know.
pub const PREVIEW_ROOM_SIGNAL: &str = "apexshot-preview:room";

/// Daemon-to-card messages on the card's stdin.
pub const PREVIEW_CARD_SLOT: &str = "slot";
pub const PREVIEW_CARD_SUSPEND: &str = "suspend";
pub const PREVIEW_CARD_RESUME: &str = "resume";
pub const PREVIEW_CARD_DISMISS: &str = "dismiss";

/// `upload-notice\t0|1`: the daemon's answer to an upload notice, 1 when the
/// notification server accepted its `Notify` call. Anything else tells the card
/// to post the notification itself.
pub const PREVIEW_CARD_UPLOAD_NOTICE_RESULT: &str = "upload-notice";

pub fn should_use_direct_preview_launch() -> bool {
    kde_screenshot::is_kde_wayland_session()
}

pub fn should_use_direct_editor_launch() -> bool {
    false
}

fn unix_epoch_millis_now() -> Option<u128> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis())
}

/// Launch the floating preview in a separate process so it keeps an isolated
/// GTK application context. This preserves GNOME extension tracking and the
/// existing single-instance preview management in the daemon.
pub fn spawn_preview_subprocess(path: &Path) -> std::io::Result<Child> {
    spawn_preview_subprocess_on_display(path, None)
}

pub fn spawn_preview_subprocess_on_display(
    path: &Path,
    display: Option<CaptureDisplay>,
) -> std::io::Result<Child> {
    spawn_preview_subprocess_on_display_with_copy(path, display, None)
}

/// Like [`spawn_preview_subprocess_on_display`], with the card owning the
/// after-capture clipboard copy.
pub fn spawn_preview_subprocess_on_display_with_copy(
    path: &Path,
    display: Option<CaptureDisplay>,
    copy: Option<CardCopy>,
) -> std::io::Result<Child> {
    preview_command(path, display, copy).spawn()
}

/// Spawn a card with piped stdin/stdout for the stack protocol, without the
/// rename handshake.
pub fn spawn_preview_subprocess_piped_on_display(
    path: &Path,
    display: Option<CaptureDisplay>,
    copy: Option<CardCopy>,
) -> std::io::Result<Child> {
    let mut command = preview_command(path, display, copy);
    command
        .env(PREVIEW_NOTICE_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command.spawn()
}

/// Launch the preview with piped stdin/stdout so the daemon can hand it the
/// capture's final path after naming and hear back if its card was used first.
pub fn spawn_preview_subprocess_with_renames_on_display(
    path: &Path,
    display: Option<CaptureDisplay>,
) -> std::io::Result<Child> {
    spawn_preview_subprocess_with_renames_on_display_and_copy(path, display, None)
}

/// Like [`spawn_preview_subprocess_with_renames_on_display`], with the card
/// owning the after-capture clipboard copy.
pub fn spawn_preview_subprocess_with_renames_on_display_and_copy(
    path: &Path,
    display: Option<CaptureDisplay>,
    copy: Option<CardCopy>,
) -> std::io::Result<Child> {
    let mut command = preview_command(path, display, copy);
    command
        .env(PREVIEW_RENAMES_ENV, "1")
        .env(PREVIEW_NOTICE_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command.spawn()
}

#[derive(Clone, Copy)]
struct PreviewRendererEnvironment<'a> {
    gsk_renderer_set: bool,
    session_type: Option<&'a str>,
    wayland_display: Option<&'a str>,
    gdk_backend: Option<&'a str>,
    desktop: Option<&'a str>,
    gnome_setup_display: Option<&'a str>,
    flatpak: bool,
}

fn preview_gsk_renderer_from_env() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let session_type = std::env::var("XDG_SESSION_TYPE").ok();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let gdk_backend = std::env::var("GDK_BACKEND").ok();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let gnome_setup_display = std::env::var("GNOME_SETUP_DISPLAY").ok();
    preview_gsk_renderer_from(
        PreviewRendererEnvironment {
            gsk_renderer_set: std::env::var_os(GSK_RENDERER_ENV).is_some(),
            session_type: session_type.as_deref(),
            wayland_display: wayland_display.as_deref(),
            gdk_backend: gdk_backend.as_deref(),
            desktop: desktop.as_deref(),
            gnome_setup_display: gnome_setup_display.as_deref(),
            flatpak: crate::app_identity::portal_only(),
        },
        Path::new("/sys"),
    )
}

fn preview_gsk_renderer_from(
    environment: PreviewRendererEnvironment<'_>,
    sysfs_root: &Path,
) -> Option<&'static str> {
    if environment.gsk_renderer_set
        || environment.flatpak
        || !is_gnome_wayland(environment)
        || gdk_backend_prefers_x11(environment.gdk_backend)
        || !hybrid_intel_nvidia_suspended(sysfs_root)
    {
        return None;
    }
    Some("gl")
}

fn is_gnome_wayland(environment: PreviewRendererEnvironment<'_>) -> bool {
    let wayland = is_wayland_session(environment.session_type, environment.wayland_display);
    let gnome = environment.desktop.is_some_and(|value| {
        value
            .split([':', ';', ','])
            .any(|part| part.trim().eq_ignore_ascii_case("GNOME"))
    }) || environment
        .gnome_setup_display
        .is_some_and(|value| !value.trim().is_empty());
    wayland && gnome
}

fn is_wayland_session(session_type: Option<&str>, wayland_display: Option<&str>) -> bool {
    match session_type {
        Some(value) if value.eq_ignore_ascii_case("wayland") => true,
        Some(value) if value.eq_ignore_ascii_case("x11") => false,
        _ => wayland_display.is_some_and(|value| !value.trim().is_empty()),
    }
}

fn gdk_backend_prefers_x11(gdk_backend: Option<&str>) -> bool {
    gdk_backend
        .and_then(|value| {
            value
                .split(',')
                .map(str::trim)
                .find(|backend| !backend.is_empty())
        })
        .is_some_and(|backend| backend.eq_ignore_ascii_case("x11"))
}

fn hybrid_intel_nvidia_suspended(sysfs_root: &Path) -> bool {
    const INTEL_VENDOR: u32 = 0x8086;
    const NVIDIA_VENDOR: u32 = 0x10de;

    let Ok(entries) = std::fs::read_dir(sysfs_root.join("class/drm")) else {
        return false;
    };
    let mut intel = false;
    let mut nvidia = false;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(number) = name.strip_prefix("card") else {
            continue;
        };
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let device = entry.path().join("device");
        let Some(vendor) = read_drm_vendor(&device) else {
            return false;
        };
        match vendor {
            INTEL_VENDOR => intel = true,
            NVIDIA_VENDOR => {
                nvidia = true;
                let Ok(status) = std::fs::read_to_string(device.join("power/runtime_status"))
                else {
                    return false;
                };
                if status.trim() != "suspended" {
                    return false;
                }
            }
            _ => {}
        }
    }
    intel && nvidia
}

fn read_drm_vendor(device: &Path) -> Option<u32> {
    let raw = std::fs::read_to_string(device.join("vendor")).ok()?;
    let raw = raw.trim();
    let digits = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    u32::from_str_radix(digits, 16).ok()
}

fn preview_command(
    path: &Path,
    display: Option<CaptureDisplay>,
    copy: Option<CardCopy>,
) -> Command {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("apexshot"));
    let mut command = Command::new(&exe);
    command.arg("preview").arg(path);

    if let Some(renderer) = preview_gsk_renderer_from_env() {
        command.env(GSK_RENDERER_ENV, renderer);
    }

    if let Some(display) = display {
        command
            .env("APEXSHOT_PREVIEW_SCREEN_X", display.x.to_string())
            .env("APEXSHOT_PREVIEW_SCREEN_Y", display.y.to_string())
            .env("APEXSHOT_PREVIEW_SCREEN_WIDTH", display.width.to_string())
            .env("APEXSHOT_PREVIEW_SCREEN_HEIGHT", display.height.to_string());
    }

    if let Some(copy) = copy {
        command.env(PREVIEW_COPY_ENV, copy.to_env_value());
    }

    if std::env::var_os(PREVIEW_TIMING_ENV).is_some() {
        if let Some(start_ms) = unix_epoch_millis_now() {
            command.env(PREVIEW_PARENT_START_ENV, start_ms.to_string());
        }
    }

    command
}

/// Best-effort fallback if the preview subprocess cannot be started.
pub fn show_preview_direct(path: PathBuf) {
    if let Err(e) = show_capture_preview_overlay(path) {
        eprintln!("Warning: Failed to show capture preview overlay: {}", e);
    }
}

pub fn show_preview_direct_on_display(path: PathBuf, display: Option<CaptureDisplay>) {
    if let Err(e) = show_capture_preview_overlay_on_display(path, display) {
        eprintln!("Warning: Failed to show capture preview overlay: {}", e);
    }
}

pub fn launch_preview(path: &Path) -> std::io::Result<()> {
    if should_use_direct_preview_launch() {
        show_preview_direct(path.to_path_buf());
        Ok(())
    } else {
        spawn_preview_subprocess(path).map(|_| ())
    }
}

pub fn launch_preview_on_display(
    path: &Path,
    display: Option<CaptureDisplay>,
) -> std::io::Result<()> {
    if should_use_direct_preview_launch() {
        show_preview_direct_on_display(path.to_path_buf(), display);
        Ok(())
    } else {
        spawn_preview_subprocess_on_display(path, display).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_sysfs(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "apexshot-preview-renderer-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(root.join("class/drm")).unwrap();
        root
    }

    fn add_card(root: &Path, index: u32, vendor: u32, status: Option<&str>) {
        let device = root.join(format!("class/drm/card{index}/device"));
        std::fs::create_dir_all(&device).unwrap();
        std::fs::write(device.join("vendor"), format!("0x{vendor:04x}\n")).unwrap();
        if let Some(status) = status {
            let power = device.join("power");
            std::fs::create_dir_all(&power).unwrap();
            std::fs::write(power.join("runtime_status"), format!("{status}\n")).unwrap();
        }
    }

    fn environment<'a>(
        session_type: Option<&'a str>,
        wayland_display: Option<&'a str>,
        desktop: Option<&'a str>,
        gnome_setup_display: Option<&'a str>,
    ) -> PreviewRendererEnvironment<'a> {
        PreviewRendererEnvironment {
            gsk_renderer_set: false,
            session_type,
            wayland_display,
            gdk_backend: None,
            desktop,
            gnome_setup_display,
            flatpak: false,
        }
    }

    fn gnome_wayland(session_type: Option<&str>) -> PreviewRendererEnvironment<'_> {
        environment(session_type, Some("wayland-0"), Some("GNOME"), None)
    }

    fn cleanup(root: &Path) {
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn preview_renderer_selects_gl_for_suspended_hybrid_gpu() {
        let root = scratch_sysfs("suspended-hybrid");
        add_card(&root, 0, 0x8086, None);
        add_card(&root, 1, 0x10de, Some("suspended"));
        std::fs::create_dir_all(root.join("class/drm/card1-DP-1")).unwrap();
        std::fs::create_dir_all(root.join("class/drm/renderD128")).unwrap();
        std::fs::write(root.join("class/drm/version"), "drm 1.0\n").unwrap();

        assert_eq!(
            preview_gsk_renderer_from(
                environment(None, Some("wayland-0"), Some("ubuntu:GNOME"), None),
                &root,
            ),
            Some("gl")
        );
        cleanup(&root);
    }

    #[test]
    fn preview_renderer_respects_an_explicit_renderer() {
        let root = scratch_sysfs("explicit-renderer");
        add_card(&root, 0, 0x8086, None);
        add_card(&root, 1, 0x10de, Some("suspended"));
        let mut settings = gnome_wayland(None);
        settings.gsk_renderer_set = true;

        assert_eq!(preview_gsk_renderer_from(settings, &root), None);
        cleanup(&root);
    }

    #[test]
    fn preview_renderer_preserves_default_without_sysfs() {
        let root = std::env::temp_dir().join(format!(
            "apexshot-preview-renderer-missing-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ));

        assert_eq!(preview_gsk_renderer_from(gnome_wayland(None), &root), None);
    }

    #[test]
    fn preview_renderer_accepts_both_vendor_orders() {
        let intel_first = scratch_sysfs("intel-first");
        add_card(&intel_first, 0, 0x8086, None);
        add_card(&intel_first, 1, 0x10de, Some("suspended"));
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(None), &intel_first),
            Some("gl")
        );
        cleanup(&intel_first);

        let nvidia_first = scratch_sysfs("nvidia-first");
        add_card(&nvidia_first, 0, 0x10de, Some("suspended"));
        add_card(&nvidia_first, 1, 0x8086, None);
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(None), &nvidia_first),
            Some("gl")
        );
        cleanup(&nvidia_first);
    }

    #[test]
    fn preview_renderer_ignores_active_or_unreadable_nvidia() {
        let active = scratch_sysfs("nvidia-active");
        add_card(&active, 0, 0x8086, None);
        add_card(&active, 1, 0x10de, Some("active"));
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(None), &active),
            None
        );
        cleanup(&active);

        let unreadable = scratch_sysfs("nvidia-unreadable");
        add_card(&unreadable, 0, 0x8086, None);
        add_card(&unreadable, 1, 0x10de, None);
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(None), &unreadable),
            None
        );
        cleanup(&unreadable);
    }

    #[test]
    fn preview_renderer_requires_gnome_wayland() {
        let root = scratch_sysfs("desktops");
        add_card(&root, 0, 0x8086, None);
        add_card(&root, 1, 0x10de, Some("suspended"));

        assert_eq!(
            preview_gsk_renderer_from(
                environment(None, Some("wayland-0"), Some("KDE"), None),
                &root,
            ),
            None
        );
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(Some("x11")), &root),
            None
        );
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(Some("X11")), &root),
            None
        );
        assert_eq!(
            preview_gsk_renderer_from(environment(None, None, Some("GNOME"), None), &root),
            None
        );
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(Some("wayland")), &root),
            Some("gl")
        );
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(Some("WaYlAnD")), &root),
            Some("gl")
        );
        assert_eq!(
            preview_gsk_renderer_from(
                environment(None, Some("wayland-0"), None, Some(":0")),
                &root,
            ),
            Some("gl")
        );
        assert_eq!(
            preview_gsk_renderer_from(environment(None, Some("wayland-0"), None, None), &root),
            None
        );
        let mut flatpak = gnome_wayland(None);
        flatpak.flatpak = true;
        assert_eq!(preview_gsk_renderer_from(flatpak, &root), None);
        cleanup(&root);
    }

    #[test]
    fn preview_renderer_respects_x11_gdk_backend() {
        let root = scratch_sysfs("gdk-backend");
        add_card(&root, 0, 0x8086, None);
        add_card(&root, 1, 0x10de, Some("suspended"));

        let mut settings = gnome_wayland(None);
        for backend in ["x11", "X11", "x11,wayland"] {
            settings.gdk_backend = Some(backend);
            assert_eq!(preview_gsk_renderer_from(settings, &root), None);
        }
        for backend in ["wayland", "wayland,x11", ""] {
            settings.gdk_backend = Some(backend);
            assert_eq!(preview_gsk_renderer_from(settings, &root), Some("gl"));
        }
        cleanup(&root);
    }

    #[test]
    fn preview_renderer_requires_both_gpu_vendors() {
        let intel_only = scratch_sysfs("intel-only");
        add_card(&intel_only, 0, 0x8086, None);
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(None), &intel_only),
            None
        );
        cleanup(&intel_only);

        let nvidia_only = scratch_sysfs("nvidia-only");
        add_card(&nvidia_only, 0, 0x10de, Some("suspended"));
        assert_eq!(
            preview_gsk_renderer_from(gnome_wayland(None), &nvidia_only),
            None
        );
        cleanup(&nvidia_only);
    }
}
