//! The video editor's cards: the same ones the GTK editor raises, on the
//! shared modal layer.
use super::{
    image_editor::{
        icons::Icon,
        modal::{ConfirmKind, Modal, ModalHost, Modals},
    },
    Editor,
};
use crate::i18n::t;
use crate::recording::editor::redaction::{RedactionNotice, ScanTargets};
use rune::{CloseResponse, Tx, Waker};

impl ModalHost for Editor {
    fn modals(&self) -> &Modals<Self> {
        &self.modals
    }

    fn modals_mut(&mut self) -> &mut Modals<Self> {
        &mut self.modals
    }

    fn modal_waker(&self) -> Option<Waker> {
        self.wake.clone()
    }

    fn before_modal(&mut self) {
        self.menus.open = None;
        self.menus.choice = None;
        self.frame.open = false;
        self.fill = None;
        if let Some(c) = &mut self.clip {
            c.pause();
        }
    }
}

/// What a confirmed delete removes.
#[derive(Clone, PartialEq)]
pub(super) enum Delete {
    Clip(usize),
    Zoom(usize),
    Music,
    Masks(Vec<usize>),
    Camera,
    CameraChange(usize),
}

impl Editor {
    /// Ask before removing something from the edit.
    pub(super) fn confirm_delete(&mut self, what: Delete) {
        let Some(c) = &self.clip else { return };
        if matches!(what, Delete::Clip(i)
            if c.model.segments_kept.iter().filter(|&&kept| kept).count() == 1
                && c.model.segments_kept.get(i) == Some(&true))
        {
            return;
        }
        // Only an imported camera clip can be removed.
        if matches!(what, Delete::Camera) && c.model.webcam_clip.is_none() {
            return;
        }
        let (title, body) = match &what {
            Delete::Clip(_) => (
                t("Delete video clip?"),
                t("This removes the clip from the timeline. Your original recording stays intact."),
            ),
            Delete::Zoom(_) => (
                t("Delete zoom?"),
                t("This removes the selected zoom from the timeline."),
            ),
            Delete::Music => (
                t("Remove music?"),
                t("This removes the background music from the project."),
            ),
            Delete::Masks(_) => (
                t("Delete redaction?"),
                t("The content covered by this mask will be visible in the exported video."),
            ),
            Delete::Camera => (
                t("Remove camera clip?"),
                t("The camera clip is removed from this project. Your original files stay intact."),
            ),
            Delete::CameraChange(_) => (
                t("Delete layout change?"),
                t("The layout before it continues from this point."),
            ),
        };
        // The edit the question was asked about, so a later one is left alone.
        let revision = c.model.redact.revision;
        self.open_modal(Modal::confirm(
            ConfirmKind::Destructive,
            title,
            body,
            t("Delete"),
            None,
            move |s: &mut Editor, _, _: &mut Tx| {
                let Some(c) = &mut s.clip else { return };
                match &what {
                    Delete::Clip(i) => {
                        c.model.selected_segment = Some(*i);
                        c.keep(false);
                    }
                    Delete::Zoom(i) => {
                        c.model.selected_zoom = Some(*i);
                        c.model.remove_selected_zoom();
                    }
                    Delete::Music => {
                        c.model.sound.background_file = None;
                        c.audio = None;
                    }
                    Delete::Masks(masks) => {
                        if c.model.redact.revision == revision {
                            c.delete_masks(masks);
                            c.model.redact.selected_group = None;
                        }
                    }
                    Delete::Camera => c.remove_camera(),
                    Delete::CameraChange(i) => c.delete_change(*i),
                }
            },
        ));
    }

    /// A scan that found nothing offers to run again.
    pub(super) fn ask_to_scan_again(&mut self, targets: ScanTargets) {
        self.open_modal(
            Modal::confirm(
                ConfirmKind::Search,
                t("Nothing private found"),
                t("The scan found no matching content. Use Manual to cover anything it missed."),
                t("Scan again"),
                None,
                move |s: &mut Editor, _, _: &mut Tx| {
                    let wake = s.wake.clone();
                    if let (Some(c), Some(wake)) = (&mut s.clip, wake) {
                        c.start_scan(targets, wake);
                    }
                },
            )
            .declined_by(t("Close")),
        );
    }

    /// Takes the "nothing found" result so it is asked about once.
    pub(super) fn poll_empty_scan(&mut self) -> bool {
        let Some(c) = &mut self.clip else {
            return false;
        };
        if !matches!(c.model.redact.notice, Some(RedactionNotice::Empty)) {
            return false;
        }
        c.model.redact.notice = None;
        let targets = c.scan_targets;
        self.ask_to_scan_again(targets);
        true
    }

    pub(super) fn notice_no_pointer(&mut self) {
        self.open_modal(Modal::notice(
            Icon::Zoom,
            t("No pointer data found"),
            t("Use Zoom to place a manual zoom on the recording."),
            t("Got it"),
        ));
    }

    pub(super) fn export_error(&mut self, message: impl Into<String>) {
        self.open_modal(Modal::notice(
            Icon::Warning,
            t("Export failed"),
            message,
            t("Close"),
        ));
    }

    /// Closing while an export runs asks first; otherwise the edit is saved
    /// and the window goes.
    pub(super) fn request_close(&mut self, tx: &mut Tx) {
        if self.export.is_some() {
            self.ask_to_abandon_export();
        } else if self.flush() {
            tx.close_window();
        }
    }

    fn ask_to_abandon_export(&mut self) {
        if matches!(self.modals.current(), Some(Modal::Confirm(c)) if c.kind == ConfirmKind::Plain)
        {
            return;
        }
        self.open_modal(
            Modal::confirm(
                ConfirmKind::Plain,
                t("Export is still running."),
                t("Closing now stops the encode. Your edit session is kept."),
                t("Close anyway"),
                None,
                |s: &mut Editor, _, tx: &mut Tx| {
                    if let Some(job) = &s.export {
                        job.cancel();
                    }
                    if let Some(c) = &mut s.clip {
                        c.cancel_scan();
                    }
                    if s.flush() {
                        tx.close_window();
                    }
                },
            )
            .declined_by(t("Keep editing")),
        );
    }
}

/// The compositor's close button and shortcuts bypass the titlebar's.
pub(super) fn close_requested(s: &mut Editor, _: &mut Tx) -> CloseResponse {
    if s.export.is_some() {
        s.ask_to_abandon_export();
        CloseResponse::Defer
    } else {
        CloseResponse::Close
    }
}
