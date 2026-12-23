//! No-op GNOME Shell integration for the Windows build.

/// Emit a tracked-window event on the session D-Bus. Windows has no session
/// D-Bus, so this does nothing.
pub fn emit_tracked_window_opened(
    tracked_id: &str,
    pid: u32,
    title: &str,
    role: &str,
    namespace: &str,
) {
    let _ = (tracked_id, pid, title, role, namespace);
}

/// Emit `TrackedWindowClosed(tracked_id)` on the session D-Bus. Windows has no
/// session D-Bus, so this does nothing.
pub fn emit_tracked_window_closed(tracked_id: &str) {
    let _ = tracked_id;
}
