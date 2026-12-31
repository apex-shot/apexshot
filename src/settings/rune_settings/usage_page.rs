//! Usage: the Cloud account's plan, storage and uploads. The readings and
//! their wording are the GTK page's.

use rune::{col, el, row, El, Tx};

use super::controls::{button, icon_button, ink, styled};
use super::view::{avatar, badge, divider, section_title, INSET};
use super::{Page, State};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::cloud::usage::UsageError;
use crate::config::is_cloud_logged_in;
use crate::i18n::t;
use crate::rune_ui::{glyph, Glyph};
use crate::settings::usage_model::{Readings, BILLING_URL};

pub(super) fn view(s: &State, th: &Theme) -> El {
    let to_cloud = || {
        button("usage-cloud", &t("Go to Cloud settings"), false, true, th)
            .on_press(|s: &mut State, _: &mut Tx| s.go(Page::Cloud))
    };
    if !is_cloud_logged_in(&s.config) {
        return notice(
            "usage-signed-out",
            t("Connect to see your usage"),
            t("Sign in to view your uploads, storage and plan."),
            th,
        )
        .child(to_cloud().mt(8.0));
    }
    if let Some((readings, updated)) = &s.usage.shown {
        return data(s, readings, updated, th);
    }
    let Some(error) = &s.usage.error else {
        return col()
            .key("usage-loading")
            .w_full()
            .pt(90.0)
            .items_center()
            .child(styled(t("Loading usage…"), 12.5, 400.0, th.text_muted));
    };
    let message = match error {
        UsageError::SignedOut | UsageError::Expired => {
            t("Your session has expired. Connect your account again in Cloud settings.")
        }
        UsageError::Unavailable => {
            t("We couldn't load your usage. Check your connection and try again.")
        }
    };
    notice("usage-failed", t("Usage is unavailable"), message, th).child(
        row()
            .mt(8.0)
            .gap(8.0)
            .child(
                button("usage-retry", &t("Retry"), false, true, th)
                    .on_press(|s: &mut State, _: &mut Tx| s.refresh_usage()),
            )
            .child(to_cloud()),
    )
}

/// The page when there is nothing to show but words.
fn notice(key: &'static str, title: String, words: String, th: &Theme) -> El {
    col()
        .key(key)
        .w_full()
        .pt(90.0)
        .gap(10.0)
        .items_center()
        .child(glyph(Glyph::Cloud, 30.0, th.text_muted))
        .child(styled(title, 14.0, 600.0, th.text))
        .child(
            styled(words, 12.5, 400.0, th.text_secondary)
                .align(rune::Align::Center)
                .wrap()
                .max_w(380.0),
        )
}

fn data(s: &State, readings: &Readings, updated: &str, th: &Theme) -> El {
    let initials = readings
        .email
        .chars()
        .find(|c| c.is_alphabetic())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string());
    let mut page = col().key("usage-data").w_full();
    let status = if s.usage.stale {
        Some((t("Could not refresh. Showing previous values."), th.danger))
    } else if s.usage.request.active {
        Some((t("Refreshing…"), th.text_muted))
    } else {
        None
    };
    if let Some((words, color)) = status {
        page = page.child(
            row()
                .key("usage-status")
                .px(INSET)
                .pb(12.0)
                .child(styled(words, 12.0, 500.0, color)),
        );
    }
    page = page
        .child(
            row()
                .w_full()
                .px(INSET)
                .gap(14.0)
                .items_center()
                .child(avatar(initials, 44.0, th))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            row()
                                .w_full()
                                .gap(8.0)
                                .items_center()
                                .child(
                                    styled(readings.email.clone(), 15.0, 600.0, th.text)
                                        .key("usage-email")
                                        .min_w(0.0)
                                        .truncate(),
                                )
                                .child(badge(readings.plan.clone(), th)),
                        )
                        .child(styled(t("ApexShot Cloud"), 12.0, 400.0, th.text_muted)),
                )
                .child(
                    button("manage-billing", &t("Manage billing"), false, true, th)
                        .on_press(|s: &mut State, _: &mut Tx| (s.services.open_url)(BILLING_URL)),
                ),
        )
        .child(divider(th))
        .child(section_title(t("Cloud storage"), None, th))
        .child(
            col()
                .w_full()
                .px(INSET)
                .gap(10.0)
                .child(
                    styled(readings.storage_used.clone(), 24.0, 600.0, th.text)
                        .key("usage-storage"),
                )
                .child(meter(readings.storage_fraction, th))
                .child(reading(
                    t("Available"),
                    readings.storage_available.clone(),
                    th,
                )),
        )
        .child(divider(th))
        .child(section_title(t("Uploads"), None, th));
    let mut uploads = col().w_full().px(INSET).gap(10.0).child(reading(
        t("This month"),
        readings.uploads.clone(),
        th,
    ));
    if let Some(fraction) = readings.uploads_fraction {
        uploads = uploads.child(meter(fraction, th));
    }
    page.child(uploads)
        .child(divider(th))
        .child(section_title(t("Details"), None, th))
        .child(
            col()
                .w_full()
                .px(INSET)
                .gap(10.0)
                .child(reading(t("Retention"), readings.retention.clone(), th))
                .child(last_updated(s, updated, th)),
        )
}

/// When the readings arrived, with the way to ask again beside it.
fn last_updated(s: &State, updated: &str, th: &Theme) -> El {
    let busy = s.usage.request.active;
    let mut refresh = icon_button("usage-refresh", &t("Refresh"), Glyph::RefreshCw, !busy, th);
    if !busy {
        refresh = refresh.on_press(|s: &mut State, _: &mut Tx| s.refresh_usage());
    }
    row()
        .w_full()
        .h(28.0)
        .gap(8.0)
        .items_center()
        .child(styled(t("Last updated"), 12.5, 400.0, th.text_secondary).grow(1.0))
        .child(styled(updated, 12.5, 600.0, th.text))
        .child(refresh)
}

/// A name and its value at either end of a line.
fn reading(name: String, value: String, th: &Theme) -> El {
    row()
        .w_full()
        .h(22.0)
        .gap(16.0)
        .items_center()
        .justify_between()
        .child(styled(name, 12.5, 400.0, th.text_secondary))
        .child(styled(value, 12.5, 600.0, th.text))
}

/// How much of a limit is used.
pub(super) fn meter(fraction: f64, th: &Theme) -> El {
    let fraction = fraction as f32;
    let mut track = el().w_full().h(8.0).radius(4.0).fill(ink(th).alpha(0.09));
    if fraction > 0.0 {
        // Wide enough to see when barely anything is used.
        track = track.child(
            el().w_frac(fraction.max(0.012))
                .h_full()
                .radius(4.0)
                .fill(th.accent),
        );
    }
    track
}
