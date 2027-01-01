//! What each step shows. The copy and the setup actions are the GTK window's.

use rune::{col, text, Align, El, Tx};

use super::widgets::{feature_row, font, heading, primary, quiet, revealed_heading, shortcut_row};
use super::{art, cloud, CopyButton, State};
use crate::capture::editor::window::icon_names::custom;
use crate::i18n::t;
use crate::onboarding::extensions::CHROME_EXTENSION_URL;
use crate::onboarding::motion::ease_out_cubic;
use crate::onboarding::OnboardingStep;

use super::theme::Theme;

/// The gap between a page's sections.
const SECTION_GAP: f32 = crate::onboarding::SECTION_GAP as f32;

/// The blocks of one step, in the order the GTK window lays them out: the body
/// under the mark, then primary actions, a row of secondary ones, and notes.
#[derive(Default)]
pub(super) struct Page {
    pub body: Vec<El>,
    pub primary: Vec<El>,
    pub secondary: Vec<El>,
    pub notes: Vec<El>,
}

/// How far a fade that starts `delay` ms in and lasts `duration` ms has got.
pub(super) fn fade(elapsed: f64, delay: f64, duration: f64) -> f32 {
    ease_out_cubic((elapsed - delay) / duration) as f32
}

pub(super) fn page(s: &State, t: &Theme, elapsed: f64, scale: f32) -> Page {
    match s.step {
        OnboardingStep::Welcome => welcome(s, t, elapsed),
        OnboardingStep::HowToUse => capturing(s, t, scale),
        OnboardingStep::Cloud => cloud::page(s, t, scale),
        OnboardingStep::ChromeExtension => extension(s, t, scale),
        OnboardingStep::Complete => complete(s, t, scale),
    }
}

fn advance(step: OnboardingStep) -> impl Fn(&mut State, &mut Tx) {
    move |s, tx| {
        if let Some(next) = step.next() {
            s.go(next, tx);
        }
    }
}

/// The quiet "Skip for now" that moves past an optional step.
pub(super) fn skip(step: OnboardingStep, t: &Theme) -> El {
    quiet("skip", self::t("Skip for now"), t).on_press(advance(step))
}

fn welcome(s: &State, theme: &Theme, elapsed: f64) -> Page {
    let width = s.content_width();
    let start = primary("get-started", t("Get started"), true, theme)
        .on_press(advance(OnboardingStep::Welcome))
        .opacity(fade(elapsed, 1350.0, 350.0));
    let note = text(t("No account needed."))
        .key("note")
        .font(font(13.0, 400.0, 16.0))
        .color(theme.note)
        .align(Align::Center)
        .wrap()
        .opacity(fade(elapsed, 1550.0, 400.0));
    Page {
        body: vec![revealed_heading(
            t("Welcome to ApexShot"),
            t("Your screenshot companion for Linux. Set it up in a few quick steps."),
            width,
            265.0,
            elapsed,
            theme,
        )],
        primary: vec![start],
        notes: vec![note],
        ..Page::default()
    }
}

fn capturing(s: &State, theme: &Theme, scale: f32) -> Page {
    let width = s.content_width();
    let icon = |name| art::icon(name, 18.0, theme.badge_ink, scale);
    let [area, screen, record] = &s.shortcuts;
    let hint = if crate::app_identity::portal_only() {
        t("These defaults require desktop GlobalShortcuts portal support and approval. Use the tray if shortcuts are unavailable.")
    } else {
        t("Defaults below. Change them anytime in Settings → Shortcuts.")
    };
    let hotkeys = col()
        .mt(SECTION_GAP)
        .items_center()
        .gap(16.0)
        .child(
            text(hint)
                .font(font(13.0, 400.0, 20.0))
                .color(theme.muted)
                .align(Align::Center)
                .wrap()
                .max_w(400.0),
        )
        .child(
            col()
                .w_full()
                .child(shortcut_row(t("Area capture"), area, theme))
                .child(shortcut_row(t("Full screen"), screen, theme))
                .child(shortcut_row(t("Record UI"), record, theme)),
        );
    let tips = col()
        .mt(SECTION_GAP)
        .child(feature_row(
            icon(custom::OVERLAPPING_WINDOWS_SYMBOLIC),
            t("Tray icon"),
            t("Right-click for Area, Screen, Window, and Record"),
            None,
            theme,
        ))
        .child(feature_row(
            icon(custom::SETTINGS_SYMBOLIC),
            t("App menu"),
            t("Opening ApexShot shows Settings; captures stay on tray and hotkeys"),
            None,
            theme,
        ));
    let test = quiet("test-screenshot", t("Take a test screenshot"), theme)
        .help(t(
            "Starts the tray daemon if needed, then takes a full screenshot",
        ))
        .on_press(|s: &mut State, _: &mut Tx| (s.services.test_screenshot)());
    Page {
        body: vec![
            heading(
                t("How to capture"),
                t("Start a capture from your keyboard or the tray menu."),
                width,
                width,
                theme,
            ),
            hotkeys,
            tips,
        ],
        primary: vec![primary("continue", t("Continue"), true, theme)
            .on_press(advance(OnboardingStep::HowToUse))],
        secondary: vec![test],
        ..Page::default()
    }
}

/// Shown only when the browser could not be opened.
pub(super) fn browser_error(s: &State, theme: &Theme) -> Option<El> {
    s.browser_error.clone().map(|error| {
        text(error)
            .key("browser-error")
            .font(font(13.0, 400.0, 20.0))
            .color(theme.muted)
            .align(Align::Center)
            .wrap()
            .max_w(300.0)
            .mt(10.0)
    })
}

fn extension(s: &State, theme: &Theme, scale: f32) -> Page {
    let width = s.content_width();
    let icon = |name| art::icon(name, 18.0, theme.badge_ink, scale);
    let desktop = if crate::app_identity::portal_only() {
        t("Host-installed browsers need scripts/install-flatpak-browser-host.py run on the host. This bridge does not support browsers installed as Flatpaks.")
    } else {
        t("Native messaging keeps the browser and ApexShot in sync")
    };
    let features = col()
        .mt(SECTION_GAP)
        .child(feature_row(
            icon(custom::SCREENSHOOTER_SYMBOLIC),
            t("Full-page scroll capture"),
            t("Stitch long pages that a normal screenshot can't fit"),
            None,
            theme,
        ))
        .child(feature_row(
            icon(custom::ARROW2_TOP_RIGHT_SYMBOLIC),
            t("Sends directly to ApexShot"),
            t("Opens in the editor so you can annotate and share immediately"),
            Some(225.0),
            theme,
        ))
        .child(feature_row(
            icon(custom::OVERLAPPING_WINDOWS_SYMBOLIC),
            t("Works with your desktop app"),
            desktop,
            Some(225.0),
            theme,
        ));
    let mut body = vec![
        heading(
            t("Browser Extension"),
            t("Optional Chrome/Chromium add-on for full-page web captures that open straight in ApexShot."),
            width,
            370.0,
            theme,
        ),
        features,
    ];
    body.extend(browser_error(s, theme));

    let install = primary("get-extension", t("Get Chrome Extension"), true, theme)
        .on_press(|s: &mut State, _: &mut Tx| s.open_in_browser(CHROME_EXTENSION_URL.to_string()));
    let copy = quiet(
        "copy-extension-link",
        s.copy_label(CopyButton::Extension, t("Copy link")),
        theme,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        s.copy(CopyButton::Extension, CHROME_EXTENSION_URL.to_string(), tx)
    });
    Page {
        body,
        primary: vec![install],
        secondary: vec![copy, skip(OnboardingStep::ChromeExtension, theme)],
        ..Page::default()
    }
}

fn complete(s: &State, theme: &Theme, scale: f32) -> Page {
    let width = s.content_width();
    let icon = |name, ink| art::icon(name, 18.0, ink, scale);
    let message = if crate::app_identity::portal_only() {
        t("The tray daemon starts when you finish. Capture from its menu; global hotkeys depend on desktop portal support and approval.")
    } else {
        t("The tray daemon starts when you finish so hotkeys and captures work right away.")
    };
    let search = if theme.dark {
        custom::SEARCH
    } else {
        custom::SEARCH_LIGHT
    };
    let checklist = col()
        .mt(SECTION_GAP)
        .child(feature_row(
            icon(custom::OVERLAPPING_WINDOWS_SYMBOLIC, theme.badge_ink),
            t("Tray icon"),
            t("Right-click for Area, Screen, and Record"),
            None,
            theme,
        ))
        .child(feature_row(
            icon(search, theme.badge_ink),
            t("Screenshots name themselves"),
            t("Search them by their text in History."),
            None,
            theme,
        ))
        .child(feature_row(
            icon(custom::SETTINGS_SYMBOLIC, theme.badge_ink),
            t("App menu"),
            t("Open ApexShot anytime for Settings, shortcuts, and preferences"),
            Some(225.0),
            theme,
        ));
    Page {
        body: vec![
            heading(t("You're all set!"), message, width, 300.0, theme),
            checklist,
        ],
        primary: vec![primary("finish", t("Start Using ApexShot"), true, theme)
            .on_press(|s: &mut State, tx: &mut Tx| s.finish(tx))],
        ..Page::default()
    }
}
