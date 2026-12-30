//! In-window modal cards: confirmation, output results and the Studio gate.
//!
//! The cards mirror the GTK editor's dialogs: a dimmed scrim over the whole
//! window and a centred rounded card with a shadow, in the editor's theme.

use std::path::PathBuf;

use rune::{col, el, row, text, text_input, Align, Color, Cursor, El, TextEdit, TextStyle, Tx};

use super::icons::{self, Icon};
use super::theme::Theme;
use super::widgets;
use super::RuneImageEditorState;
use crate::i18n::t as tr;
use crate::studio_entitlement::{
    StudioCapabilities, StudioEntitlementError,
};

const MODAL_WIDTH: f32 = 320.0;
const STUDIO_STATUS_WIDTH: f32 = 460.0;
const STUDIO_OFFER_WIDTH: f32 = 600.0;
const STUDIO_CTA_WIDTH: f32 = 320.0;
const CARD_RADIUS: f32 = 12.0;
const STUDIO_RADIUS: f32 = 22.0;
const STUDIO_OFFER_RADIUS: f32 = 24.0;

pub(super) enum Modal {
    /// Raised by the Motion mode switches and destructive actions.
    #[allow(dead_code)]
    Confirm(ConfirmModal),
    Output(OutputModal),
    Studio(StudioModal),
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfirmKind {
    Warning,
    Destructive,
}

pub(super) struct ConfirmModal {
    pub kind: ConfirmKind,
    pub title: String,
    pub body: String,
    pub confirm_label: String,
    pub skip_label: Option<String>,
    pub skip: bool,
    pub on_confirm: Box<dyn Fn(&mut RuneImageEditorState, bool, &mut Tx)>,
}

pub(super) enum OutputAction {
    OpenFolder(PathBuf),
    CopyLink(String),
}

pub(super) struct OutputModal {
    pub title: String,
    pub detail: String,
    pub remaining: Option<u32>,
    pub action_label: String,
    pub action: OutputAction,
}

pub(super) struct StudioModal {
    pub error: StudioEntitlementError,
    pub capabilities: StudioCapabilities,
    pub license: TextEdit,
    pub show_license: bool,
    pub feedback: Option<String>,
    pub retry: Option<Box<dyn Fn(&mut RuneImageEditorState, &mut Tx)>>,
    pub escape: Option<StudioEscape>,
}

/// An action beside the purchase that makes a blocked output possible on the
/// spot, such as dropping a Studio look or exporting without upscaling.
pub(super) struct StudioEscape {
    pub label: String,
    pub run: Box<dyn Fn(&mut RuneImageEditorState)>,
}

impl Modal {
    /// The shared confirm card: a warning or destructive icon, title, body,
    /// optional "Don't show this again" checkbox, and Cancel/confirm pair.
    #[allow(dead_code)]
    pub(super) fn confirm(
        kind: ConfirmKind,
        title: impl Into<String>,
        body: impl Into<String>,
        confirm_label: impl Into<String>,
        skip_label: Option<&str>,
        on_confirm: impl Fn(&mut RuneImageEditorState, bool, &mut Tx) + 'static,
    ) -> Self {
        Self::Confirm(ConfirmModal {
            kind,
            title: title.into(),
            body: body.into(),
            confirm_label: confirm_label.into(),
            skip_label: skip_label.map(str::to_string),
            skip: false,
            on_confirm: Box::new(on_confirm),
        })
    }

    pub(super) fn output(
        title: impl Into<String>,
        detail: impl Into<String>,
        remaining: Option<u32>,
        action_label: impl Into<String>,
        action: OutputAction,
    ) -> Self {
        Self::Output(OutputModal {
            title: title.into(),
            detail: detail.into(),
            remaining,
            action_label: action_label.into(),
            action,
        })
    }

    pub(super) fn studio(
        error: StudioEntitlementError,
        capabilities: StudioCapabilities,
        retry: Option<Box<dyn Fn(&mut RuneImageEditorState, &mut Tx)>>,
        escape: Option<StudioEscape>,
    ) -> Self {
        Self::Studio(StudioModal {
            error,
            capabilities,
            license: TextEdit::default(),
            show_license: false,
            feedback: None,
            retry,
            escape,
        })
    }
}

pub(super) fn view(s: &RuneImageEditorState, t: &Theme, dark: bool) -> Option<El> {
    let modal = s.modal.as_ref()?;
    let (card, studio) = match modal {
        Modal::Confirm(confirm) => (confirm_card(confirm, t, dark), false),
        Modal::Output(output) => (output_card(output, t, dark), false),
        Modal::Studio(studio) => (studio_card(studio, t, dark), true),
    };
    Some(scrim(card, dark, studio))
}

fn scrim(card: El, dark: bool, studio: bool) -> El {
    let fill = if studio {
        if dark {
            Color::BLACK.alpha(0.55)
        } else {
            Color::srgb(0x111827).alpha(0.28)
        }
    } else {
        Color::BLACK.alpha(0.45)
    };
    el().key("modal-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(fill)
        .center()
        .on_press(|_: &mut RuneImageEditorState, _: &mut Tx| {})
        .child(card)
}

fn confirm_card(confirm: &ConfirmModal, t: &Theme, dark: bool) -> El {
    let mut card = dialog_card(dark, MODAL_WIDTH, CARD_RADIUS)
        .key("confirm-modal")
        .role("alertdialog")
        .label(confirm.title.clone())
        .modal(false, |s: &mut RuneImageEditorState| s.modal = None)
        .child(confirm_icon(confirm.kind, dark))
        .child(dialog_title(&confirm.title, dark))
        .child(dialog_body(&confirm.body, dark));
    if let Some(skip_label) = &confirm.skip_label {
        card = card.child(skip_checkbox(confirm.skip, skip_label, t, dark));
    }
    let cancel = dialog_button("confirm-cancel", &tr("Cancel"), ButtonKind::Secondary, t, dark)
        .autofocus()
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.modal = None);
    let primary_kind = match confirm.kind {
        ConfirmKind::Warning => ButtonKind::Primary,
        ConfirmKind::Destructive => ButtonKind::Danger,
    };
    let confirm_label = confirm.confirm_label.clone();
    let primary = dialog_button("confirm-primary", &confirm_label, primary_kind, t, dark)
        .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.confirm_modal(tx));
    card.child(
        row()
            .w_full()
            .gap(10.0)
            .child(cancel.grow(1.0))
            .child(primary.grow(1.0)),
    )
}

fn output_card(output: &OutputModal, t: &Theme, dark: bool) -> El {
    let mut card = dialog_card(dark, MODAL_WIDTH, CARD_RADIUS)
        .key("output-modal")
        .role("dialog")
        .label(output.title.clone())
        .modal(false, |s: &mut RuneImageEditorState| s.modal = None)
        .child(
            el().w_full().h(32.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .center()
                        .child(icons::icon(
                            Icon::Success,
                            32.0,
                            if dark {
                                Color::srgb(0xFF8039)
                            } else {
                                Color::srgb(0xC2410C)
                            },
                        )),
                )
                .child(
                    modal_close_button(t, dark)
                        .pin(None, Some(-4.0), Some(-4.0), None),
                ),
        )
        .child(dialog_title(&output.title, dark))
        .child(
            text(output.detail.clone())
                .w_full()
                .align(Align::Center)
                .wrap_anywhere()
                .font(TextStyle::new(13.0, 400.0).lh(17.0))
                .color(if dark {
                    Color::WHITE.alpha(0.68)
                } else {
                    Color::srgb(0x1D2129).alpha(0.76)
                }),
        );
    if let Some(remaining) = output.remaining {
        card = card.child(
            text(crate::studio_trial::export_count_line(remaining))
                .key("output-remaining")
                .w_full()
                .align(Align::Center)
                .wrap()
                .font(TextStyle::new(13.0, 400.0).lh(17.0))
                .color(if dark {
                    Color::WHITE.alpha(0.68)
                } else {
                    Color::srgb(0x1D2129).alpha(0.76)
                }),
        );
    }
    let action_label = output.action_label.clone();
    let action = dialog_button(
        "output-action",
        &action_label,
        ButtonKind::Secondary,
        t,
        dark,
    )
    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.run_output_action());
    let done = dialog_button("output-done", &tr("Done"), ButtonKind::Primary, t, dark)
        .autofocus()
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.modal = None);
    card.child(
        row()
            .w_full()
            .gap(10.0)
            .child(action.grow(1.0))
            .child(done.grow(1.0)),
    )
}

fn studio_card(studio: &StudioModal, t: &Theme, dark: bool) -> El {
    let (title, subtitle) = studio_copy(&studio.error);
    if studio_kind(&studio.error) == StudioKind::Purchase {
        studio_purchase_card(studio, &title, &subtitle, t, dark)
    } else {
        studio_status_card(studio, &title, &subtitle, t, dark)
    }
}

fn studio_status_card(
    studio: &StudioModal,
    title: &str,
    subtitle: &str,
    t: &Theme,
    dark: bool,
) -> El {
    let kind = studio_kind(&studio.error);
    let mut card = studio_surface(dark, STUDIO_STATUS_WIDTH, STUDIO_RADIUS, false)
        .key("studio-modal")
        .role("dialog")
        .label(title.to_string())
        .modal(false, |s: &mut RuneImageEditorState| s.modal = None)
        .px(24.0)
        .py(22.0)
        .gap(12.0)
        .items_start()
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(studio_status_icon(dark))
                .child(
                    text(title.to_string())
                        .grow(1.0)
                        .font(TextStyle::new(17.0, 600.0).lh(22.0))
                        .color(studio_text(dark)),
                )
                .child(modal_close_button(t, dark)),
        )
        .child(
            text(subtitle.to_string())
                .w_full()
                .wrap()
                .font(TextStyle::new(13.0, 400.0).lh(18.0))
                .color(studio_secondary(dark)),
        );
    if kind == StudioKind::InvalidLicense {
        card = card.child(license_block(studio, dark));
    }
    card = card
        .child(
            text(tr("Capture, annotation, recording and clean exports stay free."))
                .w_full()
                .wrap()
                .font(TextStyle::new(12.0, 400.0).lh(17.0))
                .color(studio_muted(dark)),
        )
        .child(el().w_full().h(1.0).fill(studio_border(dark)));

    let action = studio_action(&studio.error);
    let mut actions = row().w_full().gap(8.0).items_center().pt(2.0);
    actions = actions.child(el().grow(1.0));
    if kind != StudioKind::StorageUnavailable {
        actions = actions.child(
            ghost_button("studio-keep", &tr("Keep editing"), t, dark)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.modal = None),
        );
    }
    if let Some(escape) = &studio.escape {
        let label = escape.label.clone();
        actions = actions.child(
            ghost_button("studio-escape", &label, t, dark)
                .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.studio_escape(tx)),
        );
    }
    let label = action.label();
    let primary = studio_primary_button("studio-primary", &label, false, dark)
        .autofocus()
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.studio_primary(action));
    card.child(actions.child(primary))
}

fn studio_purchase_card(
    studio: &StudioModal,
    title: &str,
    subtitle: &str,
    t: &Theme,
    dark: bool,
) -> El {
    let action = studio_action(&studio.error);
    let hero = el()
        .w_full()
        .child(
            col()
                .w_full()
                .pt(44.0)
                .px(28.0)
                .pb(8.0)
                .gap(8.0)
                .items_center()
                .child(
                    text(title.to_string())
                        .w_full()
                        .align(Align::Center)
                        .wrap()
                        .font(TextStyle::new(26.0, 600.0).lh(32.0))
                        .color(offer_title_color(dark)),
                )
                .child(
                    text(subtitle.to_string())
                        .w_full()
                        .align(Align::Center)
                        .wrap()
                        .font(TextStyle::new(14.0, 500.0).lh(19.0))
                        .color(offer_subtitle_color(dark)),
                ),
        )
        .child(modal_close_button(t, dark).pin(None, Some(12.0), Some(12.0), None));

    let mut body = col()
        .w_full()
        .px(28.0)
        .pb(22.0)
        .gap(0.0)
        .items_center()
        .child(
            col()
                .items_center()
                .pt(18.0)
                .gap(0.0)
                .child(
                    text(crate::studio_offer::price_label())
                        .font(TextStyle::new(38.0, 600.0).lh(44.0))
                        .color(price_color(dark)),
                )
                .child(
                    text(tr("12 months of updates"))
                        .pt(6.0)
                        .font(TextStyle::new(14.0, 500.0).lh(19.0))
                        .color(terms_color(dark)),
                )
                .child(
                    text(tr("Versions you get keep working forever."))
                        .pt(2.0)
                        .font(TextStyle::new(14.0, 400.0).lh(19.0))
                        .color(terms_note_color(dark)),
                ),
        )
        .child(
            col()
                .pt(24.0)
                .child(offer_cta(action, dark)),
        );
    body = body.child(studio_links(studio, t, dark));
    if studio.show_license {
        body = body.child(
            col()
                .key("studio-license-wrap")
                .w_full()
                .pt(8.0)
                .child(license_block(studio, dark)),
        );
    }
    body = body.child(
        text(tr("Capture, annotation, recording and clean exports stay free."))
            .pt(6.0)
            .align(Align::Center)
            .wrap()
            .font(TextStyle::new(11.0, 400.0).lh(15.0))
            .color(fineprint_color(dark)),
    );

    studio_surface(dark, STUDIO_OFFER_WIDTH, STUDIO_OFFER_RADIUS, true)
        .key("studio-modal")
        .role("dialog")
        .label(title.to_string())
        .modal(false, |s: &mut RuneImageEditorState| s.modal = None)
        .child(hero)
        .child(body)
}

fn studio_links(studio: &StudioModal, t: &Theme, dark: bool) -> El {
    let mut links = row().pt(8.0).gap(2.0).items_center();
    links = links
        .child(
            ghost_button("studio-keep", &tr("Keep editing"), t, dark)
                .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.modal = None),
        )
        .child(
            text("·")
                .px(4.0)
                .font(TextStyle::new(12.0, 400.0))
                .color(studio_separator(dark)),
        )
        .child(
            ghost_button("studio-have-license", &tr("I have a license"), t, dark).on_press(
                |s: &mut RuneImageEditorState, tx: &mut Tx| {
                    let showing = if let Some(Modal::Studio(studio)) = s.modal.as_mut() {
                        studio.show_license = !studio.show_license;
                        studio.show_license
                    } else {
                        false
                    };
                    if showing {
                        tx.focus("studio-license", true);
                    }
                },
            ),
        );
    if let Some(escape) = &studio.escape {
        let label = escape.label.clone();
        links = links
            .child(
                text("·")
                    .px(4.0)
                    .font(TextStyle::new(12.0, 400.0))
                    .color(studio_separator(dark)),
            )
            .child(
                ghost_button("studio-escape", &label, t, dark)
                    .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.studio_escape(tx)),
            );
    }
    links
}

fn license_block(studio: &StudioModal, dark: bool) -> El {
    let entry_bg = if dark {
        Color::srgb(0x17171B)
    } else {
        Color::srgb(0xFFFFFF)
    };
    let entry_border = if dark {
        Color::WHITE.alpha(0.14)
    } else {
        Color::srgb(0x111827).alpha(0.14)
    };
    let can_activate = !studio.license.text.trim().is_empty();
    let activate = studio_primary_button("studio-activate", &tr("Activate"), false, dark)
        .disabled(!can_activate)
        .opacity(if can_activate { 1.0 } else { 0.45 })
        .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| s.activate_license(tx));
    let mut block = col().key("studio-license-block").w_full().gap(6.0).pt(4.0).pb(4.0).child(
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(
                text_input(&studio.license, TextStyle::new(12.0, 400.0))
                    .key("studio-license")
                    .label("License")
                    .grow(1.0)
                    .min_w(0.0)
                    .h(34.0)
                    .px(10.0)
                    .radius(7.0)
                    .fill(entry_bg)
                    .border(1.0, entry_border)
                    .color(studio_text(dark))
                    .placeholder(&tr("Paste your license"), studio_muted(dark))
                    .on_edit(|s: &mut RuneImageEditorState| {
                        match s.modal.as_mut() {
                            Some(Modal::Studio(studio)) => &mut studio.license,
                            _ => unreachable!("the license field is only mounted inside the Studio card"),
                        }
                    })
                    .on_input_change(|s: &mut RuneImageEditorState, _: &mut Tx| {
                        if let Some(Modal::Studio(studio)) = s.modal.as_mut() {
                            studio.feedback = None;
                        }
                    })
                    .on_submit(|s: &mut RuneImageEditorState, tx: &mut Tx| s.activate_license(tx)),
            )
            .child(activate),
    );
    if let Some(feedback) = &studio.feedback {
        block = block.child(
            text(feedback.clone())
                .key("studio-feedback")
                .w_full()
                .wrap()
                .font(TextStyle::new(12.0, 400.0).lh(16.0))
                .color(if dark {
                    Color::srgb(0xFF8A80)
                } else {
                    Color::srgb(0xB42318)
                }),
        );
    }
    block
}

fn studio_primary_button(
    key: &'static str,
    label: &str,
    wide: bool,
    dark: bool,
) -> El {
    let mut button = el()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(if wide { 44.0 } else { 34.0 })
        .px(if wide { 0.0 } else { 16.0 })
        .radius(if wide { 12.0 } else { 7.0 })
        .fill(if wide {
            Color::srgb(0xD74906)
        } else {
            Color::srgb(0xFF670D)
        })
        .hover(if wide {
            Color::srgb(0xEF590B)
        } else {
            Color::srgb(0xFF792B)
        })
        .press(Color::srgb(0xB83B04))
        .center()
        .cursor(Cursor::Pointer)
        .focus_ring(
            2.0,
            2.0,
            if dark {
                Color::WHITE.alpha(0.92)
            } else {
                Color::srgb(0x111827).alpha(0.55)
            },
        )
        .child(widgets::label(
            label,
            if wide { 13.0 } else { 12.0 },
            600.0,
            Color::WHITE,
        ));
    if wide {
        button = button
            .w(STUDIO_CTA_WIDTH)
            .border(1.0, Color::WHITE.alpha(0.35))
            .shadow(5.0, 16.0, Color::BLACK.alpha(0.20));
    }
    button
}

fn offer_cta(action: StudioAction, dark: bool) -> El {
    let label = action.label();
    studio_primary_button("studio-cta", &label, true, dark)
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.studio_primary(action))
}

fn ghost_button(key: &'static str, label: &str, t: &Theme, dark: bool) -> El {
    el().key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(30.0)
        .px(10.0)
        .radius(7.0)
        .fill(Color::TRANSPARENT)
        .hover(if dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::srgb(0x111827).alpha(0.07)
        })
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .focus_ring(
            2.0,
            2.0,
            if dark {
                Color::WHITE.alpha(0.92)
            } else {
                Color::srgb(0x111827).alpha(0.55)
            },
        )
        .child(widgets::label(
            label,
            12.0,
            600.0,
            if dark {
                Color::WHITE.alpha(0.62)
            } else {
                Color::srgb(0x1D2129).alpha(0.62)
            },
        ))
}

fn modal_close_button(t: &Theme, dark: bool) -> El {
    el().key("modal-close")
        .role("button")
        .label("Close")
        .help("Close")
        .focusable(true)
        .size(28.0, 28.0)
        .radius(14.0)
        .fill(Color::TRANSPARENT)
        .hover(if dark {
            Color::WHITE.alpha(0.10)
        } else {
            Color::srgb(0x111827).alpha(0.07)
        })
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .child(icons::icon(
            Icon::Close,
            14.0,
            if dark {
                Color::WHITE.alpha(0.62)
            } else {
                Color::srgb(0x1D2129).alpha(0.62)
            },
        ))
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.modal = None)
}

fn studio_status_icon(dark: bool) -> El {
    el().size(34.0, 34.0)
        .radius(9.0)
        .fill(Color::srgb(0xFF670D).alpha(0.15))
        .center()
        .child(icons::icon(
            Icon::Info,
            18.0,
            if dark {
                Color::srgb(0xFF9D66)
            } else {
                Color::srgb(0x9C3900)
            },
        ))
}

fn studio_surface(dark: bool, width: f32, radius: f32, purchase: bool) -> El {
    let mut card = col()
        .w(width)
        .radius(radius)
        .items_center()
        .shadow(
            16.0,
            44.0,
            if dark {
                Color::BLACK.alpha(0.32)
            } else {
                Color::srgb(0x111827).alpha(0.18)
            },
        );
    if purchase {
        if dark {
            card = card
                .fill(Color::srgb(0x191514))
                .linear_gradient(
                    std::f32::consts::PI,
                    &[
                        (0.0, Color::srgb(0x2C1B12)),
                        (0.55, Color::srgb(0x1F1614)),
                        (1.0, Color::srgb(0x191514)),
                    ],
                )
                .border_gradient(
                    1.0,
                    Color::WHITE.alpha(0.32),
                    Color::WHITE.alpha(0.18),
                );
        } else {
            card = card
                .fill(Color::srgb(0xFFF8F2))
                .gradient(Color::srgb(0xFFF0E2), Color::srgb(0xFFF8F2))
                .border(1.0, Color::WHITE.alpha(0.78));
        }
    } else if dark {
        card = card
            .fill(Color::srgb(0x202020))
            .gradient(Color::srgb(0x292625), Color::srgb(0x202020))
            .border(1.0, studio_border(dark));
    } else {
        card = card
            .fill(Color::srgb(0xF6F7FB))
            .border(1.0, studio_border(dark));
    }
    card
}

fn dialog_card(dark: bool, width: f32, radius: f32) -> El {
    let mut card = col()
        .w(width)
        .px(18.0)
        .pt(18.0)
        .pb(16.0)
        .gap(12.0)
        .radius(radius)
        .items_center()
        .border(
            1.0,
            if dark {
                Color::WHITE.alpha(0.08)
            } else {
                Color::srgb(0x111827).alpha(0.08)
            },
        )
        .shadow(
            16.0,
            44.0,
            if dark {
                Color::BLACK.alpha(0.38)
            } else {
                Color::srgb(0x111827).alpha(0.18)
            },
        );
    if dark {
        card = card
            .fill(Color::srgb(0x202020))
            .gradient(Color::srgb(0x292625), Color::srgb(0x202020));
    } else {
        card = card.fill(Color::srgb(0xFFFFFF));
    }
    card
}

fn confirm_icon(kind: ConfirmKind, dark: bool) -> El {
    let color = match (kind, dark) {
        (ConfirmKind::Warning, true) => Color::srgb(0xFF8039),
        (ConfirmKind::Warning, false) => Color::srgb(0xC2410C),
        (ConfirmKind::Destructive, true) => Color::srgb(0xFF6158),
        (ConfirmKind::Destructive, false) => Color::srgb(0xD43831),
    };
    let icon = match kind {
        ConfirmKind::Warning => Icon::Warning,
        ConfirmKind::Destructive => Icon::Trash,
    };
    icons::icon(icon, 32.0, color)
}

fn dialog_title(title: &str, dark: bool) -> El {
    text(title.to_string())
        .w_full()
        .align(Align::Center)
        .wrap()
        .font(TextStyle::new(18.0, 600.0).lh(24.0))
        .color(if dark {
            Color::srgb(0xFAFAFA)
        } else {
            Color::srgb(0x1D2129).alpha(0.96)
        })
}

fn dialog_body(body: &str, dark: bool) -> El {
    text(body.to_string())
        .w_full()
        .align(Align::Center)
        .wrap()
        .font(TextStyle::new(13.0, 400.0).lh(17.0))
        .color(if dark {
            Color::WHITE.alpha(0.68)
        } else {
            Color::srgb(0x1D2129).alpha(0.76)
        })
}

fn skip_checkbox(checked: bool, label: &str, t: &Theme, dark: bool) -> El {
    row().key("modal-skip")
        .role("checkbox")
        .label(label.to_string())
        .checked(checked)
        .focusable(true)
        .gap(8.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .child(
            el().size(16.0, 16.0)
                .radius(4.0)
                .fill(if checked {
                    t.accent
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if checked {
                        t.accent
                    } else if dark {
                        Color::WHITE.alpha(0.30)
                    } else {
                        Color::srgb(0x111827).alpha(0.30)
                    },
                )
                .center()
                .child(if checked {
                    icons::icon(Icon::Check, 11.0, Color::WHITE)
                } else {
                    el()
                }),
        )
        .child(widgets::label(
            label,
            12.0,
            400.0,
            if dark {
                Color::WHITE.alpha(0.70)
            } else {
                Color::srgb(0x1D2129).alpha(0.70)
            },
        ))
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| {
            if let Some(Modal::Confirm(confirm)) = s.modal.as_mut() {
                confirm.skip = !confirm.skip;
            }
        })
}

enum ButtonKind {
    Primary,
    Danger,
    Secondary,
}

fn dialog_button(
    key: &'static str,
    label: &str,
    kind: ButtonKind,
    t: &Theme,
    dark: bool,
) -> El {
    let (fill, hover, color, border) = match kind {
        ButtonKind::Primary => (
            Color::srgb(0xF56314),
            Color::srgb(0xFF7937),
            Color::WHITE,
            None,
        ),
        ButtonKind::Danger => (
            Color::srgb(0xE64039),
            Color::srgb(0xF74C45),
            Color::WHITE,
            None,
        ),
        ButtonKind::Secondary => (
            if dark {
                Color::WHITE.alpha(0.08)
            } else {
                Color::srgb(0x111827).alpha(0.06)
            },
            if dark {
                Color::WHITE.alpha(0.12)
            } else {
                Color::srgb(0x111827).alpha(0.10)
            },
            if dark {
                Color::WHITE.alpha(0.90)
            } else {
                Color::srgb(0x1D2129)
            },
            Some(if dark {
                Color::WHITE.alpha(0.14)
            } else {
                Color::srgb(0x111827).alpha(0.12)
            }),
        ),
    };
    let mut button = el()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(38.0)
        .px(12.0)
        .radius(8.0)
        .fill(fill)
        .hover(hover)
        .press(t.press)
        .center()
        .cursor(Cursor::Pointer)
        .focus_ring(
            2.0,
            2.0,
            if dark {
                Color::WHITE.alpha(0.92)
            } else {
                Color::srgb(0x111827).alpha(0.55)
            },
        )
        .child(widgets::label(label, 13.0, 600.0, color));
    if let Some(border) = border {
        button = button.border(1.0, border);
    }
    button
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StudioKind {
    Purchase,
    InvalidLicense,
    UpdatesEnded,
    DeviceMismatch,
    RenewalRequired,
    ConfigurationUnavailable,
    StorageUnavailable,
}

fn studio_kind(error: &StudioEntitlementError) -> StudioKind {
    match error {
        StudioEntitlementError::NotActivated => StudioKind::Purchase,
        StudioEntitlementError::InvalidEntitlement => StudioKind::InvalidLicense,
        StudioEntitlementError::UpdateAccessEnded => StudioKind::UpdatesEnded,
        StudioEntitlementError::DeviceMismatch | StudioEntitlementError::UnboundLicenceRetired => {
            StudioKind::DeviceMismatch
        }
        StudioEntitlementError::RenewalRequired => StudioKind::RenewalRequired,
        StudioEntitlementError::ConfigurationUnavailable => StudioKind::ConfigurationUnavailable,
        StudioEntitlementError::Storage(_) => StudioKind::StorageUnavailable,
    }
}

fn studio_copy(error: &StudioEntitlementError) -> (String, String) {
    match (studio_kind(error), error) {
        (StudioKind::Purchase, _) => {
            let title = if crate::studio_trial::trial_remaining() == 0 {
                tr("You've used your 3 free Studio exports")
            } else {
                tr("Unlock ApexShot Studio")
            };
            (
                title,
                tr("Professional tools for presenting your captures."),
            )
        }
        (StudioKind::InvalidLicense, _) => (
            tr("Studio license couldn't be verified"),
            tr("The license saved on this device couldn't be checked. Paste a valid license to unlock Studio."),
        ),
        (StudioKind::DeviceMismatch, _) => (
            tr("This license belongs to another device"),
            tr("Copy this machine's Device ID from Settings → Studio and claim the license for it at apexshot.org/studio. Your other device keeps working."),
        ),
        (StudioKind::UpdatesEnded, _) => (
            tr("This version is newer than your license"),
            tr("Your license includes updates through an earlier release. Versions it covers keep working offline."),
        ),
        (StudioKind::RenewalRequired, _) => (
            tr("Studio access needs renewing"),
            tr("Connect this device to the internet and renew from Studio settings. You don't need to buy Studio again."),
        ),
        (StudioKind::ConfigurationUnavailable, _) => (
            tr("Studio isn't available"),
            tr("This build can't verify Studio licenses. Check the official Studio page for build availability or license recovery; buying a license alone can't enable this build."),
        ),
        (StudioKind::StorageUnavailable, _) => {
            (tr("Studio isn't available"), error.localized_message())
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StudioAction {
    Upgrade,
    GetStudioReadyBuild,
    RecoverLicense,
    ManageLicense,
    RenewLicense,
    KeepEditing,
}

impl StudioAction {
    fn label(self) -> String {
        match self {
            Self::Upgrade => tr("Upgrade to Studio"),
            Self::GetStudioReadyBuild => tr("Check Studio availability"),
            Self::RecoverLicense => tr("Recover license"),
            Self::ManageLicense => tr("Manage license"),
            Self::RenewLicense => tr("Renew license"),
            Self::KeepEditing => tr("Keep editing"),
        }
    }

    fn url(self) -> Option<String> {
        match self {
            Self::KeepEditing => None,
            _ => Some(crate::studio_entitlement::studio_page_url()),
        }
    }
}

fn studio_action(error: &StudioEntitlementError) -> StudioAction {
    match studio_kind(error) {
        StudioKind::Purchase => StudioAction::Upgrade,
        StudioKind::InvalidLicense | StudioKind::DeviceMismatch => StudioAction::RecoverLicense,
        StudioKind::UpdatesEnded => StudioAction::ManageLicense,
        StudioKind::RenewalRequired => StudioAction::RenewLicense,
        StudioKind::ConfigurationUnavailable => StudioAction::GetStudioReadyBuild,
        StudioKind::StorageUnavailable => StudioAction::KeepEditing,
    }
}

fn studio_text(dark: bool) -> Color {
    if dark {
        Color::srgb(0xF1F1F3)
    } else {
        Color::srgb(0x1D2129)
    }
}

fn studio_secondary(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.55)
    } else {
        Color::srgb(0x1D2129).alpha(0.58)
    }
}

fn studio_muted(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.50)
    } else {
        Color::srgb(0x1D2129).alpha(0.55)
    }
}

fn studio_border(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.10)
    } else {
        Color::srgb(0x111827).alpha(0.10)
    }
}

fn studio_separator(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.25)
    } else {
        Color::srgb(0x1D2129).alpha(0.25)
    }
}

fn offer_title_color(dark: bool) -> Color {
    if dark {
        Color::srgb(0xF7F7F8)
    } else {
        Color::srgb(0x111827)
    }
}

fn offer_subtitle_color(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.74)
    } else {
        Color::srgb(0x111827).alpha(0.72)
    }
}

fn price_color(dark: bool) -> Color {
    if dark {
        Color::WHITE
    } else {
        Color::srgb(0x0F172A)
    }
}

fn terms_color(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.80)
    } else {
        Color::srgb(0x111827).alpha(0.80)
    }
}

fn terms_note_color(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.64)
    } else {
        Color::srgb(0x111827).alpha(0.64)
    }
}

fn fineprint_color(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.40)
    } else {
        Color::srgb(0x1D2129).alpha(0.45)
    }
}

impl RuneImageEditorState {
    /// Raises a card over the editor, closing any floating panel first.
    pub(super) fn open_modal(&mut self, modal: Modal) {
        self.close_menu();
        if self.text_edit_active() {
            self.commit_text_edit();
        }
        self.modal = Some(modal);
    }

    /// Runs `retry` when Studio allows the output; otherwise raises the card.
    pub(super) fn studio_gate(
        &mut self,
        capabilities: StudioCapabilities,
        retry: impl Fn(&mut RuneImageEditorState, &mut Tx) + 'static,
        escape: Option<StudioEscape>,
    ) -> bool {
        let Err(error) = crate::studio_entitlement::ensure_export_allowed(capabilities) else {
            return true;
        };
        crate::usage_telemetry::record_studio_upsell_shown();
        self.open_modal(Modal::studio(
            error,
            capabilities,
            Some(Box::new(retry)),
            escape,
        ));
        false
    }

    fn confirm_modal(&mut self, tx: &mut Tx) {
        let Some(Modal::Confirm(confirm)) = self.modal.take() else {
            return;
        };
        (confirm.on_confirm)(self, confirm.skip, tx);
    }

    fn run_output_action(&mut self) {
        let Some(Modal::Output(output)) = self.modal.take() else {
            return;
        };
        match output.action {
            OutputAction::OpenFolder(path) => {
                if let Some(folder) = path.parent() {
                    let _ = crate::utils::open::open_path(folder);
                }
            }
            OutputAction::CopyLink(url) => {
                if let Err(error) = crate::utils::clipboard::copy_text_to_clipboard(&url) {
                    crate::utils::notify::desktop_notification_important(
                        &tr("Could not copy link"),
                        &format!("{url}\n{error}"),
                    );
                }
            }
        }
    }

    fn studio_primary(&mut self, action: StudioAction) {
        if let Some(url) = action.url() {
            if action == StudioAction::Upgrade {
                crate::usage_telemetry::record_studio_buy_clicked();
            }
            let _ = crate::utils::open::open_url(&url);
        } else {
            self.modal = None;
        }
    }

    fn studio_escape(&mut self, tx: &mut Tx) {
        let Some(Modal::Studio(studio)) = self.modal.take() else {
            return;
        };
        if let Some(escape) = studio.escape {
            (escape.run)(self);
        }
        if let Some(retry) = studio.retry {
            retry(self, tx);
        }
    }

    fn activate_license(&mut self, tx: &mut Tx) {
        let Some(Modal::Studio(mut studio)) = self.modal.take() else {
            return;
        };
        let token = studio.license.text.clone();
        let capabilities = studio.capabilities;
        let mut feedback = None;
        let mut retry = None;
        match crate::studio_entitlement::activate_token(&token) {
            Err(StudioEntitlementError::InvalidEntitlement) => {
                feedback = Some(tr(
                    "That license couldn't be verified. Make sure you pasted all of it.",
                ));
            }
            Err(error) => feedback = Some(error.localized_message()),
            Ok(()) => match crate::studio_entitlement::ensure_export_allowed(capabilities) {
                Err(StudioEntitlementError::DeviceMismatch) => {
                    feedback = Some(studio_copy(&StudioEntitlementError::DeviceMismatch).1);
                }
                Ok(()) => retry = studio.retry.take(),
                Err(StudioEntitlementError::UpdateAccessEnded) => {
                    feedback = Some(tr(
                        "License saved, but this version is newer than the updates it includes.",
                    ));
                }
                Err(error) => feedback = Some(error.localized_message()),
            },
        }
        if let Some(feedback) = feedback {
            studio.feedback = Some(feedback);
            self.modal = Some(Modal::Studio(studio));
        } else if let Some(retry) = retry {
            retry(self, tx);
        }
    }
}
