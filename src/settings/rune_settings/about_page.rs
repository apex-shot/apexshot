//! About: the app and its version, the ways to get help, and how to support it.

use rune::{col, row, El, Tx};

use super::controls::{button, styled};
use super::view::{divider, link_row, section_title, INSET};
use super::State;
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::{t, tfmt};
use crate::rune_ui::{app_icon, Glyph};
use crate::settings::about::{
    CLOUD_PLANS_URL, KOFI_URL, LATEST_RELEASE_URL, RELEASES_URL, WEBSITE_URL,
};

pub(super) fn view(th: &Theme) -> El {
    let link =
        |key: &'static str, mark: Glyph, name: String, hint: Option<String>, url: &'static str| {
            link_row(key, mark, name, hint, th)
                .on_press(move |s: &mut State, _: &mut Tx| (s.services.open_url)(url))
        };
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
        ))
        .child(link(
            "send-feedback",
            Glyph::MessageSquare,
            t("Send Feedback"),
            None,
            WEBSITE_URL,
        ))
        .child(link(
            "website",
            Glyph::Globe,
            t("Website"),
            None,
            WEBSITE_URL,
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
        ))
        .child(link(
            "go-pro",
            Glyph::ApexShot,
            t("Support ApexShot / Go Pro"),
            Some(t("Opens ApexShot Cloud plans. This is not a donation.")),
            CLOUD_PLANS_URL,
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
