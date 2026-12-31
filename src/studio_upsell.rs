//! The in-editor card that offers Studio at the moment an export needs it.

use crate::i18n::t;
use crate::studio_entitlement::{
    activate_token, ensure_export_allowed, studio_page_url, StudioCapabilities,
    StudioEntitlementError,
};
use gtk4::{
    glib, prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, CssProvider, Entry,
    EventControllerKey, Image, Label, Orientation, Overlay, PropagationPhase, Revealer,
    RevealerTransitionType,
};
use std::cell::Cell;
use std::rc::Rc;

#[cfg(test)]
const STUDIO_URL: &str = "https://apexshot.org/studio";
const SCRIM_CLASS: &str = "apexshot-studio-scrim";
pub(crate) const LIGHT_CLASS: &str = "apexshot-studio-light";
const CARD_WIDTH: f64 = 600.0;
const NATURAL_WIDTH_CHARS: i32 = 20;
const CTA_WIDTH: f64 = 320.0;
const HEADLINE_WIDTH_CHARS: i32 = 26;
const OFFER_TITLE_WIDTH_CHARS: i32 = 34;
const OFFER_SUBTITLE_WIDTH_CHARS: i32 = 60;
const OFFER_TERMS_WIDTH_CHARS: i32 = 52;

/// The scale the sheet is authored against. GDK already reports a scaled
/// display on Linux, so only Windows needs the conversion.
fn ui_scale() -> f64 {
    #[cfg(target_os = "windows")]
    {
        crate::platform::ui_scale()
    }
    #[cfg(not(target_os = "windows"))]
    {
        1.0
    }
}

/// Logical size to device pixels, the way the editor's own widgets do it.
/// Shared with the cloud upgrade card so both cards keep the same metrics.
pub(crate) fn px(value: f64) -> i32 {
    (value * ui_scale()).round() as i32
}

const CSS: &str = r#"
    window.apexshot-studio-prompt { background: transparent; }
    .apexshot-studio-scrim {
        background: rgba(0, 0, 0, 0.55);
        border-radius: 12px;
    }
    .apexshot-studio-card {
        font-family: 'Inter', 'Noto Sans', system-ui, sans-serif;
        background: #141414;
        color: #f1f1f3;
        border: 1px solid rgba(255, 255, 255, 0.10);
        border-radius: 14px;
        box-shadow: none;
    }
    /* Only the in-editor overlay, not standalone purchase or release windows. */
    .apexshot-studio-scrim .apexshot-studio-card {
        border-radius: 22px;
        box-shadow: 0 16px 44px alpha(black, 0.32);
    }
    .apexshot-studio-scrim:not(.apexshot-studio-light) .apexshot-studio-card:not(.apexshot-studio-card-purchase) {
        background: linear-gradient(to bottom, #292625, #202020);
    }
    .apexshot-studio-scrim button.apexshot-studio-primary,
    .apexshot-studio-scrim button.apexshot-studio-ghost,
    .apexshot-studio-scrim button.apexshot-studio-activate {
        border-radius: 8px;
    }
    .apexshot-studio-body { padding: 18px; }
    .apexshot-studio-body.apexshot-studio-body-offer { padding: 0 28px 22px 28px; }
    .apexshot-studio-body.apexshot-studio-body-status { padding: 22px 24px; }
    .apexshot-studio-body-status .apexshot-studio-title { font-size: 17px; }
    .apexshot-studio-status-icon {
        min-width: 34px;
        min-height: 34px;
        -gtk-icon-size: 18px;
        border-radius: 9px;
        background: alpha(#ff670d, 0.15);
        color: #ff9d66;
    }
    .apexshot-studio-light .apexshot-studio-status-icon { color: #9c3900; }
    .apexshot-studio-actions { border-top: 1px solid alpha(white, 0.08); padding-top: 14px; }
    .apexshot-studio-light .apexshot-studio-actions { border-top-color: alpha(#111827, 0.10); }

    /* The release highlights in a Studio card: the card surface sized to its
       content, a quiet list under the hero, and the Studio pill for the
       features that need a license. */
    window.apexshot-whats-new { background: transparent; }
    .apexshot-whats-new-body { padding: 0 28px 24px 28px; }
    .apexshot-whats-new-row { padding: 14px 0; }
    .apexshot-whats-new-divider {
        min-height: 1px;
        background: rgba(255, 255, 255, 0.10);
    }
    .apexshot-whats-new-title {
        font-size: 14px;
        font-weight: 600;
        letter-spacing: -0.1px;
        color: #f1f1f3;
    }
    .apexshot-whats-new-copy {
        margin-top: 4px;
        font-size: 13px;
        color: rgba(255, 255, 255, 0.55);
    }
    .apexshot-whats-new-pill {
        padding: 2px 9px;
        border-radius: 999px;
        background: alpha(#ff670d, 0.14);
        color: #ff670d;
        font-size: 11px;
        font-weight: 600;
    }

    .apexshot-studio-title {
        color: #f1f1f3;
        font-size: 15px;
        font-weight: 600;
        letter-spacing: -0.2px;
    }
    .apexshot-studio-subtitle {
        font-size: 13px;
        color: rgba(255, 255, 255, 0.55);
    }
    .apexshot-studio-headline {
        font-size: 40px;
        font-weight: 400;
        letter-spacing: -1.4px;
        color: #f1f1f3;
        /* A soft glow in the card's colour quiets the dots behind the words. */
        text-shadow: 0 0 22px #141414, 0 0 10px #141414, 0 0 4px #141414;
    }
    .apexshot-studio-headline-compact { font-size: 30px; }
    .apexshot-studio-lede {
        font-size: 13px;
        color: rgba(255, 255, 255, 0.55);
        text-shadow: 0 0 12px #141414, 0 0 4px #141414;
    }
    .apexshot-studio-note { font-size: 12px; color: rgba(255, 255, 255, 0.50); }
    .apexshot-studio-fineprint { font-size: 11px; color: rgba(255, 255, 255, 0.40); }
    .apexshot-studio-separator { font-size: 12px; color: rgba(255, 255, 255, 0.25); }
    .apexshot-studio-feedback { font-size: 12px; color: #ff8a80; }

    .apexshot-studio-card button {
        background-image: none;
        text-shadow: none;
        -gtk-icon-shadow: none;
        box-shadow: none;
    }
    button.apexshot-studio-primary,
    button.apexshot-studio-activate {
        min-height: 34px;
        padding: 0 16px;
        border: none;
        border-radius: 7px;
        background: #ff670d;
        color: #ffffff;
        font-size: 12px;
        font-weight: 600;
    }
    button.apexshot-studio-primary:hover,
    button.apexshot-studio-activate:hover { background: #ff792b; }
    button.apexshot-studio-primary:active,
    button.apexshot-studio-activate:active { background: #e65c0a; }
    button.apexshot-studio-primary.apexshot-whats-new-action {
        min-height: 30px;
        padding: 0 18px;
        border-radius: 8px;
        font-size: 13px;
    }
    button.apexshot-studio-primary.apexshot-studio-cta {
        min-height: 40px;
        border-radius: 8px;
        font-size: 13px;
    }
    button.apexshot-studio-ghost,
    button.apexshot-studio-link {
        min-height: 30px;
        padding: 0 10px;
        border: none;
        border-radius: 7px;
        background: transparent;
        color: rgba(255, 255, 255, 0.62);
        font-size: 12px;
        font-weight: 600;
    }
    button.apexshot-studio-ghost:hover,
    button.apexshot-studio-link:hover { background: alpha(white, 0.08); color: #f1f1f3; }
    button.apexshot-studio-close {
        min-width: 28px;
        min-height: 28px;
        padding: 0;
        border: none;
        border-radius: 999px;
        background: transparent;
        color: rgba(255, 255, 255, 0.62);
    }
    button.apexshot-studio-close:hover { background: alpha(white, 0.10); color: #ffffff; }
    button.apexshot-studio-close:active { background: alpha(white, 0.14); }
    button.apexshot-studio-close image { -gtk-icon-size: 14px; }
    button.apexshot-studio-activate:disabled {
        background: alpha(white, 0.06);
        color: rgba(255, 255, 255, 0.35);
    }
    entry.apexshot-studio-entry {
        min-height: 34px;
        padding: 0 10px;
        border: 1px solid rgba(255, 255, 255, 0.14);
        border-radius: 7px;
        background: #17171b;
        color: #f1f1f3;
        font-size: 12px;
        box-shadow: none;
    }
    entry.apexshot-studio-entry:focus-within { border-color: rgba(255, 255, 255, 0.30); }

    /* Light theme, mirroring the editor's palette. */
    .apexshot-studio-light.apexshot-studio-scrim { background: rgba(17, 24, 39, 0.28); }
    .apexshot-studio-light .apexshot-studio-card,
    .apexshot-studio-light.apexshot-studio-card {
        background: #f6f7fb;
        color: #1d2129;
        border-color: alpha(#111827, 0.10);
    }
    .apexshot-studio-light .apexshot-studio-title,
    .apexshot-studio-light .apexshot-studio-headline { color: #1d2129; }
    .apexshot-studio-light .apexshot-studio-headline {
        text-shadow: 0 0 22px #f6f7fb, 0 0 10px #f6f7fb, 0 0 4px #f6f7fb;
    }
    .apexshot-studio-light .apexshot-studio-lede {
        text-shadow: 0 0 12px #f6f7fb, 0 0 4px #f6f7fb;
    }
    .apexshot-studio-light .apexshot-studio-subtitle,
    .apexshot-studio-light .apexshot-studio-lede { color: rgba(29, 33, 41, 0.58); }
    .apexshot-studio-light .apexshot-studio-note { color: rgba(29, 33, 41, 0.55); }
    .apexshot-studio-light .apexshot-studio-fineprint { color: rgba(29, 33, 41, 0.45); }
    .apexshot-studio-light .apexshot-studio-separator { color: rgba(29, 33, 41, 0.25); }
    .apexshot-studio-light .apexshot-studio-feedback { color: #b42318; }
    .apexshot-studio-light .apexshot-whats-new-divider { background: alpha(#111827, 0.10); }
    .apexshot-studio-light .apexshot-whats-new-title { color: #1d2129; }
    .apexshot-studio-light .apexshot-whats-new-copy { color: rgba(29, 33, 41, 0.58); }
    .apexshot-studio-light .apexshot-whats-new-pill {
        background: alpha(#d15b12, 0.12);
        color: #d15b12;
    }
    .apexshot-studio-light button.apexshot-studio-ghost,
    .apexshot-studio-light button.apexshot-studio-link,
    .apexshot-studio-light button.apexshot-studio-close { color: rgba(29, 33, 41, 0.62); }
    .apexshot-studio-light button.apexshot-studio-ghost:hover,
    .apexshot-studio-light button.apexshot-studio-link:hover,
    .apexshot-studio-light button.apexshot-studio-close:hover {
        background: alpha(#111827, 0.07);
        color: #1d2129;
    }
    .apexshot-studio-light button.apexshot-studio-close:active { background: alpha(#111827, 0.11); }
    .apexshot-studio-light button.apexshot-studio-activate:disabled {
        background: alpha(#111827, 0.05);
        color: rgba(29, 33, 41, 0.35);
    }
    .apexshot-studio-light entry.apexshot-studio-entry {
        background: #ffffff;
        border-color: alpha(#111827, 0.14);
        color: #1d2129;
    }
    .apexshot-studio-light entry.apexshot-studio-entry:focus-within { border-color: alpha(#111827, 0.30); }

    /* Keep the glass highlights below the copy, with a thin lit rim. */
    .apexshot-studio-card.apexshot-studio-card-purchase {
        background-color: #191514;
        background-image:
            radial-gradient(ellipse at 96% 112%, #ffbd64 0%, rgba(255, 103, 13, 0.74) 18%, transparent 44%),
            radial-gradient(ellipse at 4% 120%, #fd6622 0%, rgba(209, 63, 9, 0.58) 24%, transparent 48%),
            linear-gradient(to bottom, alpha(white, 0.05), transparent 32%, alpha(#ff670d, 0.14));
        border-radius: 24px;
        border-color: alpha(white, 0.18);
        border-top-color: alpha(white, 0.32);
    }
    .apexshot-studio-card-purchase button.apexshot-studio-primary.apexshot-studio-cta {
        min-height: 44px;
        border-radius: 12px;
        border: 1px solid alpha(white, 0.35);
        background-color: #d74906;
        background-image: linear-gradient(110deg, alpha(#fb5212, 0.55), transparent 48%, alpha(#ffac40, 0.46)),
                          linear-gradient(to bottom, alpha(white, 0.15), transparent);
        box-shadow: inset 0 1px alpha(white, 0.22), 0 5px 16px alpha(black, 0.20);
        text-shadow: 0 1px 3px alpha(black, 0.32);
    }
    .apexshot-studio-card-purchase button.apexshot-studio-primary.apexshot-studio-cta:hover {
        background-color: #ef590b;
        border-color: alpha(white, 0.62);
    }
    .apexshot-studio-card-purchase button.apexshot-studio-primary.apexshot-studio-cta:active {
        background-color: #b83b04;
    }
    .apexshot-studio-card-purchase entry.apexshot-studio-entry {
        background: alpha(white, 0.12);
        border: 1px solid alpha(white, 0.30);
        border-radius: 12px;
        box-shadow: inset 0 1px alpha(white, 0.10);
    }
    .apexshot-studio-card-purchase entry.apexshot-studio-entry:focus-within {
        background: alpha(white, 0.16);
        border-color: alpha(white, 0.72);
        outline: none;
    }
    .apexshot-studio-card-purchase entry.apexshot-studio-entry placeholder {
        color: currentColor;
        opacity: 0.78;
    }
    .apexshot-studio-card-purchase button.apexshot-studio-activate {
        border-radius: 12px;
    }
    .apexshot-studio-card-purchase button.apexshot-studio-link,
    .apexshot-studio-card-purchase .apexshot-studio-fineprint {
        color: alpha(white, 0.88);
        text-shadow: 0 1px 4px alpha(black, 0.52);
    }
    .apexshot-studio-light .apexshot-studio-card-purchase button.apexshot-studio-link,
    .apexshot-studio-light.apexshot-studio-card-purchase button.apexshot-studio-link,
    .apexshot-studio-light .apexshot-studio-card-purchase .apexshot-studio-fineprint,
    .apexshot-studio-light.apexshot-studio-card-purchase .apexshot-studio-fineprint {
        color: alpha(#111827, 0.78);
        text-shadow: none;
    }
    .apexshot-studio-offer-title {
        font-size: 26px;
        font-weight: 600;
        letter-spacing: -0.6px;
        color: #f7f7f8;
    }
    .apexshot-studio-offer-subtitle {
        font-size: 14px;
        font-weight: 500;
        color: rgba(255, 255, 255, 0.74);
    }
    .apexshot-studio-price {
        font-size: 38px;
        font-weight: 600;
        letter-spacing: -1px;
        color: #ffffff;
    }
    .apexshot-studio-terms {
        font-size: 14px;
        font-weight: 500;
        color: rgba(255, 255, 255, 0.80);
    }
    .apexshot-studio-terms-note {
        font-size: 14px;
        color: rgba(255, 255, 255, 0.64);
    }
    .apexshot-studio-light .apexshot-studio-card.apexshot-studio-card-purchase,
    .apexshot-studio-light.apexshot-studio-card.apexshot-studio-card-purchase {
        background-color: #fff8f2;
        background-image:
            radial-gradient(ellipse at 96% 112%, #ffc57a, transparent 46%),
            radial-gradient(ellipse at 4% 120%, #ffab84, transparent 50%);
        border-color: alpha(white, 0.78);
    }
    .apexshot-studio-light .apexshot-studio-offer-title,
    .apexshot-studio-light.apexshot-studio-card .apexshot-studio-offer-title {
        color: #111827;
    }
    .apexshot-studio-light .apexshot-studio-offer-subtitle,
    .apexshot-studio-light.apexshot-studio-card .apexshot-studio-offer-subtitle {
        color: rgba(17, 24, 39, 0.72);
    }
    .apexshot-studio-light .apexshot-studio-price,
    .apexshot-studio-light.apexshot-studio-card .apexshot-studio-price { color: #0f172a; }
    .apexshot-studio-light .apexshot-studio-terms,
    .apexshot-studio-light.apexshot-studio-card .apexshot-studio-terms { color: rgba(17, 24, 39, 0.80); }
    .apexshot-studio-light .apexshot-studio-terms-note,
    .apexshot-studio-light.apexshot-studio-card .apexshot-studio-terms-note { color: rgba(17, 24, 39, 0.64); }

    /* The trial toast floats over the canvas, so it borrows the sheet's
       surface but not its size or its focus behaviour. */
    .apexshot-studio-toast {
        font-family: 'Inter', 'Noto Sans', system-ui, sans-serif;
        background: #141414;
        color: #f1f1f3;
        border: 1px solid rgba(255, 255, 255, 0.10);
        border-radius: 14px;
        box-shadow: none;
    }
    .apexshot-studio-toast-row { padding: 12px 16px; }
    .apexshot-studio-toast-title {
        font-size: 13px;
        font-weight: 600;
        color: #f1f1f3;
    }
    .apexshot-studio-toast-subtitle {
        font-size: 12px;
        color: rgba(255, 255, 255, 0.55);
    }
    button.apexshot-studio-primary.apexshot-studio-toast-action {
        min-height: 28px;
        padding: 0 12px;
        border-radius: 8px;
        font-size: 12px;
        font-weight: 600;
    }
    .apexshot-studio-toast.apexshot-studio-light {
        background: #f6f7fb;
        color: #1d2129;
        border-color: alpha(#111827, 0.12);
    }
    .apexshot-studio-light .apexshot-studio-toast-title { color: #1d2129; }
    .apexshot-studio-light .apexshot-studio-toast-subtitle { color: rgba(29, 33, 41, 0.58); }
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Purchase,
    InvalidLicense,
    UpdatesEnded,
    DeviceMismatch,
    RenewalRequired,
    ConfigurationUnavailable,
    StorageUnavailable,
}

fn kind_for(error: &StudioEntitlementError) -> Kind {
    match error {
        StudioEntitlementError::NotActivated => Kind::Purchase,
        StudioEntitlementError::InvalidEntitlement => Kind::InvalidLicense,
        StudioEntitlementError::UpdateAccessEnded => Kind::UpdatesEnded,
        StudioEntitlementError::DeviceMismatch | StudioEntitlementError::UnboundLicenceRetired => {
            Kind::DeviceMismatch
        }
        StudioEntitlementError::RenewalRequired => Kind::RenewalRequired,
        StudioEntitlementError::ConfigurationUnavailable => Kind::ConfigurationUnavailable,
        StudioEntitlementError::Storage(_) => Kind::StorageUnavailable,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimaryAction {
    Upgrade,
    GetStudioReadyBuild,
    RecoverLicense,
    ManageLicense,
    RenewLicense,
    KeepEditing,
}

impl PrimaryAction {
    fn label(self) -> String {
        match self {
            Self::Upgrade => t("Upgrade to Studio"),
            Self::GetStudioReadyBuild => t("Check Studio availability"),
            Self::RecoverLicense => t("Recover license"),
            Self::ManageLicense => t("Manage license"),
            Self::RenewLicense => t("Renew license"),
            Self::KeepEditing => t("Keep editing"),
        }
    }

    fn url(self) -> Option<String> {
        match self {
            Self::Upgrade
            | Self::GetStudioReadyBuild
            | Self::RecoverLicense
            | Self::ManageLicense
            | Self::RenewLicense => Some(studio_page_url()),
            Self::KeepEditing => None,
        }
    }
}

fn primary_action(error: &StudioEntitlementError) -> PrimaryAction {
    match kind_for(error) {
        Kind::Purchase => PrimaryAction::Upgrade,
        Kind::InvalidLicense => PrimaryAction::RecoverLicense,
        Kind::DeviceMismatch => PrimaryAction::RecoverLicense,
        Kind::UpdatesEnded => PrimaryAction::ManageLicense,
        Kind::RenewalRequired => PrimaryAction::RenewLicense,
        Kind::ConfigurationUnavailable => PrimaryAction::GetStudioReadyBuild,
        Kind::StorageUnavailable => PrimaryAction::KeepEditing,
    }
}

/// The heading and line of the offer, for a window that draws its own card.
#[cfg(all(feature = "rune-cards", not(target_os = "windows")))]
pub(crate) fn offer_copy() -> (String, String) {
    card_copy(&StudioEntitlementError::NotActivated)
}

fn card_copy(error: &StudioEntitlementError) -> (String, String) {
    match (kind_for(error), error) {
        (Kind::Purchase, _) => {
            // The card only reaches the not-activated case once the free
            // trial is spent; the copy says so instead of offering a first try.
            let title = if crate::studio_trial::trial_remaining() == 0 {
                t("You've used your 3 free Studio exports")
            } else {
                t("Unlock ApexShot Studio")
            };
            (
                title,
                t("Professional tools for presenting your captures."),
            )
        }
        (Kind::InvalidLicense, _) => (
            t("Studio license couldn't be verified"),
            t("The license saved on this device couldn't be checked. Paste a valid license to unlock Studio."),
        ),
        (Kind::DeviceMismatch, _) => (
            t("This license belongs to another device"),
            t("Copy this machine's Device ID from Settings → Studio and claim the license for it at apexshot.org/studio. Your other device keeps working."),
        ),
        (Kind::UpdatesEnded, _) => (
            t("This version is newer than your license"),
            t("Your license includes updates through an earlier release. Versions it covers keep working offline."),
        ),
        (Kind::RenewalRequired, _) => (
            t("Studio access needs renewing"),
            t("Connect this device to the internet and renew from Studio settings. You don't need to buy Studio again."),
        ),
        (Kind::ConfigurationUnavailable, _) => (
            t("Studio isn't available"),
            t("This build can't verify Studio licenses. Check the official Studio page for build availability or license recovery; buying a license alone can't enable this build."),
        ),
        (Kind::StorageUnavailable, _) => (t("Studio isn't available"), error.localized_message()),
    }
}

/// Whether a card hosted in `widget` should use its dark palette, judged by
/// the same theme class the editor windows carry.
pub(crate) fn theme_is_dark(widget: &impl IsA<gtk4::Widget>) -> bool {
    !has_descendant_with_class(widget.upcast_ref(), "editor-theme-light")
}

/// An action beside the purchase that makes a blocked export possible on the
/// spot: dropping the Studio look that was offered by default, so a free
/// still can be saved or copied without paying for a style the user never
/// chose. The card runs `run`, closes, then re-runs the output through
/// `retry`.
pub(crate) struct StudioEscape {
    pub label: String,
    pub run: Rc<dyn Fn()>,
}

/// Returns whether the export may proceed. When Studio blocks it, the card is
/// raised over the editor instead, and `retry` re-runs the export once a
/// license is activated from inside the card.
pub(crate) fn gate(
    window: &ApplicationWindow,
    capabilities: StudioCapabilities,
    retry: impl Fn() + 'static,
) -> bool {
    gate_with(window, capabilities, retry, None)
}

/// `gate` with an escape valve the card offers beside the purchase.
pub(crate) fn gate_with(
    window: &ApplicationWindow,
    capabilities: StudioCapabilities,
    retry: impl Fn() + 'static,
    escape: Option<StudioEscape>,
) -> bool {
    let Err(error) = ensure_export_allowed(capabilities) else {
        return true;
    };
    let dark = theme_is_dark(window);
    let Some(overlay) = overlay_for(window) else {
        crate::utils::notify::desktop_notification_important(
            &t("Studio export unavailable"),
            &error.localized_message(),
        );
        return false;
    };
    crate::usage_telemetry::record_studio_upsell_shown();
    present(
        &overlay,
        &error,
        capabilities,
        dark,
        Rc::new(retry),
        escape.map(Rc::new),
    );
    false
}

/// The overlay a card can be raised into. The image editor's window child is
/// one, while the video editor keeps its overlay under the window's root box,
/// so a direct-child cast would miss it there.
pub(crate) fn overlay_for(window: &impl IsA<gtk4::Window>) -> Option<Overlay> {
    let window = window.upcast_ref::<gtk4::Window>();
    let child = match gtk4::Window::clone(window).downcast::<gtk4::ApplicationWindow>() {
        Ok(application) => application.child()?,
        Err(window) => window.first_child()?,
    };
    if let Ok(overlay) = child.clone().downcast::<Overlay>() {
        return Some(overlay);
    }
    first_overlay(&child)
}

pub(crate) fn first_overlay(root: &gtk4::Widget) -> Option<Overlay> {
    if let Ok(overlay) = root.clone().downcast::<Overlay>() {
        return Some(overlay);
    }
    let mut child = root.first_child();
    while let Some(current) = child {
        if let Some(overlay) = first_overlay(&current) {
            return Some(overlay);
        }
        child = current.next_sibling();
    }
    None
}

fn present(
    overlay: &Overlay,
    error: &StudioEntitlementError,
    capabilities: StudioCapabilities,
    dark: bool,
    retry: Rc<dyn Fn()>,
    escape: Option<Rc<StudioEscape>>,
) {
    if has_child_with_class(overlay, SCRIM_CLASS) {
        return;
    }
    install_css();

    let scrim = GtkBox::new(Orientation::Vertical, 0);
    scrim.add_css_class(SCRIM_CLASS);
    scrim.set_halign(Align::Fill);
    scrim.set_valign(Align::Fill);
    scrim.set_hexpand(true);
    scrim.set_vexpand(true);
    scrim.set_can_target(true);
    if !dark {
        scrim.add_css_class(LIGHT_CLASS);
    }

    let dismiss: Rc<dyn Fn()> = Rc::new({
        let overlay = overlay.downgrade();
        let scrim = scrim.downgrade();
        move || {
            if let (Some(overlay), Some(scrim)) = (overlay.upgrade(), scrim.upgrade()) {
                overlay.remove_overlay(&scrim);
            }
        }
    });

    let (card, focus_target) = build_card(error, capabilities, &dismiss, &retry, escape.as_deref());
    let entrance = Revealer::new();
    entrance.set_transition_type(RevealerTransitionType::Crossfade);
    entrance.set_transition_duration(220);
    entrance.set_halign(Align::Center);
    entrance.set_valign(Align::Center);
    entrance.set_hexpand(true);
    entrance.set_vexpand(true);
    entrance.set_child(Some(&crate::modal_clip::clip(&card, f64::from(px(22.0)))));
    scrim.append(&entrance);

    let keys = EventControllerKey::new();
    keys.set_propagation_phase(PropagationPhase::Capture);
    keys.connect_key_pressed({
        let dismiss = dismiss.clone();
        let scrim = scrim.downgrade();
        move |_, key, _, _| {
            if key == gtk4::gdk::Key::Escape {
                dismiss();
                return glib::Propagation::Stop;
            }
            // The card's buttons still need their own keys; everything else
            // stops here so the editor shortcuts cannot act behind the card.
            if matches!(
                key,
                gtk4::gdk::Key::Tab
                    | gtk4::gdk::Key::ISO_Left_Tab
                    | gtk4::gdk::Key::Return
                    | gtk4::gdk::Key::KP_Enter
                    | gtk4::gdk::Key::space
            ) {
                return glib::Propagation::Proceed;
            }
            // The license field is the card's focused widget when a key is
            // needed; it keeps its typing and paste keys.
            let text_focused = scrim.upgrade().is_some_and(|scrim| {
                scrim.root().is_some_and(|root| {
                    root.focus()
                        .is_some_and(|widget| widget.is::<gtk4::Editable>())
                })
            });
            if text_focused {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        }
    });
    scrim.add_controller(keys);

    overlay.add_overlay(&scrim);
    overlay.set_clip_overlay(&scrim, true);
    glib::idle_add_local_once(move || {
        entrance.set_reveal_child(true);
        focus_target.grab_focus();
    });
}

/// The purchase card hosted by a window of its own: the release highlights
/// hand over to it once the reader acknowledges them. The dismiss closure runs
/// for every way the card offers to close.
pub(crate) fn standalone_purchase_card(dark: bool, dismiss: Rc<dyn Fn()>) -> GtkBox {
    install_css();
    let retry: Rc<dyn Fn()> = Rc::new(|| {});
    let (card, _) = build_card(
        &StudioEntitlementError::NotActivated,
        StudioCapabilities::default(),
        &dismiss,
        &retry,
        None,
    );
    if !dark {
        card.add_css_class(LIGHT_CLASS);
    }
    crate::modal_clip::clip(&card, f64::from(px(14.0)))
}

fn build_card(
    error: &StudioEntitlementError,
    capabilities: StudioCapabilities,
    dismiss: &Rc<dyn Fn()>,
    retry: &Rc<dyn Fn()>,
    escape: Option<&StudioEscape>,
) -> (GtkBox, gtk4::Widget) {
    let kind = kind_for(error);

    let card = GtkBox::new(Orientation::Vertical, 0);
    card.add_css_class("apexshot-studio-card");
    let width = if kind == Kind::Purchase {
        CARD_WIDTH
    } else {
        460.0
    };
    card.set_size_request(px(width), -1);
    card.set_overflow(gtk4::Overflow::Hidden);
    card.set_halign(Align::Center);
    card.set_valign(Align::Center);
    card.set_hexpand(true);
    card.set_vexpand(true);

    let body = GtkBox::new(Orientation::Vertical, 0);
    body.add_css_class("apexshot-studio-body");

    let license_row = license_entry(capabilities, dismiss, retry);
    let reveal = Revealer::new();
    reveal.set_transition_type(RevealerTransitionType::SlideDown);
    reveal.set_transition_duration(160);
    reveal.set_child(Some(&license_row.container));
    reveal.set_reveal_child(kind == Kind::InvalidLicense);

    if kind == Kind::Purchase {
        body.add_css_class("apexshot-studio-body-offer");
        card.add_css_class("apexshot-studio-card-purchase");
        let (title, subtitle) = card_copy(error);
        card.append(&hero(&title, &subtitle, dismiss));
        card.append(&body);
        let focus_target = build_offer_body(
            &body,
            primary_action(error),
            OfferActions {
                dismiss,
                retry,
                escape,
            },
            &reveal,
            &license_row.entry,
        );
        return (card, focus_target);
    }
    body.add_css_class("apexshot-studio-body-status");
    body.set_spacing(px(12.0));
    card.append(&body);

    let (title, subtitle) = card_copy(error);
    let title_row = GtkBox::new(Orientation::Horizontal, px(10.0));
    let title_label = text_label(&title, "apexshot-studio-title");
    title_label.set_hexpand(true);
    let close = close_button();
    close.connect_clicked({
        let dismiss = dismiss.clone();
        move |_| dismiss()
    });
    let icon = gtk4::Image::from_icon_name("dialog-information-symbolic");
    icon.add_css_class("apexshot-studio-status-icon");
    title_row.append(&icon);
    title_row.append(&title_label);
    title_row.append(&close);
    body.append(&title_row);

    let subtitle_label = text_label(&subtitle, "apexshot-studio-subtitle");
    subtitle_label.set_max_width_chars(49);
    body.append(&subtitle_label);

    if kind == Kind::InvalidLicense {
        body.append(&reveal);
    }

    let keep = ghost_button(&t("Keep editing"));
    keep.connect_clicked({
        let dismiss = dismiss.clone();
        move |_| dismiss()
    });

    let escape_button = escape.map(|escape| {
        let button = ghost_button(&escape.label);
        connect_escape(&button, escape, dismiss, retry);
        button
    });

    let note = text_label(
        &t("Capture, annotation, recording and clean exports stay free."),
        "apexshot-studio-note",
    );
    note.set_max_width_chars(49);
    body.append(&note);

    let actions = GtkBox::new(Orientation::Horizontal, px(8.0));
    actions.add_css_class("apexshot-studio-actions");
    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    actions.append(&spacer);
    if kind != Kind::StorageUnavailable {
        actions.append(&keep);
    }
    if let Some(button) = &escape_button {
        actions.append(button);
    }
    let primary = primary_button(&primary_action(error).label());
    connect_primary(&primary, primary_action(error), dismiss);
    actions.append(&primary);
    body.append(&actions);

    let focus_target = if kind == Kind::InvalidLicense {
        license_row.entry.upcast()
    } else {
        primary.upcast()
    };

    (card, focus_target)
}

/// Opens the action's page, or closes the card when the action has none.
fn connect_primary(primary: &Button, action: PrimaryAction, dismiss: &Rc<dyn Fn()>) {
    if let Some(url) = action.url() {
        primary.connect_clicked(move |_| {
            if action == PrimaryAction::Upgrade {
                crate::usage_telemetry::record_studio_buy_clicked();
            }
            let _ = crate::utils::open::open_url(&url);
        });
    } else {
        primary.connect_clicked({
            let dismiss = dismiss.clone();
            move |_| dismiss()
        });
    }
}

/// Wire the escape valve: drop what the card objects to, close the card, then
/// run the output again, which now goes through.
fn connect_escape(
    button: &Button,
    escape: &StudioEscape,
    dismiss: &Rc<dyn Fn()>,
    retry: &Rc<dyn Fn()>,
) {
    let run = escape.run.clone();
    let dismiss = dismiss.clone();
    let retry = retry.clone();
    button.connect_clicked(move |_| {
        run();
        dismiss();
        retry();
    });
}

struct OfferActions<'a> {
    dismiss: &'a Rc<dyn Fn()>,
    retry: &'a Rc<dyn Fn()>,
    escape: Option<&'a StudioEscape>,
}

/// The purchase card's terms and call to action, below the hero.
fn build_offer_body(
    body: &GtkBox,
    action: PrimaryAction,
    OfferActions {
        dismiss,
        retry,
        escape,
    }: OfferActions<'_>,
    reveal: &Revealer,
    entry: &Entry,
) -> gtk4::Widget {
    body.append(&purchase_terms());

    let primary = primary_button(&action.label());
    primary.add_css_class("apexshot-studio-cta");
    primary.set_halign(Align::Center);
    primary.set_size_request(px(CTA_WIDTH), -1);
    primary.set_margin_top(px(24.0));
    connect_primary(&primary, action, dismiss);
    body.append(&primary);

    let links = GtkBox::new(Orientation::Horizontal, px(2.0));
    links.set_halign(Align::Center);
    links.set_margin_top(px(8.0));
    let keep = link_button(&t("Keep editing"));
    keep.connect_clicked({
        let dismiss = dismiss.clone();
        move |_| dismiss()
    });
    let separator = Label::new(Some("·"));
    separator.add_css_class("apexshot-studio-separator");
    let have_license = link_button(&t("I have a license"));
    have_license.connect_clicked({
        let reveal = reveal.clone();
        let entry = entry.clone();
        move |_| {
            let reveal_now = !reveal.reveals_child();
            reveal.set_reveal_child(reveal_now);
            if reveal_now {
                entry.grab_focus();
            }
        }
    });
    links.append(&keep);
    links.append(&separator);
    links.append(&have_license);
    if let Some(escape) = escape {
        let escape_link = link_button(&escape.label);
        connect_escape(&escape_link, escape, dismiss, retry);
        let escape_separator = Label::new(Some("·"));
        escape_separator.add_css_class("apexshot-studio-separator");
        links.append(&escape_separator);
        links.append(&escape_link);
    }
    body.append(&links);
    reveal.set_halign(Align::Center);
    reveal.set_size_request(px(CTA_WIDTH), -1);
    body.append(reveal);

    let fine_print = centered_label(
        &t("Capture, annotation, recording and clean exports stay free."),
        "apexshot-studio-fineprint",
    );
    fine_print.set_max_width_chars(HEADLINE_WIDTH_CHARS * 2);
    fine_print.set_margin_top(px(6.0));
    body.append(&fine_print);

    primary.upcast()
}

/// The purchase card's terms: the one-time price as the card's dominant
/// element, with what it includes stated plainly underneath.
fn purchase_terms() -> GtkBox {
    let block = GtkBox::new(Orientation::Vertical, 0);
    block.set_halign(Align::Center);
    block.set_margin_top(px(18.0));

    let price = centered_label(&crate::studio_offer::price_label(), "apexshot-studio-price");
    block.append(&price);

    let updates = centered_label(&t("12 months of updates"), "apexshot-studio-terms");
    updates.set_max_width_chars(OFFER_TERMS_WIDTH_CHARS);
    updates.set_margin_top(px(6.0));
    block.append(&updates);

    let forever = centered_label(
        &t("Versions you get keep working forever."),
        "apexshot-studio-terms-note",
    );
    forever.set_max_width_chars(OFFER_TERMS_WIDTH_CHARS);
    forever.set_margin_top(px(2.0));
    block.append(&forever);

    block
}

/// Measure the heading as the main child so translated text can wrap.
fn hero(title: &str, subtitle: &str, dismiss: &Rc<dyn Fn()>) -> Overlay {
    let overlay = Overlay::new();
    let words = GtkBox::new(Orientation::Vertical, px(8.0));
    words.set_margin_top(px(44.0));
    words.set_margin_start(px(28.0));
    words.set_margin_end(px(28.0));
    words.set_margin_bottom(px(8.0));
    let headline = centered_label(title, "apexshot-studio-offer-title");
    headline.set_max_width_chars(OFFER_TITLE_WIDTH_CHARS);
    let lede = centered_label(subtitle, "apexshot-studio-offer-subtitle");
    lede.set_max_width_chars(OFFER_SUBTITLE_WIDTH_CHARS);
    words.append(&headline);
    words.append(&lede);
    overlay.set_child(Some(&words));

    let close = close_button();
    close.set_halign(Align::End);
    close.set_valign(Align::Start);
    close.set_margin_top(px(12.0));
    close.set_margin_end(px(12.0));
    close.connect_clicked({
        let dismiss = dismiss.clone();
        move |_| dismiss()
    });
    overlay.add_overlay(&close);
    overlay
}

struct LicenseEntry {
    container: GtkBox,
    entry: Entry,
}

fn license_entry(
    capabilities: StudioCapabilities,
    dismiss: &Rc<dyn Fn()>,
    retry: &Rc<dyn Fn()>,
) -> LicenseEntry {
    let container = GtkBox::new(Orientation::Vertical, px(6.0));
    container.set_margin_top(px(4.0));
    container.set_margin_bottom(px(4.0));

    let row = GtkBox::new(Orientation::Horizontal, px(8.0));
    let entry = Entry::new();
    entry.add_css_class("apexshot-studio-entry");
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some(&t("Paste your license")));
    let activate = Button::with_label(&t("Activate"));
    activate.add_css_class("apexshot-studio-activate");
    activate.set_sensitive(false);
    row.append(&entry);
    row.append(&activate);

    let feedback = text_label("", "apexshot-studio-feedback");
    feedback.set_visible(false);
    container.append(&row);
    container.append(&feedback);

    entry.connect_changed({
        let activate = activate.clone();
        let feedback = feedback.clone();
        move |entry| {
            activate.set_sensitive(!entry.text().trim().is_empty());
            feedback.set_visible(false);
        }
    });
    entry.connect_activate({
        let activate = activate.clone();
        move |_| {
            if activate.is_sensitive() {
                activate.emit_clicked();
            }
        }
    });

    let settled = Rc::new(Cell::new(false));
    activate.connect_clicked({
        let entry = entry.clone();
        let dismiss = dismiss.clone();
        let retry = retry.clone();
        move |_| {
            if settled.get() {
                return;
            }
            let message = match activate_token(&entry.text()) {
                Err(StudioEntitlementError::InvalidEntitlement) => {
                    t("That license couldn't be verified. Make sure you pasted all of it.")
                }
                Err(error) => error.localized_message(),
                Ok(()) => match ensure_export_allowed(capabilities) {
                    Err(StudioEntitlementError::DeviceMismatch) => {
                        card_copy(&StudioEntitlementError::DeviceMismatch).1
                    }
                    Ok(()) => {
                        settled.set(true);
                        dismiss();
                        let retry = retry.clone();
                        glib::idle_add_local_once(move || retry());
                        return;
                    }
                    Err(StudioEntitlementError::UpdateAccessEnded) => t(
                        "License saved, but this version is newer than the updates it includes.",
                    ),
                    Err(error) => error.localized_message(),
                },
            };
            feedback.set_text(&message);
            feedback.set_visible(true);
        }
    });

    LicenseEntry { container, entry }
}

fn text_label(text: &str, class: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(NATURAL_WIDTH_CHARS);
    label
}

pub(crate) fn centered_label(text: &str, class: &str) -> Label {
    let label = text_label(text, class);
    label.set_xalign(0.5);
    label.set_justify(gtk4::Justification::Center);
    label
}

pub(crate) fn primary_button(text: &str) -> Button {
    let button = Button::with_label(text);
    button.add_css_class("apexshot-studio-primary");
    button.set_has_frame(false);
    button
}

fn ghost_button(text: &str) -> Button {
    let button = Button::with_label(text);
    button.add_css_class("apexshot-studio-ghost");
    button.set_has_frame(false);
    button
}

pub(crate) fn link_button(text: &str) -> Button {
    let button = Button::with_label(text);
    button.add_css_class("apexshot-studio-link");
    button.set_has_frame(false);
    button
}

/// The top-right dismiss. It closes the card the same way Escape does.
pub(crate) fn close_button() -> Button {
    let tooltip = t("Close");
    let button = Button::builder()
        .has_frame(false)
        .tooltip_text(&tooltip)
        .build();
    button.add_css_class("apexshot-studio-close");
    button.set_valign(Align::Start);
    button.set_child(Some(&Image::from_icon_name("window-close-symbolic")));
    button
}

/// The sheet is authored at 100%, like the editor's own, so the Windows build
/// runs it through the same display scaler. GDK already scales on Linux.
fn scaled_css() -> String {
    #[cfg(target_os = "windows")]
    {
        crate::css_scale::scale_px_lengths(CSS, crate::platform::ui_scale())
    }
    #[cfg(not(target_os = "windows"))]
    {
        CSS.to_owned()
    }
}

pub(crate) fn install_css() {
    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
    }
    if INSTALLED.with(Cell::get) {
        return;
    }
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let provider = CssProvider::new();
    provider.load_from_data(&scaled_css());
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    INSTALLED.with(|installed| installed.set(true));
}

fn has_child_with_class(parent: &impl IsA<gtk4::Widget>, class: &str) -> bool {
    let mut child = parent.first_child();
    while let Some(widget) = child {
        if widget.has_css_class(class) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

fn has_descendant_with_class(root: &gtk4::Widget, class: &str) -> bool {
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if widget.has_css_class(class) {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            stack.push(current.clone());
            child = current.next_sibling();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entitlement_error_maps_to_one_card() {
        assert_eq!(
            kind_for(&StudioEntitlementError::NotActivated),
            Kind::Purchase
        );
        assert_eq!(
            kind_for(&StudioEntitlementError::InvalidEntitlement),
            Kind::InvalidLicense
        );
        assert_eq!(
            kind_for(&StudioEntitlementError::UpdateAccessEnded),
            Kind::UpdatesEnded
        );
        assert_eq!(
            kind_for(&StudioEntitlementError::ConfigurationUnavailable),
            Kind::ConfigurationUnavailable
        );
        assert_eq!(
            kind_for(&StudioEntitlementError::Storage("disk full".into())),
            Kind::StorageUnavailable
        );
    }

    #[test]
    fn primary_actions_match_license_state_and_use_the_official_studio_route() {
        for (error, expected, label, offers_studio) in [
            (
                StudioEntitlementError::NotActivated,
                PrimaryAction::Upgrade,
                t("Upgrade to Studio"),
                true,
            ),
            (
                StudioEntitlementError::InvalidEntitlement,
                PrimaryAction::RecoverLicense,
                t("Recover license"),
                true,
            ),
            (
                StudioEntitlementError::UpdateAccessEnded,
                PrimaryAction::ManageLicense,
                t("Manage license"),
                true,
            ),
            (
                StudioEntitlementError::ConfigurationUnavailable,
                PrimaryAction::GetStudioReadyBuild,
                t("Check Studio availability"),
                true,
            ),
            (
                StudioEntitlementError::Storage("disk full".into()),
                PrimaryAction::KeepEditing,
                t("Keep editing"),
                false,
            ),
        ] {
            let action = primary_action(&error);
            assert_eq!(action, expected);
            assert_eq!(action.label(), label);
            if offers_studio {
                let url = action.url().expect("Studio action opens a page");
                assert!(url.starts_with(STUDIO_URL), "{url}");
            } else {
                assert_eq!(action.url(), None);
            }
        }
    }

    #[test]
    fn the_purchase_card_names_the_used_up_trial() {
        let _trial = crate::studio_trial::test_trial_used_up();
        let (title, _) = card_copy(&StudioEntitlementError::NotActivated);
        assert_eq!(title, t("You've used your 3 free Studio exports"));
    }

    #[test]
    fn the_purchase_card_offers_a_first_try_while_the_trial_remains() {
        let _trial = crate::studio_trial::test_trial_path_scope();
        let (title, _) = card_copy(&StudioEntitlementError::NotActivated);
        assert_eq!(title, t("Unlock ApexShot Studio"));
    }

    #[test]
    fn unavailable_build_explains_that_purchase_alone_cannot_enable_verification() {
        let (title, subtitle) = card_copy(&StudioEntitlementError::ConfigurationUnavailable);
        assert_eq!(title, "Studio isn't available");
        assert!(subtitle.contains("buying a license alone can't enable this build"));
    }

    #[test]
    fn invalid_license_guides_recovery_without_a_purchase_pitch() {
        let (title, subtitle) = card_copy(&StudioEntitlementError::InvalidEntitlement);
        let action = primary_action(&StudioEntitlementError::InvalidEntitlement);

        assert_eq!(title, "Studio license couldn't be verified");
        assert_eq!(action.label(), t("Recover license"));
        assert!(subtitle.contains("Paste a valid license"));
        assert!(!subtitle.contains("purchase"));
        assert!(!action.label().contains("Upgrade"));
    }

    #[test]
    fn renewal_required_explains_how_to_renew_without_buying_again() {
        let error = StudioEntitlementError::RenewalRequired;
        let (title, subtitle) = card_copy(&error);
        let action = primary_action(&error);

        assert_eq!(action, PrimaryAction::RenewLicense);
        assert!(action.label().contains("Renew"));
        assert!(!action.label().contains("Upgrade"));
        assert!(!title.contains("Upgrade"));
        assert!(subtitle.contains("internet"));
        assert!(subtitle.contains("don't need to buy Studio again"));
    }

    #[test]
    fn the_purchase_card_shows_the_shared_price_and_its_terms() {
        let price = crate::studio_offer::price_label();
        let updates = t("12 months of updates");
        let forever = t("Versions you get keep working forever.");
        let Some(texts) = crate::test_support::with_gtk(move || {
            let dismiss: Rc<dyn Fn()> = Rc::new(|| {});
            let card = standalone_purchase_card(true, dismiss);
            label_texts(card.upcast_ref())
        }) else {
            eprintln!("skipping: no display available");
            return;
        };
        for expected in [price, updates, forever] {
            assert!(
                texts.iter().any(|text| text.as_str() == expected.as_str()),
                "missing {expected:?} from {texts:?}"
            );
        }
    }

    #[test]
    fn the_purchase_terms_are_styled_for_prominence_and_readability() {
        assert!(CSS.contains(".apexshot-studio-card.apexshot-studio-card-purchase"));
        assert!(CSS.contains(".apexshot-studio-price {"));
        assert!(CSS.contains("font-size: 38px"));
        assert!(CSS.contains("font-weight: 600"));
        assert!(CSS.contains(".apexshot-studio-offer-title {"));
        assert!(CSS.contains("font-size: 26px"));
        assert!(CSS.contains(".apexshot-studio-offer-subtitle {"));
    }

    fn label_texts(root: &gtk4::Widget) -> Vec<String> {
        let mut texts = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(widget) = stack.pop() {
            if let Ok(label) = widget.clone().downcast::<Label>() {
                texts.push(label.text().to_string());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                stack.push(current.clone());
                child = current.next_sibling();
            }
        }
        texts
    }

    #[test]
    fn the_stylesheet_parses_without_gtk_errors() {
        let Some((errors, probe_errors)) = crate::test_support::with_gtk(|| {
            let collect = |css: &str| {
                let provider = CssProvider::new();
                let errors = Rc::new(std::cell::RefCell::new(Vec::new()));
                provider.connect_parsing_error({
                    let errors = errors.clone();
                    move |_, _, error| errors.borrow_mut().push(error.message().to_string())
                });
                provider.load_from_data(css);
                let collected: Vec<String> = errors.borrow().clone();
                collected
            };
            (
                collect(CSS),
                collect(".probe { definitely-not-a-property: 1; }"),
            )
        }) else {
            eprintln!("skipping: no display available");
            return;
        };
        assert!(
            !probe_errors.is_empty(),
            "the parsing-error signal must fire for a bogus declaration"
        );
        assert!(errors.is_empty(), "studio card css errors: {errors:?}");
    }
}
