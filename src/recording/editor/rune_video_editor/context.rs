//! The timeline's right-click menus, with the rows the other editor offers on
//! the video, camera and redaction lanes.
use super::{
    dialogs::Delete,
    image_editor::{
        context_menu::{self, Item},
        icons::Icon,
    },
    redact,
    theme::Theme,
    Clip, Editor,
};
use crate::i18n::t as tr;
use crate::recording::editor::redaction::{MaskEdge, ScanTargets};
use rune::{El, PointerPress, Tx};

/// What was right-clicked.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    Video(usize),
    Zoom(usize),
    /// Every mask of one stretch.
    Masks(Vec<usize>),
    RedactLane,
    /// The camera, or one of its layout changes.
    Webcam(usize),
}

pub(super) struct Context {
    at: (f32, f32),
    target: Target,
}

impl Editor {
    /// A right-click at `(x, y)` on the tracks; `at` is the window point.
    pub(super) fn open_context(&mut self, x: f32, y: f32, at: PointerPress) {
        self.context = None;
        if self.export.is_some() || self.loading.is_some() {
            return;
        }
        let width = self.width;
        let Some(c) = &mut self.clip else { return };
        let view = c.timeline_view(width);
        let Some(target) = c.menu_target(x + view.offset, y, view.content) else {
            return;
        };
        self.menus.open = None;
        self.menus.choice = None;
        self.frame.open = false;
        self.fill = None;
        self.context = Some(Context {
            at: (at.x, at.y),
            target,
        });
    }
}

/// Runs `action` on the open recording.
fn on_clip(
    key: &'static str,
    icon: Icon,
    label: &str,
    action: impl Fn(&mut Clip) + 'static,
) -> Item<Editor> {
    Item::new(key, icon, tr(label), move |s: &mut Editor, _: &mut Tx| {
        if let Some(c) = &mut s.clip {
            action(c);
        }
    })
}

fn webcam(selection: usize) -> Vec<Item<Editor>> {
    vec![on_delete(if selection == super::webcam_ui::WHOLE_CLIP {
        Delete::Camera
    } else {
        Delete::CameraChange(selection)
    })]
}

/// A Delete row. Removing something from the edit always asks first.
fn on_delete(what: Delete) -> Item<Editor> {
    Item::new(
        "menu-delete",
        Icon::Trash,
        tr("Delete"),
        move |s: &mut Editor, _: &mut Tx| s.confirm_delete(what.clone()),
    )
}

fn video(c: &Clip, index: usize) -> Vec<Item<Editor>> {
    let mut items = Vec::new();
    if c.model.has_audio_track() {
        let muted = c.model.segment_is_muted(index);
        let (icon, label) = if muted {
            (Icon::Speaker, "Unmute")
        } else {
            (Icon::SpeakerOff, "Mute")
        };
        items.push(on_clip("menu-mute", icon, label, move |c| {
            c.model.selected_segment = Some(index);
            c.model.set_selected_clip_muted(!muted);
        }));
    }
    // The last clip stays: an empty edit has nothing to export.
    let others = c.model.segments_kept.iter().filter(|&&kept| kept).count() > 1;
    items.push(on_delete(Delete::Clip(index)).enabled(others));
    items
}

fn zoom(c: &Clip, index: usize) -> Vec<Item<Editor>> {
    let Some(clip) = c.model.zoom_clips.get(index) else {
        return Vec::new();
    };
    let (hidden, after) = (clip.hidden, clip.end);
    let mut items = vec![
        Item::new(
            "menu-duplicate",
            Icon::Duplicate,
            tr("Duplicate"),
            move |s: &mut Editor, _: &mut Tx| {
                let Some(c) = &mut s.clip else { return };
                if !super::zoom::duplicate(&mut c.model, index, after) {
                    s.status = tr("No room for a copy after this zoom");
                }
            },
        ),
        on_clip("menu-copy", Icon::CopyClip, "Copy", move |c| {
            super::zoom::copy(&mut c.model, index);
        }),
        on_clip("menu-cut", Icon::Cut, "Cut", move |c| {
            c.model.cut_zoom_clip(index);
        }),
        on_clip(
            "menu-hide",
            if hidden { Icon::Eye } else { Icon::EyeOff },
            if hidden { "Show" } else { "Hide" },
            move |c| c.model.set_zoom_hidden(index, !hidden),
        ),
    ];
    if c.model.can_paste_clipboard_at_playhead() {
        items.push(on_clip("menu-paste", Icon::Paste, "Paste", |c| {
            c.model.paste_clipboard_at_playhead();
        }));
    }
    items.push(on_delete(Delete::Zoom(index)));
    items
}

impl Clip {
    /// Move one end of these masks to the playhead, and keep the stretch under
    /// it selected.
    fn trim_to_playhead(&mut self, masks: &[usize], edge: MaskEdge) {
        let at = self.model.playhead_seconds;
        self.trim_masks(masks, edge, at);
        let group = redact::groups(&self.model)
            .into_iter()
            .find(|g| at >= g.start - 1e-6 && at <= g.end + 1e-6);
        self.model.redact.selected_group = group.map(|g| (g.start, g.end));
    }
}

fn masks(c: &Clip, masks: &[usize]) -> Vec<Item<Editor>> {
    let idle = !c.scanning();
    let (start, end, all) = (masks.to_vec(), masks.to_vec(), masks.to_vec());
    vec![
        on_clip(
            "menu-mask-start",
            Icon::Obfuscate,
            "Start at playhead",
            move |c| c.trim_to_playhead(&start, MaskEdge::Start),
        )
        .enabled(idle),
        on_clip(
            "menu-mask-end",
            Icon::Obfuscate,
            "End at playhead",
            move |c| c.trim_to_playhead(&end, MaskEdge::End),
        )
        .enabled(idle),
        on_delete(Delete::Masks(all)).enabled(idle),
    ]
}

/// The empty lane offers the tools that make a mask.
fn redact_lane(c: &Clip) -> Vec<Item<Editor>> {
    let mut items = vec![on_clip("menu-draw", Icon::DrawMask, "Draw a mask", |c| {
        c.pause();
        c.model.redact.drawing = !c.model.redact.drawing;
        c.model.set_add_zoom_tool(false);
        c.draft = None;
    })];
    if c.scanning() {
        return items;
    }
    for (key, icon, label, faces, text) in [
        (
            "menu-scan-all",
            Icon::Search,
            "Scan for faces and private text",
            true,
            true,
        ),
        ("menu-scan-faces", Icon::Eye, "Scan for faces", true, false),
        (
            "menu-scan-text",
            Icon::TextScan,
            "Scan for private text",
            false,
            true,
        ),
    ] {
        items.push(Item::new(
            key,
            icon,
            tr(label),
            move |s: &mut Editor, _: &mut Tx| {
                let wake = s.wake.clone();
                if let (Some(c), Some(wake)) = (&mut s.clip, wake) {
                    c.request_scan(ScanTargets { faces, text }, wake);
                }
            },
        ));
    }
    items
}

pub(super) fn view(s: &Editor, c: &Clip, t: &Theme) -> Vec<El> {
    let Some(context) = &s.context else {
        return Vec::new();
    };
    let items = match &context.target {
        Target::Video(index) => video(c, *index),
        Target::Zoom(index) => zoom(c, *index),
        Target::Masks(picked) => masks(c, picked),
        Target::RedactLane => redact_lane(c),
        Target::Webcam(index) => webcam(*index),
    };
    context_menu::view(context.at, items, t, |s: &mut Editor| s.context = None)
}
