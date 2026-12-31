//! About: the app and its version, the ways to get help, and how to support it.

use rune::{col, el, row, Cursor, El, Tx};

use super::controls::{button, styled, RADIUS};
use super::icons::{app_icon, glyph, Glyph};
use super::view::{divider, section_title, INSET};
use super::State;
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::{t, tfmt};
use crate::settings::about::{
    CLOUD_PLANS_URL, KOFI_URL, LATEST_RELEASE_URL, RELEASES_URL, WEBSITE_URL,
};

pub(super) fn view(th: &Theme) -> El {
    let open = |key: &'static str, name: String, url: &'static str| {
        button(key, &name, false, true, th)
            .on_press(move |s: &mut State, _: &mut Tx| (s.services.open_url)(url))
    };
    let identity = row()
        .w_full()
        .px(INSET)
        .gap(16.0)
        .items_center()
        .child(app_icon(56.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(styled("ApexShot", 20.0, 700.0, th.text))
                .child(styled(
                    tfmt(
                        "Version {version}",
                        &[("version", env!("CARGO_PKG_VERSION"))],
                    ),
                    12.0,
                    400.0,
                    th.text_muted,
                )),
        )
        .child(open("whats-new", t("What's New"), LATEST_RELEASE_URL))
        .child(open("check-updates", t("Check for Updates"), RELEASES_URL));
    col()
        .w_full()
        .child(identity)
        .child(divider(th))
        .child(link(
            "help-center",
            Glyph::LifeBuoy,
            t("Help Center"),
            None,
            WEBSITE_URL,
            th,
        ))
        .child(link(
            "send-feedback",
            Glyph::MessageSquare,
            t("Send Feedback"),
            None,
            WEBSITE_URL,
            th,
        ))
        .child(link(
            "website",
            Glyph::Globe,
            t("Website"),
            None,
            WEBSITE_URL,
            th,
        ))
        .child(divider(th))
        .child(section_title(
            t("Support ApexShot"),
            Some(t(
                "ApexShot is free and open source. Donations keep development going.",
            )),
            th,
        ))
        .child(link(
            "ko-fi",
            Glyph::Heart,
            t("Support on Ko-fi"),
            None,
            KOFI_URL,
            th,
        ))
        .child(link(
            "go-pro",
            Glyph::ApexShot,
            t("Support ApexShot / Go Pro"),
            Some(t("Opens ApexShot Cloud plans. This is not a donation.")),
            CLOUD_PLANS_URL,
            th,
        ))
        .child(divider(th))
        .child(
            row()
                .w_full()
                .px(INSET)
                .gap(14.0)
                .items_center()
                .child(
                    styled(
                        t("Copyright © 2026 ApexShot. All rights reserved."),
                        11.5,
                        400.0,
                        th.text_muted,
                    )
                    .grow(1.0),
                )
                .child(styled(t("Terms of Service"), 11.5, 400.0, th.text_muted))
                .child(styled(t("Privacy Policy"), 11.5, 400.0, th.text_muted)),
        )
}

/// A row that opens a page in the browser.
fn link(
    key: &'static str,
    mark: Glyph,
    name: String,
    hint: Option<String>,
    url: &'static str,
    th: &Theme,
) -> El {
    let mut words =
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(styled(name.clone(), 12.5, 500.0, th.text));
    if let Some(hint) = hint {
        words = words.child(styled(hint, 12.0, 400.0, th.text_muted).wrap());
    }
    el().key(key)
        .role("link")
        .label(name)
        .focusable(true)
        .w_full()
        .radius(RADIUS)
        .hover(th.hover)
        .press(th.press)
        .cursor(Cursor::Pointer)
        .child(
            row()
                .w_full()
                .min_h(38.0)
                .px(INSET)
                .py(6.0)
                .gap(12.0)
                .items_center()
                .child(glyph(mark, 16.0, th.text_secondary))
                .child(words)
                .child(glyph(Glyph::ArrowUpRight, 15.0, th.text_muted)),
        )
        .on_press(move |s: &mut State, _: &mut Tx| (s.services.open_url)(url))
}
