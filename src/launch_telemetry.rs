//! Window-mapping confirmation for installer-launched desktop sessions.
//!
//! A new installer passes a scoped attempt id plus the installer script and
//! version through the environment. [`capture_launch_context`] consumes that
//! environment at the very start of the process, before any thread or child
//! exists. When the first GTK window of this process actually maps,
//! [`watch_window_map`] reports `launch_window_shown` with that attempt id. A
//! map signal is evidence that GTK mapped the window; it is not proof that the
//! compositor made it visible, so no stronger claim is made.
//!
//! Old binaries ignore the environment, and a single-instance handoff leaves
//! this process without a mapped window, so both cases stay unknown and send
//! nothing. No window, no context, or telemetry opt-out all send nothing.

use crate::config::{load_config, AppConfig};
use crate::usage_telemetry;
use gtk4::prelude::*;
use serde::Serialize;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const DEFAULT_URL: &str = "https://apexshot.org/api/download-telemetry";
const EVENT: &str = "launch_window_shown";
const CHANNEL: &str = "install";
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);

/// Which window mapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchWindow {
    Onboarding,
    Settings,
}

impl LaunchWindow {
    fn status(self) -> &'static str {
        match self {
            Self::Onboarding => "onboarding",
            Self::Settings => "settings",
        }
    }
}

/// The scoped context the installer handed to this process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaunchAttempt {
    attempt_id: String,
    script: String,
    version: String,
}

#[derive(Debug, Serialize)]
struct LaunchPayload {
    event: &'static str,
    script: String,
    distro: String,
    channel: &'static str,
    version: String,
    asset_type: &'static str,
    asset_name: &'static str,
    status: &'static str,
    size_bytes: u64,
    install_id: Option<String>,
    attempt_id: String,
}

/// Proof that a window reached the screen in this process: a GTK `map`, or a
/// Rune window's first frame. Only this module can construct it, so a launch
/// event cannot be sent before either.
pub(crate) struct WindowMapped(());

fn pending_launch_attempt() -> &'static Mutex<Option<LaunchAttempt>> {
    static PENDING: OnceLock<Mutex<Option<LaunchAttempt>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(None))
}

/// Take the installer context before the process starts any threads or child
/// processes, then remove it from the environment so no child inherits it.
///
/// Call this once, first thing in `main`. The context stays process-local until
/// a window maps, so an agent, MCP server, daemon, or failed single-instance
/// handoff leaves it unused and reports nothing.
pub fn capture_launch_context() {
    let attempt = launch_attempt_from_env();
    clear_launch_context_env();
    if let Ok(mut pending) = pending_launch_attempt().lock() {
        *pending = attempt;
    }
}

fn take_launch_attempt() -> Option<LaunchAttempt> {
    pending_launch_attempt()
        .lock()
        .ok()
        .and_then(|mut pending| pending.take())
}

/// Report this process's first mapped window for an installer launch.
///
/// Requires [`WindowMapped`], which only the map handler below creates. The
/// report runs on a detached thread so a slow endpoint never blocks the UI.
pub(crate) fn report_launch_window_shown(window: LaunchWindow, mapped: WindowMapped) {
    let WindowMapped(()) = mapped;
    let Some(attempt) = take_launch_attempt() else {
        return;
    };
    let config = load_config().sanitized();
    if !should_report_with(&config, &attempt) {
        return;
    }

    let payload = LaunchPayload {
        event: EVENT,
        script: attempt.script,
        distro: usage_telemetry::detect_distro_label(),
        channel: CHANNEL,
        version: attempt.version,
        asset_type: "",
        asset_name: "",
        status: window.status(),
        size_bytes: 0,
        install_id: usage_telemetry::ensure_install_id(),
        attempt_id: attempt.attempt_id,
    };
    std::thread::Builder::new()
        .name("apexshot-launch-telemetry".into())
        .spawn(move || post(&payload))
        .ok();
}

/// Attach a one-shot map confirmation to a window. Re-mapping a window does
/// not send another event.
pub(crate) fn watch_window_map(window: &gtk4::ApplicationWindow, kind: LaunchWindow) {
    let reported = Rc::new(Cell::new(false));
    window.connect_map(move |_| {
        if reported.replace(true) {
            return;
        }
        report_launch_window_shown(kind, WindowMapped(()));
    });
}

/// The Rune backend's counterpart of [`watch_window_map`], for its first-frame
/// hook. The attempt is taken once, so later calls send nothing.
#[cfg(any(feature = "rune-settings", feature = "rune-onboarding"))]
pub(crate) fn report_rune_window_shown(window: LaunchWindow) {
    report_launch_window_shown(window, WindowMapped(()));
}

fn should_report_with(config: &AppConfig, attempt: &LaunchAttempt) -> bool {
    usage_telemetry::telemetry_enabled(config) && canonical_uuid(&attempt.attempt_id).is_some()
}

fn clear_launch_context_env() {
    for name in [
        "APEXSHOT_LAUNCH_ATTEMPT_ID",
        "APEXSHOT_LAUNCH_SCRIPT",
        "APEXSHOT_LAUNCH_VERSION",
    ] {
        std::env::remove_var(name);
    }
}

fn launch_attempt_from_env() -> Option<LaunchAttempt> {
    let attempt_id = std::env::var("APEXSHOT_LAUNCH_ATTEMPT_ID").ok()?;
    let script = std::env::var("APEXSHOT_LAUNCH_SCRIPT").ok();
    let version = std::env::var("APEXSHOT_LAUNCH_VERSION").ok();
    parse_launch_attempt(Some(&attempt_id), script.as_deref(), version.as_deref())
}

fn parse_launch_attempt(
    attempt_id: Option<&str>,
    script: Option<&str>,
    version: Option<&str>,
) -> Option<LaunchAttempt> {
    let attempt_id = canonical_uuid(attempt_id?)?;
    Some(LaunchAttempt {
        attempt_id,
        script: safe_label(script, "desktop-launch", |c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
        }),
        version: safe_label(version, "unknown", |c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-')
        }),
    })
}

fn canonical_uuid(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    if value.len() != 36 {
        return None;
    }
    for (index, character) in value.chars().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            if character != '-' {
                return None;
            }
        } else if !character.is_ascii_hexdigit() {
            return None;
        }
    }
    Some(value)
}

fn safe_label(
    value: Option<&str>,
    fallback: &'static str,
    allowed: impl Fn(char) -> bool,
) -> String {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return fallback.to_string();
    };
    if value.len() > 32 || !value.chars().all(allowed) {
        return fallback.to_string();
    }
    value.to_string()
}

fn endpoint() -> String {
    std::env::var("APEXSHOT_TELEMETRY_URL")
        .ok()
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty() && !url.contains("usage-telemetry"))
        .unwrap_or_else(|| DEFAULT_URL.to_string())
}

fn post(payload: &LaunchPayload) {
    let _ = ureq::AgentBuilder::new()
        .timeout(HTTP_TIMEOUT)
        .user_agent(&format!(
            "ApexShotLaunchTelemetry/{}",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .post(&endpoint())
        .set("Content-Type", "application/json")
        .send_json(payload);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const ID: &str = "2f0c1b9e-7d6a-4c3b-8a21-0e9f5d4c2b11";
    // Environment-mutating cases run in a fresh test-binary child. The parent
    // test process never changes its own environment, so parallel tests in
    // other modules cannot observe a transient value.
    const CHILD_MARKER: &str = "APEXSHOT_LAUNCH_TELEMETRY_TEST_CHILD";
    const ISOLATED_ENV: &[&str] = &[
        "APEXSHOT_LAUNCH_ATTEMPT_ID",
        "APEXSHOT_LAUNCH_SCRIPT",
        "APEXSHOT_LAUNCH_VERSION",
        "APEXSHOT_TELEMETRY",
        "APEXSHOT_TELEMETRY_URL",
    ];

    fn in_isolated_child() -> bool {
        std::env::var_os(CHILD_MARKER).is_some()
    }

    fn run_isolated(test: &str, set: &[(&str, &str)]) -> std::process::Output {
        let mut command =
            std::process::Command::new(std::env::current_exe().expect("test binary path"));
        command
            .arg("--test-threads=1")
            .arg("--exact")
            .arg(format!("launch_telemetry::tests::{test}"))
            .env(CHILD_MARKER, "1");
        for &name in ISOLATED_ENV {
            command.env_remove(name);
        }
        for &(name, value) in set {
            command.env(name, value);
        }
        command.output().expect("run isolated test")
    }

    fn assert_isolated(test: &str, set: &[(&str, &str)]) {
        let output = run_isolated(test, set);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "isolated `{test}` failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            stdout.contains(test),
            "isolated `{test}` did not run\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }

    fn attempt() -> LaunchAttempt {
        LaunchAttempt {
            attempt_id: ID.to_string(),
            script: "ubuntu-install".to_string(),
            version: "v9.9.9".to_string(),
        }
    }

    fn reset_launch_state() {
        clear_launch_context_env();
        if let Ok(mut pending) = pending_launch_attempt().lock() {
            *pending = None;
        }
    }

    #[test]
    fn accepts_a_canonical_attempt_uuid() {
        assert_eq!(
            parse_launch_attempt(Some(ID), Some("fedora-install"), Some("v1.2.3")),
            Some(LaunchAttempt {
                attempt_id: ID.to_string(),
                script: "fedora-install".to_string(),
                version: "v1.2.3".to_string(),
            })
        );
    }

    #[test]
    fn rejects_malformed_attempt_ids() {
        for value in [
            "",
            "not-a-uuid",
            "2f0c1b9e7d6a4c3b8a210e9f5d4c2b11",
            "2f0c1b9e-7d6a-4c3b-8a21-0e9f5d4c2b1z",
            "2f0c1b9e-7d6a-4c3b-8a21-0e9f5d4c2b111",
        ] {
            assert_eq!(parse_launch_attempt(Some(value), None, None), None);
        }
    }

    #[test]
    fn default_telemetry_setting_matches_the_app_default() {
        assert_eq!(
            AppConfig::default().telemetry_enabled,
            !cfg!(feature = "flatpak")
        );
    }

    #[test]
    fn old_binaries_and_missing_context_report_nothing() {
        assert_eq!(
            parse_launch_attempt(None, Some("ubuntu-install"), None),
            None
        );
    }

    #[test]
    fn unsafe_script_and_version_fall_back_to_safe_labels() {
        let parsed =
            parse_launch_attempt(Some(ID), Some("/tmp/evil script"), Some("v1/../../secret"))
                .unwrap();
        assert_eq!(parsed.script, "desktop-launch");
        assert_eq!(parsed.version, "unknown");
    }

    #[test]
    fn context_environment_is_optional_and_scoped() {
        if in_isolated_child() {
            return context_environment_is_optional_and_scoped_body();
        }
        assert_isolated("context_environment_is_optional_and_scoped", &[]);
    }

    fn context_environment_is_optional_and_scoped_body() {
        reset_launch_state();
        assert_eq!(launch_attempt_from_env(), None);

        std::env::set_var("APEXSHOT_LAUNCH_ATTEMPT_ID", ID);
        std::env::set_var("APEXSHOT_LAUNCH_SCRIPT", "arch-install");
        std::env::set_var("APEXSHOT_LAUNCH_VERSION", "v9.9.9");
        assert_eq!(
            launch_attempt_from_env(),
            Some(LaunchAttempt {
                attempt_id: ID.to_string(),
                script: "arch-install".to_string(),
                version: "v9.9.9".to_string(),
            })
        );

        reset_launch_state();
    }

    #[test]
    fn capture_stores_context_once_and_removes_it_from_the_environment() {
        if in_isolated_child() {
            return capture_stores_context_once_and_removes_it_from_the_environment_body();
        }
        assert_isolated(
            "capture_stores_context_once_and_removes_it_from_the_environment",
            &[("APEXSHOT_TELEMETRY_URL", "https://example.invalid/api")],
        );
    }

    fn capture_stores_context_once_and_removes_it_from_the_environment_body() {
        reset_launch_state();
        std::env::set_var("APEXSHOT_LAUNCH_ATTEMPT_ID", ID);
        std::env::set_var("APEXSHOT_LAUNCH_SCRIPT", "ubuntu-install");
        std::env::set_var("APEXSHOT_LAUNCH_VERSION", "v9.9.9");

        capture_launch_context();

        assert_eq!(std::env::var("APEXSHOT_LAUNCH_ATTEMPT_ID").ok(), None);
        assert_eq!(std::env::var("APEXSHOT_LAUNCH_SCRIPT").ok(), None);
        assert_eq!(std::env::var("APEXSHOT_LAUNCH_VERSION").ok(), None);
        assert_eq!(
            std::env::var("APEXSHOT_TELEMETRY_URL").ok().as_deref(),
            Some("https://example.invalid/api")
        );
        assert_eq!(take_launch_attempt(), Some(attempt()));
        assert_eq!(take_launch_attempt(), None);
        reset_launch_state();
    }

    #[test]
    fn captured_context_is_not_inherited_by_a_child_started_before_a_map() {
        if in_isolated_child() {
            return captured_context_is_not_inherited_by_a_child_started_before_a_map_body();
        }
        assert_isolated(
            "captured_context_is_not_inherited_by_a_child_started_before_a_map",
            &[],
        );
    }

    fn captured_context_is_not_inherited_by_a_child_started_before_a_map_body() {
        reset_launch_state();
        std::env::set_var("APEXSHOT_LAUNCH_ATTEMPT_ID", ID);
        std::env::set_var("APEXSHOT_LAUNCH_SCRIPT", "ubuntu-install");
        capture_launch_context();
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg("printf '%s' \"${APEXSHOT_LAUNCH_ATTEMPT_ID-unset}\"")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "unset");
        reset_launch_state();
    }

    #[test]
    fn capture_without_context_stores_nothing() {
        if in_isolated_child() {
            return capture_without_context_stores_nothing_body();
        }
        assert_isolated("capture_without_context_stores_nothing", &[]);
    }

    fn capture_without_context_stores_nothing_body() {
        reset_launch_state();
        capture_launch_context();
        assert_eq!(take_launch_attempt(), None);
        reset_launch_state();
    }

    #[test]
    fn endpoint_uses_the_override_and_ignores_empty_or_wrong_endpoints() {
        if in_isolated_child() {
            return endpoint_uses_the_override_and_ignores_empty_or_wrong_endpoints_body();
        }
        assert_isolated(
            "endpoint_uses_the_override_and_ignores_empty_or_wrong_endpoints",
            &[],
        );
    }

    fn endpoint_uses_the_override_and_ignores_empty_or_wrong_endpoints_body() {
        std::env::set_var("APEXSHOT_TELEMETRY_URL", "https://example.invalid/launch");
        assert_eq!(endpoint(), "https://example.invalid/launch");
        std::env::set_var("APEXSHOT_TELEMETRY_URL", "  ");
        assert_eq!(endpoint(), DEFAULT_URL);
        std::env::set_var(
            "APEXSHOT_TELEMETRY_URL",
            "https://example.invalid/api/usage-telemetry",
        );
        assert_eq!(endpoint(), DEFAULT_URL);
        std::env::remove_var("APEXSHOT_TELEMETRY_URL");
        assert_eq!(endpoint(), DEFAULT_URL);
    }

    #[test]
    fn confirmation_is_disabled_by_the_telemetry_setting() {
        let config = AppConfig {
            telemetry_enabled: false,
            ..AppConfig::default()
        };
        assert!(!should_report_with(&config, &attempt()));
    }

    #[test]
    fn confirmation_without_context_is_not_enabled() {
        assert_eq!(parse_launch_attempt(None, None, None), None);
        assert_eq!(parse_launch_attempt(Some(""), None, None), None);
    }

    #[test]
    fn payload_names_the_installer_attempt_and_window() {
        let payload = LaunchPayload {
            event: EVENT,
            script: attempt().script,
            distro: "ubuntu:24.04".to_string(),
            channel: CHANNEL,
            version: attempt().version,
            asset_type: "",
            asset_name: "",
            status: LaunchWindow::Onboarding.status(),
            size_bytes: 0,
            install_id: Some(ID.to_string()),
            attempt_id: ID.to_string(),
        };
        assert_eq!(payload.event, "launch_window_shown");
        assert_eq!(payload.status, "onboarding");
        assert_eq!(payload.attempt_id, ID);
        assert_eq!(payload.script, "ubuntu-install");
        assert_eq!(payload.version, "v9.9.9");
        assert_eq!(payload.status, LaunchWindow::Onboarding.status());
    }

    #[test]
    fn settings_and_onboarding_have_distinct_statuses() {
        assert_eq!(LaunchWindow::Onboarding.status(), "onboarding");
        assert_eq!(LaunchWindow::Settings.status(), "settings");
    }
}
