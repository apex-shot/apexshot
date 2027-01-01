use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use thiserror::Error;

use crate::capture::editor::image_transform::StaticImageTransform;
use crate::i18n::{t, tfmt};
use crate::recording::editor::model::{VideoEditState, ZoomCameraSettings, ZoomClip};

const KEY_ID: &str = "studio-v1";
const PRODUCT: &str = "apexshot-studio";
const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// Schema 1 licences carry no device binding. Those issued before this
/// instant (2026-11-23T00:00:00Z) stay valid everywhere; the service issues
/// only device-bound schema 2 licences from then on, so a later schema 1
/// token is refused.
const UNBOUND_SCHEMA_ISSUED_BEFORE: i64 = 1_795_392_000;
/// A schema 3 lease may not run longer than 31 days, so a malformed or
/// mistakenly long lease cannot silently outlive its renewal window.
const MAX_LEASE_SECONDS: i64 = 31 * 24 * 60 * 60;
/// The one official endpoint that may receive a stored entitlement for
/// renewal. It is deliberately not configurable.
const RENEWAL_URL: &str = "https://api.apexshot.org/v1/studio/renew";
const RENEWAL_TIMEOUT: Duration = Duration::from_secs(5);
/// A schema 3 lease renews once it has seven days or less left.
const RENEWAL_WINDOW_SECONDS: i64 = 7 * 24 * 60 * 60;
/// Automatic and manual attempts share this minimum spacing across processes.
const RENEWAL_RETRY_SECONDS: i64 = 60 * 60;
const RENEWAL_STATE_FILE: &str = "renewal-attempt.json";
const IDENTITY_EPSILON: f64 = 1e-7;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
std::thread_local! {
    static TEST_ENTITLEMENT_PATH_OVERRIDE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    static TEST_DEFAULT_ENTITLEMENT_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    static TEST_NOW_OVERRIDE: std::cell::RefCell<Option<i64>> = const { std::cell::RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StudioCapabilities {
    pub motion_export: bool,
    pub static_presentation: bool,
    pub advanced_zoom: bool,
    pub image_upscale: bool,
    /// Still-image frame styles, borders, scene shadows and custom watermarks.
    pub studio_style: bool,
    /// On-screen keystroke captions baked into a recording.
    pub keystroke_captions: bool,
    /// The camera person cut out of the webcam and set on the screen.
    pub camera_cutout: bool,
    /// Opaque source-time masks baked into a recording.
    pub video_redaction: bool,
}

impl StudioCapabilities {
    pub fn requires_studio(self) -> bool {
        self.motion_export
            || self.static_presentation
            || self.advanced_zoom
            || self.image_upscale
            || self.studio_style
            || self.keystroke_captions
            || self.camera_cutout
            || self.video_redaction
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioStatus {
    ConfigurationUnavailable,
    NotActivated,
    InvalidEntitlement,
    /// A device-bound licence issued to a different machine, or a schema 1
    /// licence issued after device binding became mandatory.
    DeviceMismatch,
    /// A schema 3 licence whose signed lease has run out. Renewing does not
    /// require another purchase.
    RenewalRequired,
    Active {
        updates_until: i64,
    },
    UpdateAccessEnded {
        updates_until: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioUpdateCoverage {
    Included,
    NotIncluded,
    Unknown,
    NotApplicable,
}

impl StudioStatus {
    pub fn message(self) -> String {
        match self {
            Self::ConfigurationUnavailable => "Studio isn't available in this build configuration. Free capture and editing remain available.".into(),
            Self::NotActivated => "Studio isn't activated. Free capture, editing, recording, and clean exports continue to work offline.".into(),
            Self::InvalidEntitlement => "The saved Studio entitlement couldn't be verified. Import a valid entitlement to activate this build.".into(),
            Self::DeviceMismatch => "This licence is bound to another device. Open the Studio settings on this machine, copy its Device ID, and claim the licence for it at apexshot.org/studio.".into(),
            Self::RenewalRequired => "Studio needs to be renewed. Connect this device to the internet and renew from Studio settings; you don't need to buy Studio again.".into(),
            Self::Active { updates_until } => format!(
                "Studio is active for this build. Included updates run through {}.",
                format_timestamp(updates_until)
            ),
            Self::UpdateAccessEnded { updates_until } => format!(
                "This build is outside the included update period. Covered Studio builds remain usable offline; updates were included through {}.",
                format_timestamp(updates_until)
            ),
        }
    }
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum StudioEntitlementError {
    #[error("Studio activation is unavailable in this build configuration")]
    ConfigurationUnavailable,
    #[error("Studio isn't activated on this device")]
    NotActivated,
    #[error("The Studio entitlement is invalid or could not be verified")]
    InvalidEntitlement,
    #[error("This Studio licence is bound to a different device")]
    DeviceMismatch,
    #[error("This Studio licence needs to be renewed. Connect this device to the internet and renew from Studio settings; you don't need to buy Studio again.")]
    RenewalRequired,
    #[error("This licence needs to be claimed for this device. Copy the Device ID from Studio settings and claim the licence at apexshot.org/studio.")]
    UnboundLicenceRetired,
    #[error("This build is outside the entitlement's included update period")]
    UpdateAccessEnded,
    #[error("Studio entitlement storage failed: {0}")]
    Storage(String),
}

impl StudioEntitlementError {
    /// The message a person should see for this failure. `Display` stays the
    /// stable English text the CLI and logs print; every UI surface shows this
    /// localized form instead.
    pub fn localized_message(&self) -> String {
        match self {
            Self::ConfigurationUnavailable => {
                t("Studio activation is unavailable in this build configuration")
            }
            Self::NotActivated => t("Studio isn't activated on this device"),
            Self::InvalidEntitlement => {
                t("The Studio entitlement is invalid or could not be verified")
            }
            Self::DeviceMismatch => t(
                "This Studio licence is bound to a different device. Copy this machine's Device ID from Studio settings and claim the licence at apexshot.org/studio.",
            ),
            Self::RenewalRequired => t(
                "This Studio licence needs to be renewed. Connect this device to the internet and renew from Studio settings; you don't need to buy Studio again.",
            ),
            Self::UnboundLicenceRetired => t(
                "This licence needs to be claimed for this device. Copy the Device ID from Studio settings and claim the licence at apexshot.org/studio.",
            ),
            Self::UpdateAccessEnded => {
                t("This build is outside the entitlement's included update period")
            }
            Self::Storage(detail) => tfmt(
                "Studio entitlement storage failed: {detail}",
                &[("detail", detail)],
            ),
        }
    }
}

#[derive(Clone)]
struct BuildConfiguration {
    verifying_key: VerifyingKey,
    release_timestamp: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntitlementEnvelope {
    key_id: String,
    payload: String,
    signature: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RenewalResponse {
    entitlement: serde_json::Value,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct EntitlementPayload {
    schema_version: u8,
    license_id: String,
    product: String,
    issued_at: i64,
    updates_until: i64,
    // Schema 2 and 3 only. Optional so schema 1 tokens still deserialize;
    // `deny_unknown_fields` would otherwise reject every licence issued
    // before device binding existed.
    #[serde(default)]
    install_id: Option<String>,
    #[serde(default)]
    licensee: Option<String>,
    #[serde(default)]
    devices_max: Option<u8>,
    // Schema 3 only. Optional so schema 1 and schema 2 tokens still
    // deserialize under `deny_unknown_fields`.
    #[serde(default)]
    activation_id: Option<String>,
    #[serde(default)]
    lease_issued_at: Option<i64>,
    #[serde(default)]
    lease_expires_at: Option<i64>,
}

pub fn current_status() -> StudioStatus {
    let Ok(configuration) = build_configuration() else {
        return StudioStatus::ConfigurationUnavailable;
    };
    let path = match entitlement_path() {
        Ok(path) => path,
        Err(_) => return StudioStatus::InvalidEntitlement,
    };
    match read_entitlement(&path, &configuration) {
        Ok(Some(entitlement))
            if build_is_covered(configuration.release_timestamp, entitlement.updates_until) =>
        {
            StudioStatus::Active {
                updates_until: entitlement.updates_until,
            }
        }
        Ok(Some(entitlement)) => StudioStatus::UpdateAccessEnded {
            updates_until: entitlement.updates_until,
        },
        Ok(None) => StudioStatus::NotActivated,
        Err(StudioEntitlementError::DeviceMismatch)
        | Err(StudioEntitlementError::UnboundLicenceRetired) => StudioStatus::DeviceMismatch,
        Err(StudioEntitlementError::RenewalRequired) => StudioStatus::RenewalRequired,
        Err(_) => StudioStatus::InvalidEntitlement,
    }
}

/// Whether an active licence already covers this build, so an export that needs
/// Studio would not stop for activation. Panels use it to skip the "needs
/// activation" preview copy instead of demanding a step the user has taken.
pub fn studio_unlocked() -> bool {
    matches!(current_status(), StudioStatus::Active { .. })
}

pub fn activate_token(token: &str) -> Result<(), StudioEntitlementError> {
    let configuration = build_configuration()?;
    let path = entitlement_path()?;
    activate_token_at_path(&path, token, &configuration)?;
    // The Windows capture shell reads the licence state from its settings
    // mirror, so publish the activation instead of waiting for Settings.
    #[cfg(all(target_os = "windows", not(test)))]
    if let Err(error) = crate::settings::actions::sync_shell_settings_on_start() {
        eprintln!("[studio] could not refresh the shell settings: {error}");
    }
    Ok(())
}

/// Activates the licence carried by an `apexshot://studio/activate` link.
///
/// The purchase page hands a device-bound licence back through this link, with
/// the signed token envelope as unpadded base64url in its `token` parameter.
/// The token is verified exactly like a pasted one, so a link from any page can
/// only install a licence signed by the official key and bound to this device.
pub fn activate_from_url(url: &str) -> Result<(), StudioEntitlementError> {
    let token = decode_activation_url(url)?;
    activate_token(&token)
}

/// Renews the saved device-bound lease through the one official service.
///
/// The network request runs without the entitlement lock. The lock is taken
/// afterwards only long enough to confirm the stored token has not changed
/// while the request was in flight and then write the renewed token. Any
/// network, server, or response-verification failure leaves the stored licence
/// untouched.
pub fn renew_saved_lease() -> Result<(), StudioEntitlementError> {
    renew_saved_lease_with(post_renewal_request)
}

pub(crate) fn renew_saved_lease_with<F>(request: F) -> Result<(), StudioEntitlementError>
where
    F: FnOnce(&str) -> Result<String, StudioEntitlementError>,
{
    let configuration = build_configuration()?;
    let path = entitlement_path()?;
    let stored = match read_verified_token(&path, &configuration) {
        Ok(stored) => stored,
        // Schema 1 licences have no renewal path; leave them alone.
        Err(StudioEntitlementError::UnboundLicenceRetired) => return Ok(()),
        Err(error) => return Err(error),
    };
    let Some((token, entitlement)) = stored else {
        return Ok(());
    };
    if entitlement.schema_version == 1 {
        return Ok(());
    }

    let envelope: serde_json::Value = serde_json::from_str(token.trim())
        .map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    if !envelope.is_object() {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let body = serde_json::json!({ "entitlement": envelope }).to_string();
    let response = request(&body)?;
    let renewed_token = validate_renewal_response(
        &response,
        &entitlement,
        &configuration.verifying_key,
        current_unix_seconds()?,
    )?;

    let _lock = lock_entitlement(&path)?;
    match fs::read_to_string(&path) {
        Ok(current) if current == token => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(StudioEntitlementError::Storage(error.to_string())),
    }
    write_token_atomically(&path, &renewed_token)
}

/// Runs renewal only when the stored licence can use it and the hourly
/// throttle permits another attempt. Missing and schema 1 licences are left
/// alone; a v2 licence is due for migration; a v3 licence is due once seven
/// days or less remain on its signed lease.
pub fn renew_saved_lease_if_due() -> Result<(), StudioEntitlementError> {
    renew_saved_lease_if_due_with(renew_saved_lease)
}

pub(crate) fn renew_saved_lease_if_due_with<F>(renew: F) -> Result<(), StudioEntitlementError>
where
    F: FnOnce() -> Result<(), StudioEntitlementError>,
{
    let configuration = build_configuration()?;
    let path = entitlement_path()?;
    let stored = match read_verified_token(&path, &configuration) {
        Ok(stored) => stored,
        Err(StudioEntitlementError::UnboundLicenceRetired) => return Ok(()),
        Err(error) => return Err(error),
    };
    let Some((_, entitlement)) = stored else {
        return Ok(());
    };
    if entitlement.schema_version == 1 {
        return Ok(());
    }
    let now = current_unix_seconds()?;
    if !renewal_is_due(&entitlement, now) {
        return Ok(());
    }

    let state_path = renewal_state_path(&path)?;
    let mut state = lock_renewal_state(&state_path)?;
    let mut contents = String::new();
    let _ = state.read_to_string(&mut contents);
    if renewal_is_throttled(renewal_timestamp(&contents), now) {
        return Ok(());
    }
    let attempt = serde_json::json!({ "last_attempt_unix": now }).to_string();
    state
        .set_len(0)
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    state
        .seek(SeekFrom::Start(0))
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    state
        .write_all(attempt.as_bytes())
        .and_then(|()| state.sync_all())
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    drop(state);

    renew()
}

fn renewal_is_due(entitlement: &EntitlementPayload, now: i64) -> bool {
    match entitlement.schema_version {
        2 => true,
        3 => entitlement
            .lease_expires_at
            .is_some_and(|expires_at| expires_at.saturating_sub(now) <= RENEWAL_WINDOW_SECONDS),
        _ => false,
    }
}

/// A timestamp later than now is treated as corrupt rather than as a reason to
/// suppress renewal indefinitely.
fn renewal_is_throttled(last_attempt: Option<i64>, now: i64) -> bool {
    last_attempt.is_some_and(|last| {
        last > 0 && last <= now && now.saturating_sub(last) < RENEWAL_RETRY_SECONDS
    })
}

fn renewal_timestamp(contents: &str) -> Option<i64> {
    serde_json::from_str::<serde_json::Value>(contents)
        .ok()?
        .get("last_attempt_unix")?
        .as_i64()
}

fn renewal_state_path(entitlement_path: &Path) -> Result<PathBuf, StudioEntitlementError> {
    entitlement_path
        .parent()
        .map(|directory| directory.join(RENEWAL_STATE_FILE))
        .ok_or_else(|| StudioEntitlementError::Storage("configuration path has no parent".into()))
}

fn lock_renewal_state(path: &Path) -> Result<File, StudioEntitlementError> {
    let parent = path.parent().ok_or_else(|| {
        StudioEntitlementError::Storage("renewal state path has no parent".into())
    })?;
    fs::create_dir_all(parent)
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    set_private_directory_permissions(parent)?;

    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    set_private_file_mode(&mut options);
    let file = options
        .open(path)
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    file.lock()
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    Ok(file)
}

fn post_renewal_request(body: &str) -> Result<String, StudioEntitlementError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(RENEWAL_TIMEOUT)
        .timeout_read(RENEWAL_TIMEOUT)
        .timeout_write(RENEWAL_TIMEOUT)
        // The token travels in the body only, and only to the official origin.
        .redirects(0)
        .build();
    let response = agent
        .post(RENEWAL_URL)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(body)
        // HTTP and transport failures both leave the stored licence in place;
        // the caller can still report that renewal has not happened.
        .map_err(|_| StudioEntitlementError::RenewalRequired)?;
    if !(200..300).contains(&response.status()) {
        return Err(StudioEntitlementError::RenewalRequired);
    }
    if response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length > MAX_TOKEN_BYTES as u64)
    {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let mut reader = response.into_reader().take((MAX_TOKEN_BYTES + 1) as u64);
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|_| StudioEntitlementError::RenewalRequired)?;
    if bytes.len() > MAX_TOKEN_BYTES {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    String::from_utf8(bytes).map_err(|_| StudioEntitlementError::InvalidEntitlement)
}

fn validate_renewal_response(
    body: &str,
    previous: &EntitlementPayload,
    verifying_key: &VerifyingKey,
    now: i64,
) -> Result<String, StudioEntitlementError> {
    let response: RenewalResponse =
        serde_json::from_str(body).map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    if !response.entitlement.is_object() {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let token = serde_json::to_string(&response.entitlement)
        .map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    let renewed = verify_token(&token, verifying_key)
        .map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    if renewed.schema_version != 3 || !same_purchase(previous, &renewed) {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    if previous.schema_version == 3 {
        if renewed.activation_id != previous.activation_id {
            return Err(StudioEntitlementError::InvalidEntitlement);
        }
        let previous_issued = previous
            .lease_issued_at
            .ok_or(StudioEntitlementError::InvalidEntitlement)?;
        let renewed_issued = renewed
            .lease_issued_at
            .ok_or(StudioEntitlementError::InvalidEntitlement)?;
        if renewed_issued < previous_issued {
            return Err(StudioEntitlementError::InvalidEntitlement);
        }
    }
    ensure_lease_current(&renewed, now)?;
    Ok(token)
}

/// Purchase identity a renewal must preserve. The signed licensee email may
/// change because the owner's account address can be updated.
fn same_purchase(previous: &EntitlementPayload, renewed: &EntitlementPayload) -> bool {
    previous.license_id == renewed.license_id
        && previous.install_id == renewed.install_id
        && previous.issued_at == renewed.issued_at
        && previous.updates_until == renewed.updates_until
        && previous.devices_max == renewed.devices_max
}

fn decode_activation_url(url: &str) -> Result<String, StudioEntitlementError> {
    let query = url
        .strip_prefix("apexshot://studio/activate?")
        .or_else(|| url.strip_prefix("apexshot://studio/activate/?"))
        .ok_or(StudioEntitlementError::InvalidEntitlement)?;
    if query.is_empty() || query.contains('#') {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }

    // The link carries exactly one parameter; anything else is malformed.
    if query.contains('&') {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let token = query
        .strip_prefix("token=")
        .ok_or(StudioEntitlementError::InvalidEntitlement)?;

    let decoded = percent_decode(token)?;
    if decoded.len() > MAX_TOKEN_BYTES {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let token =
        String::from_utf8(decoded).map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    let bytes = decode_base64url(token.trim_end_matches('='))?;
    if bytes.len() > MAX_TOKEN_BYTES {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    String::from_utf8(bytes).map_err(|_| StudioEntitlementError::InvalidEntitlement)
}

fn percent_decode(value: &str) -> Result<Vec<u8>, StudioEntitlementError> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes
                .get(index + 1)
                .copied()
                .and_then(hex_value)
                .ok_or(StudioEntitlementError::InvalidEntitlement)?;
            let low = bytes
                .get(index + 2)
                .copied()
                .and_then(hex_value)
                .ok_or(StudioEntitlementError::InvalidEntitlement)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Ok(decoded)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The entitlement text saved on this device, exactly as it was accepted.
///
/// Settings offers it so a license can be carried to another machine without a
/// trip back to the purchase page. It is deliberately unverified: the caller
/// wants the stored bytes, and `current_status` already answers whether this
/// build can use them.
pub fn stored_token() -> Option<String> {
    let path = entitlement_path().ok()?;
    let token = fs::read_to_string(path).ok()?;
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn activate_token_at_path(
    path: &Path,
    token: &str,
    configuration: &BuildConfiguration,
) -> Result<(), StudioEntitlementError> {
    let token = token.trim();
    let bytes = token.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_TOKEN_BYTES {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let entitlement = verify_token(token, &configuration.verifying_key)?;
    let local = crate::usage_telemetry::ensure_install_id();
    if bound_to_other_device(&entitlement, local.as_deref()) {
        // Saving it would leave the app permanently mismatched with no way to
        // tell the user why, so this is refused outright.
        return Err(StudioEntitlementError::DeviceMismatch);
    }
    ensure_lease_current_now(&entitlement)?;
    let _lock = lock_entitlement(path)?;
    write_token_atomically(path, token)
}

/// How this build may treat one output's Studio capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioAccess {
    /// The output needs no Studio capability and is always free.
    NotNeeded,
    /// A verified licence covers this build.
    Licensed,
    /// No licence covers this build, but free trial exports remain.
    Trial { remaining: u32 },
    /// The output needs Studio and neither a licence nor the trial allows it.
    Blocked(StudioEntitlementError),
}

impl StudioAccess {
    pub fn is_trial(&self) -> bool {
        matches!(self, Self::Trial { .. })
    }
}

/// Decide what an output with `capabilities` may do right now.
///
/// The free trial applies to every refusal that activation could fix: a
/// missing, invalid, mismatched, or uncovered licence. A build that cannot
/// verify licences, or cannot read its storage, never falls back to the
/// trial, because the user could not end the trial by buying Studio anyway.
pub fn studio_access(capabilities: StudioCapabilities) -> StudioAccess {
    if !capabilities.requires_studio() {
        return StudioAccess::NotNeeded;
    }
    match licence_allows_studio() {
        Ok(()) => StudioAccess::Licensed,
        Err(error) => {
            let remaining = match &error {
                StudioEntitlementError::ConfigurationUnavailable
                | StudioEntitlementError::Storage(_) => 0,
                _ => crate::studio_trial::trial_remaining(),
            };
            access_for_licence_result(Err(error), remaining)
        }
    }
}

/// The licence check `studio_access` starts from: a valid, covering token.
fn licence_allows_studio() -> Result<(), StudioEntitlementError> {
    let configuration = build_configuration()?;
    let path = entitlement_path()?;
    let entitlement =
        read_entitlement(&path, &configuration)?.ok_or(StudioEntitlementError::NotActivated)?;
    if !build_is_covered(configuration.release_timestamp, entitlement.updates_until) {
        return Err(StudioEntitlementError::UpdateAccessEnded);
    }
    Ok(())
}

fn access_for_licence_result(
    licence: Result<(), StudioEntitlementError>,
    remaining: u32,
) -> StudioAccess {
    match licence {
        Ok(()) => StudioAccess::Licensed,
        Err(error) => {
            let trial_applies = remaining > 0
                && !matches!(
                    &error,
                    StudioEntitlementError::ConfigurationUnavailable
                        | StudioEntitlementError::Storage(_)
                );
            if trial_applies {
                StudioAccess::Trial { remaining }
            } else {
                StudioAccess::Blocked(error)
            }
        }
    }
}

/// Consume one free export when `access` started as a trial.
///
/// Every layer of one export shares the same check, so only the output's own
/// completion calls this. A licensed or free output leaves the counter alone.
pub fn finish_trial_export(access: StudioAccess) -> Option<u32> {
    access
        .is_trial()
        .then(crate::studio_trial::record_trial_export)
}

/// Whether the output may proceed. A trial allows it without consuming
/// anything; only the finished output calls [`finish_trial_export`].
pub fn ensure_export_allowed(
    capabilities: StudioCapabilities,
) -> Result<(), StudioEntitlementError> {
    match studio_access(capabilities) {
        StudioAccess::Blocked(error) => Err(error),
        _ => Ok(()),
    }
}

pub fn update_coverage_for_release(
    release_timestamp: Option<i64>,
    release_key_fingerprint: Option<&str>,
) -> StudioUpdateCoverage {
    let Ok(configuration) = build_configuration() else {
        return StudioUpdateCoverage::NotApplicable;
    };
    let Ok(path) = entitlement_path() else {
        return StudioUpdateCoverage::Unknown;
    };
    match read_entitlement(&path, &configuration) {
        Ok(Some(entitlement)) => update_coverage(
            release_timestamp,
            release_key_fingerprint,
            Some(&entitlement),
            &verifying_key_fingerprint(&configuration.verifying_key),
        ),
        Ok(None) => StudioUpdateCoverage::NotApplicable,
        Err(_) => StudioUpdateCoverage::Unknown,
    }
}

fn update_coverage(
    release_timestamp: Option<i64>,
    release_key_fingerprint: Option<&str>,
    entitlement: Option<&EntitlementPayload>,
    current_key_fingerprint: &str,
) -> StudioUpdateCoverage {
    let Some(entitlement) = entitlement else {
        return StudioUpdateCoverage::NotApplicable;
    };
    let Some(release_timestamp) = release_timestamp else {
        return StudioUpdateCoverage::Unknown;
    };
    if release_timestamp <= 0 || release_key_fingerprint != Some(current_key_fingerprint) {
        return StudioUpdateCoverage::Unknown;
    }
    if build_is_covered(release_timestamp, entitlement.updates_until) {
        StudioUpdateCoverage::Included
    } else {
        StudioUpdateCoverage::NotIncluded
    }
}

fn verifying_key_fingerprint(key: &VerifyingKey) -> String {
    use sha2::Digest;

    let digest = sha2::Sha256::digest(key.as_bytes());
    let mut fingerprint = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        write!(&mut fingerprint, "{byte:02x}").expect("writing to String succeeds");
    }
    fingerprint
}

pub fn capabilities_for_static_image(transform: StaticImageTransform) -> StudioCapabilities {
    StudioCapabilities {
        static_presentation: !transform.sanitized().is_identity(),
        ..StudioCapabilities::default()
    }
}

/// The still-image export's capabilities: the frozen pose plus the
/// decorative appearance. The caller computes `style` because only the
/// document knows its appearance.
pub fn capabilities_for_image_style(
    transform: StaticImageTransform,
    style: bool,
) -> StudioCapabilities {
    StudioCapabilities {
        studio_style: style,
        ..capabilities_for_static_image(transform)
    }
}

pub fn capabilities_for_video(state: &VideoEditState) -> StudioCapabilities {
    let video_redaction = state.has_active_redactions();
    let camera_cutout = crate::recording::editor::webcam::exports_cutout(state);
    if state.zoom_hidden {
        return StudioCapabilities {
            camera_cutout,
            video_redaction,
            ..StudioCapabilities::default()
        };
    }

    let zoom_clips = state
        .zoom_clips
        .iter()
        .filter(|clip| {
            !clip.hidden
                && clip.start.is_finite()
                && clip.end.is_finite()
                && clip.end > clip.start
                && clip.scale.is_finite()
                && clip.scale > 1.0 + IDENTITY_EPSILON
        })
        .collect::<Vec<_>>();
    let visible_zooms = zoom_clips
        .iter()
        .copied()
        .filter(|clip| clip_intersects_visible_video(state, clip))
        .collect::<Vec<_>>();
    let camera = state.zoom_camera.clamped();
    let defaults = ZoomCameraSettings::default();
    let has_early_window = !state.zoom_classic
        && camera.start_early
        && has_early_window(state, &zoom_clips, camera.lead_in_seconds());
    let has_animated_zoom = visible_zooms.iter().any(|clip| !clip.instant) || has_early_window;
    let nondefault_camera = has_animated_zoom
        && ((camera.motion_blur - defaults.motion_blur).abs() > IDENTITY_EPSILON
            || (!state.zoom_classic
                && ((camera.speed - defaults.speed).abs() > IDENTITY_EPSILON
                    || (camera.smoothness - defaults.smoothness).abs() > IDENTITY_EPSILON
                    || has_early_window)));

    StudioCapabilities {
        advanced_zoom: visible_zooms.iter().any(|clip| clip.instant) || nondefault_camera,
        camera_cutout,
        video_redaction,
        ..StudioCapabilities::default()
    }
}

pub fn capabilities_for_motion_export() -> StudioCapabilities {
    StudioCapabilities {
        motion_export: true,
        ..StudioCapabilities::default()
    }
}

fn clip_intersects_visible_video(state: &VideoEditState, clip: &ZoomClip) -> bool {
    if clip.hidden || !clip.start.is_finite() || !clip.end.is_finite() || clip.end <= clip.start {
        return false;
    }
    let boundaries = state.segment_boundaries();
    state.segment_order.iter().any(|&index| {
        if !state.segments_kept.get(index).copied().unwrap_or(true) {
            return false;
        }
        let Some(&(source_start, source_end)) = boundaries.get(index) else {
            return false;
        };
        if source_end <= source_start {
            return false;
        }
        let start = state.segment_start(index);
        let freeze_tail = if state.freeze_applies_to_segment(index) {
            state.freeze_tail_seconds()
        } else {
            0.0
        };
        let end = start + state.segment_timeline_duration(index) + freeze_tail;
        end > start && clip.start < end && clip.end > start
    })
}

fn has_early_window(state: &VideoEditState, clips: &[&ZoomClip], lead_in_seconds: f64) -> bool {
    let boundaries = state.segment_boundaries();
    clips.iter().any(|clip| {
        if clip.instant {
            return false;
        }
        let lead_start = (clip.start - lead_in_seconds).max(0.0);
        state.segment_order.iter().any(|&index| {
            if !state.segments_kept.get(index).copied().unwrap_or(true) {
                return false;
            }
            let Some(&(source_start, source_end)) = boundaries.get(index) else {
                return false;
            };
            if source_end <= source_start {
                return false;
            }
            let start = state.segment_start(index);
            let freeze_tail = if state.freeze_applies_to_segment(index) {
                state.freeze_tail_seconds()
            } else {
                0.0
            };
            let end = start + state.segment_timeline_duration(index) + freeze_tail;
            start < clip.start && end > lead_start
        })
    })
}

#[cfg(not(test))]
fn build_configuration() -> Result<BuildConfiguration, StudioEntitlementError> {
    parse_build_configuration(
        option_env!("APEXSHOT_STUDIO_VERIFY_KEY"),
        option_env!("APEXSHOT_STUDIO_RELEASE_TIMESTAMP"),
    )
}

#[cfg(test)]
fn build_configuration() -> Result<BuildConfiguration, StudioEntitlementError> {
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    Ok(BuildConfiguration {
        verifying_key: signing_key.verifying_key(),
        release_timestamp: 200,
    })
}

fn parse_build_configuration(
    encoded_key: Option<&str>,
    timestamp: Option<&str>,
) -> Result<BuildConfiguration, StudioEntitlementError> {
    let encoded_key = encoded_key.ok_or(StudioEntitlementError::ConfigurationUnavailable)?;
    let timestamp = timestamp.ok_or(StudioEntitlementError::ConfigurationUnavailable)?;
    let key_bytes = decode_base64url(encoded_key)
        .map_err(|_| StudioEntitlementError::ConfigurationUnavailable)?;
    let key_bytes: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| StudioEntitlementError::ConfigurationUnavailable)?;
    let verifying_key = VerifyingKey::from_bytes(&key_bytes)
        .map_err(|_| StudioEntitlementError::ConfigurationUnavailable)?;
    if timestamp.is_empty()
        || timestamp.starts_with('0')
        || !timestamp.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(StudioEntitlementError::ConfigurationUnavailable);
    }
    let release_timestamp = timestamp
        .parse::<i64>()
        .ok()
        .filter(|timestamp| *timestamp > 0)
        .ok_or(StudioEntitlementError::ConfigurationUnavailable)?;
    Ok(BuildConfiguration {
        verifying_key,
        release_timestamp,
    })
}

fn verify_token(
    token: &str,
    verifying_key: &VerifyingKey,
) -> Result<EntitlementPayload, StudioEntitlementError> {
    let envelope: EntitlementEnvelope =
        serde_json::from_str(token).map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    if envelope.key_id != KEY_ID {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let payload = decode_base64url(&envelope.payload)?;
    let signature = decode_base64url(&envelope.signature)?;
    if payload.len() > MAX_TOKEN_BYTES {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let signature = Signature::from_slice(&signature)
        .map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    verifying_key
        .verify_strict(&payload, &signature)
        .map_err(|_| StudioEntitlementError::InvalidEntitlement)?;

    let entitlement: EntitlementPayload =
        serde_json::from_slice(&payload).map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    if entitlement.product != PRODUCT
        || !is_uuid(&entitlement.license_id)
        || entitlement.issued_at <= 0
        || entitlement.updates_until < entitlement.issued_at
    {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    match entitlement.schema_version {
        // Schema 1 predates device binding; only licences issued before the
        // device-binding cutoff stay valid everywhere.
        1 => {
            if entitlement.install_id.is_some()
                || entitlement.licensee.is_some()
                || entitlement.devices_max.is_some()
                || entitlement.activation_id.is_some()
                || entitlement.lease_issued_at.is_some()
                || entitlement.lease_expires_at.is_some()
            {
                return Err(StudioEntitlementError::InvalidEntitlement);
            }
            if entitlement.issued_at >= UNBOUND_SCHEMA_ISSUED_BEFORE {
                return Err(StudioEntitlementError::UnboundLicenceRetired);
            }
        }
        2 => {
            validate_bound_fields(&entitlement)?;
            if entitlement.activation_id.is_some()
                || entitlement.lease_issued_at.is_some()
                || entitlement.lease_expires_at.is_some()
            {
                return Err(StudioEntitlementError::InvalidEntitlement);
            }
        }
        3 => {
            validate_bound_fields(&entitlement)?;
            let activation_id = entitlement
                .activation_id
                .as_deref()
                .ok_or(StudioEntitlementError::InvalidEntitlement)?;
            if !is_uuid(activation_id) {
                return Err(StudioEntitlementError::InvalidEntitlement);
            }
            let lease_issued_at = entitlement
                .lease_issued_at
                .ok_or(StudioEntitlementError::InvalidEntitlement)?;
            let lease_expires_at = entitlement
                .lease_expires_at
                .ok_or(StudioEntitlementError::InvalidEntitlement)?;
            if lease_issued_at <= 0 || lease_expires_at <= 0 || lease_expires_at <= lease_issued_at
            {
                return Err(StudioEntitlementError::InvalidEntitlement);
            }
            let lease_seconds = lease_expires_at
                .checked_sub(lease_issued_at)
                .ok_or(StudioEntitlementError::InvalidEntitlement)?;
            if lease_seconds > MAX_LEASE_SECONDS {
                return Err(StudioEntitlementError::InvalidEntitlement);
            }
        }
        _ => return Err(StudioEntitlementError::InvalidEntitlement),
    }
    Ok(entitlement)
}

fn validate_bound_fields(entitlement: &EntitlementPayload) -> Result<(), StudioEntitlementError> {
    let install_id = entitlement
        .install_id
        .as_deref()
        .ok_or(StudioEntitlementError::InvalidEntitlement)?;
    if !is_uuid(install_id)
        || entitlement
            .licensee
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        || !matches!(entitlement.devices_max, Some(1..=16))
    {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    Ok(())
}

/// This machine's Studio device ID, created on first use.
///
/// The website needs it before a licence exists, and the Studio settings page
/// offers it for copying, so it has to be readable without an entitlement.
pub fn device_id() -> Option<String> {
    crate::usage_telemetry::ensure_install_id()
}

/// The official Studio page, carrying this machine's Device ID and the schema 3
/// token contract so a purchase can be bound to it without the customer
/// copying anything.
///
/// Falls back to the plain page when no id is available; the customer can then
/// still copy the Device ID from Settings and claim the licence by hand.
pub fn studio_page_url() -> String {
    let Some(device_id) = device_id() else {
        return "https://apexshot.org/studio".to_string();
    };
    if !is_uuid(&device_id) {
        return "https://apexshot.org/studio".to_string();
    }
    let platform = if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    format!("https://apexshot.org/studio?device={device_id}&from=app&platform={platform}&token_schema=3")
}

/// One line a customer can paste into a support request: the licence state and
/// whether this build can verify licences at all. Never includes the token.
pub fn studio_status_line() -> String {
    match current_status() {
        StudioStatus::ConfigurationUnavailable => {
            "studio: unavailable (this build cannot verify licences)".to_string()
        }
        StudioStatus::NotActivated => "studio: not activated".to_string(),
        StudioStatus::InvalidEntitlement => {
            "studio: saved licence could not be verified".to_string()
        }
        StudioStatus::DeviceMismatch => {
            "studio: licence is bound to a different device".to_string()
        }
        StudioStatus::RenewalRequired => {
            "studio: licence needs renewal (connect to the internet)".to_string()
        }
        StudioStatus::Active { updates_until } => {
            format!("studio: active (updates through {updates_until})")
        }
        StudioStatus::UpdateAccessEnded { updates_until } => {
            format!("studio: build newer than licence (updates through {updates_until})")
        }
    }
}

/// Whether a verified entitlement was issued for a machine other than this one.
///
/// Schema 1 licences carry no binding and always pass; schemas 2 and 3 bind.
fn bound_to_other_device(entitlement: &EntitlementPayload, local_install_id: Option<&str>) -> bool {
    if !matches!(entitlement.schema_version, 2 | 3) {
        return false;
    }
    let Some(bound) = entitlement.install_id.as_deref() else {
        return false;
    };
    match local_install_id {
        Some(local) => !local.eq_ignore_ascii_case(bound),
        // A build that cannot read its own install id cannot prove the binding
        // either way; refuse rather than silently granting a shared licence.
        None => true,
    }
}

fn decode_base64url(encoded: &str) -> Result<Vec<u8>, StudioEntitlementError> {
    if encoded.contains('=')
        || encoded.is_empty()
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    if URL_SAFE_NO_PAD.encode(&decoded) != encoded {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    Ok(decoded)
}

fn is_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    value.bytes().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}

#[cfg(not(test))]
fn entitlement_path() -> Result<PathBuf, StudioEntitlementError> {
    dirs::config_dir()
        .map(|directory| directory.join("apexshot/studio/entitlement.json"))
        .ok_or_else(|| {
            StudioEntitlementError::Storage("configuration directory is unavailable".into())
        })
}

#[cfg(test)]
fn entitlement_path() -> Result<PathBuf, StudioEntitlementError> {
    Ok(TEST_ENTITLEMENT_PATH_OVERRIDE
        .with(|path| path.borrow().clone())
        .unwrap_or_else(|| {
            TEST_DEFAULT_ENTITLEMENT_PATH.with(|path| {
                path.borrow_mut()
                    .get_or_insert_with(new_test_entitlement_path)
                    .clone()
            })
        }))
}

fn read_verified_token(
    path: &Path,
    configuration: &BuildConfiguration,
) -> Result<Option<(String, EntitlementPayload)>, StudioEntitlementError> {
    let token = match fs::read_to_string(path) {
        Ok(token) => token,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(StudioEntitlementError::Storage(error.to_string())),
    };
    if token.len() > MAX_TOKEN_BYTES {
        return Err(StudioEntitlementError::InvalidEntitlement);
    }
    let entitlement = verify_token(token.trim(), &configuration.verifying_key)?;
    let local = crate::usage_telemetry::ensure_install_id();
    if bound_to_other_device(&entitlement, local.as_deref()) {
        return Err(StudioEntitlementError::DeviceMismatch);
    }
    Ok(Some((token, entitlement)))
}

fn read_entitlement(
    path: &Path,
    configuration: &BuildConfiguration,
) -> Result<Option<EntitlementPayload>, StudioEntitlementError> {
    match read_verified_token(path, configuration)? {
        Some((_, entitlement)) => {
            ensure_lease_current_now(&entitlement)?;
            Ok(Some(entitlement))
        }
        None => Ok(None),
    }
}

/// Hold the entitlement's advisory lock for a short write. The lock file lives
/// beside the token in its private directory and is never deleted: removing a
/// lock file that another process may have opened would defeat the lock.
fn lock_entitlement(path: &Path) -> Result<File, StudioEntitlementError> {
    let parent = path.parent().ok_or_else(|| {
        StudioEntitlementError::Storage("configuration path has no parent".into())
    })?;
    fs::create_dir_all(parent)
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    set_private_directory_permissions(parent)?;

    let mut lock_name = path
        .file_name()
        .ok_or_else(|| StudioEntitlementError::Storage("configuration path has no name".into()))?
        .to_os_string();
    lock_name.push(".lock");
    let lock_path = path.with_file_name(lock_name);

    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    set_private_file_mode(&mut options);
    let file = options
        .open(&lock_path)
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    file.lock()
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    Ok(file)
}

fn write_token_atomically(path: &Path, token: &str) -> Result<(), StudioEntitlementError> {
    let parent = path.parent().ok_or_else(|| {
        StudioEntitlementError::Storage("configuration path has no parent".into())
    })?;
    fs::create_dir_all(parent)
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
    set_private_directory_permissions(parent)?;

    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".studio-entitlement-{}-{sequence}.tmp",
        std::process::id()
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        set_private_file_mode(&mut options);
        let mut file = options
            .open(&temporary)
            .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
        file.write_all(token.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
        fs::rename(&temporary, path)
            .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
        #[cfg(not(target_os = "windows"))]
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| StudioEntitlementError::Storage(error.to_string()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(unix)]
fn set_private_directory_permissions(path: &Path) -> Result<(), StudioEntitlementError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|error| StudioEntitlementError::Storage(error.to_string()))
}

#[cfg(not(unix))]
fn set_private_directory_permissions(_path: &Path) -> Result<(), StudioEntitlementError> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file_mode(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
fn set_private_file_mode(_options: &mut OpenOptions) {}

/// The current Unix time in whole seconds. A clock that cannot be read fails
/// closed: a schema 3 lease is never treated as current without a timestamp.
fn current_unix_seconds() -> Result<i64, StudioEntitlementError> {
    #[cfg(test)]
    if let Some(now) = TEST_NOW_OVERRIDE.with(|now| *now.borrow()) {
        return Ok(now);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| StudioEntitlementError::InvalidEntitlement)?;
    i64::try_from(now.as_secs()).map_err(|_| StudioEntitlementError::InvalidEntitlement)
}

/// Whether a verified schema 3 lease has run out at `now_seconds`. The
/// boundary is inclusive: the lease is spent at its expiry second.
fn lease_has_expired(entitlement: &EntitlementPayload, now_seconds: i64) -> bool {
    entitlement.schema_version == 3
        && entitlement
            .lease_expires_at
            .is_some_and(|expires_at| now_seconds >= expires_at)
}

fn ensure_lease_current(
    entitlement: &EntitlementPayload,
    now_seconds: i64,
) -> Result<(), StudioEntitlementError> {
    if lease_has_expired(entitlement, now_seconds) {
        Err(StudioEntitlementError::RenewalRequired)
    } else {
        Ok(())
    }
}

/// Apply the lease check to a token that was just read or activated. Schemas 1
/// and 2 carry no lease and never consult the wall clock here, so their
/// existing behaviour is unchanged.
fn ensure_lease_current_now(
    entitlement: &EntitlementPayload,
) -> Result<(), StudioEntitlementError> {
    if entitlement.schema_version != 3 {
        return Ok(());
    }
    ensure_lease_current(entitlement, current_unix_seconds()?)
}

fn format_timestamp(timestamp: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0)
        .map(|date| date.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| timestamp.to_string())
}

fn build_is_covered(release_timestamp: i64, updates_until: i64) -> bool {
    release_timestamp <= updates_until
}

#[cfg(test)]
pub(crate) struct TestEntitlementGuard {
    previous_path: Option<PathBuf>,
    cleanup_directory: Option<PathBuf>,
}

#[cfg(test)]
impl Drop for TestEntitlementGuard {
    fn drop(&mut self) {
        TEST_ENTITLEMENT_PATH_OVERRIDE.with(|path| {
            *path.borrow_mut() = self.previous_path.take();
        });
        if let Some(directory) = self.cleanup_directory.take() {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

#[cfg(test)]
struct TestNowGuard {
    previous: Option<i64>,
}

#[cfg(test)]
impl Drop for TestNowGuard {
    fn drop(&mut self) {
        TEST_NOW_OVERRIDE.with(|now| {
            *now.borrow_mut() = self.previous.take();
        });
    }
}

#[cfg(test)]
fn test_now_scope(now: i64) -> TestNowGuard {
    let previous = TEST_NOW_OVERRIDE.with(|current| current.replace(Some(now)));
    TestNowGuard { previous }
}

#[cfg(test)]
fn new_test_entitlement_path() -> PathBuf {
    std::env::temp_dir()
        .join(format!(
            "apexshot-studio-entitlement-test-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ))
        .join("entitlement.json")
}

#[cfg(test)]
fn test_entitlement_path_scope(path: PathBuf) -> TestEntitlementGuard {
    let previous_path = TEST_ENTITLEMENT_PATH_OVERRIDE.with(|current| current.replace(Some(path)));
    TestEntitlementGuard {
        previous_path,
        cleanup_directory: None,
    }
}

#[cfg(test)]
pub(crate) fn test_studio_entitlement() -> TestEntitlementGuard {
    let path = new_test_entitlement_path();
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let configuration = build_configuration().expect("test build config");
    let payload = serde_json::json!({
        "schema_version": 1,
        "license_id": "550e8400-e29b-41d4-a716-446655440000",
        "product": PRODUCT,
        "issued_at": 100,
        "updates_until": 3_000_000_000_i64,
    })
    .to_string();
    let token = signed_token_for_test(&signing_key, payload.as_bytes());
    activate_token_at_path(&path, &token, &configuration).expect("save test entitlement");
    let mut guard = test_entitlement_path_scope(path.clone());
    guard.cleanup_directory = path.parent().map(Path::to_path_buf);
    guard
}

#[cfg(test)]
fn signed_token_for_test(signing_key: &ed25519_dalek::SigningKey, payload: &[u8]) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ed25519_dalek::Signer;
    let signature = signing_key.sign(payload);
    serde_json::json!({
        "key_id": KEY_ID,
        "payload": URL_SAFE_NO_PAD.encode(payload),
        "signature": URL_SAFE_NO_PAD.encode(signature.to_bytes()),
    })
    .to_string()
}

#[cfg(test)]
mod lease_tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    const LEASE_DEVICE: &str = "8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b";
    const OTHER_DEVICE: &str = "11111111-2222-3333-4444-555555555555";
    const ACTIVATION_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const LEASE_BASE: i64 = 1_800_000_000;

    fn lease_signing_key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&[7; 32])
    }

    fn schema3_payload(
        install_id: &str,
        lease_issued_at: i64,
        lease_expires_at: i64,
    ) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 3,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
            "install_id": install_id,
            "licensee": "buyer@example.com",
            "devices_max": 3,
            "activation_id": ACTIVATION_ID,
            "lease_issued_at": lease_issued_at,
            "lease_expires_at": lease_expires_at,
        })
    }

    fn schema2_payload(install_id: &str) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 2,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
            "install_id": install_id,
            "licensee": "buyer@example.com",
            "devices_max": 3,
        })
    }

    fn schema1_payload() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
        })
    }

    fn verify_value(
        payload: &serde_json::Value,
    ) -> Result<EntitlementPayload, StudioEntitlementError> {
        let signing_key = lease_signing_key();
        let token = signed_token_for_test(&signing_key, payload.to_string().as_bytes());
        verify_token(&token, &signing_key.verifying_key())
    }

    fn signed_schema3(install_id: &str, expires_at: i64) -> String {
        let payload = schema3_payload(install_id, LEASE_BASE, expires_at);
        signed_token_for_test(&lease_signing_key(), payload.to_string().as_bytes())
    }

    fn scoped_path() -> (PathBuf, TestEntitlementGuard) {
        let path = new_test_entitlement_path();
        let mut scope = test_entitlement_path_scope(path.clone());
        scope.cleanup_directory = path.parent().map(Path::to_path_buf);
        (path, scope)
    }

    #[test]
    fn signed_schema3_lease_activates_before_it_expires() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let configuration = build_configuration().expect("test build config");
        let token = signed_schema3(&device, LEASE_BASE + 3_600);
        let _now = test_now_scope(LEASE_BASE + 3_599);

        assert_eq!(
            activate_token_at_path(&path, &token, &configuration),
            Ok(())
        );
        assert_eq!(
            current_status(),
            StudioStatus::Active {
                updates_until: 3_000_000_000
            }
        );
        assert!(studio_unlocked());
    }

    #[test]
    fn schema3_lease_expiry_is_inclusive() {
        let entitlement = verify_value(&schema3_payload(
            LEASE_DEVICE,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ))
        .expect("schema 3 verifies");
        assert_eq!(entitlement.schema_version, 3);
        assert_eq!(entitlement.lease_issued_at, Some(LEASE_BASE));
        assert_eq!(entitlement.lease_expires_at, Some(LEASE_BASE + 3_600));

        assert_eq!(
            ensure_lease_current(&entitlement, LEASE_BASE + 3_599),
            Ok(())
        );
        assert!(!lease_has_expired(&entitlement, LEASE_BASE + 3_599));
        assert_eq!(
            ensure_lease_current(&entitlement, LEASE_BASE + 3_600),
            Err(StudioEntitlementError::RenewalRequired)
        );
        assert!(lease_has_expired(&entitlement, LEASE_BASE + 3_600));
        assert_eq!(
            ensure_lease_current(&entitlement, LEASE_BASE + 3_601),
            Err(StudioEntitlementError::RenewalRequired)
        );
    }

    #[test]
    fn an_expired_schema3_lease_reports_renewal_required_and_locks_studio() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, signed_schema3(&device, LEASE_BASE + 3_600)).unwrap();
        let _now = test_now_scope(LEASE_BASE + 3_600);

        assert_eq!(current_status(), StudioStatus::RenewalRequired);
        assert!(!studio_unlocked());
    }

    #[test]
    fn an_expired_schema3_lease_cannot_replace_a_valid_stored_token() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let configuration = build_configuration().expect("test build config");
        let valid = signed_token_for_test(
            &lease_signing_key(),
            schema2_payload(&device).to_string().as_bytes(),
        );
        activate_token_at_path(&path, &valid, &configuration).expect("valid token saves");

        let expired = signed_schema3(&device, LEASE_BASE + 3_600);
        let _now = test_now_scope(LEASE_BASE + 3_600);
        assert_eq!(
            activate_token_at_path(&path, &expired, &configuration),
            Err(StudioEntitlementError::RenewalRequired)
        );
        assert_eq!(stored_token(), Some(valid));
    }

    #[test]
    fn schema3_tokens_are_bound_to_their_device() {
        let entitlement = verify_value(&schema3_payload(
            LEASE_DEVICE,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ))
        .expect("schema 3 verifies");
        assert!(!bound_to_other_device(&entitlement, Some(LEASE_DEVICE)));
        assert!(!bound_to_other_device(
            &entitlement,
            Some(&LEASE_DEVICE.to_ascii_uppercase())
        ));
        assert!(bound_to_other_device(&entitlement, Some(OTHER_DEVICE)));
        assert!(bound_to_other_device(&entitlement, None));

        let (path, _scope) = scoped_path();
        let configuration = build_configuration().expect("test build config");
        let token = signed_schema3(OTHER_DEVICE, LEASE_BASE + 3_600);
        let _now = test_now_scope(LEASE_BASE);
        assert_eq!(
            activate_token_at_path(&path, &token, &configuration),
            Err(StudioEntitlementError::DeviceMismatch)
        );
        assert!(!path.exists());
    }

    #[test]
    fn schema3_requires_a_signed_uuid_activation_id() {
        let valid = schema3_payload(LEASE_DEVICE, LEASE_BASE, LEASE_BASE + 3_600);
        assert_eq!(
            verify_value(&valid).unwrap().activation_id.as_deref(),
            Some(ACTIVATION_ID)
        );

        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove("activation_id");
        assert_eq!(
            verify_value(&missing),
            Err(StudioEntitlementError::InvalidEntitlement)
        );

        for malformed in ["", "not-a-uuid", "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa"] {
            let mut payload = valid.clone();
            payload["activation_id"] = serde_json::json!(malformed);
            assert_eq!(
                verify_value(&payload),
                Err(StudioEntitlementError::InvalidEntitlement),
                "{malformed:?}"
            );
        }
    }

    #[test]
    fn schema3_requires_positive_bounded_lease_fields() {
        let valid = schema3_payload(LEASE_DEVICE, LEASE_BASE, LEASE_BASE + 3_600);
        assert!(verify_value(&valid).is_ok());

        let accepted = schema3_payload(LEASE_DEVICE, LEASE_BASE, LEASE_BASE + MAX_LEASE_SECONDS);
        assert!(verify_value(&accepted).is_ok());

        let mut missing_issued = valid.clone();
        missing_issued
            .as_object_mut()
            .unwrap()
            .remove("lease_issued_at");
        let mut missing_expires = valid.clone();
        missing_expires
            .as_object_mut()
            .unwrap()
            .remove("lease_expires_at");
        let mut wrong_type = valid.clone();
        wrong_type["lease_expires_at"] = serde_json::json!("soon");

        for broken in [
            missing_issued,
            missing_expires,
            wrong_type,
            schema3_payload(LEASE_DEVICE, 0, LEASE_BASE),
            schema3_payload(LEASE_DEVICE, LEASE_BASE, 0),
            schema3_payload(LEASE_DEVICE, -1, LEASE_BASE),
            schema3_payload(LEASE_DEVICE, LEASE_BASE, -1),
            schema3_payload(LEASE_DEVICE, LEASE_BASE, LEASE_BASE),
            schema3_payload(LEASE_DEVICE, LEASE_BASE, LEASE_BASE - 1),
            schema3_payload(LEASE_DEVICE, LEASE_BASE, LEASE_BASE + MAX_LEASE_SECONDS + 1),
            schema3_payload(LEASE_DEVICE, 1, i64::MAX),
        ] {
            assert_eq!(
                verify_value(&broken),
                Err(StudioEntitlementError::InvalidEntitlement),
                "{broken}"
            );
        }
    }

    #[test]
    fn a_tampered_schema3_lease_fails_signature_verification() {
        let payload = schema3_payload(LEASE_DEVICE, LEASE_BASE, LEASE_BASE + 3_600).to_string();
        let token = signed_token_for_test(&lease_signing_key(), payload.as_bytes());
        let envelope: EntitlementEnvelope = serde_json::from_str(&token).unwrap();
        let mut bytes = URL_SAFE_NO_PAD.decode(&envelope.payload).unwrap();
        let marker = b"lease_expires_at\":";
        let marker_start = bytes
            .windows(marker.len())
            .position(|window| window == marker)
            .expect("lease field in payload");
        let digit = marker_start + marker.len();
        assert!(bytes[digit].is_ascii_digit());
        bytes[digit] = if bytes[digit] == b'9' { b'8' } else { b'9' };
        let tampered = serde_json::json!({
            "key_id": KEY_ID,
            "payload": URL_SAFE_NO_PAD.encode(&bytes),
            "signature": envelope.signature,
        })
        .to_string();

        assert_eq!(
            verify_token(&tampered, &lease_signing_key().verifying_key()),
            Err(StudioEntitlementError::InvalidEntitlement)
        );
    }

    #[test]
    fn schema1_and_schema2_reject_lease_fields() {
        let cases = [
            serde_json::json!({
                "lease_issued_at": LEASE_BASE,
                "lease_expires_at": LEASE_BASE + 3_600,
            }),
            serde_json::json!({ "lease_issued_at": LEASE_BASE }),
            serde_json::json!({ "lease_expires_at": LEASE_BASE + 3_600 }),
        ];
        for lease_fields in cases {
            for mut payload in [schema1_payload(), schema2_payload(LEASE_DEVICE)] {
                for (field, value) in lease_fields.as_object().unwrap() {
                    payload[field.as_str()] = value.clone();
                }
                assert_eq!(
                    verify_value(&payload),
                    Err(StudioEntitlementError::InvalidEntitlement),
                    "{payload}"
                );
            }
        }

        for mut payload in [schema1_payload(), schema2_payload(LEASE_DEVICE)] {
            payload["activation_id"] = serde_json::json!(ACTIVATION_ID);
            assert_eq!(
                verify_value(&payload),
                Err(StudioEntitlementError::InvalidEntitlement)
            );
        }
    }

    #[test]
    fn schema1_and_schema2_ignore_the_lease_clock() {
        let schema1 = verify_value(&schema1_payload()).expect("v1 still verifies");
        let schema2 = verify_value(&schema2_payload(LEASE_DEVICE)).expect("v2 still verifies");
        for entitlement in [&schema1, &schema2] {
            assert!(!lease_has_expired(entitlement, i64::MAX));
            assert_eq!(ensure_lease_current(entitlement, i64::MAX), Ok(()));
        }
        assert!(!bound_to_other_device(&schema1, Some(OTHER_DEVICE)));
        assert!(!bound_to_other_device(&schema2, Some(LEASE_DEVICE)));
        assert!(bound_to_other_device(&schema2, Some(OTHER_DEVICE)));
    }

    #[test]
    fn studio_page_url_declares_the_schema3_token_contract() {
        let device = device_id().expect("test device id");
        let url = studio_page_url();
        assert!(url.contains(&format!("device={device}")));
        assert!(url.contains("from=app"));
        assert!(url.contains(if cfg!(target_os = "windows") {
            "platform=windows"
        } else {
            "platform=linux"
        }));
        assert!(url.contains("token_schema=3"));
    }

    #[test]
    fn renewal_required_keeps_the_same_trial_semantics_as_activation_states() {
        assert_eq!(
            access_for_licence_result(Err(StudioEntitlementError::RenewalRequired), 3),
            StudioAccess::Trial { remaining: 3 }
        );
        assert_eq!(
            access_for_licence_result(Err(StudioEntitlementError::RenewalRequired), 0),
            StudioAccess::Blocked(StudioEntitlementError::RenewalRequired)
        );
    }
}

#[cfg(test)]
mod renewal_tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    const OTHER_DEVICE: &str = "11111111-2222-3333-4444-555555555555";
    const ACTIVATION_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const OTHER_ACTIVATION_ID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    const LEASE_BASE: i64 = 1_800_000_000;

    fn signing_key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&[7; 32])
    }

    fn v2_payload(install_id: &str) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 2,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
            "install_id": install_id,
            "licensee": "buyer@example.com",
            "devices_max": 3,
        })
    }

    fn v3_payload(
        install_id: &str,
        activation_id: &str,
        lease_issued_at: i64,
        lease_expires_at: i64,
    ) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 3,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
            "install_id": install_id,
            "licensee": "buyer@example.com",
            "devices_max": 3,
            "activation_id": activation_id,
            "lease_issued_at": lease_issued_at,
            "lease_expires_at": lease_expires_at,
        })
    }

    fn signed(payload: &serde_json::Value) -> String {
        signed_token_for_test(&signing_key(), payload.to_string().as_bytes())
    }

    fn response_for(token: &str) -> String {
        let envelope: serde_json::Value = serde_json::from_str(token).expect("signed envelope");
        serde_json::json!({ "entitlement": envelope }).to_string()
    }

    fn scoped_path() -> (PathBuf, TestEntitlementGuard) {
        let path = new_test_entitlement_path();
        let mut scope = test_entitlement_path_scope(path.clone());
        scope.cleanup_directory = path.parent().map(Path::to_path_buf);
        (path, scope)
    }

    fn store(path: &Path, token: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, token).unwrap();
    }

    fn store_renewal_state(path: &Path, contents: &str) {
        let state_path = renewal_state_path(path).expect("renewal state path");
        fs::create_dir_all(state_path.parent().unwrap()).unwrap();
        fs::write(state_path, contents).unwrap();
    }

    fn stored_renewal_timestamp(path: &Path) -> Option<i64> {
        let state_path = renewal_state_path(path).expect("renewal state path");
        fs::read_to_string(state_path)
            .ok()
            .and_then(|contents| renewal_timestamp(&contents))
    }

    #[test]
    fn a_v2_licence_renews_to_a_current_schema3_lease() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let old = signed(&v2_payload(&device));
        store(&path, &old);
        let renewed = signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ));
        let response = response_for(&renewed);
        let _now = test_now_scope(LEASE_BASE + 1);
        let mut sent_body = None;

        renew_saved_lease_with(|body| {
            sent_body = Some(body.to_string());
            Ok(response.clone())
        })
        .expect("renewal succeeds");

        let sent: serde_json::Value =
            serde_json::from_str(sent_body.as_deref().expect("request sent")).unwrap();
        assert!(sent["entitlement"].is_object());
        assert!(sent["entitlement"] == serde_json::from_str::<serde_json::Value>(&old).unwrap());
        let saved = stored_token().expect("renewed token saved");
        let saved_payload = verify_token(&saved, &signing_key().verifying_key()).unwrap();
        assert_eq!(saved_payload.schema_version, 3);
        assert_eq!(saved_payload.activation_id.as_deref(), Some(ACTIVATION_ID));
        assert_eq!(
            current_status(),
            StudioStatus::Active {
                updates_until: 3_000_000_000
            }
        );
    }

    #[test]
    fn a_renewal_may_refresh_the_signed_licensee_email() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let mut old_payload = v3_payload(&device, ACTIVATION_ID, LEASE_BASE, LEASE_BASE + 3_600);
        old_payload["licensee"] = serde_json::json!("old@example.com");
        let old = signed(&old_payload);
        store(&path, &old);
        let mut renewed_payload =
            v3_payload(&device, ACTIVATION_ID, LEASE_BASE, LEASE_BASE + 3_600);
        renewed_payload["licensee"] = serde_json::json!("new@example.com");
        let renewed = signed(&renewed_payload);
        let response = response_for(&renewed);
        let _now = test_now_scope(LEASE_BASE + 1);

        renew_saved_lease_with(|_| Ok(response.clone())).expect("renewal succeeds");
        let saved = stored_token().expect("renewed token saved");
        let saved_payload = verify_token(&saved, &signing_key().verifying_key()).unwrap();
        assert_eq!(saved_payload.licensee.as_deref(), Some("new@example.com"));
        assert_eq!(
            current_status(),
            StudioStatus::Active {
                updates_until: 3_000_000_000
            }
        );
    }

    #[test]
    fn an_expired_schema3_licence_can_still_prove_itself_for_renewal() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let old = signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ));
        store(&path, &old);
        let renewed = signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            LEASE_BASE + 3_600,
            LEASE_BASE + 7_200,
        ));
        let response = response_for(&renewed);
        let _now = test_now_scope(LEASE_BASE + 5_000);

        assert_eq!(current_status(), StudioStatus::RenewalRequired);
        renew_saved_lease_with(|_| Ok(response.clone())).expect("renewal succeeds");
        let saved = stored_token().expect("renewed token saved");
        let saved_payload = verify_token(&saved, &signing_key().verifying_key()).unwrap();
        assert_eq!(saved_payload.lease_issued_at, Some(LEASE_BASE + 3_600));
        assert_eq!(
            current_status(),
            StudioStatus::Active {
                updates_until: 3_000_000_000
            }
        );
    }

    #[test]
    fn a_network_error_leaves_the_stored_licence_alone() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let old = signed(&v2_payload(&device));
        store(&path, &old);

        let result = renew_saved_lease_with(|_| Err(StudioEntitlementError::RenewalRequired));
        assert_eq!(result, Err(StudioEntitlementError::RenewalRequired));
        assert!(
            stored_token().as_deref() == Some(old.as_str()),
            "network failure preserved the stored token"
        );
    }

    #[test]
    fn malformed_and_untrusted_responses_leave_the_stored_licence_alone() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let old = signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ));
        store(&path, &old);
        let _now = test_now_scope(LEASE_BASE + 1);
        let wrong_key = {
            let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
            let payload = v3_payload(&device, ACTIVATION_ID, LEASE_BASE, LEASE_BASE + 3_600);
            signed_token_for_test(&key, payload.to_string().as_bytes())
        };
        let tampered = {
            let token = signed(&v3_payload(
                &device,
                ACTIVATION_ID,
                LEASE_BASE,
                LEASE_BASE + 3_600,
            ));
            let envelope: serde_json::Value = serde_json::from_str(&token).unwrap();
            let mut payload = URL_SAFE_NO_PAD
                .decode(envelope["payload"].as_str().unwrap())
                .unwrap();
            payload[0] ^= 1;
            serde_json::json!({
                "key_id": KEY_ID,
                "payload": URL_SAFE_NO_PAD.encode(payload),
                "signature": envelope["signature"],
            })
            .to_string()
        };
        let different_licence = {
            let mut payload = v3_payload(&device, ACTIVATION_ID, LEASE_BASE, LEASE_BASE + 3_600);
            payload["license_id"] = serde_json::json!("123e4567-e89b-12d3-a456-426614174000");
            signed(&payload)
        };
        let different_device = signed(&v3_payload(
            OTHER_DEVICE,
            ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ));
        let different_generation = signed(&v3_payload(
            &device,
            OTHER_ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ));
        let different_purchase_terms = {
            let mut payload = v3_payload(&device, ACTIVATION_ID, LEASE_BASE, LEASE_BASE + 3_600);
            payload["updates_until"] = serde_json::json!(3_000_000_001_i64);
            signed(&payload)
        };
        let backwards_lease = signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            LEASE_BASE - 1,
            LEASE_BASE + 3_600,
        ));
        let expired_response = signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 1,
        ));

        for (index, body) in [
            "not json".to_string(),
            "{}".to_string(),
            serde_json::json!({ "entitlement": "not an object" }).to_string(),
            serde_json::json!({
                "entitlement": serde_json::from_str::<serde_json::Value>(&old).unwrap(),
                "extra": true,
            })
            .to_string(),
            response_for(&wrong_key),
            response_for(&tampered),
            response_for(&different_licence),
            response_for(&different_device),
            response_for(&different_generation),
            response_for(&different_purchase_terms),
            response_for(&backwards_lease),
            response_for(&expired_response),
        ]
        .into_iter()
        .enumerate()
        {
            let result = renew_saved_lease_with(|_| Ok(body.clone()));
            assert!(result.is_err(), "response {index}");
            assert!(
                stored_token().as_deref() == Some(old.as_str()),
                "response {index} preserved the stored token"
            );
        }
    }

    #[test]
    fn a_token_changed_while_the_request_is_pending_is_not_overwritten() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let old = signed(&v2_payload(&device));
        store(&path, &old);
        let mut replacement_payload = v2_payload(&device);
        replacement_payload["license_id"] =
            serde_json::json!("123e4567-e89b-12d3-a456-426614174000");
        let replacement = signed(&replacement_payload);
        let response = response_for(&signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        )));
        let _now = test_now_scope(LEASE_BASE + 1);

        let result = renew_saved_lease_with(|_| {
            store(&path, &replacement);
            Ok(response.clone())
        });
        assert_eq!(result, Ok(()));
        assert!(
            stored_token().as_deref() == Some(replacement.as_str()),
            "pending write kept the newer token"
        );
    }

    #[test]
    fn no_token_and_schema1_are_harmless_no_ops() {
        let (_first_path, _first_scope) = scoped_path();
        renew_saved_lease_with(|_| panic!("no token must not make a request"))
            .expect("no token is a no-op");

        let (path, _second_scope) = scoped_path();
        let schema1 = signed(&serde_json::json!({
            "schema_version": 1,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
        }));
        store(&path, &schema1);
        renew_saved_lease_with(|_| panic!("schema 1 must not make a request"))
            .expect("schema 1 is a no-op");
        assert!(
            stored_token().as_deref() == Some(schema1.as_str()),
            "schema 1 token kept"
        );
    }

    #[test]
    fn a_wrong_device_licence_is_refused_before_any_request() {
        let (path, _scope) = scoped_path();
        let old = signed(&v3_payload(
            OTHER_DEVICE,
            ACTIVATION_ID,
            LEASE_BASE,
            LEASE_BASE + 3_600,
        ));
        store(&path, &old);

        let result = renew_saved_lease_with(|_| panic!("wrong device must not make a request"));
        assert_eq!(result, Err(StudioEntitlementError::DeviceMismatch));
        assert!(
            stored_token().as_deref() == Some(old.as_str()),
            "wrong-device token kept"
        );
    }

    #[test]
    fn renewal_skips_missing_schema1_and_fresh_schema3() {
        {
            let (_path, _scope) = scoped_path();
            renew_saved_lease_if_due_with(|| panic!("missing token must not renew"))
                .expect("missing token is a no-op");
        }

        {
            let (path, _scope) = scoped_path();
            let schema1 = signed(&serde_json::json!({
                "schema_version": 1,
                "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT,
                "issued_at": 100,
                "updates_until": 3_000_000_000_i64,
            }));
            store(&path, &schema1);
            renew_saved_lease_if_due_with(|| panic!("schema 1 must not renew"))
                .expect("schema 1 is a no-op");
        }

        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let now = LEASE_BASE;
        let _now = test_now_scope(now);
        let fresh = signed(&v3_payload(
            &device,
            ACTIVATION_ID,
            now,
            now + RENEWAL_WINDOW_SECONDS + 1,
        ));
        store(&path, &fresh);
        renew_saved_lease_if_due_with(|| panic!("a fresh lease must not renew"))
            .expect("a fresh lease is not due");
    }

    #[test]
    fn renewal_is_due_for_schema2_near_expiry_and_expired_schema3() {
        let device = device_id().expect("test device id");
        let now = LEASE_BASE;
        let _now = test_now_scope(now);

        {
            let (path, _scope) = scoped_path();
            store(&path, &signed(&v2_payload(&device)));
            let mut calls = 0;
            renew_saved_lease_if_due_with(|| {
                calls += 1;
                Ok(())
            })
            .expect("v2 migration is due");
            assert_eq!(calls, 1);
        }

        {
            let (path, _scope) = scoped_path();
            store(
                &path,
                &signed(&v3_payload(
                    &device,
                    ACTIVATION_ID,
                    now,
                    now + RENEWAL_WINDOW_SECONDS,
                )),
            );
            let mut calls = 0;
            renew_saved_lease_if_due_with(|| {
                calls += 1;
                Ok(())
            })
            .expect("seven days left is due");
            assert_eq!(calls, 1);
        }

        {
            let (path, _scope) = scoped_path();
            store(
                &path,
                &signed(&v3_payload(&device, ACTIVATION_ID, now - 3_600, now - 1)),
            );
            let mut calls = 0;
            renew_saved_lease_if_due_with(|| {
                calls += 1;
                Ok(())
            })
            .expect("an expired lease is due");
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn a_failed_renewal_keeps_the_token_and_retries_after_an_hour() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let now = LEASE_BASE;
        let token = signed(&v3_payload(&device, ACTIVATION_ID, now, now + 3_600));
        store(&path, &token);
        let mut calls = 0;

        {
            let _now = test_now_scope(now);
            let result = renew_saved_lease_if_due_with(|| {
                calls += 1;
                Err(StudioEntitlementError::RenewalRequired)
            });
            assert_eq!(result, Err(StudioEntitlementError::RenewalRequired));
        }
        assert!(
            stored_token().as_deref() == Some(token.as_str()),
            "failed renewal kept the stored token"
        );
        assert_eq!(stored_renewal_timestamp(&path), Some(now));

        {
            let _now = test_now_scope(now + RENEWAL_RETRY_SECONDS - 1);
            renew_saved_lease_if_due_with(|| panic!("the hourly throttle must skip"))
                .expect("throttled renewal is a no-op");
            assert_eq!(calls, 1);
        }

        {
            let _now = test_now_scope(now + RENEWAL_RETRY_SECONDS);
            let result = renew_saved_lease_if_due_with(|| {
                calls += 1;
                Err(StudioEntitlementError::RenewalRequired)
            });
            assert_eq!(result, Err(StudioEntitlementError::RenewalRequired));
            assert_eq!(calls, 2);
        }
    }

    #[test]
    fn a_successful_due_renewal_uses_the_same_hourly_throttle() {
        let (path, _scope) = scoped_path();
        let device = device_id().expect("test device id");
        let now = LEASE_BASE;
        store(
            &path,
            &signed(&v3_payload(&device, ACTIVATION_ID, now, now + 3_600)),
        );
        let mut calls = 0;

        {
            let _now = test_now_scope(now);
            renew_saved_lease_if_due_with(|| {
                calls += 1;
                Ok(())
            })
            .expect("renewal succeeds");
        }
        {
            let _now = test_now_scope(now + RENEWAL_RETRY_SECONDS - 1);
            renew_saved_lease_if_due_with(|| panic!("the hourly throttle must skip"))
                .expect("throttled renewal is a no-op");
            assert_eq!(calls, 1);
        }
        {
            let _now = test_now_scope(now + RENEWAL_RETRY_SECONDS);
            renew_saved_lease_if_due_with(|| {
                calls += 1;
                Ok(())
            })
            .expect("renewal is due again");
            assert_eq!(calls, 2);
        }
    }

    #[test]
    fn corrupt_renewal_state_cannot_suppress_retry() {
        let device = device_id().expect("test device id");
        let now = LEASE_BASE;
        let cases = [
            "not json".to_string(),
            serde_json::json!({ "last_attempt_unix": now + 86_400 }).to_string(),
            serde_json::json!({ "last_attempt_unix": 0 }).to_string(),
            serde_json::json!({ "last_attempt_unix": -1 }).to_string(),
            serde_json::json!({ "last_attempt_unix": 1 }).to_string(),
            serde_json::json!({ "last_attempt_unix": "soon" }).to_string(),
        ];

        for contents in cases {
            let (path, _scope) = scoped_path();
            store(
                &path,
                &signed(&v3_payload(&device, ACTIVATION_ID, now, now + 3_600)),
            );
            store_renewal_state(&path, &contents);
            let _now = test_now_scope(now);
            let mut calls = 0;
            renew_saved_lease_if_due_with(|| {
                calls += 1;
                Ok(())
            })
            .expect("corrupt state still allows an attempt");
            assert_eq!(calls, 1, "{contents}");
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod windows_tests {
    use super::*;

    fn signed_token(device: Option<&str>, updates_until: i64) -> String {
        let mut payload = serde_json::json!({
            "schema_version": 1,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": updates_until,
        });
        if let Some(device) = device {
            payload["schema_version"] = 2.into();
            payload["install_id"] = device.into();
            payload["licensee"] = "user@example.invalid".into();
            payload["devices_max"] = 3.into();
        }
        signed_token_for_test(
            &ed25519_dalek::SigningKey::from_bytes(&[7; 32]),
            payload.to_string().as_bytes(),
        )
    }

    #[test]
    fn activation_checks_signature_device_and_build_coverage() {
        let path = new_test_entitlement_path();
        let mut scope = test_entitlement_path_scope(path.clone());
        scope.cleanup_directory = path.parent().map(Path::to_path_buf);
        // This test is about the licence states themselves, not the trial.
        let _trial = crate::studio_trial::test_trial_used_up();
        let capabilities = StudioCapabilities {
            static_presentation: true,
            ..Default::default()
        };
        assert_eq!(
            ensure_export_allowed(capabilities),
            Err(StudioEntitlementError::NotActivated)
        );
        assert_eq!(
            activate_token("{}"),
            Err(StudioEntitlementError::InvalidEntitlement)
        );
        let other = signed_token(Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"), 300);
        assert_eq!(
            activate_token(&other),
            Err(StudioEntitlementError::DeviceMismatch)
        );
        let expired = signed_token(None, 150);
        activate_token(&expired).unwrap();
        assert_eq!(
            ensure_export_allowed(capabilities),
            Err(StudioEntitlementError::UpdateAccessEnded)
        );
        let valid = signed_token(device_id().as_deref(), 300);
        activate_token(&valid).unwrap();
        assert_eq!(stored_token(), Some(valid));
        assert!(ensure_export_allowed(capabilities).is_ok());
        assert!(matches!(current_status(), StudioStatus::Active { .. }));
    }

    #[test]
    fn build_configuration_requires_a_valid_public_key_and_timestamp() {
        let signing = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let encoded = URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes());
        assert!(parse_build_configuration(Some(&encoded), Some("200")).is_ok());
        assert!(parse_build_configuration(None, Some("200")).is_err());
        assert!(parse_build_configuration(Some(&encoded), Some("0")).is_err());
        assert!(parse_build_configuration(Some("invalid"), Some("200")).is_err());
    }
}

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    use super::*;
    #[test]
    fn neural_upscale_requires_studio_without_changing_free_image_exports() {
        let transform = StaticImageTransform::default();
        assert!(!capabilities_for_static_image(transform).requires_studio());
        let capabilities = StudioCapabilities {
            image_upscale: true,
            ..capabilities_for_static_image(transform)
        };
        assert!(capabilities.image_upscale);
        assert!(capabilities.requires_studio());
        let path = scratch_path();
        let _path = test_entitlement_path_scope(path);
        // The free trial would otherwise let this output through.
        let _trial = crate::studio_trial::test_trial_used_up();
        assert_eq!(
            ensure_export_allowed(capabilities),
            Err(StudioEntitlementError::NotActivated)
        );
    }

    #[test]
    fn a_decorative_style_needs_studio_but_a_clean_still_stays_free() {
        let clean = StaticImageTransform::default();
        assert!(!capabilities_for_image_style(clean, false).requires_studio());
        let styled = capabilities_for_image_style(clean, true);
        assert!(styled.studio_style);
        assert!(styled.requires_studio());
    }

    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ed25519_dalek::{Signer, SigningKey};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn synthetic_signing_key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn signed_token(signing_key: &SigningKey, payload: &[u8]) -> String {
        let signature = signing_key.sign(payload);
        serde_json::json!({
            "key_id": KEY_ID,
            "payload": URL_SAFE_NO_PAD.encode(payload),
            "signature": URL_SAFE_NO_PAD.encode(signature.to_bytes()),
        })
        .to_string()
    }

    fn valid_payload(updates_until: i64) -> Vec<u8> {
        serde_json::json!({
            "schema_version": 1,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": updates_until,
        })
        .to_string()
        .into_bytes()
    }

    fn video_state() -> VideoEditState {
        VideoEditState::new(crate::recording::editor::model::VideoMetadata {
            path: PathBuf::from("/nonexistent/studio-entitlement-fixture.mp4"),
            duration_seconds: 10.0,
            width: 1920,
            height: 1080,
            file_size_bytes: 0,
            has_audio: false,
            frame_rate: 30.0,
        })
    }

    fn scratch_path() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "apexshot-studio-entitlement-{}-{stamp}.json",
                std::process::id()
            ))
            .join("entitlement.json")
    }

    #[test]
    fn strict_signature_verifies_the_exact_original_payload_bytes() {
        let signing_key = synthetic_signing_key();
        let key = signing_key.verifying_key();
        let payload = br#"{ "schema_version": 1, "license_id": "550e8400-e29b-41d4-a716-446655440000", "product": "apexshot-studio", "issued_at": 100, "updates_until": 300 }"#;
        let token = signed_token(&signing_key, payload);

        assert_eq!(verify_token(&token, &key).unwrap().updates_until, 300);

        let envelope: EntitlementEnvelope = serde_json::from_str(&token).unwrap();
        let mut changed_payload = URL_SAFE_NO_PAD.decode(envelope.payload).unwrap();
        changed_payload.insert(1, b' ');
        let tampered = serde_json::json!({
            "key_id": KEY_ID,
            "payload": URL_SAFE_NO_PAD.encode(changed_payload),
            "signature": envelope.signature,
        })
        .to_string();
        assert_eq!(
            verify_token(&tampered, &key),
            Err(StudioEntitlementError::InvalidEntitlement)
        );
    }

    #[test]
    fn cloud_issuer_golden_token_verifies_against_its_exact_payload_bytes() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/studio-entitlement-v1.json"))
                .unwrap();
        let public_key = fixture["public_key"].as_str().unwrap();
        let release_timestamp = fixture["release_timestamp"].as_i64().unwrap();
        let release_timestamp_text = release_timestamp.to_string();
        let configuration =
            parse_build_configuration(Some(public_key), Some(&release_timestamp_text)).unwrap();
        assert_eq!(
            verifying_key_fingerprint(&configuration.verifying_key),
            "10ba682c8ad13513971e8b56881aab8bd702bb807796eca81932c735a94d6e6d"
        );
        let envelope = &fixture["envelope"];
        let payload = decode_base64url(envelope["payload"].as_str().unwrap()).unwrap();

        assert_eq!(
            payload,
            fixture["payload_json"].as_str().unwrap().as_bytes()
        );
        let entitlement =
            verify_token(&envelope.to_string(), &configuration.verifying_key).unwrap();
        assert_eq!(
            entitlement.license_id,
            "123e4567-e89b-12d3-a456-426614174000"
        );
        assert_eq!(entitlement.issued_at, 1_792_022_400);
        assert_eq!(entitlement.updates_until, 1_823_558_400);
        assert!(build_is_covered(
            configuration.release_timestamp,
            entitlement.updates_until
        ));
    }

    #[test]
    fn token_fields_and_signature_are_all_required_and_validated() {
        let signing_key = synthetic_signing_key();
        let key = signing_key.verifying_key();
        let valid = valid_payload(300);
        let token = signed_token(&signing_key, &valid);
        assert!(verify_token(&token, &key).is_ok());
        let envelope: EntitlementEnvelope = serde_json::from_str(&token).unwrap();
        for malformed in [
            String::new(),
            "not-json".to_string(),
            serde_json::json!({
                "key_id": KEY_ID,
                "payload": envelope.payload,
                "signature": envelope.signature,
                "extra": true,
            })
            .to_string(),
            serde_json::json!({
                "key_id": KEY_ID,
                "payload": "AA=",
                "signature": "AA",
            })
            .to_string(),
        ] {
            assert_eq!(
                verify_token(&malformed, &key),
                Err(StudioEntitlementError::InvalidEntitlement)
            );
        }

        for payload in [
            serde_json::json!({
                "schema_version": 2,
                "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT,
                "issued_at": 100,
                "updates_until": 300,
            })
            .to_string()
            .into_bytes(),
            serde_json::json!({
                "schema_version": 1,
                "license_id": "not-a-uuid",
                "product": PRODUCT,
                "issued_at": 100,
                "updates_until": 300,
            })
            .to_string()
            .into_bytes(),
            serde_json::json!({
                "schema_version": 1,
                "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": "apexshot-cloud",
                "issued_at": 100,
                "updates_until": 300,
            })
            .to_string()
            .into_bytes(),
            serde_json::json!({
                "schema_version": 1,
                "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT,
                "issued_at": 301,
                "updates_until": 300,
            })
            .to_string()
            .into_bytes(),
            serde_json::json!({
                "schema_version": 1,
                "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT,
                "issued_at": 100,
                "updates_until": 300,
                "extra": true,
            })
            .to_string()
            .into_bytes(),
        ] {
            assert_eq!(
                verify_token(&signed_token(&signing_key, &payload), &key),
                Err(StudioEntitlementError::InvalidEntitlement)
            );
        }
    }

    #[test]
    fn update_eligibility_uses_the_immutable_build_marker_not_wall_clock() {
        let signing_key = synthetic_signing_key();
        let key = signing_key.verifying_key();
        let token = signed_token(&signing_key, &valid_payload(300));
        let entitlement = verify_token(&token, &key).unwrap();

        assert!(build_is_covered(250, entitlement.updates_until));
        assert!(build_is_covered(300, entitlement.updates_until));
        assert!(!build_is_covered(301, entitlement.updates_until));
    }

    #[test]
    fn update_notice_coverage_uses_only_the_target_release_marker() {
        let entitlement: EntitlementPayload = serde_json::from_slice(&valid_payload(300)).unwrap();
        let current_key_fingerprint =
            verifying_key_fingerprint(&synthetic_signing_key().verifying_key());

        assert_eq!(
            update_coverage(
                Some(299),
                Some(&current_key_fingerprint),
                Some(&entitlement),
                &current_key_fingerprint
            ),
            StudioUpdateCoverage::Included
        );
        assert_eq!(
            update_coverage(
                Some(300),
                Some(&current_key_fingerprint),
                Some(&entitlement),
                &current_key_fingerprint
            ),
            StudioUpdateCoverage::Included
        );
        assert_eq!(
            update_coverage(
                Some(301),
                Some(&current_key_fingerprint),
                Some(&entitlement),
                &current_key_fingerprint
            ),
            StudioUpdateCoverage::NotIncluded
        );
        assert_eq!(
            update_coverage(
                None,
                Some(&current_key_fingerprint),
                Some(&entitlement),
                &current_key_fingerprint
            ),
            StudioUpdateCoverage::Unknown
        );
        assert_eq!(
            update_coverage(
                Some(301),
                Some("b".repeat(64).as_str()),
                Some(&entitlement),
                &current_key_fingerprint
            ),
            StudioUpdateCoverage::Unknown
        );
        assert_eq!(
            update_coverage(
                Some(301),
                Some(&current_key_fingerprint),
                None,
                &current_key_fingerprint
            ),
            StudioUpdateCoverage::NotApplicable
        );
    }

    #[test]
    fn export_guard_distinguishes_missing_invalid_and_uncovered_tokens() {
        let path = scratch_path();
        let _path = test_entitlement_path_scope(path.clone());
        // No free trial here: this test is about licence failures.
        let _trial = crate::studio_trial::test_trial_used_up();
        let capabilities = StudioCapabilities {
            advanced_zoom: true,
            ..StudioCapabilities::default()
        };
        assert_eq!(
            ensure_export_allowed(capabilities),
            Err(StudioEntitlementError::NotActivated)
        );

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not-json").unwrap();
        assert_eq!(
            ensure_export_allowed(capabilities),
            Err(StudioEntitlementError::InvalidEntitlement)
        );

        let signing_key = synthetic_signing_key();
        write_token_atomically(&path, &signed_token(&signing_key, &valid_payload(199))).unwrap();
        assert_eq!(
            ensure_export_allowed(capabilities),
            Err(StudioEntitlementError::UpdateAccessEnded)
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn access_decision_distinguishes_free_licensed_trial_and_blocked() {
        let path = scratch_path();
        let _path = test_entitlement_path_scope(path.clone());
        let _trial = crate::studio_trial::test_trial_path_scope();

        assert_eq!(
            studio_access(StudioCapabilities::default()),
            StudioAccess::NotNeeded
        );

        let needed = StudioCapabilities {
            advanced_zoom: true,
            ..StudioCapabilities::default()
        };
        assert_eq!(studio_access(needed), StudioAccess::Trial { remaining: 3 });

        let signing_key = synthetic_signing_key();
        write_token_atomically(&path, &signed_token(&signing_key, &valid_payload(300))).unwrap();
        assert_eq!(studio_access(needed), StudioAccess::Licensed);
        assert_eq!(
            crate::studio_trial::trial_remaining(),
            crate::studio_trial::STUDIO_FREE_EXPORTS,
            "a licence never consumes the trial"
        );

        fs::remove_file(&path).unwrap();
        for _ in 0..crate::studio_trial::STUDIO_FREE_EXPORTS {
            crate::studio_trial::record_trial_export();
        }
        assert_eq!(
            studio_access(needed),
            StudioAccess::Blocked(StudioEntitlementError::NotActivated)
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn configuration_and_storage_failures_never_become_a_trial() {
        assert_eq!(
            access_for_licence_result(
                Err(StudioEntitlementError::ConfigurationUnavailable),
                crate::studio_trial::STUDIO_FREE_EXPORTS
            ),
            StudioAccess::Blocked(StudioEntitlementError::ConfigurationUnavailable)
        );
        assert_eq!(
            access_for_licence_result(
                Err(StudioEntitlementError::Storage("disk full".into())),
                crate::studio_trial::STUDIO_FREE_EXPORTS
            ),
            StudioAccess::Blocked(StudioEntitlementError::Storage("disk full".into()))
        );
        assert_eq!(
            access_for_licence_result(
                Err(StudioEntitlementError::NotActivated),
                crate::studio_trial::STUDIO_FREE_EXPORTS
            ),
            StudioAccess::Trial { remaining: 3 }
        );
        assert_eq!(access_for_licence_result(Ok(()), 0), StudioAccess::Licensed);
    }

    #[test]
    fn a_trial_export_passes_without_consuming_a_free_export() {
        let path = scratch_path();
        let _path = test_entitlement_path_scope(path);
        let _trial = crate::studio_trial::test_trial_path_scope();
        let capabilities = StudioCapabilities {
            advanced_zoom: true,
            ..StudioCapabilities::default()
        };

        assert_eq!(
            crate::studio_trial::trial_remaining(),
            crate::studio_trial::STUDIO_FREE_EXPORTS
        );
        assert_eq!(ensure_export_allowed(capabilities), Ok(()));
        assert_eq!(
            crate::studio_trial::trial_remaining(),
            crate::studio_trial::STUDIO_FREE_EXPORTS
        );

        assert_eq!(finish_trial_export(studio_access(capabilities)), Some(2));
        assert_eq!(crate::studio_trial::trial_remaining(), 2);
        assert_eq!(
            finish_trial_export(StudioAccess::Licensed),
            None,
            "a licensed output never consumes the trial"
        );
        assert_eq!(crate::studio_trial::trial_remaining(), 2);
    }

    #[test]
    fn activated_file_is_reverified_after_a_fresh_entitlement_path_scope() {
        let path = scratch_path();
        let signing_key = synthetic_signing_key();
        let token = signed_token(&signing_key, &valid_payload(300));
        let capabilities = StudioCapabilities {
            advanced_zoom: true,
            ..StudioCapabilities::default()
        };

        {
            let _path = test_entitlement_path_scope(path.clone());
            activate_token(&token).unwrap();
        }
        {
            let _fresh_path = test_entitlement_path_scope(path.clone());
            assert_eq!(ensure_export_allowed(capabilities), Ok(()));
            assert_eq!(
                current_status(),
                StudioStatus::Active { updates_until: 300 }
            );
        }

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invalid_activation_keeps_the_previous_valid_token() {
        let signing_key = synthetic_signing_key();
        let key = signing_key.verifying_key();
        let previous = signed_token(&signing_key, &valid_payload(300));
        let path = scratch_path();
        let configuration = BuildConfiguration {
            verifying_key: key,
            release_timestamp: 250,
        };
        write_token_atomically(&path, &previous).unwrap();
        assert_eq!(
            read_entitlement(&path, &configuration)
                .unwrap()
                .unwrap()
                .updates_until,
            300
        );

        assert_eq!(
            activate_token_at_path(&path, "not-json", &configuration),
            Err(StudioEntitlementError::InvalidEntitlement)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), previous);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invalid_token_diagnostics_do_not_echo_token_contents() {
        let token = "test-only-sensitive-token-content";
        let path = scratch_path();
        let error = activate_token_at_path(
            &path,
            token,
            &BuildConfiguration {
                verifying_key: synthetic_signing_key().verifying_key(),
                release_timestamp: 200,
            },
        )
        .unwrap_err();

        assert_eq!(error, StudioEntitlementError::InvalidEntitlement);
        assert!(!error.to_string().contains(token));
        assert!(!path.exists());
    }

    #[test]
    fn free_defaults_classic_animation_and_legacy_zero_ease_remain_free() {
        assert_eq!(ensure_export_allowed(StudioCapabilities::default()), Ok(()));
        let transform = StaticImageTransform::default();
        assert!(!capabilities_for_static_image(transform).requires_studio());

        let mut state = video_state();
        state.zoom_classic = true;
        state.zoom_clips.push(ZoomClip {
            ease_ms: 0,
            ..ZoomClip::default()
        });
        assert!(!capabilities_for_video(&state).requires_studio());

        state.zoom_camera.speed = 2.0;
        state.zoom_camera.smoothness = 0.9;
        state.zoom_camera.start_early = true;
        assert!(!capabilities_for_video(&state).requires_studio());

        let mut perspective = transform;
        perspective.perspective = 0.4;
        assert!(!capabilities_for_static_image(perspective).requires_studio());
        perspective.yaw = 5.0;
        assert!(capabilities_for_static_image(perspective).static_presentation);
    }

    #[test]
    fn unused_zoom_card_pose_fields_do_not_gate_export() {
        let mut state = video_state();
        state.zoom_clips.push(ZoomClip {
            rotation_y: 8.0,
            ..ZoomClip::default()
        });
        assert!(!capabilities_for_video(&state).requires_studio());
    }

    #[test]
    fn zoom_visibility_and_exported_segments_determine_studio_requirements() {
        let mut state = video_state();
        state.zoom_clips.push(ZoomClip {
            instant: true,
            hidden: true,
            ..ZoomClip::default()
        });
        assert!(!capabilities_for_video(&state).requires_studio());

        state.zoom_clips[0].hidden = false;
        state.zoom_hidden = true;
        assert!(!capabilities_for_video(&state).requires_studio());

        state.zoom_hidden = false;
        state.video_hidden = true;
        assert!(capabilities_for_video(&state).advanced_zoom);

        state.video_hidden = false;
        state.segments_kept[0] = false;
        assert!(!capabilities_for_video(&state).requires_studio());
    }

    fn redaction_mask(start: f64, end: f64) -> crate::recording::editor::redaction::RedactionMask {
        crate::recording::editor::redaction::RedactionMask {
            kind: crate::recording::editor::redaction::RedactionKind::Manual,
            spans: vec![crate::recording::editor::redaction::RedactionSpan {
                start,
                end,
                rect: crate::recording::editor::redaction::RedactionRect {
                    left: 0.25,
                    top: 0.25,
                    right: 0.75,
                    bottom: 0.75,
                },
            }],
        }
    }

    #[test]
    fn redaction_gates_export_even_when_zooms_are_hidden() {
        let mut state = video_state();
        state.zoom_hidden = true;
        state.redactions.push(redaction_mask(1.0, 2.0));

        let capabilities = capabilities_for_video(&state);
        assert!(capabilities.video_redaction);
        assert!(!capabilities.advanced_zoom);
        assert!(capabilities.requires_studio());
    }

    #[test]
    fn only_a_cutout_the_export_shows_needs_studio() {
        use crate::recording::editor::webcam::{
            CameraLayout, LayerSettings, LayoutCue, LayoutSettings,
        };
        let cue = |at, layout| LayoutCue {
            at,
            layout,
            position: None,
            cutout_x: None,
        };
        let mut state = video_state();
        state.webcam_clip = Some("camera.mp4".into());
        state.webcam_layouts = Some(LayoutSettings::default());
        assert!(!capabilities_for_video(&state).requires_studio());

        let end = state.content_end_seconds();
        let mut layouts = LayoutSettings {
            cues: vec![cue(end + 1.0, CameraLayout::CameraCutout)],
            ..LayoutSettings::default()
        };
        state.webcam_layouts = Some(layouts.clone());
        assert!(!capabilities_for_video(&state).camera_cutout);

        layouts.cues[0].at = 1.0;
        state.webcam_layouts = Some(layouts);
        assert!(capabilities_for_video(&state).camera_cutout);
        // Hiding the zoom lane says nothing about the camera.
        state.zoom_hidden = true;
        assert!(capabilities_for_video(&state).camera_cutout);

        // A default cutout replaced from the first instant never shows.
        state.webcam_layouts = Some(LayoutSettings {
            default_layout: CameraLayout::CameraCutout,
            cues: vec![cue(0.0, CameraLayout::CameraOverlay)],
            ..LayoutSettings::default()
        });
        assert!(!capabilities_for_video(&state).camera_cutout);

        state.webcam_layouts = Some(LayoutSettings {
            default_layout: CameraLayout::CameraCutout,
            ..LayoutSettings::default()
        });
        assert!(capabilities_for_video(&state).camera_cutout);
        state.webcam_settings = Some(LayerSettings {
            enabled: false,
            ..LayerSettings::default()
        });
        assert!(!capabilities_for_video(&state).camera_cutout);
        state.webcam_settings = None;
        state.webcam_clip = None;
        assert!(!capabilities_for_video(&state).camera_cutout);
    }

    #[test]
    fn redaction_in_a_removed_segment_does_not_gate_export() {
        let mut state = video_state();
        state.redactions.push(redaction_mask(1.0, 2.0));
        state.segments_kept[0] = false;

        let capabilities = capabilities_for_video(&state);
        assert!(!capabilities.video_redaction);
        assert!(!capabilities.requires_studio());
    }

    #[test]
    fn freeze_tail_and_its_early_window_are_part_of_the_exported_zoom() {
        let mut state = video_state();
        state.extend_last_segment(1.0);
        state.zoom_clips.push(ZoomClip {
            start: 10.5,
            end: 10.9,
            instant: true,
            ..ZoomClip::default()
        });
        assert!(capabilities_for_video(&state).advanced_zoom);

        state.zoom_clips[0].start = 10.8;
        state.zoom_clips[0].end = 11.0;
        state.zoom_clips[0].instant = false;
        state.zoom_camera.start_early = true;
        assert!(capabilities_for_video(&state).advanced_zoom);
    }

    #[test]
    fn camera_controls_and_instant_are_paid_only_on_active_applicable_zooms() {
        let mut state = video_state();
        state.zoom_camera.speed = 2.0;
        assert!(!capabilities_for_video(&state).requires_studio());

        state.zoom_camera.speed = 1.0;
        state.zoom_clips.push(ZoomClip::default());
        assert!(!capabilities_for_video(&state).requires_studio());

        state.zoom_clips[0].instant = true;
        assert!(capabilities_for_video(&state).advanced_zoom);

        state.zoom_clips[0].instant = false;
        state.zoom_clips[0].start = 1.0;
        state.zoom_clips[0].end = 3.0;
        state.zoom_camera.speed = 2.0;
        assert!(capabilities_for_video(&state).advanced_zoom);

        state.zoom_camera.speed = 1.0;
        state.zoom_camera.smoothness = 0.5;
        state.zoom_camera.start_early = true;
        assert!(capabilities_for_video(&state).advanced_zoom);
    }

    #[test]
    fn motion_blur_is_paid_only_when_an_animated_zoom_uses_it() {
        let mut state = video_state();
        state.zoom_camera.motion_blur = 0.4;
        assert!(!capabilities_for_video(&state).requires_studio());

        state.zoom_clips.push(ZoomClip::default());
        assert!(capabilities_for_video(&state).advanced_zoom);

        state.zoom_classic = true;
        assert!(capabilities_for_video(&state).advanced_zoom);
    }

    #[test]
    fn early_camera_window_covers_short_leads_and_lead_only_output_overlap() {
        let mut state = video_state();
        state.zoom_clips.push(ZoomClip {
            start: 0.2,
            end: 1.0,
            ..ZoomClip::default()
        });
        assert!(!capabilities_for_video(&state).requires_studio());
        state.zoom_camera.start_early = true;
        assert!(capabilities_for_video(&state).advanced_zoom);

        state.zoom_clips[0].start = 10.2;
        state.zoom_clips[0].end = 11.0;
        assert!(capabilities_for_video(&state).advanced_zoom);

        state.zoom_clips[0].start = 10.36;
        state.zoom_clips[0].end = 11.0;
        assert!(!capabilities_for_video(&state).requires_studio());
    }

    #[test]
    fn missing_or_malformed_official_build_configuration_is_unavailable() {
        let key = URL_SAFE_NO_PAD.encode(synthetic_signing_key().verifying_key().to_bytes());
        assert!(matches!(
            parse_build_configuration(None, Some("200")),
            Err(StudioEntitlementError::ConfigurationUnavailable)
        ));
        assert!(matches!(
            parse_build_configuration(Some(&key), None),
            Err(StudioEntitlementError::ConfigurationUnavailable)
        ));
        for timestamp in ["", "0", "0200", "200x", "9223372036854775808"] {
            assert!(matches!(
                parse_build_configuration(Some(&key), Some(timestamp)),
                Err(StudioEntitlementError::ConfigurationUnavailable)
            ));
        }
    }

    #[test]
    fn motion_export_is_studio_but_project_preview_is_not_a_capability_check() {
        assert!(capabilities_for_motion_export().motion_export);
        assert!(!StudioCapabilities::default().requires_studio());
    }

    fn verify_synthetic(
        payload: serde_json::Value,
    ) -> Result<EntitlementPayload, StudioEntitlementError> {
        let token = signed_token_for_test(&synthetic_signing_key(), payload.to_string().as_bytes());
        verify_token(&token, &synthetic_signing_key().verifying_key())
    }

    fn schema1_payload() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
        })
    }

    fn schema2_payload(install_id: &str) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 2,
            "license_id": "550e8400-e29b-41d4-a716-446655440000",
            "product": PRODUCT,
            "issued_at": 100,
            "updates_until": 3_000_000_000_i64,
            "install_id": install_id,
            "licensee": "buyer@example.com",
            "devices_max": 3,
        })
    }

    #[test]
    fn schema1_licences_still_verify_after_device_binding_lands() {
        // Regression: deny_unknown_fields means a non-optional v2 field would
        // lock every pre-existing customer out on upgrade.
        let entitlement = verify_synthetic(schema1_payload()).expect("v1 must still verify");
        assert_eq!(entitlement.schema_version, 1);
        assert!(!bound_to_other_device(&entitlement, Some("any-device")));
        assert!(!bound_to_other_device(&entitlement, None));
    }

    #[test]
    fn schema1_licences_issued_before_the_device_binding_cutoff_stay_valid() {
        let mut payload = schema1_payload();
        payload["issued_at"] = serde_json::json!(UNBOUND_SCHEMA_ISSUED_BEFORE - 1);
        let entitlement =
            verify_synthetic(payload).expect("licences issued before the cutoff stay valid");
        assert_eq!(entitlement.schema_version, 1);
    }

    #[test]
    fn schema1_licences_issued_at_or_after_the_cutoff_are_retired() {
        for issued_at in [
            UNBOUND_SCHEMA_ISSUED_BEFORE,
            UNBOUND_SCHEMA_ISSUED_BEFORE + 86_400 * 30,
        ] {
            let mut payload = schema1_payload();
            payload["issued_at"] = serde_json::json!(issued_at);
            assert_eq!(
                verify_synthetic(payload),
                Err(StudioEntitlementError::UnboundLicenceRetired)
            );
        }
    }

    #[test]
    fn a_stored_retired_unbound_licence_reports_a_device_mismatch() {
        let path = scratch_path();
        let _scope = test_entitlement_path_scope(path.clone());
        let mut payload = schema1_payload();
        payload["issued_at"] = serde_json::json!(UNBOUND_SCHEMA_ISSUED_BEFORE);
        let token = signed_token_for_test(&synthetic_signing_key(), payload.to_string().as_bytes());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, token).unwrap();
        assert_eq!(current_status(), StudioStatus::DeviceMismatch);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_retired_unbound_licence_is_never_saved() {
        let path = scratch_path();
        let configuration = build_configuration().expect("test build config");
        let mut payload = schema1_payload();
        payload["issued_at"] = serde_json::json!(UNBOUND_SCHEMA_ISSUED_BEFORE);
        let token = signed_token_for_test(&synthetic_signing_key(), payload.to_string().as_bytes());
        let result = activate_token_at_path(&path, &token, &configuration);
        assert_eq!(result, Err(StudioEntitlementError::UnboundLicenceRetired));
        assert!(!path.exists());
    }

    #[test]
    fn schema2_licences_issued_after_the_cutoff_still_verify_for_their_device() {
        let device = "8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b";
        let mut payload = schema2_payload(device);
        payload["issued_at"] = serde_json::json!(UNBOUND_SCHEMA_ISSUED_BEFORE + 86_400);
        let entitlement = verify_synthetic(payload).expect("schema 2 verifies after the cutoff");
        assert_eq!(entitlement.schema_version, 2);
        assert!(!bound_to_other_device(&entitlement, Some(device)));
    }

    #[test]
    fn schema2_licence_matches_only_the_device_it_was_issued_to() {
        let device = "8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b";
        let entitlement = verify_synthetic(schema2_payload(device)).expect("v2 verifies");
        assert!(!bound_to_other_device(&entitlement, Some(device)));
        assert!(!bound_to_other_device(
            &entitlement,
            Some(&device.to_ascii_uppercase())
        ));
        assert!(bound_to_other_device(
            &entitlement,
            Some("11111111-2222-3333-4444-555555555555")
        ));
        // A machine that cannot read its own id must not be granted the licence.
        assert!(bound_to_other_device(&entitlement, None));
    }

    #[test]
    fn schema2_requires_a_well_formed_binding() {
        for broken in [
            serde_json::json!({
                "schema_version": 2, "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT, "issued_at": 100, "updates_until": 3_000_000_000_i64,
                "licensee": "buyer@example.com", "devices_max": 3,
            }),
            schema2_payload("not-a-uuid"),
            serde_json::json!({
                "schema_version": 2, "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT, "issued_at": 100, "updates_until": 3_000_000_000_i64,
                "install_id": "8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b",
                "licensee": "   ", "devices_max": 3,
            }),
            serde_json::json!({
                "schema_version": 2, "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT, "issued_at": 100, "updates_until": 3_000_000_000_i64,
                "install_id": "8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b",
                "licensee": "buyer@example.com", "devices_max": 0,
            }),
            serde_json::json!({
                "schema_version": 2, "license_id": "550e8400-e29b-41d4-a716-446655440000",
                "product": PRODUCT, "issued_at": 100, "updates_until": 3_000_000_000_i64,
                "install_id": "8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b",
                "licensee": "buyer@example.com", "devices_max": 17,
            }),
        ] {
            assert_eq!(
                verify_synthetic(broken),
                Err(StudioEntitlementError::InvalidEntitlement)
            );
        }
    }

    #[test]
    fn schema1_rejects_binding_fields_and_unknown_versions() {
        let mut with_binding = schema1_payload();
        with_binding["install_id"] = serde_json::json!("8f14e45f-ceea-467f-a1b2-3c5d6e7f8a9b");
        assert_eq!(
            verify_synthetic(with_binding),
            Err(StudioEntitlementError::InvalidEntitlement)
        );

        let mut unknown = schema1_payload();
        unknown["schema_version"] = serde_json::json!(3);
        assert_eq!(
            verify_synthetic(unknown),
            Err(StudioEntitlementError::InvalidEntitlement)
        );
    }

    #[test]
    fn a_token_for_another_device_is_never_saved() {
        let path = scratch_path();
        let configuration = build_configuration().expect("test build config");
        let other = "11111111-2222-3333-4444-555555555555";
        let token = signed_token_for_test(
            &synthetic_signing_key(),
            schema2_payload(other).to_string().as_bytes(),
        );
        let result = activate_token_at_path(&path, &token, &configuration);
        // Either the local id differs (mismatch) or cannot be read (also refused);
        // both must leave nothing on disk.
        assert_eq!(result, Err(StudioEntitlementError::DeviceMismatch));
        assert!(!path.exists());
    }

    #[test]
    fn an_activation_link_saves_a_device_bound_licence() {
        let device = device_id().expect("test device id");
        let token = signed_token_for_test(
            &synthetic_signing_key(),
            schema2_payload(&device).to_string().as_bytes(),
        );
        let encoded = URL_SAFE_NO_PAD.encode(token.as_bytes());
        let mut padded = encoded.clone();
        while !padded.len().is_multiple_of(4) {
            padded.push('=');
        }

        for (prefix, value) in [
            ("apexshot://studio/activate?", encoded),
            ("apexshot://studio/activate/?", padded.clone()),
            ("apexshot://studio/activate?", padded.replace('=', "%3D")),
        ] {
            let path = scratch_path();
            let _scope = test_entitlement_path_scope(path.clone());
            let url = format!("{prefix}token={value}");
            assert_eq!(activate_from_url(&url), Ok(()));
            assert_eq!(
                current_status(),
                StudioStatus::Active {
                    updates_until: 3_000_000_000
                }
            );
            let _ = fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn malformed_activation_links_are_rejected_without_writing() {
        let path = scratch_path();
        let _scope = test_entitlement_path_scope(path.clone());
        let oversized = "A".repeat(MAX_TOKEN_BYTES * 2);
        for url in [
            "https://studio/activate?token=e30".to_string(),
            "apexshot://studio/purchase?token=e30".to_string(),
            "apexshot://studio/activate".to_string(),
            "apexshot://studio/activate?from=app".to_string(),
            "apexshot://studio/activate?token=".to_string(),
            "apexshot://studio/activate?token=not*base64".to_string(),
            "apexshot://studio/activate?token=e30&from=app".to_string(),
            "apexshot://studio/activate?token=e30#fragment".to_string(),
            "apexshot://studio/activate?token=%ZZ".to_string(),
            format!("apexshot://studio/activate?token={oversized}"),
        ] {
            assert_eq!(
                activate_from_url(&url),
                Err(StudioEntitlementError::InvalidEntitlement),
                "{url}"
            );
            assert!(!path.exists());
        }
    }

    #[test]
    fn user_facing_errors_localize_without_changing_display() {
        let renewal = StudioEntitlementError::RenewalRequired;
        assert_eq!(
            renewal.to_string(),
            "This Studio licence needs to be renewed. Connect this device to the internet and renew from Studio settings; you don't need to buy Studio again."
        );
        assert_eq!(
            renewal.localized_message(),
            t("This Studio licence needs to be renewed. Connect this device to the internet and renew from Studio settings; you don't need to buy Studio again.")
        );

        let mismatch = StudioEntitlementError::DeviceMismatch;
        assert_eq!(
            mismatch.to_string(),
            "This Studio licence is bound to a different device"
        );
        assert!(mismatch.localized_message().contains("Device ID"));
        assert!(mismatch.localized_message().contains("apexshot.org/studio"));

        let storage = StudioEntitlementError::Storage("disk full".into());
        assert_eq!(
            storage.to_string(),
            "Studio entitlement storage failed: disk full"
        );
        assert!(storage.localized_message().contains("disk full"));
    }
}
