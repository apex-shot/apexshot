//! In-window modal cards shared by the image and video editors: confirmations,
//! notices, output results, the Studio gate, sign-in and the Cloud limit.
//!
//! The cards mirror the GTK editors' dialogs: a dimmed scrim over the whole
//! window and a centred rounded card with a shadow, in the editor's theme.

use std::collections::VecDeque;
use std::path::PathBuf;

use rune::{
    col, el, row, text, text_input, Align, Color, Cursor, El, TextEdit, TextStyle, Tx, Waker,
};

use super::cloud_cards::{self, LimitCard, SignIn};
use super::icons::{self, Icon};
use super::theme::Theme;
use super::widgets;
use crate::i18n::t as tr;
use crate::studio_entitlement::{StudioCapabilities, StudioEntitlementError};

const MODAL_WIDTH: f32 = 320.0;
const STUDIO_STATUS_WIDTH: f32 = 460.0;
const STUDIO_OFFER_WIDTH: f32 = 600.0;
const STUDIO_CTA_WIDTH: f32 = 320.0;
const CARD_RADIUS: f32 = 12.0;
const STUDIO_RADIUS: f32 = 22.0;
const STUDIO_OFFER_RADIUS: f32 = 24.0;

pub(crate) enum Modal<S> {
    Confirm(ConfirmModal<S>),
    Notice(NoticeModal),
    Output(OutputModal),
    Studio(StudioModal<S>),
    SignIn(SignIn<S>),
    Limit(LimitCard),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfirmKind {
    Warning,
    Destructive,
    /// A finished search that can be run again.
    Search,
    /// No icon, left aligned copy and trailing buttons.
    Plain,
}

pub(crate) struct ConfirmModal<S> {
    pub kind: ConfirmKind,
    pub title: String,
    pub body: String,
    pub confirm_label: String,
    pub cancel_label: String,
    pub skip_label: Option<String>,
    pub skip: bool,
    pub on_confirm: Box<dyn Fn(&mut S, bool, &mut Tx)>,
}

/// A message with one button to dismiss it.
pub(crate) struct NoticeModal {
    pub icon: Icon,
    pub title: String,
    pub body: String,
    pub action_label: String,
}

pub(crate) enum OutputAction {
    OpenFolder(PathBuf),
    CopyLink(String),
}

pub(crate) struct OutputModal {
    pub title: String,
    pub detail: String,
    pub remaining: Option<u32>,
    pub action_label: String,
    pub action: OutputAction,
}

pub(crate) struct StudioModal<S> {
    pub error: StudioEntitlementError,
    pub capabilities: StudioCapabilities,
    pub license: TextEdit,
    pub show_license: bool,
    pub feedback: Option<String>,
    pub retry: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    pub escape: Option<StudioEscape<S>>,
}

/// An action beside the purchase that makes a blocked output possible on the
/// spot, such as dropping a Studio look or exporting without upscaling.
pub(crate) struct StudioEscape<S> {
    pub label: String,
    pub run: Box<dyn Fn(&mut S)>,
}

/// The cards an editor has up. One shows at a time; the rest wait their turn.
pub(crate) struct Modals<S> {
    current: Option<Modal<S>>,
    queue: VecDeque<Modal<S>>,
}

impl<S> Default for Modals<S> {
    fn default() -> Self {
        Self {
            current: None,
            queue: VecDeque::new(),
        }
    }
}

impl<S> Modals<S> {
    pub(crate) fn is_open(&self) -> bool {
        self.current.is_some()
    }

    pub(crate) fn current(&self) -> Option<&Modal<S>> {
        self.current.as_ref()
    }

    pub(crate) fn current_mut(&mut self) -> Option<&mut Modal<S>> {
        self.current.as_mut()
    }

    pub(crate) fn push(&mut self, modal: Modal<S>) {
        if self.current.is_some() {
            self.queue.push_back(modal);
        } else {
            self.current = Some(modal);
        }
    }

    /// Removes the card on screen and raises the next one.
    pub(crate) fn take(&mut self) -> Option<Modal<S>> {
        std::mem::replace(&mut self.current, self.queue.pop_front())
    }

    pub(crate) fn close(&mut self) {
        self.take();
    }

    /// Put a card that was taken back in front.
    fn restore(&mut self, modal: Modal<S>) {
        if let Some(next) = self.current.replace(modal) {
            self.queue.push_front(next);
        }
    }
}

/// What an editor provides so the shared cards can act on it.
pub(crate) trait ModalHost: Sized + 'static {
    fn modals(&self) -> &Modals<Self>;
    fn modals_mut(&mut self) -> &mut Modals<Self>;
    fn modal_waker(&self) -> Option<Waker>;

    /// Close floating panels so nothing sits above the card.
    fn before_modal(&mut self) {}

    /// Raises a card over the editor.
    fn open_modal(&mut self, modal: Modal<Self>) {
        self.before_modal();
        self.modals_mut().push(modal);
    }

    /// Runs `retry` when Studio allows the output; otherwise raises the card.
    fn studio_gate(
        &mut self,
        capabilities: StudioCapabilities,
        retry: impl Fn(&mut Self, &mut Tx) + 'static,
        escape: Option<StudioEscape<Self>>,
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
}

impl<S> Modal<S> {
    /// The shared confirm card: a warning or destructive icon, title, body,
    /// optional "Don't show this again" checkbox, and Cancel/confirm pair.
    pub(crate) fn confirm(
        kind: ConfirmKind,
        title: impl Into<String>,
        body: impl Into<String>,
        confirm_label: impl Into<String>,
        skip_label: Option<&str>,
        on_confirm: impl Fn(&mut S, bool, &mut Tx) + 'static,
    ) -> Self {
        Self::Confirm(ConfirmModal {
            kind,
            title: title.into(),
            body: body.into(),
            confirm_label: confirm_label.into(),
            cancel_label: tr("Cancel"),
            skip_label: skip_label.map(str::to_string),
            skip: false,
            on_confirm: Box::new(on_confirm),
        })
    }

    /// Names the button that declines a confirm card.
    pub(crate) fn declined_by(mut self, label: impl Into<String>) -> Self {
        if let Self::Confirm(confirm) = &mut self {
            confirm.cancel_label = label.into();
        }
        self
    }

    pub(crate) fn notice(
        icon: Icon,
        title: impl Into<String>,
        body: impl Into<String>,
        action_label: impl Into<String>,
    ) -> Self {
        Self::Notice(NoticeModal {
            icon,
            title: title.into(),
            body: body.into(),
            action_label: action_label.into(),
        })
    }

    #[cfg(test)]
    pub(crate) fn output(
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

    pub(crate) fn studio(
        error: StudioEntitlementError,
        capabilities: StudioCapabilities,
        retry: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
        escape: Option<StudioEscape<S>>,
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

pub(crate) fn view<S: ModalHost>(s: &S, t: &Theme, dark: bool) -> Option<El> {
    let modal = s.modals().current()?;
    let (card, studio) = match modal {
        Modal::Confirm(confirm) => (confirm_card::<S>(confirm, t, dark), false),
        Modal::Notice(notice) => (notice_card::<S>(notice, t, dark), false),
        Modal::Output(output) => (output_card::<S>(output, t, dark), false),
        Modal::Studio(studio) => (studio_card::<S>(studio, t, dark), true),
        Modal::SignIn(sign_in) => (cloud_cards::sign_in_card::<S>(sign_in, t, dark), true),
        Modal::Limit(limit) => (cloud_cards::limit_card::<S>(limit, t, dark), true),
    };
    Some(scrim::<S>(card, dark, studio))
}

fn scrim<S: ModalHost>(card: El, dark: bool, studio: bool) -> El {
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
        .on_press(|_: &mut S, _: &mut Tx| {})
        .child(card)
}

fn confirm_card<S: ModalHost>(confirm: &ConfirmModal<S>, t: &Theme, dark: bool) -> El {
    let plain = confirm.kind == ConfirmKind::Plain;
    let mut card = dialog_card(dark, MODAL_WIDTH, CARD_RADIUS)
        .key("confirm-modal")
        .role("alertdialog")
        .label(confirm.title.clone())
        .modal(false, |s: &mut S| s.modals_mut().close());
    card = if plain {
        card.child(dialog_title(&confirm.title, dark).align(Align::Start))
            .child(dialog_body(&confirm.body, dark).align(Align::Start))
    } else {
        card.child(confirm_icon(confirm.kind, dark))
            .child(dialog_title(&confirm.title, dark))
            .child(dialog_body(&confirm.body, dark))
    };
    if let Some(skip_label) = &confirm.skip_label {
        card = card.child(skip_checkbox::<S>(confirm.skip, skip_label, t, dark));
    }
    let cancel = dialog_button(
        "confirm-cancel",
        &confirm.cancel_label,
        ButtonKind::Secondary,
        t,
        dark,
    )
    .autofocus()
    .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close());
    let primary_kind = match confirm.kind {
        ConfirmKind::Destructive => ButtonKind::Danger,
        _ => ButtonKind::Primary,
    };
    let confirm_label = confirm.confirm_label.clone();
    let primary = dialog_button("confirm-primary", &confirm_label, primary_kind, t, dark)
        .on_press(|s: &mut S, tx: &mut Tx| confirm_modal(s, tx));
    let buttons = if plain {
        row()
            .w_full()
            .gap(12.0)
            .pt(2.0)
            .child(el().grow(1.0))
            .child(cancel)
            .child(primary)
    } else {
        row()
            .w_full()
            .gap(10.0)
            .child(cancel.grow(1.0))
            .child(primary.grow(1.0))
    };
    card.child(buttons)
}

fn notice_card<S: ModalHost>(notice: &NoticeModal, t: &Theme, dark: bool) -> El {
    dialog_card(dark, MODAL_WIDTH, CARD_RADIUS)
        .key("notice-modal")
        .role("alertdialog")
        .label(notice.title.clone())
        .modal(false, |s: &mut S| s.modals_mut().close())
        .child(icons::icon(
            notice.icon,
            32.0,
            if dark {
                Color::srgb(0xFF8039)
            } else {
                Color::srgb(0xC2410C)
            },
        ))
        .child(dialog_title(&notice.title, dark))
        .child(dialog_body(&notice.body, dark))
        .child(
            dialog_button(
                "notice-action",
                &notice.action_label,
                ButtonKind::Primary,
                t,
                dark,
            )
            .w_full()
            .autofocus()
            .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close()),
        )
}

fn output_card<S: ModalHost>(output: &OutputModal, t: &Theme, dark: bool) -> El {
    let mut card = dialog_card(dark, MODAL_WIDTH, CARD_RADIUS)
        .key("output-modal")
        .role("dialog")
        .label(output.title.clone())
        .modal(false, |s: &mut S| s.modals_mut().close())
        .child(
            el().w_full()
                .h(32.0)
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
                .child(modal_close_button::<S>(t, dark).pin(None, Some(-4.0), Some(-4.0), None)),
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
    .on_press(|s: &mut S, _: &mut Tx| run_output_action(s));
    let done = dialog_button("output-done", &tr("Done"), ButtonKind::Primary, t, dark)
        .autofocus()
        .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close());
    card.child(
        row()
            .w_full()
            .gap(10.0)
            .child(action.grow(1.0))
            .child(done.grow(1.0)),
    )
}

fn studio_card<S: ModalHost>(studio: &StudioModal<S>, t: &Theme, dark: bool) -> El {
    let (title, subtitle) = studio_copy(&studio.error);
    if studio_kind(&studio.error) == StudioKind::Purchase {
        studio_purchase_card::<S>(studio, &title, &subtitle, t, dark)
    } else {
        studio_status_card::<S>(studio, &title, &subtitle, t, dark)
    }
}

fn studio_status_card<S: ModalHost>(
    studio: &StudioModal<S>,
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
        .modal(false, |s: &mut S| s.modals_mut().close())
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
                .child(modal_close_button::<S>(t, dark)),
        )
        .child(
            text(subtitle.to_string())
                .w_full()
                .wrap()
                .font(TextStyle::new(13.0, 400.0).lh(18.0))
                .color(studio_secondary(dark)),
        );
    if kind == StudioKind::InvalidLicense {
        card = card.child(license_block::<S>(studio, dark));
    }
    card = card
        .child(
            text(tr(
                "Capture, annotation, recording and clean exports stay free.",
            ))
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
                .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close()),
        );
    }
    if let Some(escape) = &studio.escape {
        let label = escape.label.clone();
        actions = actions.child(
            ghost_button("studio-escape", &label, t, dark)
                .on_press(|s: &mut S, tx: &mut Tx| studio_escape(s, tx)),
        );
    }
    let label = action.label();
    let primary = studio_primary_button("studio-primary", &label, false, dark)
        .autofocus()
        .on_press(move |s: &mut S, _: &mut Tx| studio_primary(s, action));
    card.child(actions.child(primary))
}

fn studio_purchase_card<S: ModalHost>(
    studio: &StudioModal<S>,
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
        .child(modal_close_button::<S>(t, dark).pin(None, Some(12.0), Some(12.0), None));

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
        .child(col().pt(24.0).child(offer_cta::<S>(action, dark)));
    body = body.child(studio_links::<S>(studio, t, dark));
    if studio.show_license {
        body = body.child(
            col()
                .key("studio-license-wrap")
                .w_full()
                .pt(8.0)
                .child(license_block::<S>(studio, dark)),
        );
    }
    body = body.child(
        text(tr(
            "Capture, annotation, recording and clean exports stay free.",
        ))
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
        .modal(false, |s: &mut S| s.modals_mut().close())
        .child(hero)
        .child(body)
}

fn studio_links<S: ModalHost>(studio: &StudioModal<S>, t: &Theme, dark: bool) -> El {
    let mut links = row().pt(8.0).gap(2.0).items_center();
    links = links
        .child(
            ghost_button("studio-keep", &tr("Keep editing"), t, dark)
                .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close()),
        )
        .child(
            text("·")
                .px(4.0)
                .font(TextStyle::new(12.0, 400.0))
                .color(studio_separator(dark)),
        )
        .child(
            ghost_button("studio-have-license", &tr("I have a license"), t, dark).on_press(
                |s: &mut S, tx: &mut Tx| {
                    let showing = if let Some(Modal::Studio(studio)) = s.modals_mut().current_mut()
                    {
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
                    .on_press(|s: &mut S, tx: &mut Tx| studio_escape(s, tx)),
            );
    }
    links
}

fn license_block<S: ModalHost>(studio: &StudioModal<S>, dark: bool) -> El {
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
        .on_press(|s: &mut S, tx: &mut Tx| activate_license(s, tx));
    let mut block = col()
        .key("studio-license-block")
        .w_full()
        .gap(6.0)
        .pt(4.0)
        .pb(4.0)
        .child(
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
                        .on_edit(|s: &mut S| match s.modals_mut().current_mut() {
                            Some(Modal::Studio(studio)) => &mut studio.license,
                            _ => unreachable!(
                                "the license field is only mounted inside the Studio card"
                            ),
                        })
                        .on_input_change(|s: &mut S, _: &mut Tx| {
                            if let Some(Modal::Studio(studio)) = s.modals_mut().current_mut() {
                                studio.feedback = None;
                            }
                        })
                        .on_submit(|s: &mut S, tx: &mut Tx| activate_license(s, tx)),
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

pub(super) fn studio_primary_button(key: &'static str, label: &str, wide: bool, dark: bool) -> El {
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

fn offer_cta<S: ModalHost>(action: StudioAction, dark: bool) -> El {
    let label = action.label();
    studio_primary_button("studio-cta", &label, true, dark)
        .on_press(move |s: &mut S, _: &mut Tx| studio_primary(s, action))
}

pub(super) fn ghost_button(key: &'static str, label: &str, t: &Theme, dark: bool) -> El {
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

pub(super) fn modal_close_button<S: ModalHost>(t: &Theme, dark: bool) -> El {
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
        .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close())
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

pub(super) fn studio_surface(dark: bool, width: f32, radius: f32, purchase: bool) -> El {
    let mut card = col().w(width).radius(radius).items_center().shadow(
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
                .border_gradient(1.0, Color::WHITE.alpha(0.32), Color::WHITE.alpha(0.18));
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

pub(super) fn dialog_card(dark: bool, width: f32, radius: f32) -> El {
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
        (ConfirmKind::Destructive, true) => Color::srgb(0xFF6158),
        (ConfirmKind::Destructive, false) => Color::srgb(0xD43831),
        (_, true) => Color::srgb(0xFF8039),
        (_, false) => Color::srgb(0xC2410C),
    };
    let icon = match kind {
        ConfirmKind::Destructive => Icon::Trash,
        ConfirmKind::Search => Icon::Zoom,
        _ => Icon::Warning,
    };
    icons::icon(icon, 32.0, color)
}

pub(super) fn dialog_title(title: &str, dark: bool) -> El {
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

pub(super) fn dialog_body(body: &str, dark: bool) -> El {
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

fn skip_checkbox<S: ModalHost>(checked: bool, label: &str, t: &Theme, dark: bool) -> El {
    row()
        .key("modal-skip")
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
        .on_press(|s: &mut S, _: &mut Tx| {
            if let Some(Modal::Confirm(confirm)) = s.modals_mut().current_mut() {
                confirm.skip = !confirm.skip;
            }
        })
}

pub(super) enum ButtonKind {
    Primary,
    Danger,
    Secondary,
}

pub(super) fn dialog_button(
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

pub(super) fn studio_text(dark: bool) -> Color {
    if dark {
        Color::srgb(0xF1F1F3)
    } else {
        Color::srgb(0x1D2129)
    }
}

pub(super) fn studio_secondary(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.55)
    } else {
        Color::srgb(0x1D2129).alpha(0.58)
    }
}

pub(super) fn studio_muted(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.50)
    } else {
        Color::srgb(0x1D2129).alpha(0.55)
    }
}

pub(super) fn studio_border(dark: bool) -> Color {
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

fn confirm_modal<S: ModalHost>(s: &mut S, tx: &mut Tx) {
    let Some(Modal::Confirm(confirm)) = s.modals_mut().take() else {
        return;
    };
    (confirm.on_confirm)(s, confirm.skip, tx);
}

fn run_output_action<S: ModalHost>(s: &mut S) {
    let Some(Modal::Output(output)) = s.modals_mut().take() else {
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

fn studio_primary<S: ModalHost>(s: &mut S, action: StudioAction) {
    if let Some(url) = action.url() {
        if action == StudioAction::Upgrade {
            crate::usage_telemetry::record_studio_buy_clicked();
        }
        let _ = crate::utils::open::open_url(&url);
    } else {
        s.modals_mut().close();
    }
}

fn studio_escape<S: ModalHost>(s: &mut S, tx: &mut Tx) {
    let Some(Modal::Studio(studio)) = s.modals_mut().take() else {
        return;
    };
    if let Some(escape) = studio.escape {
        (escape.run)(s);
    }
    if let Some(retry) = studio.retry {
        retry(s, tx);
    }
}

fn activate_license<S: ModalHost>(s: &mut S, tx: &mut Tx) {
    let Some(Modal::Studio(mut studio)) = s.modals_mut().take() else {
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
        s.modals_mut().restore(Modal::Studio(studio));
    } else if let Some(retry) = retry {
        retry(s, tx);
    }
}
