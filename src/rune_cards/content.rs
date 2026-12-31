//! What each window says, whichever way it is drawn.

use super::icon::Icon;
use crate::i18n::{t, tfmt};

pub(super) enum Extra {
    None,
    /// A sign-in code to type.
    Code(&'static str),
    /// How far along a download is.
    Progress(f32),
}

/// What the colour of a window says.
#[derive(Clone, Copy)]
pub(super) enum Tone {
    Brand,
    Good,
    Bad,
}

pub(super) struct Content {
    pub name: &'static str,
    pub icon: Icon,
    pub glyph: Icon,
    pub key: Icon,
    pub tone: Tone,
    pub title: String,
    pub body: String,
    pub notes: Vec<String>,
    pub extra: Extra,
    pub main: Option<String>,
    pub others: Vec<String>,
}

pub(super) fn all() -> Vec<Content> {
    let studio = Content {
        name: "studio",
        icon: Icon::Studio,
        glyph: Icon::GlyphStudio,
        key: Icon::KeyStudio,
        tone: Tone::Brand,
        title: t("Unlock ApexShot Studio"),
        body: t("Professional tools for presenting your captures."),
        notes: vec![
            format!(
                "{} · {}",
                t("12 months of updates"),
                t("Versions you get keep working forever.")
            ),
            t("Capture, annotation, recording and clean exports stay free."),
        ],
        extra: Extra::None,
        main: Some(format!(
            "{} · {}",
            t("Upgrade to Studio"),
            crate::studio_offer::price_label()
        )),
        others: vec![t("I have a license")],
    };
    let used = tfmt(
        "{used} of {max} used.",
        &[("used", "500 MB"), ("max", "500 MB")],
    );
    let storage = Content {
        name: "storage",
        icon: Icon::Storage,
        glyph: Icon::GlyphStorage,
        key: Icon::KeyStorage,
        tone: Tone::Brand,
        title: t("Your free Cloud storage is full"),
        body: format!("{used} {}", t("Delete old uploads, or Go Pro for 50 GB.")),
        notes: vec![t("Your capture is saved on this computer.")],
        extra: Extra::None,
        main: Some(t("Go Pro")),
        others: vec![t("Manage uploads"), t("Keep working")],
    };
    let sign_in = Content {
        name: "sign-in",
        icon: Icon::SignIn,
        glyph: Icon::GlyphSignIn,
        key: Icon::KeySignIn,
        tone: Tone::Brand,
        title: t("Sign in to get a share link"),
        body: t("Your capture is saved. Connect a free ApexShot account and every upload becomes a link in your clipboard."),
        notes: vec![],
        extra: Extra::None,
        main: Some(t("Connect account")),
        others: vec![t("Not now")],
    };
    let device = Content {
        name: "device-code",
        icon: Icon::Device,
        glyph: Icon::GlyphDevice,
        key: Icon::KeyDevice,
        tone: Tone::Brand,
        title: t("Authorize this device"),
        body: t("Enter this code in your browser to link this device."),
        notes: vec![t("Waiting for you to authorize…")],
        extra: Extra::Code("KQ7M-2XPD"),
        main: Some(t("Open browser")),
        others: vec![t("Copy code")],
    };
    let connected = Content {
        name: "connected",
        icon: Icon::Connected,
        glyph: Icon::GlyphConnected,
        key: Icon::KeyConnected,
        tone: Tone::Good,
        title: t("Connected"),
        body: tfmt("Connected as {email}", &[("email", "you@example.com")]),
        notes: vec![t("Uploading your capture…")],
        extra: Extra::None,
        main: None,
        others: vec![],
    };
    let version = |template| tfmt(template, &[("version", "0.4.2")]);
    let update = Content {
        name: "update",
        icon: Icon::Update,
        glyph: Icon::GlyphUpdate,
        key: Icon::KeyUpdate,
        tone: Tone::Brand,
        title: t("Update available"),
        body: version("ApexShot v{version} is ready to install."),
        notes: vec![],
        extra: Extra::None,
        main: Some(t("Update now")),
        others: vec![t("Release notes"), t("Later")],
    };
    let downloading = Content {
        name: "downloading",
        icon: Icon::Update,
        glyph: Icon::GlyphUpdate,
        key: Icon::KeyUpdate,
        tone: Tone::Brand,
        title: t("Downloading update"),
        body: version("ApexShot v{version} is on its way. Keep this window open."),
        notes: vec![],
        extra: Extra::Progress(0.64),
        main: None,
        others: vec![t("Cancel download")],
    };
    let failed = Content {
        name: "update-failed",
        icon: Icon::Failed,
        glyph: Icon::GlyphFailed,
        key: Icon::KeyFailed,
        tone: Tone::Bad,
        title: t("Update failed"),
        body: version("ApexShot v{version} could not be updated."),
        notes: vec![],
        extra: Extra::None,
        main: Some(t("Try again")),
        others: vec![t("Close")],
    };
    let ai_names = Content {
        name: "ai-names",
        icon: Icon::AiNames,
        glyph: Icon::GlyphAiNames,
        key: Icon::KeyAiNames,
        tone: Tone::Brand,
        title: t("Want clearer screenshot names?"),
        body: t("Your screenshots are named from their window titles. AI names also reads what is on screen, using a small model on this PC."),
        notes: vec![],
        extra: Extra::None,
        main: Some(t("Try AI names")),
        others: vec![t("Not now")],
    };
    let trial_over = Content {
        name: "ai-trial-over",
        icon: Icon::AiNames,
        glyph: Icon::GlyphAiNames,
        key: Icon::KeyAiNames,
        tone: Tone::Brand,
        title: t("AI named {} of your screenshots").replacen("{}", "25", 1),
        body: t("That was the free trial. New screenshots go back to window-title names."),
        notes: vec![crate::studio_offer::ai_names_price_note()],
        extra: Extra::None,
        main: Some(t("Keep AI names")),
        others: vec![t("Not now")],
    };
    vec![
        studio,
        storage,
        sign_in,
        device,
        connected,
        update,
        downloading,
        failed,
        ai_names,
        trial_over,
    ]
}
