//! Desktop notifications.
//!
//! Ubuntu/GNOME keeps the pre-746a922 `notify-send` path because D-Bus `Notify`
//! can return success from background daemons without showing a banner. KDE /
//! Plasma keeps the Fedora fix: D-Bus first, then `notify-send` fallback.

use std::collections::HashMap;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use zbus::zvariant::Value;

const DEFAULT_TIMEOUT_MS: i32 = 8_000;

/// Freedesktop notification urgency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

/// Show a desktop notification with ApexShot branding (normal urgency).
pub fn desktop_notification(summary: &str, body: &str) {
    let _ = desktop_notification_with_options(summary, body, Urgency::Normal, 0);
}

/// Important user-facing feedback (uploads, config missing, errors).
pub fn desktop_notification_important(summary: &str, body: &str) {
    let _ = desktop_notification_with_options(summary, body, Urgency::Critical, 0);
}

/// Post a notification over D-Bus only, with the body sent over IPC.
///
/// Use this for a private share link: unlike the `notify-send` path, the body
/// never becomes a process argument that other local users can read. Returns
/// whether the notification server accepted the call; there is deliberately no
/// `notify-send` fallback here.
pub fn desktop_notification_dbus(summary: &str, body: &str, urgency: Urgency) -> bool {
    if summary.is_empty() && body.is_empty() {
        return false;
    }
    notify_via_dbus(summary, body, urgency, 0).is_ok()
}

/// Replace a previous notification where the backend supports it.
pub fn desktop_notification_replace(replaces_id: u32, summary: &str, body: &str) -> u32 {
    // Upload results use this path. Critical notifications intentionally stay
    // open on GNOME, so use normal urgency for transient completion feedback.
    desktop_notification_with_options(summary, body, Urgency::Normal, replaces_id).unwrap_or(0)
}

pub fn desktop_notification_with_options(
    summary: &str,
    body: &str,
    urgency: Urgency,
    replaces_id: u32,
) -> Option<u32> {
    if summary.is_empty() && body.is_empty() {
        return None;
    }

    if tokio::runtime::Handle::try_current().is_ok() {
        let summary = summary.to_string();
        let body = body.to_string();
        return crate::utils::run_off_tokio(move || {
            desktop_notification_with_options_inner(&summary, &body, urgency, replaces_id)
        });
    }

    desktop_notification_with_options_inner(summary, body, urgency, replaces_id)
}

fn desktop_notification_with_options_inner(
    summary: &str,
    body: &str,
    urgency: Urgency,
    replaces_id: u32,
) -> Option<u32> {
    // Flatpak: D-Bus Notifications only — never shell out to notify-send.
    let force_dbus = crate::app_identity::portal_only() || prefer_dbus_primary();

    if force_dbus {
        match notify_via_dbus(summary, body, urgency, replaces_id) {
            Ok(id) => return Some(id),
            Err(dbus_err) if crate::app_identity::portal_only() => {
                eprintln!("[notify] Failed via D-Bus ({dbus_err})");
                return None;
            }
            Err(dbus_err) => match notify_via_notify_send(summary, body, urgency) {
                Ok(()) => return None,
                Err(cli_err) => {
                    eprintln!("[notify] Failed via D-Bus ({dbus_err}) and notify-send ({cli_err})");
                    return None;
                }
            },
        }
    }

    match notify_via_notify_send(summary, body, urgency) {
        Ok(()) => None,
        Err(cli_err) => match notify_via_dbus(summary, body, urgency, replaces_id) {
            Ok(id) => Some(id),
            Err(dbus_err) => {
                eprintln!("[notify] Failed via notify-send ({cli_err}) and D-Bus ({dbus_err})");
                None
            }
        },
    }
}

fn prefer_dbus_primary() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let session = std::env::var("XDG_SESSION_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let desktop_session = std::env::var("DESKTOP_SESSION")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let combined = format!("{desktop};{session};{desktop_session}");
    combined.contains("kde") || combined.contains("plasma")
}

fn app_name() -> &'static str {
    crate::app_identity::app_name()
}

fn app_icon() -> &'static str {
    if crate::app_identity::is_dev()
        || std::path::Path::new("/usr/share/icons/hicolor/scalable/apps/apexshot.svg").exists()
        || std::path::Path::new("/usr/share/pixmaps/apexshot.svg").exists()
    {
        "apexshot"
    } else {
        crate::app_identity::icon_name()
    }
}

fn desktop_entry() -> &'static str {
    crate::app_identity::app_id()
}

fn urgency_byte(urgency: Urgency) -> u8 {
    match urgency {
        Urgency::Low => 0,
        Urgency::Normal => 1,
        Urgency::Critical => 2,
    }
}

fn urgency_flag(urgency: Urgency) -> &'static str {
    match urgency {
        Urgency::Low => "low",
        Urgency::Normal => "normal",
        Urgency::Critical => "critical",
    }
}

/// The session connection every notification call reuses.
///
/// The notification server ties a notification to the bus name of the process
/// that posted it, and drops the whole notification when that name leaves the
/// bus. A connection opened per call is closed as the call returns, so the
/// banner would disappear moments after it appeared; this one lives as long as
/// the process does.
fn notification_connection() -> &'static Mutex<Option<zbus::blocking::Connection>> {
    static SLOT: OnceLock<Mutex<Option<zbus::blocking::Connection>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn notify_via_dbus(
    summary: &str,
    body: &str,
    urgency: Urgency,
    replaces_id: u32,
) -> Result<u32, String> {
    let mut slot = notification_connection()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if slot.is_none() {
        *slot = Some(zbus::blocking::Connection::session().map_err(|e| e.to_string())?);
    }
    let first = send_notify(
        slot.as_ref().expect("the connection was just opened"),
        summary,
        body,
        urgency,
        replaces_id,
    );
    match first {
        Ok(id) => Ok(id),
        Err(first_error) => {
            // One reconnect covers a session bus that restarted or a
            // connection the server closed; a real refusal fails again here.
            *slot = None;
            let connection = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
            let retried = send_notify(&connection, summary, body, urgency, replaces_id);
            if retried.is_ok() {
                *slot = Some(connection);
            }
            retried.map_err(|retry_error| format!("{first_error}; retried once: {retry_error}"))
        }
    }
}

fn send_notify(
    conn: &zbus::blocking::Connection,
    summary: &str,
    body: &str,
    urgency: Urgency,
    replaces_id: u32,
) -> Result<u32, String> {
    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("desktop-entry", Value::from(desktop_entry()));
    hints.insert("urgency", Value::U8(urgency_byte(urgency)));
    hints.insert("suppress-sound", Value::Bool(false));

    let reply = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                app_name(),
                replaces_id,
                app_icon(),
                summary,
                body,
                &[] as &[&str],
                hints,
                DEFAULT_TIMEOUT_MS,
            ),
        )
        .map_err(|e| e.to_string())?;

    reply.body().deserialize().map_err(|e| e.to_string())
}

fn notify_via_notify_send(summary: &str, body: &str, urgency: Urgency) -> Result<(), String> {
    if let Some(msg) = crate::app_identity::host_escape_blocked("notify-send") {
        return Err(msg);
    }
    let mut cmd = Command::new("notify-send");
    cmd.arg("-a")
        .arg(app_name())
        .arg("-i")
        .arg(app_icon())
        .arg("-u")
        .arg(urgency_flag(urgency))
        .arg("-t")
        .arg(DEFAULT_TIMEOUT_MS.to_string())
        .arg(summary);

    if !body.is_empty() {
        cmd.arg(body);
    }

    let status = cmd
        .status()
        .map_err(|e| format!("failed to run notify-send: {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("notify-send exited with {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_is_nonempty() {
        assert!(!app_name().is_empty());
    }

    #[test]
    fn desktop_entry_matches_app_id() {
        assert_eq!(desktop_entry(), crate::app_identity::app_id());
    }

    #[test]
    fn empty_notification_is_noop() {
        desktop_notification("", "");
        assert!(desktop_notification_with_options("", "", Urgency::Normal, 0).is_none());
    }

    #[test]
    fn desktop_notification_inside_tokio_does_not_panic() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            desktop_notification("ApexShot test", "nested-runtime guard");
        });
    }

    #[test]
    fn urgency_values_match_freedesktop() {
        assert_eq!(urgency_byte(Urgency::Low), 0);
        assert_eq!(urgency_byte(Urgency::Normal), 1);
        assert_eq!(urgency_byte(Urgency::Critical), 2);
    }

    #[test]
    fn dbus_primary_detection_is_callable() {
        let _ = prefer_dbus_primary();
    }

    #[test]
    fn smoke_send_notification_when_requested() {
        if std::env::var_os("APEXSHOT_NOTIFY_SMOKE").is_none() {
            return;
        }
        assert!(
            notify_via_notify_send(
                "ApexShot notification test",
                "If you see this popup, notify-send works on this session.",
                Urgency::Critical,
            )
            .is_ok(),
            "notify-send should succeed when a notification daemon is running"
        );
    }
}
