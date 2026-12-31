//! The cards themselves.

use rune::{col, el, row, text, Color, Cursor, El, TextStyle};

use super::icon::{icon, Icon};
use super::shell::{actions, card, close, head, para, primary, quiet, Look, INSET, WIDTH};
use crate::i18n::{t, tfmt};
use crate::rune_ui::styled;

fn mono(content: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(content.into())
        .font(TextStyle::new(size, weight).mono())
        .color(color)
}

/// A card that is only words and actions under its icon.
fn simple(look: &Look, top: El, main: Option<El>, others: Vec<El>) -> El {
    card(look, WIDTH)
        .child(top)
        .child(actions(main, others))
        .child(close(look))
}

pub(super) fn studio_offer(look: &Look) -> El {
    let upgrade = format!(
        "{} · {}",
        t("Upgrade to Studio"),
        crate::studio_offer::price_label()
    );
    let terms = format!(
        "{} · {}",
        t("12 months of updates"),
        t("Versions you get keep working forever.")
    );
    let top = head(
        look,
        Icon::Studio,
        t("Unlock ApexShot Studio"),
        t("Professional tools for presenting your captures."),
    )
    .child(el().h(10.0))
    .child(para(terms, 11.5, 400.0, 16.0, look.th.text_muted));
    card(look, WIDTH)
        .child(top)
        .child(actions(
            Some(primary(look, &upgrade)),
            vec![quiet(look, &t("I have a license"))],
        ))
        .child(el().w_full().px(INSET).pb(20.0).child(para(
            t("Capture, annotation, recording and clean exports stay free."),
            11.0,
            400.0,
            15.0,
            look.th.text_muted,
        )))
        .child(close(look))
}

pub(super) fn storage_full(look: &Look) -> El {
    let used = tfmt(
        "{used} of {max} used.",
        &[("used", "500 MB"), ("max", "500 MB")],
    );
    let top = head(
        look,
        Icon::Storage,
        t("Your free Cloud storage is full"),
        format!("{used} {}", t("Delete old uploads, or Go Pro for 50 GB.")),
    )
    .child(el().h(10.0))
    .child(para(
        t("Your capture is saved on this computer."),
        11.5,
        400.0,
        16.0,
        look.th.text_muted,
    ));
    simple(
        look,
        top,
        Some(primary(look, &t("Go Pro"))),
        vec![
            quiet(look, &t("Manage uploads")),
            quiet(look, &t("Keep working")),
        ],
    )
}

pub(super) fn sign_in(look: &Look) -> El {
    simple(
        look,
        head(
            look,
            Icon::SignIn,
            t("Sign in to get a share link"),
            t("Your capture is saved. Connect a free ApexShot account and every upload becomes a link in your clipboard."),
        ),
        Some(primary(look, &t("Connect account"))),
        vec![quiet(look, &t("Not now"))],
    )
}

pub(super) fn device_code(look: &Look) -> El {
    let cell = |character: char| {
        el().size(30.0, 42.0)
            .radius(10.0)
            .fill(look.th.hover)
            .center()
            .child(mono(character.to_string(), 19.0, 700.0, look.th.text))
    };
    let mut code = row().pt(18.0).gap(4.0).items_center();
    for character in "KQ7M".chars() {
        code = code.child(cell(character));
    }
    code = code.child(el().size(8.0, 2.0).radius(1.0).fill(look.th.text_muted));
    for character in "2XPD".chars() {
        code = code.child(cell(character));
    }
    let top = head(
        look,
        Icon::Device,
        t("Authorize this device"),
        t("Enter this code in your browser to link this device."),
    )
    .child(code)
    .child(
        row()
            .pt(14.0)
            .gap(7.0)
            .items_center()
            .child(el().size(7.0, 7.0).radius(3.5).fill(look.th.accent))
            .child(styled(
                t("Waiting for you to authorize…"),
                12.0,
                500.0,
                look.th.text_muted,
            )),
    );
    simple(
        look,
        top,
        Some(primary(look, &t("Open browser"))),
        vec![quiet(look, &t("Copy code"))],
    )
}

pub(super) fn connected(look: &Look) -> El {
    let top = head(
        look,
        Icon::Connected,
        t("Connected"),
        tfmt("Connected as {email}", &[("email", "you@example.com")]),
    )
    .child(el().h(6.0))
    .child(para(
        t("Uploading your capture…"),
        12.0,
        400.0,
        18.0,
        look.th.text_muted,
    ));
    card(look, WIDTH)
        .child(top)
        .child(el().h(34.0))
        .child(close(look))
}

fn progress(look: &Look, done: f32) -> El {
    col()
        .w_full()
        .pt(20.0)
        .gap(8.0)
        .child(
            el().w_full()
                .h(6.0)
                .radius(3.0)
                .fill(look.th.control_track)
                .child(
                    el().absolute(0.0, 0.0)
                        .w_frac(done)
                        .h_full()
                        .radius(3.0)
                        .fill(look.th.accent),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(mono("24 of 38 MB", 11.0, 500.0, look.th.text_muted))
                .child(mono("64%", 11.0, 700.0, look.th.text_secondary)),
        )
}

pub(super) fn update_available(look: &Look) -> El {
    simple(
        look,
        head(
            look,
            Icon::Update,
            t("Update available"),
            tfmt(
                "ApexShot v{version} is ready to install.",
                &[("version", "0.4.2")],
            ),
        ),
        Some(primary(look, &t("Update now"))),
        vec![quiet(look, &t("Release notes")), quiet(look, &t("Later"))],
    )
}

pub(super) fn update_downloading(look: &Look) -> El {
    let top = head(
        look,
        Icon::Update,
        t("Downloading update"),
        tfmt(
            "ApexShot v{version} is on its way. Keep this window open.",
            &[("version", "0.4.2")],
        ),
    )
    .child(progress(look, 0.64));
    simple(look, top, None, vec![quiet(look, &t("Cancel download"))])
}

pub(super) fn update_failed(look: &Look) -> El {
    simple(
        look,
        head(
            look,
            Icon::Failed,
            t("Update failed"),
            tfmt(
                "ApexShot v{version} could not be updated.",
                &[("version", "0.4.2")],
            ),
        ),
        Some(primary(look, &t("Try again"))),
        vec![quiet(look, &t("Close"))],
    )
}

pub(super) fn ai_names(look: &Look) -> El {
    simple(
        look,
        head(
            look,
            Icon::AiNames,
            t("Want clearer screenshot names?"),
            t("Your screenshots are named from their window titles. AI names also reads what is on screen, using a small model on this PC."),
        ),
        Some(primary(look, &t("Try AI names"))),
        vec![quiet(look, &t("Not now"))],
    )
}

pub(super) fn ai_trial_over(look: &Look) -> El {
    let top = head(
        look,
        Icon::AiNames,
        t("AI named {} of your screenshots").replacen("{}", "25", 1),
        t("That was the free trial. New screenshots go back to window-title names."),
    )
    .child(el().h(10.0))
    .child(para(
        crate::studio_offer::ai_names_price_note(),
        11.5,
        400.0,
        16.0,
        look.th.text_muted,
    ));
    simple(
        look,
        top,
        Some(primary(look, &t("Keep AI names"))),
        vec![quiet(look, &t("Not now"))],
    )
}

/// One display to choose.
fn display(look: &Look, number: usize, name: &str, mode: &str, chosen: bool) -> El {
    const ART: f32 = 172.0;
    let (kind, ink) = if chosen {
        (Icon::MonitorChosen, Color::WHITE)
    } else {
        (Icon::Monitor, Color::srgb(0x2A2C33))
    };
    let (fill, edge) = if chosen {
        (look.th.accent.alpha(0.09), look.th.accent.alpha(0.55))
    } else {
        (look.th.hover, Color::TRANSPARENT)
    };
    col()
        .key(format!("display-{number}"))
        .role("button")
        .label(name.to_string())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(236.0)
        .radius(22.0)
        .fill(fill)
        .border(1.5, edge)
        .pt(8.0)
        .pb(18.0)
        .items_center()
        .child(
            el().size(ART, ART).child(icon(kind, ART)).child(
                // The number sits in the middle of the screen.
                col()
                    .absolute(0.0, 0.0)
                    .size(ART, ART * 0.875)
                    .center()
                    .child(styled(number.to_string(), 38.0, 700.0, ink)),
            ),
        )
        .child(styled(name, 14.0, 600.0, look.th.text))
        .child(el().h(2.0))
        .child(styled(mode, 12.0, 400.0, look.th.text_muted))
}

pub(super) fn monitor_picker(look: &Look) -> El {
    card(look, 544.0)
        .child(
            col()
                .w_full()
                .px(INSET)
                .pt(30.0)
                .gap(6.0)
                .items_center()
                .child(para("Choose a display", 20.0, 600.0, 26.0, look.th.text))
                .child(para(
                    "Pick the screen to capture.",
                    13.5,
                    400.0,
                    20.0,
                    look.th.text_secondary,
                )),
        )
        .child(
            row()
                .w_full()
                .px(28.0)
                .pt(22.0)
                .pb(28.0)
                .gap(16.0)
                .justify_center()
                .child(display(look, 1, "eDP-1", "1920 × 1200", false))
                .child(display(look, 2, "DP-2", "2560 × 1440", true)),
        )
        .child(close(look))
}
