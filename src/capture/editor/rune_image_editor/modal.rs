//! In-window modal cards shared by the image and video editors: confirmations,
//! notices, output results, the Studio gate, sign-in and the Cloud limit.
//!
//! Each is the app's shared card over a dimmed editor, with the same words and
//! actions as the GTK editors' dialogs.

use std::collections::VecDeque;
use std::path::PathBuf;

use rune::{
    col, el, row, text, text_input, Color, Cursor, Direction, El, TextEdit, TextStyle, Tx, Waker,
};

use super::cloud_cards::{self, LimitCard, SignIn};
use super::icons::{self, Icon};
use super::theme::Theme;
use crate::i18n::t as tr;
use crate::rune_ui::card::{self, Action, Card, Feature};
use crate::rune_ui::{button, field_fill, styled, Icon as Mark, RADIUS};
use crate::studio_entitlement::{StudioCapabilities, StudioEntitlementError};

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
    let card = match s.modals().current()? {
        Modal::Confirm(confirm) => confirm_card::<S>(confirm, t),
        Modal::Notice(notice) => notice_card::<S>(notice, t),
        Modal::Output(output) => output_card::<S>(output, t),
        Modal::Studio(studio) => studio_card::<S>(studio, t),
        Modal::SignIn(sign_in) => cloud_cards::sign_in_card::<S>(sign_in, t),
        Modal::Limit(limit) => cloud_cards::limit_card::<S>(limit, t),
    };
    Some(scrim::<S>(card, dark))
}

fn scrim<S: ModalHost>(card: El, dark: bool) -> El {
    el().key("modal-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(scrim_fill(dark))
        .center()
        .on_press(|_: &mut S, _: &mut Tx| {})
        .child(card)
}

/// What dims the editor behind a card.
pub(super) fn scrim_fill(dark: bool) -> Color {
    if dark {
        Color::BLACK.alpha(0.55)
    } else {
        Color::srgb(0x111827).alpha(0.32)
    }
}

/// `card` over the editor, with each button doing what `press` says for it.
/// A press outside or Escape closes it.
fn modal_card<S: ModalHost>(t: &Theme, key: &'static str, card: Card) -> El {
    card::over(t, key, card, |id, button| {
        button.on_press(move |s: &mut S, tx: &mut Tx| press(s, id, tx))
    })
    .modal(false, |s: &mut S| s.modals_mut().close())
}

fn press<S: ModalHost>(s: &mut S, id: &str, tx: &mut Tx) {
    match id {
        "confirm-primary" => confirm_modal(s, tx),
        "output-action" => run_output_action(s),
        "studio-cta" | "studio-primary" => {
            let Some(Modal::Studio(studio)) = s.modals().current() else {
                return;
            };
            let action = studio_action(&studio.error);
            studio_primary(s, action);
        }
        "studio-have-license" => {
            let Some(Modal::Studio(studio)) = s.modals_mut().current_mut() else {
                return;
            };
            studio.show_license = !studio.show_license;
            if studio.show_license {
                tx.focus_when_shown("studio-license", false);
            }
        }
        "studio-escape" => studio_escape(s, tx),
        // Close, cancel, done and keep editing.
        _ => s.modals_mut().close(),
    }
}

fn confirm_card<S: ModalHost>(confirm: &ConfirmModal<S>, t: &Theme) -> El {
    let (feature, mark) = match confirm.kind {
        ConfirmKind::Destructive => (Feature::Failure, Mark::Trash),
        ConfirmKind::Search => (Feature::App, Mark::Search),
        ConfirmKind::Warning | ConfirmKind::Plain => (Feature::App, Mark::Failed),
    };
    let mut card = Card::new(feature, mark, confirm.title.clone(), confirm.body.clone());
    card.compact = true;
    card.extra = confirm
        .skip_label
        .as_ref()
        .map(|label| skip_checkbox::<S>(confirm.skip, label, feature, t));
    card.main = Some(Action::new(
        "confirm-primary",
        confirm.confirm_label.clone(),
    ));
    card.others = vec![Action::new("confirm-cancel", confirm.cancel_label.clone())];
    // Enter on a card that has just appeared must not delete anything.
    card.focus = Some("confirm-cancel");
    modal_card::<S>(t, "confirm-modal", card).role("alertdialog")
}

fn notice_card<S: ModalHost>(notice: &NoticeModal, t: &Theme) -> El {
    let (feature, mark) = match notice.icon {
        Icon::Warning => (Feature::Failure, Mark::Failed),
        Icon::Zoom => (Feature::App, Mark::Search),
        _ => (Feature::App, Mark::ApexShot),
    };
    let mut card = Card::new(feature, mark, notice.title.clone(), notice.body.clone());
    card.compact = true;
    card.main = Some(Action::new("notice-action", notice.action_label.clone()));
    modal_card::<S>(t, "notice-modal", card).role("alertdialog")
}

fn output_card<S: ModalHost>(output: &OutputModal, t: &Theme) -> El {
    // The detail is a path or a link, which has to break anywhere.
    let mut detail = col().w_full().gap(6.0).child(
        text(output.detail.clone())
            .w_full()
            .wrap_anywhere()
            .font(TextStyle::new(12.5, 400.0).lh(19.0))
            .color(t.text_secondary),
    );
    if let Some(remaining) = output.remaining {
        detail = detail.child(
            text(crate::studio_trial::export_count_line(remaining))
                .key("output-remaining")
                .w_full()
                .wrap()
                .font(TextStyle::new(12.0, 400.0).lh(17.0))
                .color(t.text_muted),
        );
    }
    let mut card = Card::new(
        Feature::Success,
        Mark::Connected,
        output.title.clone(),
        String::new(),
    );
    card.compact = true;
    card.extra = Some(detail);
    card.main = Some(Action::new("output-done", tr("Done")));
    card.others = vec![Action::new("output-action", output.action_label.clone())];
    modal_card::<S>(t, "output-modal", card)
}

fn studio_card<S: ModalHost>(studio: &StudioModal<S>, t: &Theme) -> El {
    let (title, subtitle) = studio_copy(&studio.error);
    let kind = studio_kind(&studio.error);
    let mut card = Card::new(Feature::Studio, Mark::ApexShot, title, subtitle);
    let free = tr("Capture, annotation, recording and clean exports stay free.");
    if kind == StudioKind::Purchase {
        card.extra = studio.show_license.then(|| license_block::<S>(studio, t));
        card.notes = vec![
            format!(
                "{} · {}",
                tr("12 months of updates"),
                tr("Versions you get keep working forever.")
            ),
            free,
        ];
        card.main = Some(Action::new(
            "studio-cta",
            format!(
                "{} · {}",
                studio_action(&studio.error).label(),
                crate::studio_offer::price_label()
            ),
        ));
        card.others = vec![
            Action::new("studio-have-license", tr("I have a license")),
            Action::new("studio-keep", tr("Keep editing")),
        ];
    } else {
        card.compact = true;
        card.extra = (kind == StudioKind::InvalidLicense).then(|| license_block::<S>(studio, t));
        card.notes = vec![free];
        card.main = Some(Action::new(
            "studio-primary",
            studio_action(&studio.error).label(),
        ));
        // With storage gone the main button is already "Keep editing".
        if kind != StudioKind::StorageUnavailable {
            card.others = vec![Action::new("studio-keep", tr("Keep editing"))];
        }
    }
    if let Some(escape) = &studio.escape {
        card.others
            .push(Action::new("studio-escape", escape.label.clone()));
    }
    modal_card::<S>(t, "studio-modal", card)
}

fn license_block<S: ModalHost>(studio: &StudioModal<S>, t: &Theme) -> El {
    let can_activate = !studio.license.text.trim().is_empty();
    let entry = row()
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .px(10.0)
        .items_center()
        .radius(RADIUS)
        .fill(field_fill(t))
        .child(
            text_input(&studio.license, TextStyle::new(12.5, 400.0))
                .key("studio-license")
                .label(tr("Paste your license"))
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .color(t.text)
                .placeholder(tr("Paste your license"), t.text_muted)
                .dir(Direction::Ltr)
                .on_edit(|s: &mut S| match s.modals_mut().current_mut() {
                    Some(Modal::Studio(studio)) => &mut studio.license,
                    _ => unreachable!("the license field is only mounted inside the Studio card"),
                })
                .on_input_change(|s: &mut S, _: &mut Tx| {
                    if let Some(Modal::Studio(studio)) = s.modals_mut().current_mut() {
                        studio.feedback = None;
                    }
                })
                .on_submit(|s: &mut S, tx: &mut Tx| activate_license(s, tx)),
        );
    let mut activate = button("studio-activate", &tr("Activate"), false, can_activate, t);
    if can_activate {
        activate = activate.on_press(|s: &mut S, tx: &mut Tx| activate_license(s, tx));
    }
    let mut block = col()
        .key("studio-license-block")
        .w_full()
        .pt(8.0)
        .gap(6.0)
        .child(row().w_full().gap(8.0).child(entry).child(activate));
    if let Some(feedback) = &studio.feedback {
        block = block.child(
            styled(feedback.clone(), 12.0, 500.0, t.danger)
                .wrap()
                .w_full()
                .key("studio-feedback"),
        );
    }
    block
}

fn skip_checkbox<S: ModalHost>(checked: bool, label: &str, feature: Feature, t: &Theme) -> El {
    let colour = feature.colour();
    row()
        .key("modal-skip")
        .role("checkbox")
        .label(label.to_string())
        .checked(checked)
        .focusable(true)
        .pt(6.0)
        .gap(8.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .child(
            el().size(16.0, 16.0)
                .radius(4.0)
                .fill(if checked { colour } else { Color::TRANSPARENT })
                .border(1.0, if checked { colour } else { t.border_strong })
                .center()
                .child(if checked {
                    icons::icon(Icon::Check, 11.0, Color::WHITE)
                } else {
                    el()
                }),
        )
        .child(styled(label.to_string(), 12.0, 400.0, t.text_secondary))
        .on_press(|s: &mut S, _: &mut Tx| {
            if let Some(Modal::Confirm(confirm)) = s.modals_mut().current_mut() {
                confirm.skip = !confirm.skip;
            }
        })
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
