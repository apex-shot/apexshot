//! What the Usage page reads from the account and how a request for it is
//! tracked. No widgets: both Settings windows, on Linux and Windows, use it.

use crate::cloud::usage::UsageSnapshot;
use crate::config::{resolve_cloud_backend_url, AppConfig};
use crate::i18n::{t, tfmt};

pub(super) const BILLING_URL: &str = "https://apexshot.org/dashboard/settings/billing";

pub(super) struct Readings {
    pub(super) email: String,
    pub(super) plan: String,
    pub(super) storage_used: String,
    pub(super) storage_available: String,
    pub(super) storage_fraction: f64,
    pub(super) uploads: String,
    pub(super) uploads_fraction: Option<f64>,
    pub(super) retention: String,
}

pub(super) fn session_key(config: &AppConfig) -> (String, String) {
    (
        config.cloud_api_token.clone(),
        resolve_cloud_backend_url(config),
    )
}

pub(super) fn remaining(used: i64, limit: i64) -> i64 {
    limit.saturating_sub(used).max(0)
}

pub(super) fn bar_fraction(value: i64, limit: i64) -> f64 {
    if limit <= 0 {
        0.0
    } else {
        (value as f64 / limit as f64).clamp(0.0, 1.0)
    }
}

pub(super) fn uploads_reading(used: i64, max: i64) -> (String, Option<f64>) {
    if max < 0 {
        (format!("{used} · {}", t("Unlimited")), None)
    } else {
        (
            tfmt(
                "{used} of {limit}",
                &[("used", &used.to_string()), ("limit", &max.to_string())],
            ),
            Some(bar_fraction(used, max)),
        )
    }
}

pub(super) fn format_bytes(bytes: i64) -> String {
    let mut value = bytes.max(0) as f64;
    let mut unit = "B";
    for next in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit == "B" || value >= 100.0 || value.fract() == 0.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

impl Readings {
    pub(super) fn of(snapshot: &UsageSnapshot) -> Self {
        let used = snapshot.usage.storage_bytes;
        let limit = snapshot.limits.max_storage_bytes;
        let (uploads, uploads_fraction) =
            uploads_reading(snapshot.usage.uploads, snapshot.limits.max_uploads);
        Self {
            email: if snapshot.email.trim().is_empty() {
                t("Connected")
            } else {
                snapshot.email.clone()
            },
            plan: if snapshot.tier.trim().is_empty() {
                t("Plan unavailable")
            } else {
                tfmt("{plan} plan", &[("plan", &capitalize(&snapshot.tier))])
            },
            storage_used: tfmt(
                "{used} of {limit}",
                &[
                    ("used", &format_bytes(used)),
                    ("limit", &format_bytes(limit)),
                ],
            ),
            storage_available: format_bytes(remaining(used, limit)),
            storage_fraction: bar_fraction(used, limit),
            uploads,
            uploads_fraction,
            retention: match snapshot.limits.retention_days {
                days if days > 0 => tfmt("{days} days", &[("days", &days.to_string())]),
                _ => t("Not set"),
            },
        }
    }
}

#[derive(Default)]
pub(super) struct RequestState {
    pub(super) generation: u64,
    pub(super) active: bool,
    pub(super) session: (String, String),
}

impl RequestState {
    pub(super) fn begin(&mut self, session: (String, String)) -> Option<u64> {
        if self.active && self.session == session {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.active = true;
        self.session = session;
        Some(self.generation)
    }

    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.active = false;
    }

    pub(super) fn complete(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.active = false;
        true
    }
}
