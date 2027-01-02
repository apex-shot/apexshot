//! The Rune shell for the image editor.
//!
//! This module is gated behind the `rune-image-editor` feature, which is on by
//! default; `APEXSHOT_IMAGE_EDITOR_BACKEND=gtk` opens the GTK editor instead.

#[path = "rune_image_editor/appearance.rs"]
pub(crate) mod appearance;
#[path = "rune_image_editor/canvas.rs"]
mod canvas;
#[path = "rune_image_editor/cloud_cards.rs"]
pub(crate) mod cloud_cards;
#[path = "rune_image_editor/context_menu.rs"]
pub(crate) mod context_menu;
#[path = "rune_image_editor/cursor.rs"]
mod cursor;
#[path = "rune_image_editor/fill.rs"]
pub(crate) mod fill;
#[path = "rune_image_editor/icons.rs"]
pub(crate) mod icons;
#[path = "rune_image_editor/interaction.rs"]
mod interaction;
#[path = "rune_image_editor/modal.rs"]
pub(crate) mod modal;
#[path = "rune_image_editor/motion.rs"]
mod motion;
use crate::i18n;
use motion::Sample;
#[path = "rune_image_editor/options.rs"]
pub(crate) mod options;
#[path = "rune_image_editor/output.rs"]
mod output;
#[path = "rune_image_editor/overlay.rs"]
mod overlay;
#[path = "rune_image_editor/picker.rs"]
mod picker;
#[path = "rune_image_editor/preview_mark.rs"]
mod preview_mark;
#[path = "rune_image_editor/previews.rs"]
mod previews;
#[path = "rune_image_editor/render.rs"]
mod render;
#[path = "rune_image_editor/session.rs"]
mod session;
#[path = "rune_image_editor/sidebar.rs"]
mod sidebar;
#[path = "rune_image_editor/theme.rs"]
pub(crate) mod theme;
#[path = "rune_image_editor/toolbar.rs"]
mod toolbar;
#[path = "rune_image_editor/transform.rs"]
mod transform;
#[path = "rune_image_editor/transport.rs"]
pub(crate) mod transport;
#[path = "rune_image_editor/upscale_sheet.rs"]
mod upscale_sheet;
#[path = "rune_image_editor/widgets.rs"]
pub(crate) mod widgets;

use rune::{
    col, el, row, text, App, AppSpec, Color, ColorScheme, Cursor, Cx, El, FileDialogOptions, Key,
    KeyEvent, Mods, Pixels, TextEdit, TextStyle, Titlebar, Tx,
};
use std::path::PathBuf;

use modal::ModalHost;

use super::color::{load_persisted_custom_slot_colors, save_persisted_custom_slot_colors};
use super::image_transform::StaticImageTransform;
use super::numbering_style::{NumberSize, NumberingStyle};
#[cfg(feature = "rune-video-editor")]
pub(crate) use super::state::CropDrag;
use super::state::EditorState;
use super::state::Look;
use super::types::{
    frame_needs_canvas, AnnotationAction, BackgroundStyle, CropAspectRatio, DrawColor, FrameStyle,
    ObfuscateMethod, Point, Rect, Tool, ViewTransform,
};
use super::upscale::SourceUpscale;
use super::window::background_panel;
use super::window::events::output::{
    collision_free_suggestion, edited_image_suggestion, is_jpeg, notify_closed_export,
    static_export_needs_chooser,
};
use super::EditorError;
use crate::recording::editor::model::{
    MotionSceneShadowPreset, MotionState, WatermarkMode, WatermarkStyle,
};

/// Wallpapers shown before the grid is expanded.
const SCREEN_WALLPAPERS: usize = 15;
/// Seconds without a change before the sidebar thumbnails are redrawn.
const THUMBNAIL_REST: f64 = 0.2;
const DEFAULT_WIDTH: f32 = 1560.0;
const AUTOSAVE_WAKE: rune::WakeKey = rune::WakeKey::new(1);
/// Look changes closer together than this share one undo step.
const LOOK_BURST_SECONDS: f64 = 0.35;
/// While the Studio mark is up, look again for a licence activated elsewhere.
const LICENSE_WAKE: rune::WakeKey = rune::WakeKey::new(2);
const DEFAULT_HEIGHT: f32 = 900.0;
const MIN_WIDTH: f32 = 980.0;
const MIN_HEIGHT: f32 = 560.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TransformTab {
    Zoom,
    Tilt,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AppearanceSection {
    Border,
    Style,
    Shadow,
    Watermark,
}

pub(crate) struct Wallpaper {
    pub pixels: Pixels,
    pub path: PathBuf,
}

/// A finished export, and whether the window closes after it.
struct Exported {
    path: PathBuf,
    remaining: Option<u32>,
    close: bool,
    video: bool,
}

/// What a background output job tells the window.
enum Report {
    Card(modal::OutputModal),
    Exported(Exported),
    Limit(crate::cloud::upload::CloudLimit, bool),
    /// A worker ended with nothing to show; the view still needs a redraw.
    Done,
}

struct Reports {
    send: std::sync::mpsc::Sender<Report>,
    receive: std::sync::mpsc::Receiver<Report>,
}

impl Default for Reports {
    fn default() -> Self {
        let (send, receive) = std::sync::mpsc::channel();
        Self { send, receive }
    }
}

impl ModalHost for RuneImageEditorState {
    fn modals(&self) -> &modal::Modals<Self> {
        &self.modals
    }

    fn modals_mut(&mut self) -> &mut modal::Modals<Self> {
        &mut self.modals
    }

    fn modal_waker(&self) -> Option<rune::Waker> {
        self.waker.clone()
    }

    fn before_modal(&mut self) {
        self.close_menu();
        if self.text_edit_active() {
            self.commit_text_edit();
        }
    }
}

pub(super) struct RuneImageEditorState {
    editor: Option<EditorState>,
    /// What is saved for the open document; None without one.
    session: Option<session::Session>,
    preview_mark: preview_mark::PreviewMark,
    /// The look as last seen, and when it last changed, for undo.
    seen_look: Option<Look>,
    look_changed_at: f64,
    pub pixels: Pixels,
    pub preview_size: (f32, f32),
    /// The pose the picture on screen was drawn at. A new pose shows a moment
    /// after it is set, and what lies over the card has to wait with it.
    shown_pose: StaticImageTransform,
    pub title: String,
    pub empty: bool,
    pub path: Option<PathBuf>,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub pan_start: [f32; 2],
    pub canvas_size: [f32; 2],
    checker_dark: Pixels,
    checker_light: Pixels,
    /// Settings → General → Theme; `None` follows the desktop.
    forced_dark: Option<bool>,
    pub wallpapers: Vec<Wallpaper>,
    previews: previews::Previews,
    motion: motion::Inspector,
    transform_tab: TransformTab,
    transform_views: transform::TransformViews,
    thumbnail_titles: Option<transform::Titles>,
    copy_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    share_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Space turns a canvas drag into a pan, as in the GTK editor.
    space_held: bool,
    /// None renders inline, which keeps tests deterministic.
    renderer: Option<render::Renderer>,
    /// The annotation layer, redrawn on every view.
    overlay: Pixels,
    gesture: interaction::Gesture,
    /// The text gesture under way.
    text_drag: Option<interaction::TextDrag>,
    /// Text a key copied, waiting to go on the clipboard.
    clipboard_out: Option<String>,
    /// Where the pointer last was over the canvas, and its shape there.
    pointer: [f32; 2],
    cursor: Cursor,
    /// The last frame was a rough one.
    /// Device pixels per point, and the source edge last sent to the canvas.
    display_scale: f32,
    canvas_edge: u32,
    /// The canvas is `backdrop` with `pixels` over it, not `pixels` alone.
    layered: bool,
    /// Where the last canvas job put the card for the titles.
    canvas_shift: (f64, f64),
    backdrop: Pixels,
    /// Wallpapers already handed to the GPU, so switching back is free.
    wallpaper_layers: std::collections::HashMap<PathBuf, Pixels>,
    /// Sidebar thumbnail of a background image that is not a bundled one.
    image_thumb: Option<(PathBuf, Pixels)>,
    watermark_thumb: Option<(PathBuf, Pixels)>,
    backdrop_overridden: bool,
    last_backdrop: Option<String>,
    /// Effects shown on screen are ahead of the committed picture.
    effects_live: bool,
    last_blink: f64,
    /// The open tool-bar dropdown.
    menu: Option<options::Menu>,
    /// The floating custom colour panel.
    picker: Option<picker::Picker>,
    /// The Background tile popover that is open.
    fill: Option<fill::Fill>,
    /// The modal cards raised over the editor.
    modals: modal::Modals<RuneImageEditorState>,
    /// The upscale question or comparison, ahead of the save dialog.
    upscale: Option<upscale_sheet::Upscale>,
    /// Background Share and export results.
    reports: Reports,
    /// An upscaled export is still being written.
    exporting: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Wakes the window when a background output finishes.
    waker: Option<rune::Waker>,
    frame_width: TextEdit,
    frame_height: TextEdit,
    preview_dirty: bool,
    last_preview_render: f64,
    wallpaper_expanded: bool,
    open_section: Option<AppearanceSection>,
    pub(super) watermark_text: TextEdit,
}

impl RuneImageEditorState {
    fn load(path: Option<PathBuf>) -> Result<Self, EditorError> {
        let checker_dark = make_checker([0x1b, 0x1b, 0x1b], [0x25, 0x25, 0x25]);
        let checker_light = make_checker([0xee, 0xee, 0xee], [0xf8, 0xf8, 0xf8]);
        let wallpapers = load_wallpapers();
        let previews = previews::load();
        let Some(path) = path else {
            return Ok(Self {
                editor: None,
                session: None,
                preview_mark: Default::default(),
                seen_look: None,
                look_changed_at: f64::NEG_INFINITY,
                pixels: Pixels::new(),
                preview_size: (0.0, 0.0),
                shown_pose: Default::default(),
                title: i18n::t("ApexShot Editor"),
                empty: true,
                path: None,
                zoom: 1.0,
                pan: [0.0, 0.0],
                pan_start: [0.0, 0.0],
                canvas_size: [DEFAULT_WIDTH - 2.0 * theme::SIDEBAR_WIDTH, DEFAULT_HEIGHT],
                checker_dark,
                checker_light,
                forced_dark: None,
                wallpapers,
                previews,
                motion: Default::default(),
                transform_tab: TransformTab::Zoom,
                transform_views: Default::default(),
                thumbnail_titles: None,
                copy_busy: Default::default(),
                share_busy: Default::default(),
                space_held: false,
                renderer: None,
                overlay: Pixels::new(),
                gesture: Default::default(),
                text_drag: None,
                clipboard_out: None,
                pointer: [-1.0, -1.0],
                cursor: Cursor::Default,
                display_scale: 1.0,
                canvas_edge: render::MAX_PREVIEW_EDGE,
                layered: false,
                canvas_shift: (0.0, 0.0),
                backdrop: Pixels::new(),
                wallpaper_layers: Default::default(),
                image_thumb: None,
                watermark_thumb: None,
                backdrop_overridden: false,
                last_backdrop: None,
                effects_live: false,
                last_blink: 0.0,
                menu: None,
                picker: None,
                fill: None,
                modals: Default::default(),
                upscale: None,
                reports: Default::default(),
                exporting: Default::default(),
                waker: None,
                frame_width: TextEdit::default(),
                frame_height: TextEdit::default(),
                preview_dirty: false,
                last_preview_render: 0.0,
                wallpaper_expanded: false,
                open_section: None,
                watermark_text: TextEdit::default(),
            });
        };
        let Loaded {
            editor,
            pixels,
            preview_size,
            motion,
            warning,
        } = match load_editor_state(&path) {
            Ok(loaded) => loaded,
            Err(session::OpenError::Failed(error)) => return Err(error),
            Err(session::OpenError::Withheld) => {
                let mut state = Self::load(None)?;
                state.warn_withheld();
                return Ok(state);
            }
        };
        let title = window_title(&path);
        let mut state = Self {
            preview_mark: Default::default(),
            seen_look: Some(Look::of(&editor)),
            look_changed_at: f64::NEG_INFINITY,
            session: Some(session::Session::new(&editor, motion.clone())),
            shown_pose: editor.static_image_transform,
            editor: Some(editor),
            pixels,
            preview_size,
            title,
            empty: false,
            path: Some(path),
            zoom: 1.0,
            pan: [0.0, 0.0],
            pan_start: [0.0, 0.0],
            canvas_size: [DEFAULT_WIDTH - 2.0 * theme::SIDEBAR_WIDTH, DEFAULT_HEIGHT],
            checker_dark,
            checker_light,
            forced_dark: None,
            wallpapers,
            previews,
            motion: Default::default(),
            transform_tab: TransformTab::Zoom,
            transform_views: Default::default(),
            thumbnail_titles: None,
            copy_busy: Default::default(),
            share_busy: Default::default(),
            space_held: false,
            renderer: None,
            overlay: Pixels::new(),
            gesture: Default::default(),
            text_drag: None,
            clipboard_out: None,
            pointer: [-1.0, -1.0],
            cursor: Cursor::Default,
            display_scale: 1.0,
            canvas_edge: render::MAX_PREVIEW_EDGE,
            layered: false,
            canvas_shift: (0.0, 0.0),
            backdrop: Pixels::new(),
            wallpaper_layers: Default::default(),
            image_thumb: None,
            watermark_thumb: None,
            backdrop_overridden: false,
            last_backdrop: None,
            effects_live: false,
            last_blink: 0.0,
            menu: None,
            picker: None,
            fill: None,
            modals: Default::default(),
            upscale: None,
            reports: Default::default(),
            exporting: Default::default(),
            waker: None,
            frame_width: TextEdit::default(),
            frame_height: TextEdit::default(),
            preview_dirty: false,
            last_preview_render: 0.0,
            wallpaper_expanded: false,
            open_section: None,
            watermark_text: TextEdit::default(),
        };
        state.watermark_text.text = state
            .editor
            .as_ref()
            .map(|e| e.watermark.text.clone())
            .unwrap_or_default();
        if let Some(motion) = motion {
            state.motion.restore(motion);
        }
        state.sync_transform_views();
        if let Some(warning) = warning {
            state.warn(warning);
        }
        Ok(state)
    }

    fn raise_open_notice(&mut self, title: &str, body: &str) {
        self.open_modal(modal::Modal::notice(
            icons::Icon::Warning,
            crate::i18n::t(title),
            crate::i18n::t(body),
            crate::i18n::t("Got it"),
        ));
    }

    fn warn(&mut self, warning: session::Warning) {
        match warning {
            session::Warning::Edits => self.raise_open_notice(
                "Saved edits not restored",
                "The image was opened as it is on disk, without its saved edits.",
            ),
            session::Warning::Background => self.raise_open_notice(
                "Saved background not restored",
                "The background image is missing, so it was left out.",
            ),
        }
    }

    fn warn_withheld(&mut self) {
        self.raise_open_notice(
            "Image not opened",
            "Its saved edits cannot be restored, and showing it without them could reveal what they hide.",
        );
    }

    /// Writes what has not been saved yet. Called before the window closes or
    /// another image takes the document's place.
    pub(super) fn save_document(&mut self) {
        if let Some(editor) = &mut self.editor {
            interaction::commit_text(editor);
            save_preferences(editor);
        }
        if let (Some(session), Some(editor), Some(path)) =
            (&mut self.session, &self.editor, &self.path)
        {
            session.save(path, editor);
            session.save_motion(path, editor, self.motion.model());
        }
    }

    fn document_edited(&self) -> bool {
        let (Some(session), Some(editor)) = (&self.session, &self.editor) else {
            return false;
        };
        let typing = editor.editing_text().is_some_and(|text| !text.is_empty());
        typing || session.edited(editor, self.motion.model())
    }

    fn load_dropped_paths(&mut self, paths: &[PathBuf]) {
        let Some(path) = paths.iter().find(|path| is_supported_image(path)) else {
            return;
        };
        if self.busy_exporting() || self.modals.is_open() || self.upscale.is_some() {
            return;
        }
        if !self.document_edited() {
            self.load_path(path.clone());
            return;
        }
        let path = path.clone();
        let name = self
            .path
            .as_deref()
            .and_then(std::path::Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.open_modal(modal::Modal::confirm(
            modal::ConfirmKind::Warning,
            crate::i18n::t("Open another image?"),
            crate::i18n::tfmt(
                "Your edits to {name} are saved and come back when you open it again.",
                &[("name", &name)],
            ),
            crate::i18n::t("Open"),
            None,
            move |s: &mut Self, _, _| s.load_path(path.clone()),
        ));
    }

    fn load_path(&mut self, path: PathBuf) {
        // Saved first, so reopening the same file reads the newest record.
        self.save_document();
        match load_editor_state(&path) {
            Ok(Loaded {
                editor,
                pixels,
                preview_size,
                motion,
                warning,
            }) => {
                let mut watermark_text = TextEdit::default();
                watermark_text.text = editor.watermark.text.clone();
                self.watermark_text = watermark_text;
                self.motion = Default::default();
                self.close_menu();
                self.seen_look = Some(Look::of(&editor));
                self.look_changed_at = f64::NEG_INFINITY;
                self.session = Some(session::Session::new(&editor, motion.clone()));
                if let Some(motion) = motion {
                    self.motion.restore(motion);
                }
                self.shown_pose = editor.static_image_transform;
                self.editor = Some(editor);
                self.pixels = pixels;
                self.preview_size = preview_size;
                self.path = Some(path.clone());
                self.empty = false;
                self.title = window_title(&path);
                self.zoom = 1.0;
                self.pan = [0.0, 0.0];
                self.pan_start = [0.0, 0.0];
                self.transform_views.mark_stale();
                self.sync_transform_views();
                #[cfg(target_os = "windows")]
                if !cfg!(test) {
                    crate::update::open_windows::register_image_editor(self.path.as_deref());
                    crate::update::open_windows::set_busy(self.busy_exporting());
                }
                if let Some(warning) = warning {
                    self.warn(warning);
                }
            }
            Err(session::OpenError::Withheld) => self.warn_withheld(),
            Err(session::OpenError::Failed(error)) => {
                eprintln!("Failed to load image for editing: {error}")
            }
        }
    }

    /// Loads the sidebar thumbnails of pictures picked from disk.
    fn refresh_image_thumbs(&mut self) {
        let Some(editor) = &self.editor else {
            return;
        };
        if let BackgroundStyle::Wallpaper(path) = &editor.background_style {
            if !self.wallpapers.iter().any(|w| &w.path == path) {
                load_thumb(&mut self.image_thumb, path);
            }
        }
        match &editor.watermark.image_file_name {
            Some(path) => load_thumb(&mut self.watermark_thumb, std::path::Path::new(path)),
            None => self.watermark_thumb = None,
        }
    }

    fn request_preview(&mut self) {
        self.refresh_image_thumbs();
        self.preview_dirty = true;
        self.transform_views.mark_stale();
    }

    /// The source edge that puts one rendered pixel on each screen pixel.
    fn wanted_edge(&self) -> u32 {
        let (Some(editor), Some((_, _, width, _))) = (&self.editor, self.image_rect()) else {
            return render::MAX_PREVIEW_EDGE;
        };
        let source = editor
            .working_image
            .width()
            .max(editor.working_image.height()) as f32;
        let on_screen = width * self.display_scale / self.preview_size.0.max(1.0);
        render::preview_edge(source * on_screen.min(1.0))
    }

    /// How far the titles move the card, as a part of the picture.
    fn title_shift(&self) -> (f64, f64) {
        let shift = self.motion.card_shift(self.title_scene());
        match (shift, self.image_rect()) {
            (Some(shift), Some((_, _, width, height))) => {
                (shift.x / f64::from(width), shift.y / f64::from(height))
            }
            _ => (0.0, 0.0),
        }
    }

    fn poll_preview(&mut self, now: f64) -> bool {
        let received = self.receive_renders();
        // A picture that holds its backdrop is drawn again to move the card.
        if self.renderer.is_some() && self.editor.is_some() && !self.layered {
            let (x, y) = self.title_shift();
            if (x - self.canvas_shift.0).abs() > 1e-4 || (y - self.canvas_shift.1).abs() > 1e-4 {
                self.preview_dirty = true;
            }
        }
        // A zoom or resize changes how many pixels the frame covers.
        if self.renderer.is_some()
            && self.editor.is_some()
            && self.wanted_edge() != self.canvas_edge
        {
            self.preview_dirty = true;
        }
        // The worker skips superseded jobs; inline rendering has to throttle.
        let throttled = self.renderer.is_none() && now - self.last_preview_render < 1.0 / 30.0;
        if !self.preview_dirty || throttled {
            // Thumbnails cost far more than the canvas, so they wait out a drag.
            if self.renderer.is_some()
                && !self.preview_dirty
                && self.transform_views.stale()
                && !self.motion.playing()
                && now - self.last_preview_render > THUMBNAIL_REST
            {
                self.render_job(None, false);
            }
            return received;
        }
        self.preview_dirty = false;
        self.last_preview_render = now;
        if self.renderer.is_some() {
            self.canvas_edge = self.wanted_edge();
            self.render_job(None, true);
        } else {
            self.render_preview(None);
        }
        true
    }

    fn receive_renders(&mut self) -> bool {
        let Some(renderer) = &mut self.renderer else {
            return false;
        };
        let mut changed = false;
        for output in renderer.take() {
            match output {
                render::Output::Canvas {
                    image,
                    size,
                    layering,
                    pose,
                } => {
                    self.shown_pose = pose;
                    self.apply_layering(layering);
                    let (width, height) = image.dimensions();
                    self.pixels.set(width, height, image.into_raw());
                    self.preview_size = size;
                    changed = true;
                }
                render::Output::Views(update) => {
                    self.transform_views.apply(update);
                    changed = true;
                }
            }
        }
        changed
    }

    fn render_job(&mut self, draft: Option<AnnotationAction>, canvas: bool) {
        let preview_pose = self.preview_pose();
        let video = (canvas && self.motion.plays_video())
            .then(|| self.video_project())
            .flatten();
        let shift = self.title_shift();
        if canvas {
            self.canvas_shift = shift;
        }
        let (Some(editor), Some(renderer)) = (&self.editor, &mut self.renderer) else {
            return;
        };
        // The knob is drawn immediately. Send the matching pose to the sidebar
        // worker on the same frame, reusing its card and preset tiles.
        let playing = self.motion.playing();
        let update_preview = self.transform_views.requested_pose != Some(preview_pose);
        let submit_views = update_preview || (!canvas && !playing);
        let rebuild_views = !playing
            && if submit_views {
                self.transform_views.take_stale()
            } else {
                self.transform_views.stale()
            };
        if submit_views {
            self.transform_views.requested_pose = Some(preview_pose);
        }
        let frame = self.motion.frame();
        let edge = self.canvas_edge;
        let resend_backdrop = canvas && std::mem::take(&mut self.backdrop_overridden);
        let titles = self.motion.settled_titles();
        let job = |draft, video| render::Job {
            preview_pose,
            dragging: self.transform_views.dragging,
            titles: titles.clone(),
            frame: frame.clone(),
            video,
            motion: self.motion.active(),
            shift,
            snapshot: Box::new(self.motion.preview_snapshot(editor)),
            draft,
            edge,
            rebuild_views,
            rebuild_effects: self.effects_live,
            resend_backdrop,
        };
        if submit_views {
            renderer.submit_views(job(None, None));
        }
        if canvas {
            renderer.submit_canvas(job(draft, video));
        }
    }

    /// Redraws whichever thumbnails no longer match, without touching the canvas.
    pub(super) fn sync_transform_views(&mut self) {
        if self.renderer.is_some() {
            self.render_job(None, false);
        } else {
            self.build_transform_views();
        }
    }

    fn refresh_preview(&mut self) {
        self.transform_views.mark_stale();
        self.render_preview(None);
    }

    fn render_preview(&mut self, draft: Option<AnnotationAction>) {
        if self.renderer.is_some() {
            self.render_job(draft, true);
            return;
        }
        let Some(editor) = &self.editor else {
            return;
        };
        let mut document = self.motion.preview_snapshot(editor)();
        if self.effects_live {
            document.rebuild_effect_layer();
        }
        let resend = std::mem::take(&mut self.backdrop_overridden);
        let baked = self.motion.active() && !document.static_image_transform.is_identity();
        let frame = render::compose(
            &document,
            draft.as_ref(),
            &mut self.last_backdrop,
            resend,
            baked,
        );
        if let Some((image, layering)) = frame {
            self.shown_pose = document.static_image_transform;
            let (width, height) = image.dimensions();
            self.apply_layering(layering);
            self.pixels.set(width, height, image.into_raw());
            self.preview_size = (width as f32, height as f32);
        }
        if draft.is_none() {
            self.build_transform_views();
        }
    }

    fn wallpaper_layer(&mut self, path: &std::path::Path) -> Option<Pixels> {
        if let Some(layer) = self.wallpaper_layers.get(path) {
            return Some(layer.clone());
        }
        let image = super::state::export::cached_screen_background(path)?;
        let layer = Pixels::from_rgba(image.width(), image.height(), image.as_raw().clone());
        self.wallpaper_layers
            .insert(path.to_path_buf(), layer.clone());
        Some(layer)
    }

    fn apply_layering(&mut self, layering: render::Layering) {
        match layering {
            render::Layering::Single => self.layered = false,
            render::Layering::Keep => self.layered = true,
            render::Layering::Over(backdrop) => {
                let layer = match backdrop {
                    render::Backdrop::Wallpaper(path) => self.wallpaper_layer(&path),
                    render::Backdrop::Raster(image) => {
                        let (width, height) = image.dimensions();
                        Some(Pixels::from_rgba(width, height, image.into_raw()))
                    }
                };
                if let Some(layer) = layer {
                    self.backdrop = layer;
                    self.layered = true;
                }
            }
        }
    }

    /// Changes the fill. When it is already a layer of its own, the new one is
    /// put up at once and the renderer catches up behind it.
    pub(super) fn set_background_style(&mut self, style: BackgroundStyle) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.background_style = style;
        let cheap = match &editor.background_style {
            BackgroundStyle::PlainColor(_) => editor.background_noise <= 0.0,
            BackgroundStyle::Gradient(_) | BackgroundStyle::Wallpaper(_) => {
                editor.background_blur <= 0.0 && editor.background_noise <= 0.0
            }
            _ => false,
        };
        // A wallpaper not yet decoded is left to the renderer.
        let ready = match &editor.background_style {
            BackgroundStyle::Wallpaper(path) => {
                super::state::export::cached_screen_background(path).is_some()
            }
            _ => true,
        };
        if self.layered && cheap && ready && editor.layerable() {
            if let Some(backdrop) = render::backdrop(editor) {
                self.apply_layering(render::Layering::Over(backdrop));
                self.backdrop_overridden = true;
            }
        }
        self.request_preview();
    }

    pub(super) fn checker(&self, dark: bool) -> &Pixels {
        if dark {
            &self.checker_dark
        } else {
            &self.checker_light
        }
    }

    pub(super) fn active_tool(&self) -> Tool {
        self.editor
            .as_ref()
            .map(|editor| editor.selected_tool)
            .unwrap_or(Tool::Background)
    }

    pub(super) fn select_tool(&mut self, tool: Tool) {
        self.close_menu();
        if self.text_edit_active() && tool != Tool::Text {
            self.commit_text_edit();
        }
        if let Some(editor) = &mut self.editor {
            editor.set_tool(tool);
        }
        self.refresh_cursor();
    }

    pub(super) fn stroke_size(&self) -> f32 {
        self.editor
            .as_ref()
            .map(|editor| editor.stroke_size as f32)
            .unwrap_or(4.0)
    }

    pub(super) fn set_stroke_size(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            if editor.set_stroke_size(f64::from(value)) {
                self.request_preview();
            }
        }
    }

    pub(super) fn text_size(&self) -> f32 {
        self.editor
            .as_ref()
            .map(|editor| editor.text_size as f32)
            .unwrap_or(32.0)
    }

    pub(super) fn set_text_size(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            if editor.set_text_size(f64::from(value)) {
                self.request_preview();
            }
        }
    }

    pub(super) fn text_font_family(&self) -> String {
        self.editor
            .as_ref()
            .map(|editor| editor.text_font_family.clone())
            .unwrap_or_else(|| "Sans".to_string())
    }

    pub(super) fn set_text_font_family(&mut self, family: &'static str) {
        if let Some(editor) = &mut self.editor {
            editor.text_font_family = family.to_string();
            if editor.set_selected_text_font_family(family.to_string()) {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn active_numbering_style(&self) -> NumberingStyle {
        self.editor
            .as_ref()
            .map(|editor| editor.active_numbering_style())
            .unwrap_or_default()
    }

    pub(super) fn set_numbering_style(&mut self, style: NumberingStyle) {
        if let Some(editor) = &mut self.editor {
            if editor.set_numbering_style(style) {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn active_number_size(&self) -> NumberSize {
        self.editor
            .as_ref()
            .map(|editor| editor.active_number_size())
            .unwrap_or_default()
    }

    pub(super) fn set_number_size(&mut self, size: NumberSize) {
        if let Some(editor) = &mut self.editor {
            if editor.set_number_size(size) {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn active_number_start(&self) -> u32 {
        self.editor
            .as_ref()
            .map(|editor| editor.active_number_start())
            .unwrap_or(1)
    }

    pub(super) fn step_number_start(&mut self, delta: i32) {
        let next = self
            .active_number_start()
            .saturating_add_signed(delta)
            .max(1);
        if let Some(editor) = &mut self.editor {
            if editor.set_active_number_start(next) {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn obfuscate_method(&self) -> ObfuscateMethod {
        self.editor
            .as_ref()
            .map(|editor| editor.obfuscate_method)
            .unwrap_or(ObfuscateMethod::Pixelate)
    }

    pub(super) fn set_obfuscate_method(&mut self, method: ObfuscateMethod) {
        if let Some(editor) = &mut self.editor {
            editor.set_obfuscate_method(method);
        }
    }

    pub(super) fn focus_intensity(&self) -> f32 {
        self.editor
            .as_ref()
            .map(|editor| editor.focus_intensity as f32)
            .unwrap_or(0.65)
    }

    pub(super) fn set_focus_intensity(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.focus_intensity = f64::from(value).clamp(0.0, 1.0);
        }
    }

    pub(super) fn crop_ratio(&self) -> CropAspectRatio {
        self.editor
            .as_ref()
            .map(|editor| editor.crop_ratio)
            .unwrap_or(CropAspectRatio::Freeform)
    }

    pub(super) fn set_crop_ratio(&mut self, ratio: CropAspectRatio) {
        if let Some(editor) = &mut self.editor {
            editor.set_crop_ratio(ratio);
        }
    }

    pub(super) fn crop_rect(&self) -> Option<Rect> {
        self.editor.as_ref()?.crop_rect
    }

    pub(super) fn crop_dimensions_label(&self) -> String {
        self.crop_rect()
            .map(|rect| format!("{} × {}", rect.width, rect.height))
            .unwrap_or_else(|| "—".to_string())
    }

    pub(super) fn can_apply_crop(&self) -> bool {
        let Some(editor) = &self.editor else {
            return false;
        };
        let Some(rect) = editor.crop_rect else {
            return false;
        };
        let (width, height) = editor.base_image.dimensions();
        rect.x != 0 || rect.y != 0 || rect.width != width as i32 || rect.height != height as i32
    }

    pub(super) fn apply_crop(&mut self) {
        if let Some(editor) = &mut self.editor {
            if editor.apply_pending_crop() {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn cancel_crop(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.cancel_crop();
        }
    }

    pub(super) fn selected_color(&self) -> Color {
        let color = self
            .editor
            .as_ref()
            .map(|editor| editor.selected_color)
            .unwrap_or_else(|| DrawColor::new(1.0, 1.0, 1.0, 1.0));
        Color::srgba_u8(
            (color.r.clamp(0.0, 1.0) * 255.0) as u8,
            (color.g.clamp(0.0, 1.0) * 255.0) as u8,
            (color.b.clamp(0.0, 1.0) * 255.0) as u8,
            (color.a.clamp(0.0, 1.0) * 255.0) as u8,
        )
    }

    pub(super) fn wallpaper_expanded(&self) -> bool {
        self.wallpaper_expanded
    }

    pub(super) fn toggle_wallpaper_expanded(&mut self) {
        self.wallpaper_expanded = !self.wallpaper_expanded;
    }

    pub(super) fn section_open(&self, section: AppearanceSection) -> bool {
        self.open_section == Some(section)
    }

    pub(super) fn toggle_section(&mut self, section: AppearanceSection) {
        self.open_section = if self.open_section == Some(section) {
            None
        } else {
            Some(section)
        };
    }

    pub(super) fn active_color(&self) -> DrawColor {
        let Some(editor) = &self.editor else {
            return DrawColor::new(1.0, 1.0, 1.0, 1.0);
        };
        if editor.selected_tool == Tool::Background {
            if let BackgroundStyle::PlainColor(color) = editor.background_style {
                return color;
            }
        }
        editor.selected_color
    }

    pub(super) fn apply_color(&mut self, color: DrawColor) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.selected_tool == Tool::Background {
            editor.background_style = BackgroundStyle::PlainColor(color);
        } else {
            editor.selected_color = color;
            let _ = editor.set_selected_action_color(color);
        }
        self.request_preview();
    }

    pub(super) fn background_is_gradient(&self) -> bool {
        matches!(
            self.editor.as_ref().map(|editor| &editor.background_style),
            Some(BackgroundStyle::Gradient(_))
        )
    }

    pub(super) fn background_is_blurrable(&self) -> bool {
        matches!(
            self.editor.as_ref().map(|editor| &editor.background_style),
            Some(
                BackgroundStyle::Gradient(_)
                    | BackgroundStyle::Wallpaper(_)
                    | BackgroundStyle::Blurred(_)
            )
        )
    }

    pub(super) fn background_blur_hint(&self) -> Option<&'static str> {
        if self.background_is_none() {
            return None;
        }
        if self.background_is_blurrable() {
            None
        } else {
            Some("Background blur needs a gradient, wallpaper, or image.")
        }
    }

    pub(super) fn frame_style(&self) -> FrameStyle {
        self.editor
            .as_ref()
            .map(|editor| editor.frame_style)
            .unwrap_or_default()
    }

    pub(super) fn set_frame_style(&mut self, style: FrameStyle) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let spec = style.spec();
        editor.frame_style = style;
        editor.border_thickness = spec.border_thickness;
        editor.border_color = spec.border_color;
        if (spec.liquid || style.is_band()) && editor.background_corner_radius < 12.0 {
            editor.background_corner_radius = 20.0;
        }
        self.request_preview();
    }

    /// A tile press. Metal also opens its colour popover, and pressing it again
    /// keeps the colour already chosen.
    pub(super) fn pick_frame_style(&mut self, style: FrameStyle) {
        self.close_menu();
        if self.frame_style() != style {
            self.set_frame_style(style);
        }
        if style == FrameStyle::LiquidMetal {
            self.open_frame_fill();
        }
    }

    pub(super) fn frame_tint(&self) -> DrawColor {
        self.editor
            .as_ref()
            .map_or(DrawColor::new(1.0, 1.0, 1.0, 1.0), |editor| {
                editor.border_color
            })
    }

    /// A ready metal's swatch.
    pub(super) fn set_frame_tint(&mut self, color: DrawColor) {
        self.tint_frame(color);
        self.sync_frame_fill();
    }

    pub(super) fn tint_frame(&mut self, color: DrawColor) {
        if let Some(editor) = &mut self.editor {
            editor.border_color = color;
        }
        self.request_preview();
    }

    pub(super) fn scene_shadow_preset(&self) -> MotionSceneShadowPreset {
        self.editor
            .as_ref()
            .map(|editor| editor.scene_shadow.preset)
            .unwrap_or_default()
    }

    pub(super) fn scene_shadow_opacity(&self) -> f32 {
        self.editor
            .as_ref()
            .map(|editor| editor.scene_shadow.opacity as f32)
            .unwrap_or(1.0)
    }

    pub(super) fn scene_shadow_light(&self) -> (f32, f32) {
        self.editor
            .as_ref()
            .map(|editor| {
                (
                    editor.scene_shadow.light.0 as f32,
                    editor.scene_shadow.light.1 as f32,
                )
            })
            .unwrap_or((0.65, 0.65))
    }

    fn apply_scene_shadow(&mut self) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.scene_shadow = editor.scene_shadow.clamped();
        let short = f64::from(editor.base_image.width().min(editor.base_image.height())).max(1.0);
        let (opacity, blur, offset) = editor.scene_shadow.resolved(short);
        editor.shadow_opacity = opacity;
        editor.shadow_blur = blur;
        editor.shadow_offset_x = offset.0;
        editor.shadow_offset_y = offset.1;
        self.request_preview();
    }

    pub(super) fn set_shadow_preset(&mut self, preset: MotionSceneShadowPreset) {
        if let Some(editor) = &mut self.editor {
            editor.scene_shadow.select_preset(preset);
        }
        self.apply_scene_shadow();
    }

    pub(super) fn set_shadow_opacity(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.scene_shadow.opacity = f64::from(value).clamp(0.0, 1.0);
        }
        self.apply_scene_shadow();
    }

    pub(super) fn set_shadow_light(&mut self, x: f32, y: f32) {
        if let Some(editor) = &mut self.editor {
            editor.scene_shadow.light =
                (f64::from(x).clamp(-1.0, 1.0), f64::from(y).clamp(-1.0, 1.0));
        }
        self.apply_scene_shadow();
    }

    pub(super) fn watermark_mode(&self) -> WatermarkMode {
        self.editor
            .as_ref()
            .map(|editor| editor.watermark.mode)
            .unwrap_or_default()
    }

    pub(super) fn set_watermark_mode(&mut self, mode: WatermarkMode) {
        if let Some(editor) = &mut self.editor {
            editor.watermark.mode = mode;
            self.request_preview();
        }
    }

    pub(super) fn sync_watermark_text(&mut self) {
        let text = self.watermark_text.text.clone();
        if let Some(editor) = &mut self.editor {
            if editor.watermark.text == text {
                return;
            }
            editor.watermark.text = text.clone();
            if !text.trim().is_empty() && editor.watermark.mode == WatermarkMode::Image {
                editor.watermark.mode = WatermarkMode::ImageText;
            }
            self.request_preview();
        }
    }

    pub(super) fn watermark_style(&self) -> WatermarkStyle {
        self.editor
            .as_ref()
            .map(|editor| editor.watermark.style)
            .unwrap_or_default()
    }

    pub(super) fn set_watermark_style(&mut self, style: WatermarkStyle) {
        if let Some(editor) = &mut self.editor {
            editor.watermark.style = style;
            self.request_preview();
        }
    }

    pub(super) fn watermark_dark(&self) -> bool {
        self.editor
            .as_ref()
            .map(|editor| editor.watermark.dark)
            .unwrap_or(false)
    }

    pub(super) fn set_watermark_dark(&mut self, dark: bool) {
        if let Some(editor) = &mut self.editor {
            editor.watermark.dark = dark;
            self.request_preview();
        }
    }

    pub(super) fn watermark_position(&self) -> (f32, f32) {
        self.editor
            .as_ref()
            .map(|editor| {
                (
                    editor.watermark.position.0 as f32,
                    editor.watermark.position.1 as f32,
                )
            })
            .unwrap_or((0.9, 0.9))
    }

    pub(super) fn set_watermark_position(&mut self, x: f32, y: f32) {
        if let Some(editor) = &mut self.editor {
            editor.watermark.position =
                (f64::from(x).clamp(0.0, 1.0), f64::from(y).clamp(0.0, 1.0));
            self.request_preview();
        }
    }

    pub(super) fn watermark_size(&self) -> f32 {
        self.editor
            .as_ref()
            .map(|editor| editor.watermark.size as f32)
            .unwrap_or(0.18)
    }

    pub(super) fn set_watermark_size(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.watermark.size = f64::from(value).clamp(0.02, 0.8);
            self.request_preview();
        }
    }

    pub(super) fn watermark_inset(&self) -> f32 {
        self.editor
            .as_ref()
            .map(|editor| editor.watermark.inset as f32)
            .unwrap_or(0.04)
    }

    pub(super) fn set_watermark_inset(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.watermark.inset = f64::from(value).clamp(0.0, 0.45);
            self.request_preview();
        }
    }

    pub(super) fn watermark_image_name(&self) -> Option<String> {
        self.editor
            .as_ref()?
            .watermark
            .image_file_name
            .as_ref()
            .and_then(|path| std::path::Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .map(str::to_owned)
    }

    pub(super) fn choose_watermark_image(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: i18n::t("Choose Watermark Image"),
            ..FileDialogOptions::default()
        }
        .filter(i18n::t("Images"), &["png", "jpg", "jpeg", "webp"]);
        tx.open_file(
            options,
            |s: &mut RuneImageEditorState, result, _: &mut Tx| {
                if let Ok(Some(path)) = result {
                    if let Some(editor) = &mut s.editor {
                        editor.watermark.image_file_name =
                            Some(path.to_string_lossy().into_owned());
                        editor.watermark.mode = WatermarkMode::Image;
                        s.request_preview();
                    }
                }
            },
        );
    }

    pub(super) fn clear_watermark_image(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.watermark.image_file_name = None;
            self.request_preview();
        }
    }

    pub(super) fn background_is_none(&self) -> bool {
        matches!(
            self.editor.as_ref().map(|editor| &editor.background_style),
            Some(BackgroundStyle::None) | None
        )
    }

    pub(super) fn background_is_color(&self) -> bool {
        matches!(
            self.editor.as_ref().map(|editor| &editor.background_style),
            Some(BackgroundStyle::PlainColor(_) | BackgroundStyle::Gradient(_))
        )
    }

    pub(super) fn background_is_image(&self) -> bool {
        matches!(
            self.editor.as_ref().map(|editor| &editor.background_style),
            Some(BackgroundStyle::Wallpaper(_) | BackgroundStyle::Blurred(_))
        )
    }

    pub(super) fn wallpaper_selected(&self, index: usize) -> bool {
        let Some(wallpaper) = self.wallpapers.get(index) else {
            return false;
        };
        matches!(
            self.editor.as_ref().map(|editor| &editor.background_style),
            Some(BackgroundStyle::Wallpaper(path)) if path == &wallpaper.path
        )
    }

    pub(super) fn background_values(&self) -> (f32, f32, f32, f32) {
        let Some(editor) = &self.editor else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        (
            editor.background_padding as f32,
            editor.background_blur as f32,
            editor.background_corner_radius as f32,
            editor.background_noise as f32,
        )
    }

    pub(super) fn background_none(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.background_style = BackgroundStyle::None;
            self.request_preview();
        }
    }

    pub(super) fn apply_plain_color(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.background_style = BackgroundStyle::PlainColor(editor.selected_color);
            self.request_preview();
        }
    }

    pub(super) fn apply_wallpaper(&mut self, index: usize) {
        if let Some(path) = self
            .wallpapers
            .get(index)
            .map(|wallpaper| wallpaper.path.clone())
        {
            self.set_background_style(BackgroundStyle::Wallpaper(path));
        }
    }

    fn set_wallpaper_path(&mut self, path: PathBuf) {
        self.set_background_style(BackgroundStyle::Wallpaper(path));
    }

    pub(super) fn choose_background_image(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: i18n::t("Choose background image"),
            ..FileDialogOptions::default()
        }
        .filter(i18n::t("Images"), &["png", "jpg", "jpeg", "webp", "bmp"]);
        tx.open_file(
            options,
            |s: &mut RuneImageEditorState, result, _: &mut Tx| match result {
                Ok(Some(path)) => s.set_wallpaper_path(path),
                Ok(None) => {}
                Err(error) => eprintln!("Failed to open the image picker: {error}"),
            },
        );
    }

    pub(super) fn set_background_padding(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.background_padding = f64::from(value).clamp(0.0, 200.0);
            self.request_preview();
        }
    }

    pub(super) fn set_background_blur(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.background_blur = f64::from(value).clamp(0.0, 1.0);
            self.request_preview();
        }
    }

    pub(super) fn set_background_radius(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.background_corner_radius = f64::from(value).clamp(0.0, 40.0);
            self.request_preview();
        }
    }

    pub(super) fn set_background_noise(&mut self, value: f32) {
        if let Some(editor) = &mut self.editor {
            editor.background_noise = f64::from(value).clamp(0.0, 1.0);
            self.request_preview();
        }
    }

    pub(super) fn transform(&self) -> StaticImageTransform {
        if let Some(pose) = self.motion.pose() {
            return pose;
        }
        self.editor
            .as_ref()
            .map(|editor| editor.static_image_transform)
            .unwrap_or_default()
    }

    pub(super) fn transform_tab(&self) -> TransformTab {
        self.transform_tab
    }

    pub(super) fn set_transform_tab(&mut self, tab: TransformTab) {
        self.transform_tab = tab;
        self.sync_transform_views();
    }

    fn set_transform(&mut self, transform: StaticImageTransform) {
        if self.motion.active() {
            self.motion.set_pose(transform);
            self.preview_dirty = true;
            return;
        }
        if let Some(editor) = &mut self.editor {
            if editor.set_static_image_transform(transform) {
                // The pose leaves the thumbnails' layers untouched.
                self.preview_dirty = true;
            }
        }
    }

    pub(super) fn set_transform_zoom(&mut self, value: f32) {
        let mut transform = self.transform();
        transform.zoom = f64::from(value);
        self.set_transform(transform);
    }

    pub(super) fn set_transform_roll(&mut self, value: f32) {
        let mut transform = self.transform();
        transform.roll = f64::from(value);
        self.set_transform(transform);
    }

    pub(super) fn set_transform_perspective(&mut self, value: f32) {
        let mut transform = self.transform();
        transform.perspective = f64::from(value);
        self.set_transform(transform);
    }

    pub(super) fn set_transform_pos_x(&mut self, value: f32) {
        let mut transform = self.transform();
        transform.pos_x = f64::from(value);
        self.set_transform(transform);
    }

    pub(super) fn set_transform_pos_y(&mut self, value: f32) {
        let mut transform = self.transform();
        transform.pos_y = f64::from(value);
        self.set_transform(transform);
    }

    pub(super) fn begin_gesture(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.begin_history_interaction();
        }
    }

    pub(super) fn end_gesture(&mut self) {
        if std::mem::take(&mut self.transform_views.dragging) {
            self.preview_dirty = true;
        }
        if let Some(editor) = &mut self.editor {
            editor.finish_history_interaction();
        }
    }

    pub(super) fn reset_transform(&mut self) {
        self.set_transform(StaticImageTransform::default());
    }

    pub(super) fn image_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let (canvas_width, canvas_height) = (self.canvas_size[0], self.canvas_size[1]);
        let (image_width, image_height) = self.preview_size;
        if canvas_width < 1.0 || canvas_height < 1.0 || image_width <= 0.0 || image_height <= 0.0 {
            return None;
        }
        let fit = ((canvas_width - 48.0) / image_width)
            .min((canvas_height - 48.0) / image_height)
            .max(0.01);
        let scale = fit * self.zoom;
        let width = image_width * scale;
        let height = image_height * scale;
        let x = (canvas_width - width) / 2.0 + self.pan[0];
        let y = (canvas_height - height) / 2.0 + self.pan[1];
        Some((x, y, width, height))
    }

    pub(super) fn zoom_percent(&self) -> f32 {
        let fit = if self.canvas_size[0] > 1.0
            && self.canvas_size[1] > 1.0
            && self.preview_size.0 > 0.0
            && self.preview_size.1 > 0.0
        {
            ((self.canvas_size[0] - 48.0) / self.preview_size.0)
                .min((self.canvas_size[1] - 48.0) / self.preview_size.1)
                .max(0.01)
        } else {
            1.0
        };
        fit * self.zoom * 100.0
    }

    pub(super) fn zoom_in(&mut self) {
        self.zoom = (self.zoom * 1.1).clamp(0.1, 8.0);
    }

    pub(super) fn zoom_out(&mut self) {
        self.zoom = (self.zoom / 1.1).clamp(0.1, 8.0);
    }

    pub(super) fn zoom_fit(&mut self) {
        self.zoom = 1.0;
        self.pan = [0.0, 0.0];
    }

    pub(super) fn history_availability(&self) -> (bool, bool) {
        self.editor
            .as_ref()
            .map(|editor| editor.history_availability())
            .unwrap_or((false, false))
    }

    pub(super) fn can_delete_selected(&self) -> bool {
        self.editor
            .as_ref()
            .map(|editor| editor.can_remove_selected_action())
            .unwrap_or(false)
    }

    pub(super) fn undo(&mut self) {
        if let Some(editor) = &mut self.editor {
            // An open block steps back through its typing first.
            if editor.undo_typing(false) {
                return;
            }
            editor.finish_text_session();
            if editor.undo() {
                self.show_restored();
            }
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some(editor) = &mut self.editor {
            if editor.text_session().is_some() {
                editor.undo_typing(true);
                return;
            }
            if editor.redo() {
                self.show_restored();
            }
        }
    }

    /// Puts the controls and canvas back in step with an undone or redone edit.
    fn show_restored(&mut self) {
        if let Some(editor) = &self.editor {
            self.seen_look = Some(Look::of(editor));
            self.watermark_text.text = editor.watermark.text.clone();
        }
        self.look_changed_at = f64::NEG_INFINITY;
        self.refresh_image_thumbs();
        self.refresh_preview();
    }

    /// Called after every event, so no background or frame control has to
    /// record its own undo step. Motion keeps a history of its own.
    fn record_look(&mut self, now: f64) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let look = Look::of(editor);
        if !self.motion.active() {
            if let Some(seen) = self.seen_look.take().filter(|seen| *seen != look) {
                let merge = now - self.look_changed_at <= LOOK_BURST_SECONDS;
                editor.commit_look_change(seen, look.clone(), merge);
                self.look_changed_at = now;
            }
        }
        self.seen_look = Some(look);
    }

    pub(super) fn clear_selection(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.clear_selection();
            self.refresh_preview();
        }
    }

    fn handle_key(&mut self, key: &Key, mods: Mods) -> bool {
        if self.active_tool() == Tool::Crop {
            if key == &Key::Enter {
                self.apply_crop();
                return true;
            }
            if key == &Key::Escape {
                self.cancel_crop();
                return true;
            }
        }
        if key == &Key::Enter && !mods.cmd && self.edit_selected_text() {
            return true;
        }
        if key == &Key::Escape {
            if self.stop_sampling() {
                return true;
            }
            if self.menu.is_some() || self.picker.is_some() || self.fill.is_some() {
                self.close_menu();
                return true;
            }
            if self.active_tool() == Tool::Select {
                self.clear_selection();
                return true;
            }
            return false;
        }
        if mods.cmd {
            match key {
                Key::Command('z') => {
                    if mods.shift {
                        self.redo();
                    } else {
                        self.undo();
                    }
                    return true;
                }
                Key::Command('y') => {
                    self.redo();
                    return true;
                }
                Key::Command('=') | Key::Command('+') => {
                    self.zoom_in();
                    return true;
                }
                Key::Command('-') => {
                    self.zoom_out();
                    return true;
                }
                Key::Command('0') => {
                    self.zoom_fit();
                    return true;
                }
                _ => return false,
            }
        }
        if mods.ctrl || mods.alt || mods.logo {
            return false;
        }
        if let Key::Text(text) = key {
            let mut chars = text.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if let Some((tool, _)) = super::types::tool_shortcut_target(ch) {
                    self.select_tool(tool);
                    return true;
                }
            }
        }
        if matches!(key, Key::Delete | Key::Backspace) && self.can_delete_selected() {
            self.delete_selected();
            return true;
        }
        false
    }

    pub(super) fn delete_selected(&mut self) {
        if let Some(editor) = &mut self.editor {
            if editor.discard_text_session() || editor.remove_selected_action() {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn choose_image(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: i18n::t("Open image"),
            ..FileDialogOptions::default()
        }
        .filter(i18n::t("Images"), &["png", "jpg", "jpeg", "webp", "bmp"]);
        tx.open_file(
            options,
            |s: &mut RuneImageEditorState, result, _: &mut Tx| {
                if let Ok(Some(path)) = result {
                    s.load_path(path);
                }
            },
        );
    }

    /// What the current output needs: Motion's video always needs Studio, a
    /// still only for its Studio looks.
    pub(super) fn export_capabilities(
        &self,
    ) -> Option<crate::studio_entitlement::StudioCapabilities> {
        let editor = self.editor.as_ref()?;
        Some(if self.motion.active() {
            crate::studio_entitlement::capabilities_for_motion_export()
        } else {
            editor.studio_capabilities()
        })
    }

    /// An export holds the editor until its file is written.
    fn busy_exporting(&self) -> bool {
        self.exporting.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn export_dialog(&mut self, tx: &mut Tx) {
        self.finish_typing();
        let Some(capabilities) = self.export_capabilities() else {
            return;
        };
        if self.exporting.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        // A blocked document goes straight to the Studio card. Otherwise
        // offer enhancement before the destination chooser opens.
        if crate::studio_entitlement::ensure_export_allowed(capabilities).is_ok()
            && self.offer_upscale()
        {
            return;
        }
        self.export_scaled(SourceUpscale::Off, tx);
    }

    fn export_scaled(&mut self, scale: SourceUpscale, tx: &mut Tx) {
        let Some(mut capabilities) = self.export_capabilities() else {
            return;
        };
        let video = self.motion.active();
        capabilities.image_upscale = scale != SourceUpscale::Off;
        let choice = std::rc::Rc::new(std::cell::Cell::new(scale));
        let escape = (!video && scale != SourceUpscale::Off).then(|| {
            let choice = choice.clone();
            modal::StudioEscape {
                label: crate::i18n::t("Export without upscaling"),
                run: Box::new(move |_: &mut Self| choice.set(SourceUpscale::Off)),
            }
        });
        if !self.studio_gate(
            capabilities,
            move |s, tx| s.export_scaled(choice.get(), tx),
            escape,
        ) {
            return;
        }
        let access = crate::studio_entitlement::studio_access(capabilities);
        if video {
            self.choose_video(scale, access, tx);
            return;
        }
        let (Some(editor), Some(source)) = (&self.editor, self.path.clone()) else {
            return;
        };
        let config = crate::config::load_config().sanitized();
        let close = config.annotate_close_after_export;
        let destination = export_destination(editor, &source, &config);
        if !destination.ask {
            self.save_export(destination.path, scale, access, close, tx);
            return;
        }
        let options = FileDialogOptions {
            title: crate::i18n::t("Export"),
            directory: destination.path.parent().map(std::path::Path::to_path_buf),
            file_name: destination
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            confirm_label: Some(crate::i18n::t("Export")),
            ..FileDialogOptions::default()
        }
        .filter(
            crate::i18n::t("Image files"),
            &["png", "jpg", "jpeg", "webp"],
        );
        let overwrite = destination.overwrite;
        tx.save_file(
            options,
            move |s: &mut RuneImageEditorState, result, tx: &mut Tx| {
                let Ok(Some(path)) = result else { return };
                if !overwrite && crate::utils::paths_alias(&source, &path) {
                    export_failed(&crate::i18n::t(
                        "Choose a different destination to keep the original image unchanged.",
                    ));
                    return;
                }
                s.save_export(path, scale, access, close, tx);
            },
        );
    }

    /// Writes the file. Enhancement is slow, so it renders on a thread and
    /// reports back; a plain export finishes at once.
    fn save_export(
        &mut self,
        path: PathBuf,
        scale: SourceUpscale,
        access: crate::studio_entitlement::StudioAccess,
        close: bool,
        tx: &mut Tx,
    ) {
        let Some(editor) = &self.editor else { return };
        let source = self.path.clone().unwrap_or_else(|| path.clone());
        let record = self
            .session
            .as_mut()
            .map(|session| session.export_record(editor, self.motion.model()))
            .unwrap_or_default();
        if scale == SourceUpscale::Off {
            match write_export(editor, &path) {
                Ok(()) => {
                    let remaining = crate::studio_entitlement::finish_trial_export(access);
                    let mut close = close;
                    match session::persist_export(&record, &source, &path, editor) {
                        Ok(()) => {
                            if let Some(session) = &mut self.session {
                                session.wrote(editor);
                            }
                        }
                        // Stay open: closing would try, and lose, the same record.
                        Err(error) => {
                            close = false;
                            session_not_saved(&error.to_string());
                        }
                    }
                    let exported = Exported {
                        path,
                        remaining,
                        close,
                        video: false,
                    };
                    self.finish_export(exported, tx);
                }
                Err(error) => export_failed(&error),
            }
            return;
        }
        let snapshot = editor.export_snapshot();
        let (reports, waker) = (self.reports.send.clone(), self.waker.clone());
        let exporting = self.exporting.clone();
        set_exporting(&exporting, true);
        std::thread::spawn(move || {
            let mut edited = snapshot();
            edited.source_upscale = scale;
            let report = match write_export(&edited, &path) {
                Ok(()) => {
                    let remaining = crate::studio_entitlement::finish_trial_export(access);
                    let mut close = close;
                    if let Err(error) = session::persist_export(&record, &source, &path, &edited) {
                        close = false;
                        session_not_saved(&error.to_string());
                    }
                    Report::Exported(Exported {
                        path,
                        remaining,
                        close,
                        video: false,
                    })
                }
                Err(error) => {
                    export_failed(&error);
                    Report::Done
                }
            };
            // Free the button before the report that redraws it arrives.
            set_exporting(&exporting, false);
            let _ = reports.send(report);
            if let Some(waker) = waker {
                waker();
            }
        });
    }

    /// What follows a written file, as in the GTK editor: the clipboard for a
    /// still, then either the result card or a closed window.
    fn finish_export(&mut self, exported: Exported, tx: &mut Tx) {
        let Exported {
            path,
            remaining,
            close,
            video,
        } = exported;
        let config = crate::config::load_config().sanitized();
        // Tests must not reach this machine's clipboard or notifications.
        if !video && !cfg!(test) {
            crate::daemon::copy_screenshot_to_clipboard(&path, &config);
        }
        if !close {
            self.open_modal(modal::Modal::Output(exported_card(path, remaining)));
            return;
        }
        if !cfg!(test) {
            notify_closed_export(&path, remaining);
            if !video
                && config.after_capture_show_quick_access
                && !crate::daemon::show_preview_via_daemon(&path)
            {
                let executable =
                    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("apexshot"));
                if let Err(error) = std::process::Command::new(executable)
                    .arg("preview")
                    .arg(&path)
                    .spawn()
                {
                    eprintln!("[editor] Failed to open preview: {error}");
                }
            }
        }
        tx.close_window();
    }
}

/// Where a still export goes, decided as the GTK editor decides it.
struct Destination {
    path: PathBuf,
    /// Whether to raise the Save dialog, suggesting `path`.
    ask: bool,
    /// Whether the dialog may name the source itself.
    overwrite: bool,
}

fn export_destination(
    editor: &EditorState,
    source: &std::path::Path,
    config: &crate::config::AppConfig,
) -> Destination {
    // A JPEG source must not silently turn a transparent frame opaque.
    let transparent = editor.background_style == BackgroundStyle::None
        && (frame_needs_canvas(editor.frame_style, editor.border_thickness)
            || !editor.static_image_transform.is_identity());
    let overwrite = config.annotate_overwrite_original_image && !(transparent && is_jpeg(source));
    if !static_export_needs_chooser(source, overwrite) {
        return Destination {
            path: source.to_path_buf(),
            ask: false,
            overwrite,
        };
    }
    let mut path = edited_image_suggestion(source, config);
    if transparent && is_jpeg(&path) {
        path = collision_free_suggestion(path.with_extension("png"));
    }
    Destination {
        path,
        ask: true,
        overwrite,
    }
}

/// Locks or frees the editor around a background export. On Windows an update
/// install waits for it too.
fn set_exporting(exporting: &std::sync::atomic::AtomicBool, on: bool) {
    exporting.store(on, std::sync::atomic::Ordering::Release);
    #[cfg(target_os = "windows")]
    crate::update::open_windows::set_busy(on);
}

/// Written beside the destination and renamed over it, so a failure leaves
/// any existing file as it was.
fn write_export(editor: &EditorState, path: &std::path::Path) -> Result<(), String> {
    super::io_ops::save_edited_image(path, editor)
        .map_err(|error| format!("Failed to export image to {}: {error}", path.display()))
}

fn exported_card(path: PathBuf, remaining: Option<u32>) -> modal::OutputModal {
    modal::OutputModal {
        title: crate::i18n::t("Export complete"),
        detail: path.display().to_string(),
        remaining,
        action_label: crate::i18n::t("Open folder"),
        action: modal::OutputAction::OpenFolder(path),
    }
}

fn export_failed(error: &str) {
    crate::utils::notify::desktop_notification_important(&crate::i18n::t("Export failed"), error);
}

/// The file was written; only the record for re-editing it was not.
fn session_not_saved(error: &str) {
    eprintln!("Image exported, but the editing session could not be saved: {error}");
    crate::utils::notify::desktop_notification_important(
        &crate::i18n::t("Export complete"),
        &crate::i18n::tfmt(
            "Export completed, but the editing session could not be saved: {error}",
            &[("error", error)],
        ),
    );
}

/// Fills `slot` with a small copy of `path`, unless it already holds one.
fn load_thumb(slot: &mut Option<(PathBuf, Pixels)>, path: &std::path::Path) {
    if slot.as_ref().is_some_and(|(loaded, _)| loaded == path) {
        return;
    }
    *slot = image::open(path).ok().map(|image| {
        let thumb = image.thumbnail(64, 64).to_rgba8();
        let (width, height) = thumb.dimensions();
        let pixels = Pixels::from_rgba(width, height, thumb.into_raw());
        (path.to_path_buf(), pixels)
    });
}

pub(crate) fn is_supported_image(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "bmp")
    )
}

fn window_title(path: &std::path::Path) -> String {
    let editor = i18n::t("ApexShot Editor");
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| format!("{name} — {editor}"))
        .unwrap_or(editor)
}

/// A document read from disk, with the first picture of it.
struct Loaded {
    editor: EditorState,
    pixels: Pixels,
    preview_size: (f32, f32),
    /// The Motion project saved for the image.
    motion: Option<MotionState>,
    warning: Option<session::Warning>,
}

/// Settings → Annotate, as the GTK editor applies them.
fn apply_drawing_settings(editor: &mut EditorState, config: &crate::config::AppConfig) {
    editor.inverse_arrow_direction = config.annotate_inverse_arrow;
    editor.smooth_drawing_enabled = config.annotate_smooth_drawing;
    editor.draw_object_shadow = config.annotate_draw_shadow;
    editor.auto_expand_canvas = config.annotate_auto_expand;
}

/// Keeps the tool, colour and sizes for the next image.
fn save_preferences(editor: &EditorState) {
    // Tests must not write this machine's preferences.
    if !cfg!(test) {
        let preferences = super::preferences::EditorPreferences::from_state(editor);
        super::preferences::save_editor_prefs(&preferences);
    }
}

fn load_editor_state(path: &std::path::Path) -> Result<Loaded, session::OpenError> {
    let opened = session::open(path)?;
    let mut editor = EditorState::new(opened.image);
    // Tests must not depend on this machine's saved preferences.
    if !cfg!(test) {
        apply_drawing_settings(&mut editor, &crate::config::load_config().sanitized());
        super::preferences::load_editor_prefs().apply_to_state(&mut editor);
    }
    // After the preferences: an image's own record wins over them.
    if let Some(edits) = &opened.edits {
        session::apply(&mut editor, edits);
    }
    // A file opened without its edits already shows its look.
    let motion = session::restore_motion(
        &mut editor,
        path,
        opened.warning != Some(session::Warning::Edits),
    );
    let mark = &mut editor.watermark;
    if !mark.canvas && mark.image_file_name.is_none() && mark.text.is_empty() {
        mark.mode = WatermarkMode::ImageText;
        mark.size = 0.14;
        mark.inset = 0.05;
        mark.position = (0.5, 1.0);
    }
    mark.canvas = true;
    if !cfg!(test) {
        editor.restart_text_detection();
    }
    let rendered = {
        let mut base = editor.export_snapshot()();
        render::strip_overlay_annotations(&mut base);
        base.render_final_image()
            .map_err(session::OpenError::Failed)?
    };
    let (width, height) = rendered.dimensions();
    Ok(Loaded {
        editor,
        pixels: Pixels::from_rgba(width, height, rendered.into_raw()),
        preview_size: (width as f32, height as f32),
        motion,
        warning: opened.warning,
    })
}

fn make_checker(a: [u8; 3], b: [u8; 3]) -> Pixels {
    let mut rgba = Vec::with_capacity(24 * 24 * 4);
    for y in 0..24 {
        for x in 0..24 {
            let color = if ((x / 12) + (y / 12)) % 2 == 0 { a } else { b };
            rgba.extend_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }
    Pixels::from_rgba(24, 24, rgba)
}

#[cfg(feature = "rune-video-editor")]
pub(crate) fn wallpaper_pixels(path: &std::path::Path) -> Option<Pixels> {
    let image = super::state::export::screen_background(path).ok()?;
    Some(Pixels::from_rgba(
        image.width(),
        image.height(),
        image.as_raw().clone(),
    ))
}

pub(crate) fn load_wallpapers() -> Vec<Wallpaper> {
    background_panel::MOTION_WALLPAPER_FILES
        .iter()
        .filter_map(|file_name| {
            let preview = background_panel::motion_wallpaper_preview_asset_path(file_name);
            let image = image::open(&preview).ok()?.to_rgba8();
            let thumb =
                image::imageops::resize(&image, 96, 64, image::imageops::FilterType::Triangle);
            Some(Wallpaper {
                pixels: Pixels::from_rgba(96, 64, thumb.into_raw()),
                path: background_panel::background_gradient_asset_path(file_name),
            })
        })
        .collect()
}

fn close_button(t: &theme::Theme) -> El {
    widgets::plain_icon_button("window-close", icons::Icon::Close, &i18n::t("Close"), t)
        .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| tx.close_window())
}

/// The sidebars and canvas; in Motion the timeline runs under all three.
fn workspace(s: &RuneImageEditorState, t: &theme::Theme, dark: bool) -> Vec<El> {
    let panes = [
        appearance::appearance_sidebar(s, t),
        canvas::canvas_area(s, t, dark),
        sidebar::transform_sidebar(s, t),
    ];
    if !s.motion.active() {
        return panes.into();
    }
    vec![col()
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .child(row().w_full().grow(1.0).h(0.0).min_h(0.0).children(panes))
        .child(motion::timeline::dock(s, t))]
}

fn view(s: &RuneImageEditorState, cx: &mut Cx<RuneImageEditorState>) -> El {
    let dark = s.forced_dark.unwrap_or_else(|| cx.system_dark());
    let t = theme::theme(dark);
    // Rune otherwise springs every change of layout, which makes the timeline
    // and canvas trail the pointer. Fades stay.
    cx.reduced_motion(true);
    if s.empty {
        return el()
            .key("root")
            .w_full()
            .h_full()
            .fill(t.bg)
            .accepts_files(is_supported_image)
            .on_drop_files(|s: &mut RuneImageEditorState, paths, _: &mut Tx| {
                s.load_dropped_paths(paths)
            })
            .child(canvas::canvas_area(s, &t, dark))
            .child(
                row()
                    .pin(Some(0.0), Some(0.0), Some(0.0), None)
                    .h(56.0)
                    .px(16.0)
                    .items_center()
                    .justify_between()
                    .window_drag()
                    .child(
                        text(s.title.as_str())
                            .font(TextStyle::new(14.0, 500.0))
                            .color(t.text),
                    )
                    .child(close_button(&t)),
            )
            .children(modal::view(s, &t, dark));
    }
    let window = cx.window_size();
    row()
        .key("root")
        .w_full()
        .h_full()
        .fill(t.bg)
        .on_key_up(|s: &mut RuneImageEditorState, ev: &KeyEvent, _: &mut Tx| {
            let space = matches!(&ev.key, Key::Text(text) if text == " ");
            if space {
                s.space_held = false;
            }
            space
        })
        .accepts_files(is_supported_image)
        .on_drop_files(|s: &mut RuneImageEditorState, paths, _: &mut Tx| {
            s.load_dropped_paths(paths)
        })
        // The canvas draws its own text box, so the window takes its pastes.
        .on_paste(|s: &mut RuneImageEditorState, text, _: &mut Tx| s.paste_text(text))
        .children(workspace(s, &t, dark))
        .children(options::intensity(s, &t))
        .children(picker::panel(s, &t))
        .children(fill::popover(s, &t))
        .children(fill::loupe(s, &t))
        .children(options::menu(s, &t))
        .children(s.motion.font_popup(&t))
        .children(s.clip_menu(&t))
        .children(upscale_sheet::view(s, window, &t, dark))
        // Like the other editor, nothing is editable while a file is written.
        .children(s.busy_exporting().then(|| {
            el().key("export-lock")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .on_press(|_: &mut RuneImageEditorState, _: &mut Tx| {})
        }))
        .children(modal::view(s, &t, dark))
}

fn poll(s: &mut RuneImageEditorState, now: f64, tx: &mut Tx) -> bool {
    s.display_scale = tx.scale();
    let played = s.motion.tick(now);
    if played {
        s.preview_dirty = true;
        tx.request_poll();
    }
    let mut changed = s.poll_preview(now) || played;
    changed |= s.motion.poll_hover(now, tx);
    changed |= s.motion.poll_title(now, tx);
    changed |= s.motion.step_samples(now, tx);
    if let Some(editor) = &s.editor {
        changed |= s.motion.keep_film(&editor.working_image);
    }
    s.motion.sync_easing();
    // A new title, or a new place for it, redraws the layout thumbnails.
    let titles = s.motion.settled_titles().map(|m| transform::titles_of(&m));
    if titles != s.thumbnail_titles {
        s.thumbnail_titles = titles;
        s.sync_transform_views();
    }
    let reports: Vec<_> = s.reports.receive.try_iter().collect();
    for report in reports {
        match report {
            Report::Card(output) => s.open_modal(modal::Modal::Output(output)),
            Report::Exported(exported) => s.finish_export(exported, tx),
            Report::Limit(limit, almost) => s.open_modal(cloud_cards::limit(limit, almost)),
            Report::Done => {}
        }
        changed = true;
    }
    changed |= cloud_cards::poll(s, tx);
    changed |= s.poll_upscale(tx);
    let typing = s.text_edit_active();
    if typing && now - s.last_blink > 0.5 {
        s.last_blink = now;
        if let Some(editor) = &mut s.editor {
            editor.blink_text_caret();
        }
        changed = true;
    }
    s.record_look(now);
    s.record_motion_history(now);
    if let (Some(session), Some(editor), Some(path)) = (&mut s.session, &s.editor, &s.path) {
        if let Some(wait) = session.autosave(path, editor, now) {
            tx.wake_after_key(AUTOSAVE_WAKE, std::time::Duration::from_secs_f64(wait));
        }
    }
    let marked = s.studio_mark_due();
    if marked {
        tx.wake_after_key(LICENSE_WAKE, std::time::Duration::from_secs(1));
    }
    if marked != s.preview_mark.was_due {
        s.preview_mark.was_due = marked;
        if marked && !cfg!(test) {
            crate::usage_telemetry::record_studio_tool_opened();
        }
        changed = true;
    }
    let rendering = s.renderer.as_ref().is_some_and(|renderer| renderer.busy);
    if (s.preview_dirty && !changed)
        || rendering
        || typing
        || (s.renderer.is_some() && s.transform_views.stale())
    {
        tx.request_poll();
    }
    changed
}

/// An open text block takes its keys before a focused button does, which
/// would otherwise press itself on Space and Enter.
fn capture_key(s: &mut RuneImageEditorState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // The colour panels have fields of their own to type in.
    if s.modals.is_open()
        || s.busy_exporting()
        || s.upscale.is_some()
        || s.motion.active()
        || s.picker.is_some()
        || s.fill.is_some()
    {
        return false;
    }
    typed(s, ev, tx)
}

/// A key for the open text block, with whatever it copied.
fn typed(s: &mut RuneImageEditorState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let taken = s.text_key(&ev.key, ev.mods);
    if let Some(text) = s.clipboard_out.take() {
        tx.copy(text);
    }
    taken
}

fn on_key(s: &mut RuneImageEditorState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    if s.modals.is_open() || s.busy_exporting() {
        return false;
    }
    if s.upscale.is_some() {
        if ev.key == Key::Escape {
            s.dismiss_upscale();
            return true;
        }
        return false;
    }
    // An open clip menu takes the keys, so nothing edits the lane under it.
    if s.motion.clip_menu_open() {
        return ev.key == Key::Escape && s.close_clip_menu();
    }
    if s.motion.active() {
        if ev.key == Key::Escape {
            if !s.stop_sampling() {
                s.close_menu();
            }
            return true;
        }
        match &ev.key {
            Key::Command('z') if ev.mods.shift => s.redo_motion(),
            Key::Command('z') => s.undo_motion(),
            Key::Command('y') => s.redo_motion(),
            Key::Text(text) if text == " " => s.toggle_playback(_tx),
            Key::Delete | Key::Backspace => s.delete_clip(_tx),
            _ => return false,
        }
        return true;
    }
    if typed(s, ev, _tx) {
        return true;
    }
    if matches!(&ev.key, Key::Text(text) if text == " ") {
        s.space_held = true;
        return true;
    }
    s.handle_key(&ev.key, ev.mods)
}

pub(super) fn open_image_editor(path: Option<PathBuf>) -> Result<(), EditorError> {
    crate::usage_telemetry::record_editor_opened();
    // Before anything lays out text, so both text stacks start with the faces.
    crate::typography::register_bundled_fonts();
    crate::typography::register_rune_fonts();
    let mut state = RuneImageEditorState::load(path)?;
    state.renderer = Some(render::Renderer::new());
    state.forced_dark = crate::config::load_config().forced_dark_theme();
    let visible: Vec<PathBuf> = state
        .wallpapers
        .iter()
        .take(SCREEN_WALLPAPERS)
        .map(|wallpaper| wallpaper.path.clone())
        .collect();
    std::thread::spawn(move || {
        for path in visible {
            let _ = super::state::export::screen_background(&path);
        }
    });
    // The worker keeps its own thumbnail layers, so hand it the first document.
    state.transform_views.mark_stale();
    state.sync_transform_views();
    let spec = move |size| AppSpec {
        min_size: Some((MIN_WIDTH, MIN_HEIGHT)),
        on_key: Some(on_key),
        poll: Some(poll),
        setup: Some(|s: &mut RuneImageEditorState, waker| {
            s.waker = Some(waker.clone());
            if let Some(renderer) = &s.renderer {
                renderer.set_waker(waker);
            }
        }),
        ..AppSpec::without_init(i18n::t("ApexShot Editor"), size, view)
    };
    let scheme = color_scheme(state.forced_dark);
    // Settings → Annotate → Always on top.
    #[cfg(target_os = "windows")]
    let pinned = crate::config::load_config().annotate_always_on_top;
    #[cfg(target_os = "windows")]
    crate::update::open_windows::register_image_editor(state.path.as_deref());
    run_fitted((DEFAULT_WIDTH, DEFAULT_HEIGHT), move |size| {
        let app = wired(App::new(spec(size)).with_state(state)).color_scheme(scheme);
        #[cfg(target_os = "windows")]
        let app = app.window_options(rune::WindowOptions::default().always_on_top(pinned));
        app.titlebar(
            Titlebar::new(theme::TOP_CHROME_HEIGHT)
                .own_frame(true)
                .controls(false),
        )
    });
    #[cfg(target_os = "windows")]
    crate::update::open_windows::unregister();
    Ok(())
}

/// What the window does beyond its spec.
fn wired(app: App<RuneImageEditorState>) -> App<RuneImageEditorState> {
    // Without it the desktop cannot tell whose window this is.
    saving_on_close(app)
        .app_id(crate::app_identity::app_id())
        .on_key_capture(capture_key)
        // Vietnamese, Chinese, Japanese and Korean typing, dead keys and the
        // emoji picker all compose through the input method.
        .on_ime(|s: &mut RuneImageEditorState, ime, _: &mut Tx| s.composed_input(ime))
}

/// Saves the document however the window goes, and keeps it open while an
/// export is still being written.
fn saving_on_close(app: App<RuneImageEditorState>) -> App<RuneImageEditorState> {
    app.on_close_request(|s: &mut RuneImageEditorState, _: &mut Tx| {
        if s.busy_exporting() {
            rune::CloseResponse::Defer
        } else {
            rune::CloseResponse::Close
        }
    })
    .on_close(|s: &mut RuneImageEditorState, _: &mut Tx| s.save_document())
    .on_quit(|s: &mut RuneImageEditorState, _: &mut Tx| s.save_document())
}

/// The window's own chrome follows the same theme as its contents.
pub(crate) fn color_scheme(forced_dark: Option<bool>) -> ColorScheme {
    match forced_dark {
        Some(true) => ColorScheme::Dark,
        Some(false) => ColorScheme::Light,
        None => ColorScheme::System,
    }
}

/// The preferred editor size, held well inside the screen. A window wider than
/// the screen, or covering most of it, is maximized by the compositor.
fn fitted_size(preferred: (f32, f32), screen: (f32, f32)) -> (f32, f32) {
    (
        preferred.0.min((screen.0 * 0.86).floor()),
        preferred.1.min((screen.1 * 0.84).floor()),
    )
}

/// Run one editor window, sized for the primary display. The display is only
/// known once the event loop is up, so the app is built inside it.
pub(crate) fn run_fitted<S: 'static>(
    preferred: (f32, f32),
    build: impl FnOnce((f32, f32)) -> App<S> + 'static,
) {
    // Rune would otherwise end the process as the window closes, skipping the
    // editor's last save, its cleanup and whatever follows the run.
    rune::orderly_exit();
    rune::run_windows(move |displays| {
        let screen = displays
            .iter()
            .find(|d| d.primary)
            .or_else(|| displays.first());
        let size = screen.map_or(preferred, |d| {
            let scale = d.scale.max(1.0) as f32;
            fitted_size(
                preferred,
                (d.size.0 as f32 / scale, d.size.1 as f32 / scale),
            )
        });
        [rune::WindowSpec::from_app("editor", build(size))]
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;
    use rune::Phase;
    use rune::{Env, Runtime};
    use rune::{Key, Mods};

    fn test_state() -> RuneImageEditorState {
        test_state_sized(2, 2)
    }

    pub(super) fn test_state_sized(image_width: u32, image_height: u32) -> RuneImageEditorState {
        let image = RgbaImage::from_pixel(image_width, image_height, image::Rgba([255, 0, 0, 255]));
        let editor = EditorState::new(image);
        let rendered = editor.render_final_image().unwrap();
        let (width, height) = rendered.dimensions();
        RuneImageEditorState {
            preview_mark: Default::default(),
            seen_look: Some(Look::of(&editor)),
            look_changed_at: f64::NEG_INFINITY,
            editor: Some(editor),
            session: None,
            pixels: Pixels::from_rgba(width, height, rendered.into_raw()),
            preview_size: (width as f32, height as f32),
            shown_pose: Default::default(),
            title: "test.png — ApexShot Editor".to_string(),
            empty: false,
            path: None,
            zoom: 1.0,
            pan: [0.0, 0.0],
            pan_start: [0.0, 0.0],
            canvas_size: [1000.0, 700.0],
            checker_dark: make_checker([0x1b, 0x1b, 0x1b], [0x25, 0x25, 0x25]),
            checker_light: make_checker([0xee, 0xee, 0xee], [0xf8, 0xf8, 0xf8]),
            forced_dark: None,
            wallpapers: Vec::new(),
            previews: previews::load(),
            motion: Default::default(),
            transform_tab: TransformTab::Zoom,
            transform_views: Default::default(),
            thumbnail_titles: None,
            copy_busy: Default::default(),
            share_busy: Default::default(),
            space_held: false,
            renderer: None,
            overlay: Pixels::new(),
            gesture: Default::default(),
            text_drag: None,
            clipboard_out: None,
            pointer: [-1.0, -1.0],
            cursor: Cursor::Default,
            display_scale: 1.0,
            canvas_edge: render::MAX_PREVIEW_EDGE,
            layered: false,
            canvas_shift: (0.0, 0.0),
            backdrop: Pixels::new(),
            wallpaper_layers: Default::default(),
            image_thumb: None,
            watermark_thumb: None,
            backdrop_overridden: false,
            last_backdrop: None,
            effects_live: false,
            last_blink: 0.0,
            menu: None,
            picker: None,
            fill: None,
            modals: Default::default(),
            upscale: None,
            reports: Default::default(),
            exporting: Default::default(),
            waker: None,
            frame_width: TextEdit::default(),
            frame_height: TextEdit::default(),
            preview_dirty: false,
            last_preview_render: 0.0,
            wallpaper_expanded: false,
            open_section: None,
            watermark_text: TextEdit::default(),
        }
    }

    fn test_wallpapers(count: usize) -> Vec<Wallpaper> {
        (0..count)
            .map(|index| Wallpaper {
                pixels: Pixels::from_rgba(
                    2,
                    2,
                    vec![
                        40, 40, 40, 255, 80, 80, 80, 255, 120, 120, 120, 255, 160, 160, 160, 255,
                    ],
                ),
                path: PathBuf::from(format!("wallpaper-{index}.png")),
            })
            .collect()
    }

    #[test]
    fn a_scaled_laptop_screen_gets_a_window_that_stays_unmaximized() {
        let (width, height) = fitted_size((1560.0, 900.0), (1536.0, 960.0));
        assert_eq!((width, height), (1320.0, 806.0));
        // Under four fifths of the screen left beside a panel and a dock.
        assert!(width * height < 0.8 * 1466.0 * 928.0);
        assert_eq!(
            fitted_size((1560.0, 900.0), (2560.0, 1440.0)),
            (1560.0, 900.0)
        );
    }

    #[test]
    fn renders_the_editor_chrome_headlessly() {
        let state = test_state();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("image").is_some());
        assert!(rt.find("toolbar").is_some());
        assert!(rt.find("left-sidebar").is_some());
        assert!(rt.find("right-sidebar").is_some());
        assert!(rt.find("zoom-control").is_some());
        assert!(rt.find("history-control").is_some());
        assert!(rt.find("export-button").is_some());
    }

    #[test]
    fn motion_switch_moves_the_frame_picker_and_shares_appearance() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("frame-guide").is_some());
        rt.click("tool-pen");
        rt.click("switch-motion");
        assert!(rt.find("frame-guide").is_some());
        assert!(rt.find("toolbar").is_none());
        assert!(rt.find("history-control").is_none());
        assert!(rt.find("motion-layers").is_some());
        assert!(rt.find("transform-controls").is_some());
        rt.click("frame-ratio");
        rt.click("frame-4");
        rt.click("motion-canvas-tab");
        assert!(rt.find("appearance-content").is_some());
        rt.state.apply_plain_color();
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.find("frame-guide").is_none());
        rt.click("background-none");
        assert!(rt.find("frame-guide").is_some());
        rt.click("switch-static");
        assert!(rt.find("motion-navigation").is_none());
        assert!(rt.find("toolbar").is_some());
        assert_eq!(rt.state.active_tool(), Tool::Pen);
        assert!(rt.state.background_is_none());
        assert_eq!(
            rt.state.editor.as_ref().unwrap().background_aspect_ratio,
            CropAspectRatio::Square
        );
    }

    #[test]
    fn motion_layers_route_the_camera_without_changing_the_static_pose() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let still = rt.state.transform();
        rt.click("switch-motion");
        for edge in ["motion-enter", "motion-exit"] {
            rt.click(edge);
            assert!(rt.find("edge-gallery").is_some());
            assert!(rt.find("transform-controls").is_none());
            rt.click("edge-Fade");
        }
        rt.click("motion-add");
        assert!(rt.find("transform-controls").is_some());
        rt.click("motion-clip-0");
        assert!(rt.find("motion-detail").is_some());
        rt.update(|s, _| s.set_transform_zoom(2.0));
        assert_eq!(rt.state.transform().zoom, 2.0);
        rt.click("motion-back");
        rt.click("motion-clip-0");
        assert_eq!(rt.state.transform().zoom, 2.0);
        rt.click("switch-static");
        // Leaving Motion with clips asks first, unless the user turned that off.
        if rt.find("confirm-modal").is_some() {
            assert_eq!(rt.state.transform().zoom, 2.0);
            rt.click("confirm-primary");
        }
        assert_eq!(rt.state.transform(), still);
    }

    #[test]
    fn motion_gallery_plays_a_preview_only_under_the_pointer() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("switch-motion");
        rt.click("motion-enter");
        let (x, y) = rt.find("edge-Fade").unwrap();
        rt.pointer_move(x, y);
        rt.frame(0.05);
        rt.update(|s, tx| {
            s.motion.poll_hover(0.05, tx);
        });
        rt.frame(0.1);
        assert!(rt.find("motion-hover-preview").is_some());
        rt.pointer_move(600.0, 400.0);
        rt.frame(0.2);
        assert!(rt.find("motion-hover-preview").is_none());
        rt.click("motion-text-tab");
        rt.click("motion-text-add");
        rt.click("motion-font");
        assert!(rt.find("motion-font-search").is_some());
        rt.click("motion-family-0");
        assert!(rt.find("motion-font-popup").is_none());
        rt.click("motion-animate");
        let (x, y) = rt.find("text-effect-Fade").unwrap();
        rt.pointer_move(x, y);
        rt.frame(0.3);
        rt.update(|s, tx| {
            s.motion.poll_hover(0.3, tx);
        });
        rt.frame(0.4);
        assert!(rt.find("motion-hover-preview").is_some());
        assert_eq!(
            rt.state.motion.titles().unwrap().text_segments[0].animation,
            crate::recording::editor::model::MotionTextAnimation::None
        );
        rt.click("motion-style");
        assert!(rt.find("motion-hover-preview").is_none());
    }

    #[test]
    fn motion_position_controls_follow_the_anchor_for_the_whole_title() {
        let mut rt = Runtime::new(
            test_state(),
            view,
            (DEFAULT_WIDTH, 1100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        for key in [
            "switch-motion",
            "motion-text-tab",
            "motion-text-add",
            "text-new",
            "text-anchor-2",
            "text-direction-2",
        ] {
            rt.click(key);
        }
        assert!(rt.find("text-width-auto").is_some());
        let lines = &rt.state.motion.titles().unwrap().text_segments;
        assert_eq!(lines.len(), 2);
        assert!(lines
            .iter()
            .all(|l| l.format.outside_anchor == 2 && l.format.outside_alignment == 2));
        rt.click("text-anchor-1");
        assert!(rt.find("text-width").is_none());
        assert!(rt.find("text-direction-2").is_none());
        assert!(rt.find("text-gap").is_some());
        assert!(rt
            .state
            .motion
            .titles()
            .unwrap()
            .text_segments
            .iter()
            .all(|l| l.format.outside_anchor == 1 && l.format.outside_alignment == 1));
    }

    #[test]
    fn a_title_moves_the_card_and_can_be_dragged_to_another_side() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        for key in ["switch-motion", "motion-text-tab", "motion-text-add"] {
            rt.click(key);
        }
        rt.frame(0.1);
        // How far the card's middle stands from the frame's.
        let shift = |s: &RuneImageEditorState| {
            let shift = s.motion.card_shift(s.title_scene()).unwrap();
            (shift.x, shift.y)
        };
        rt.click("text-anchor-1");
        rt.update(|s, tx| {
            s.motion.poll_title(0.2, tx);
            s.motion.poll_title(0.9, tx);
        });
        let top = shift(&rt.state);
        assert!(top.1 > 0.0, "a title above pushes the card down: {top:?}");

        rt.click("text-anchor-3");
        rt.update(|s, tx| {
            s.motion.poll_title(1.0, tx);
            s.motion.poll_title(1.16, tx);
        });
        let midway = shift(&rt.state);
        assert!(midway.1 < top.1, "the card is on its way: {midway:?}");
        rt.update(|s, tx| {
            s.motion.poll_title(2.0, tx);
        });
        let bottom = shift(&rt.state);
        assert!(bottom.1 < 0.0 && bottom.1 < midway.1, "{bottom:?}");

        // Grab the title where it now sits and drop it on the left edge.
        rt.frame(2.1);
        let (x, y, w, h) = rt.state.image_rect().unwrap();
        let grab = (0..h as i32)
            .rev()
            .step_by(3)
            .flat_map(|row| {
                (0..w as i32)
                    .step_by(4)
                    .map(move |column| (x + column as f32, y + row as f32))
            })
            .find(|&(px, py)| {
                rt.state.hover_title(px, py);
                rt.state.motion.title_cursor() == Cursor::Grab
            })
            .expect("the title is under the pointer somewhere in the frame");
        let drop = (x + 8.0, y + h / 2.0);
        rt.update(|s, tx| {
            s.drag_title(Phase::Down, grab, (0.0, 0.0), false, tx);
            let travel = (drop.0 - grab.0, drop.1 - grab.1);
            s.drag_title(Phase::Move, drop, travel, false, tx);
            s.drag_title(Phase::Up, drop, travel, false, tx);
            s.motion.poll_title(3.0, tx);
            s.motion.poll_title(4.0, tx);
        });
        let format = &rt.state.motion.titles().unwrap().text_segments[0].format;
        assert_eq!(format.outside_anchor, 0);
        // Another tab moves the playhead; the still keeps showing the title.
        rt.click("motion-tab");
        let still = rt.state.motion.still_titles().unwrap();
        let line = &still.text_segments[0];
        assert!(still.playhead > line.start && still.playhead < line.end);

        // A side title moves the card sideways only.
        let left = shift(&rt.state);
        assert!(left.0 > 0.0 && left.1.abs() < 1.0, "{left:?}");
    }

    #[test]
    fn the_timeline_adds_drags_and_plays_clips() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("switch-motion");
        rt.frame(0.1);
        rt.frame(0.2);
        // Press empty Text lane space to add a title, then drag it later.
        rt.click("timeline-text");
        rt.frame(0.3);
        let start = |s: &RuneImageEditorState| s.motion.titles().unwrap().text_segments[0].start;
        let before = start(&rt.state);
        let (x, y) = rt.find("timeline-text").unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.frame(0.4);
        rt.pointer_move(x + 80.0, y);
        rt.frame(0.5);
        rt.pointer_up(x + 80.0, y);
        rt.frame(0.6);
        assert!(start(&rt.state) > before, "{before} {}", start(&rt.state));

        rt.update(|s, tx| {
            s.toggle_playback(tx);
            s.motion.tick(1.0);
            s.motion.tick(1.05);
        });
        assert!(rt.state.motion.playing() && rt.state.motion.live());
        assert!(rt.state.motion.pose().is_some());
        rt.frame(1.1);
        rt.click("timeline-play");
        assert!(!rt.state.motion.playing());
    }

    #[test]
    fn motion_choices_play_a_preview_under_the_pointer() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, 1100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("switch-motion");
        let hover = |rt: &mut Runtime<RuneImageEditorState>, key: &str, preview: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
            rt.pointer_move(x, y);
            rt.frame(0.1);
            rt.update(|s, tx| {
                s.motion.poll_hover(0.2, tx);
            });
            rt.frame(0.3);
            assert!(rt.find(preview).is_some(), "{key} does not play");
        };
        rt.update(|s, _| s.sync_transform_views());
        rt.frame(0.05);
        assert!(rt.state.motion.active());
        hover(&mut rt, "layout-1", "layout-hover-preview");
        rt.click("motion-add");
        rt.click("motion-clip-0");
        hover(&mut rt, "timing-preview", "timing-playing");
        rt.click("timing-preset");
        rt.click("timing-preset-4");
        rt.click("timing-spring");
        assert!(rt.find("timing-bounce").is_some());
        rt.click("timing-hold");
        assert!(rt.find("timing-preview").is_none());
        rt.click("timing-ease");
        // Dragging a handle edits the curve itself.
        rt.frame(0.35);
        let (x, y) = rt.find("timing-handle-1").unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.frame(0.36);
        rt.pointer_move(x + 40.0, y - 40.0);
        rt.frame(0.37);
        rt.pointer_up(x + 40.0, y - 40.0);
        rt.frame(0.38);
        rt.click("motion-text-tab");
        rt.click("motion-text-add");
        rt.click("motion-animate");
        rt.click("text-effect-Fade");
        // The grouping samples loop by themselves, without a hover.
        assert!(rt.find("scope-Word").is_some());
    }

    #[test]
    fn motion_text_galleries_follow_selection_and_style_or_animate() {
        let mut rt = Runtime::new(
            test_state(),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("switch-motion");
        rt.click("motion-text-tab");
        assert!(rt.find("motion-text-empty").is_some());
        assert!(rt.find("transform-controls").is_some());
        rt.click("motion-text-add");
        assert!(rt.find("motion-fonts").is_some());
        rt.click("motion-animate");
        assert!(rt.find("motion-animations").is_some());
        rt.click("text-phase-1");
        assert!(rt.find("text-effect-Wave").is_some());
        rt.click("motion-canvas-tab");
        assert!(rt.find("motion-animations").is_none());
        assert!(rt.find("transform-controls").is_some());
        rt.click("motion-text-tab");
        assert!(rt.find("motion-animations").is_some());
        rt.click("motion-style");
        assert!(rt.find("motion-fonts").is_some());
        rt.click("motion-tab");
        assert!(rt.find("motion-layers").is_some());
        assert!(rt.find("transform-controls").is_some());
    }

    #[test]
    fn toolbar_and_panel_controls_change_editor_state() {
        let state = test_state();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("tool-pen");
        assert_eq!(rt.state.active_tool(), Tool::Pen);
        rt.click("tool-select");
        assert_eq!(rt.state.active_tool(), Tool::Select);
        rt.click("zoom-plus");
        assert!(rt.state.zoom > 1.0);
        rt.click("zoom-reset");
        assert_eq!(rt.state.zoom, 1.0);
        rt.click("background-color");
        assert!(rt.find("fill-popover").is_some());
        rt.click("fill-square");
        assert!(rt.state.background_is_color());
        rt.click("background-none");
        assert!(rt.state.background_is_none());
        rt.click("tab-tilt");
        assert_eq!(rt.state.transform_tab(), TransformTab::Tilt);
        rt.click("tab-zoom");
        assert_eq!(rt.state.transform_tab(), TransformTab::Zoom);
    }

    #[test]
    fn a_finished_render_wakes_the_window() {
        let mut state = test_state_sized(400, 300);
        let renderer = render::Renderer::new();
        let (sender, woken) = std::sync::mpsc::channel();
        renderer.set_waker(std::sync::Arc::new(move || {
            let _ = sender.send(());
        }));
        state.renderer = Some(renderer);
        state.refresh_preview();
        woken
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the worker never woke the window");
    }

    #[test]
    fn the_fill_popovers_write_the_background() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        let fill =
            |state: &RuneImageEditorState| state.editor.as_ref().unwrap().background_style.clone();
        rt.frame(0.0);
        rt.click("background-color");
        // Opening the popover changes nothing until a value is picked.
        assert!(rt.state.background_is_none());
        rt.click("fill-square");
        assert!(matches!(fill(&rt.state), BackgroundStyle::PlainColor(_)));
        rt.click("fill-tab-gradient");
        let points = |state: &RuneImageEditorState| match fill(state) {
            BackgroundStyle::Gradient(gradient) => gradient.stops.len(),
            other => panic!("expected a gradient, got {other:?}"),
        };
        assert_eq!(points(&rt.state), 2);
        rt.click("gradient-add");
        assert_eq!(points(&rt.state), 3);
        rt.click("gradient-remove");
        assert_eq!(points(&rt.state), 2);
        rt.click("background-image");
        assert!(rt.find("fill-choose-image").is_some());
        rt.click("background-image");
        assert!(rt.find("fill-popover").is_none());
    }

    #[test]
    fn motion_text_samples_from_the_rainbow_popover_without_changing_the_background() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let before = rt.state.editor.as_ref().unwrap().background_style.clone();
        rt.click("switch-motion");
        rt.click("motion-text-tab");
        rt.click("motion-text-add");
        assert!(rt.find("motion-color-spectrum").is_some());
        assert!(rt.find("fill-eyedropper").is_none());
        rt.click("motion-custom-color");
        assert!(rt.find("color-picker").is_none());
        let (cx, cy) = rt.find("motion-custom-color").unwrap();
        let (px, py) = rt.find("motion-color-popover").unwrap();
        assert!(px < cx && cx - px < 180.0 && (py - cy).abs() < 120.0);
        rt.click("fill-eyedropper");
        assert!(rt.find("motion-color-popover").is_none());
        let (x, y, w, h) = rt.state.image_rect().unwrap();
        let (x, y) = (theme::SIDEBAR_WIDTH + x + w * 0.5, y + h * 0.5);
        rt.pointer_move(x, y);
        rt.frame(0.016);
        assert!(rt.find("eyedropper-loupe").is_some());
        rt.pointer_down(x, y);
        rt.frame(0.032);
        rt.pointer_up(x, y);
        rt.frame(0.048);
        assert!(rt.find("motion-color-popover").is_some());
        let c = rt.state.motion.text_color().unwrap();
        assert_eq!((c.r, c.g, c.b), (1.0, 0.0, 0.0));
        assert_eq!(rt.state.editor.as_ref().unwrap().background_style, before);
    }

    #[test]
    fn the_eyedropper_hides_the_popover_and_names_what_it_is_over() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("background-color");
        rt.click("fill-eyedropper");
        assert!(rt.find("fill-popover").is_none());
        let (x, y, width, height) = rt.state.image_rect().unwrap();
        let (x, y) = (x + width * 0.5, y + height * 0.5);
        rt.pointer_move(theme::SIDEBAR_WIDTH + x, y);
        rt.frame(0.016);
        assert!(rt.find("eyedropper-loupe").is_some());
        assert_eq!(rt.state.sampled(), Some(((255, 0, 0), "Red")));
        let (wx, wy) = (theme::SIDEBAR_WIDTH + x, y);
        rt.pointer_down(wx, wy);
        rt.frame(0.024);
        rt.pointer_up(wx, wy);
        rt.frame(0.032);
        assert!(rt.find("fill-popover").is_some());
        assert!(rt.find("eyedropper-loupe").is_none());
        assert!(rt.state.background_is_color());
    }

    #[test]
    fn the_obfuscate_slider_redraws_the_region_before_release() {
        let mut state = canvas_state(Tool::Obfuscate);
        // A picture with detail for the pixelation to change.
        let editor = state.editor.as_mut().unwrap();
        let detail = RgbaImage::from_fn(400, 300, |x, y| {
            image::Rgba([(x * 37 % 251) as u8, (y * 53 % 241) as u8, 0, 255])
        });
        editor.base_image = std::sync::Arc::new(detail);
        editor.working_image = editor.base_image.clone();
        drag(&mut state, (0.2, 0.2), (0.7, 0.7));
        let committed = state.editor.as_ref().unwrap().working_image.clone();
        let before = state.pixels.to_rgba().unwrap().2;
        state.set_tool_intensity(1.0);
        assert!(state.poll_preview(10.0));
        assert_ne!(state.pixels.to_rgba().unwrap().2, before, "no live redraw");
        // The committed picture only changes on release.
        assert!(std::sync::Arc::ptr_eq(
            &committed,
            &state.editor.as_ref().unwrap().working_image
        ));
        state.commit_intensity();
        assert_ne!(
            committed.as_raw(),
            state.editor.as_ref().unwrap().working_image.as_raw()
        );
    }

    #[test]
    fn stacked_layers_match_the_exported_picture() {
        use crate::capture::editor::types::{CropAspectRatio, FrameStyle};
        let mut checked = 0;
        for style in FrameStyle::ALL {
            let mut editor = EditorState::new(RgbaImage::from_fn(200, 150, |x, y| {
                image::Rgba([(x % 200) as u8, (y % 150) as u8, 90, 255])
            }));
            editor.frame_style = style;
            let spec = style.spec();
            editor.border_thickness = spec.border_thickness;
            editor.border_color = spec.border_color;
            editor.background_style = BackgroundStyle::Gradient(Default::default());
            editor.background_aspect_ratio = CropAspectRatio::Square;
            editor.background_padding = 30.0;
            editor.background_corner_radius = 20.0;
            editor.background_noise = 0.4;
            editor.shadow_opacity = 0.6;
            editor.shadow_blur = 24.0;
            editor.shadow_offset_y = 10.0;
            if !editor.layerable() {
                continue;
            }
            let full = editor.render_final_image().unwrap();
            let mut stacked = editor.render_backdrop().unwrap();
            let top = editor.export_snapshot()().into_foreground().unwrap();
            assert_eq!(stacked.dimensions(), top.dimensions(), "{style:?}");
            assert_eq!(stacked.dimensions(), full.dimensions(), "{style:?}");
            image::imageops::overlay(&mut stacked, &top, 0, 0);
            let worst = stacked
                .as_raw()
                .iter()
                .zip(full.as_raw())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 3, "{style:?} differs by {worst}");
            checked += 1;
        }
        assert!(checked >= 6, "only {checked} frame styles can be layered");
    }

    #[test]
    fn a_new_fill_shows_before_the_card_is_recomposed() {
        let mut state = test_state_sized(400, 300);
        state.set_background_style(BackgroundStyle::PlainColor(DrawColor::new(
            1.0, 0.0, 0.0, 1.0,
        )));
        assert!(state.poll_preview(10.0));
        assert!(state.layered);
        // The next colour is on screen at once, with no render in between.
        state.set_background_style(BackgroundStyle::PlainColor(DrawColor::new(
            0.0, 0.0, 1.0, 1.0,
        )));
        assert_eq!(state.backdrop.to_rgba().unwrap().2, vec![0, 0, 255, 255]);
        state.set_background_style(BackgroundStyle::None);
        assert!(state.poll_preview(20.0));
        assert!(!state.layered);
    }

    #[test]
    fn annotations_outside_the_screenshot_are_exported() {
        use crate::capture::editor::types::CropAspectRatio;
        for tool in [Tool::Line, Tool::Box, Tool::Pen] {
            let mut state = test_state_sized(400, 300);
            state.editor.as_mut().unwrap().background_aspect_ratio = CropAspectRatio::Square;
            state.refresh_preview();
            state.canvas_size = [1000.0, 700.0];
            state.select_tool(tool);
            state.editor.as_mut().unwrap().selected_color = DrawColor::new(0.0, 1.0, 0.0, 1.0);
            let (x, y, width, height) = state.image_rect().unwrap();
            // Both ends sit in the empty band above the picture.
            state.pointer_down(x + width * 0.2, y + height * 0.03, 1, false);
            state.pointer_move(x + width * 0.8, y + height * 0.08, false);
            state.pointer_up(x + width * 0.8, y + height * 0.08, false);
            let editor = state.editor.as_ref().unwrap();
            let layout = editor.background_layout_for(&editor.working_image);
            let image = editor.render_final_image().unwrap();
            let top = layout.image_rect.y as u32;
            let green = image
                .enumerate_pixels()
                .filter(|(_, y, p)| *y + 4 < top && p[1] > 150 && p[0] < 100 && p[3] > 150)
                .count();
            assert!(green > 0, "{tool:?} is missing from the export");
        }
    }

    #[test]
    fn the_render_worker_delivers_a_screen_sized_preview() {
        let mut state = test_state_sized(3200, 2000);
        state.renderer = Some(render::Renderer::new());
        state.pixels = Pixels::new();
        state.refresh_preview();
        let started = std::time::Instant::now();
        let mut now = 0.0;
        while state
            .renderer
            .as_ref()
            .is_some_and(|renderer| renderer.busy)
        {
            assert!(started.elapsed().as_secs() < 60, "render worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(10));
            now += 1.0;
            state.poll_preview(now);
        }
        let (width, height, _) = state.pixels.to_rgba().unwrap();
        assert!(width <= 1600 && height <= 1600);
        // The canvas still measures the picture at its full size.
        assert_eq!(state.preview_size, (3200.0, 2000.0));
    }

    #[test]
    fn the_worker_draws_played_frames_whole() {
        let mut state = test_state_sized(400, 300);
        state.renderer = Some(render::Renderer::new());
        state.pixels = Pixels::new();
        let mut tx = rune::Tx::default();
        state.switch_mode(&mut tx);
        state.toggle_playback(&mut tx);
        state.poll_preview(1.0);
        let started = std::time::Instant::now();
        while state.pixels.to_rgba().is_none() {
            assert!(started.elapsed().as_secs() < 60, "render worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(5));
            state.receive_renders();
        }
        // Nothing is drawn over a played frame on the UI thread.
        assert!(state.paint_overlay().is_none());
    }

    /// A state with a 400x300 picture and no frame ratio, so view points map
    /// plainly onto it.
    fn canvas_state(tool: Tool) -> RuneImageEditorState {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        state.select_tool(tool);
        state
    }

    fn at(state: &RuneImageEditorState, fx: f32, fy: f32) -> (f32, f32) {
        let (x, y, width, height) = state.image_rect().unwrap();
        (x + width * fx, y + height * fy)
    }

    fn drag(state: &mut RuneImageEditorState, from: (f32, f32), to: (f32, f32)) {
        let (x, y) = at(state, from.0, from.1);
        state.pointer_down(x, y, 1, false);
        let (x, y) = at(state, to.0, to.1);
        state.pointer_move(x, y, false);
        state.pointer_up(x, y, false);
    }

    fn actions(state: &RuneImageEditorState) -> &[AnnotationAction] {
        &state.editor.as_ref().unwrap().actions
    }

    #[test]
    fn dragging_draws_the_armed_tool_and_shows_it_while_drawing() {
        let mut state = canvas_state(Tool::Obfuscate);
        let (x, y) = at(&state, 0.2, 0.2);
        state.pointer_down(x, y, 1, false);
        let (x, y) = at(&state, 0.6, 0.5);
        state.pointer_move(x, y, false);
        assert!(matches!(
            state.editor.as_ref().unwrap().draft_action(),
            Some(AnnotationAction::Obfuscate { .. })
        ));
        state.pointer_up(x, y, false);
        assert_eq!(actions(&state).len(), 1);
    }

    #[test]
    fn a_posed_still_is_drawn_on_where_the_pointer_is() {
        use crate::capture::editor::image_transform::StaticImageTransform;
        use crate::capture::editor::types::Point;
        let mut state = canvas_state(Tool::Box);
        let pose = StaticImageTransform {
            zoom: 1.3,
            roll: 8.0,
            ..StaticImageTransform::default()
        };
        assert!(state
            .editor
            .as_mut()
            .unwrap()
            .set_static_image_transform(pose));
        assert!(state.pose_active());
        state.render_preview(None);
        // Posing opens the Background panel; picking a tool comes after.
        state.select_tool(Tool::Box);
        let t = state
            .view_transform()
            .expect("a posed still takes the pointer");
        let (from, to) = (Point { x: 100.0, y: 80.0 }, Point { x: 260.0, y: 200.0 });
        let (a, b) = (t.image_to_view(from), t.image_to_view(to));
        state.pointer_down(a.x as f32, a.y as f32, 1, false);
        state.pointer_move(b.x as f32, b.y as f32, false);
        state.pointer_up(b.x as f32, b.y as f32, false);
        match actions(&state) {
            [AnnotationAction::Box { rect, .. }] => {
                assert!(
                    (rect.x - 100).abs() <= 2 && (rect.y - 80).abs() <= 2,
                    "{rect:?}"
                );
                assert!((rect.width - 160).abs() <= 3 && (rect.height - 120).abs() <= 3);
            }
            other => panic!("expected one box, got {other:?}"),
        }
        // Text goes on the posed card too.
        state.select_tool(Tool::Text);
        let at = t.image_to_view(Point { x: 200.0, y: 250.0 });
        state.pointer_down(at.x as f32, at.y as f32, 1, false);
        state.pointer_up(at.x as f32, at.y as f32, false);
        assert!(state.text_edit_active());
        assert!(state.text_key(&Key::Text("Hi".into()), Mods::default()));
        state.commit_text_edit();
        assert_eq!(actions(&state).len(), 2);
    }

    #[test]
    fn a_tilted_still_maps_the_pointer_onto_the_exported_card_and_draws_live() {
        use crate::capture::editor::image_transform::StaticImageTransform;
        use crate::capture::editor::types::{BackgroundStyle, DrawColor, Point};
        let mut state = canvas_state(Tool::Box);
        let editor = state.editor.as_mut().unwrap();
        editor.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.0, 0.0, 1.0, 1.0));
        editor.background_padding = 40.0;
        editor.shadow_opacity = 0.0;
        assert!(editor.set_static_image_transform(StaticImageTransform {
            pitch: 18.0,
            yaw: -22.0,
            roll: 6.0,
            ..StaticImageTransform::default()
        }));
        state.render_preview(None);
        let picture = state.editor.as_ref().unwrap().render_final_image().unwrap();
        let t = state.view_transform().unwrap();
        let (x, y, width, _) = state.image_rect().unwrap();
        let scale = f64::from(picture.width()) / f64::from(width);
        // Just inside each corner of the card is picture, just outside is fill.
        for (at, inside) in [
            ((4.0, 150.0), true),
            ((396.0, 150.0), true),
            ((200.0, 4.0), true),
            ((200.0, 296.0), true),
            ((-5.0, 150.0), false),
            ((405.0, 150.0), false),
            ((200.0, -5.0), false),
            ((200.0, 305.0), false),
        ] {
            let view = t.image_to_view(Point { x: at.0, y: at.1 });
            let pixel = picture.get_pixel(
                ((view.x - f64::from(x)) * scale) as u32,
                ((view.y - f64::from(y)) * scale) as u32,
            );
            assert_eq!(pixel[0] > 128, inside, "{at:?} {pixel:?}");
        }
        // The stroke shows on the overlay while the button is still down.
        state.select_tool(Tool::Box);
        let (from, to) = (Point { x: 100.0, y: 80.0 }, Point { x: 260.0, y: 200.0 });
        let (a, b) = (t.image_to_view(from), t.image_to_view(to));
        state.pointer_down(a.x as f32, a.y as f32, 1, false);
        state.pointer_move(b.x as f32, b.y as f32, false);
        let edge = t.image_to_view(Point { x: 180.0, y: 80.0 });
        let overlay = state.overlay_image().expect("an overlay");
        let drawn = (-4..=4)
            .any(|dy| overlay.get_pixel(edge.x as u32, (edge.y + f64::from(dy)) as u32)[3] > 128);
        assert!(drawn, "nothing under the pointer while dragging");
    }

    #[test]
    fn a_band_style_reaches_the_export_and_the_posed_card() {
        use crate::capture::editor::types::FrameStyle;
        let mut state = test_state_sized(800, 500);
        state.editor.as_mut().unwrap().background_style =
            BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
        for style in [FrameStyle::LightInset, FrameStyle::DarkInset] {
            state.set_frame_style(style);
            let editor = state.editor.as_ref().unwrap();
            let image = editor.render_final_image().unwrap();
            let card = editor
                .background_layout_for(&editor.working_image)
                .image_rect;
            let y = (card.y + card.height / 2.0) as u32;
            let edge = image.get_pixel(card.x as u32 + 6, y).0;
            assert_ne!(edge, [255, 0, 0, 255], "{style:?} missing from the export");
            let posed = editor.to_motion_card_image().unwrap();
            assert_ne!(
                posed.get_pixel(6, 250).0,
                [255, 0, 0, 255],
                "{style:?} posed"
            );
            assert_eq!(posed.get_pixel(400, 250).0, [255, 0, 0, 255]);
        }
    }

    #[test]
    fn glass_and_metal_go_round_the_picture_not_over_it() {
        use crate::capture::editor::types::FrameStyle;
        let mut state = test_state_sized(800, 500);
        state.editor.as_mut().unwrap().background_style =
            BackgroundStyle::PlainColor(DrawColor::new(0.0, 0.5, 0.0, 1.0));
        let render = |state: &RuneImageEditorState| {
            let editor = state.editor.as_ref().unwrap();
            let image = editor.render_final_image().unwrap();
            let card = editor
                .background_layout_for(&editor.working_image)
                .image_rect;
            let unit = editor.frame_style.spec().border_thickness * 2.0;
            let y = (card.y + card.height / 2.0) as u32;
            (
                image.get_pixel(card.x as u32 + 2, y).0,
                image.get_pixel((card.x - unit / 2.0) as u32, y).0,
            )
        };
        for style in [FrameStyle::LiquidGlass, FrameStyle::LiquidMetal] {
            state.set_frame_style(style);
            let (inside, outside) = render(&state);
            assert_eq!(inside, [255, 0, 0, 255], "{style:?} covers the picture");
            assert_ne!(outside, [0, 127, 0, 255], "{style:?} is missing");
        }
        state.set_frame_tint(DrawColor::new(0.1, 0.2, 1.0, 1.0));
        let (_, blue) = render(&state);
        assert!(
            blue[2] > blue[0],
            "the tint did not reach the band: {blue:?}"
        );
    }

    #[test]
    fn liquid_metal_opens_its_colour_panel_and_keeps_the_chosen_tint() {
        use crate::capture::editor::types::FrameStyle;
        let mut state = test_state_sized(400, 300);
        state.select_tool(Tool::Background);
        state.pick_frame_style(FrameStyle::LiquidMetal);
        assert!(state.open_fill_kind() == Some(fill::FillKind::Frame));
        let blue = DrawColor::new(0.2, 0.4, 1.0, 1.0);
        let fill = state.editor.as_ref().unwrap().background_style.clone();
        state.choose_fill_color(blue);
        let editor = state.editor.as_ref().unwrap();
        assert_eq!(editor.border_color, blue);
        assert_eq!(editor.background_style, fill, "the wallpaper stays");
        state.pick_frame_style(FrameStyle::LiquidMetal);
        assert_eq!(state.frame_tint(), blue);
    }

    #[test]
    fn annotations_wait_for_the_tilted_picture_before_they_move() {
        use crate::capture::editor::image_transform::StaticImageTransform;
        use crate::capture::editor::types::Point;
        let mut state = canvas_state(Tool::Box);
        drag(&mut state, (0.2, 0.2), (0.6, 0.6));
        let corner = Point { x: 80.0, y: 60.0 };
        let level = state.view_transform().unwrap().image_to_view(corner);
        assert!(state
            .editor
            .as_mut()
            .unwrap()
            .set_static_image_transform(StaticImageTransform {
                yaw: 30.0,
                ..StaticImageTransform::default()
            }));
        // The tilted picture is still on its way.
        let waiting = state.view_transform().unwrap().image_to_view(corner);
        assert_eq!((waiting.x, waiting.y), (level.x, level.y));
        state.render_preview(None);
        let tilted = state.view_transform().unwrap().image_to_view(corner);
        assert!((tilted.x - level.x).hypot(tilted.y - level.y) > 5.0);
    }

    #[test]
    fn chrome_takes_on_the_colour_of_what_is_around_it() {
        use crate::capture::editor::types::{BackgroundStyle, DrawColor, FrameStyle};
        // The band's colour halfway down the left side, over a fill.
        let band = |fill: DrawColor| {
            let mut state = test_state_sized(400, 300);
            state.editor.as_mut().unwrap().background_style = BackgroundStyle::PlainColor(fill);
            state.set_frame_style(FrameStyle::LiquidMetal);
            let editor = state.editor.as_ref().unwrap();
            let image = editor.render_final_image().unwrap();
            let card = editor
                .background_layout_for(&editor.working_image)
                .image_rect;
            image
                .get_pixel((card.x - 1.5) as u32, (card.y + card.height / 2.0) as u32)
                .0
        };
        let red = band(DrawColor::new(1.0, 0.1, 0.1, 1.0));
        let blue = band(DrawColor::new(0.1, 0.1, 1.0, 1.0));
        assert!(
            i32::from(red[0]) - i32::from(red[2]) > i32::from(blue[0]) - i32::from(blue[2]) + 20,
            "{red:?} {blue:?}"
        );
    }

    #[test]
    fn every_offered_frame_is_the_same_width() {
        use crate::capture::editor::types::{FrameStyle, FRAME_WIDTH};
        for style in FrameStyle::OFFERED {
            if style == FrameStyle::Default {
                continue;
            }
            let spec = style.spec();
            let rim = spec.outer1.map_or(0.0, |outer| outer.thickness);
            assert_eq!(spec.border_thickness + rim, FRAME_WIDTH, "{style:?}");
        }
    }

    #[test]
    fn titles_move_the_card_and_leave_a_glass_frames_backdrop() {
        use crate::capture::editor::types::{BackgroundStyle, DrawColor, FrameStyle};
        let mut state = test_state_sized(400, 300);
        let editor = state.editor.as_mut().unwrap();
        editor.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.0, 0.0, 1.0, 1.0));
        editor.background_padding = 40.0;
        state.set_frame_style(FrameStyle::LiquidGlass);
        state.renderer = Some(render::Renderer::new());
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("switch-motion");
        rt.frame(0.016);
        rt.click("timeline-add-Titles");
        let mut now = 1.0;
        for _ in 0..600 {
            rt.update(|s, tx| {
                poll(s, now, tx);
            });
            now += 0.05;
            std::thread::sleep(std::time::Duration::from_millis(20));
            let settled = !rt.state.preview_dirty
                && rt
                    .state
                    .renderer
                    .as_ref()
                    .is_some_and(|renderer| !renderer.busy);
            if settled && now > 3.0 {
                break;
            }
        }
        assert!(!rt.state.layered, "glass is one picture with its backdrop");
        let shift = rt.state.motion.card_shift(rt.state.title_scene()).unwrap();
        assert!(
            shift.x > 20.0,
            "a title on the left moves the card right: {shift:?}"
        );
        // The backdrop still reaches the left edge, where the title stands,
        // and the card is further right inside the picture.
        let card = rt.state.editor.as_ref().map(|editor| {
            let layout = editor.background_layout_for(&editor.working_image);
            (layout.image_rect.x / layout.canvas_width) as f32
        });
        rt.state
            .pixels
            .with_rgba(|width, height, rgba| {
                let row = (height / 2 * width) as usize;
                let at = |x: usize| &rgba[(row + x) * 4..(row + x) * 4 + 4];
                assert_eq!(at(2), [0, 0, 255, 255]);
                let first = (0..width as usize).find(|&x| at(x)[0] > 200).unwrap();
                let moved = first as f32 / width as f32 - card.unwrap();
                assert!(moved > 0.05, "the card stayed at {first} of {width}");
            })
            .unwrap();
        // The picture itself is not slid, or its backdrop would slide too.
        assert_eq!(rt.find("image"), rt.find("card-frame"));
        // No letter of the title lies on the card: every white pixel of the
        // overlay is left of where the card begins on screen.
        let (x, _, w, _) = rt.state.image_rect().unwrap();
        let card_left = rt
            .state
            .pixels
            .with_rgba(|width, height, rgba| {
                let row = (height / 2 * width) as usize;
                let first = (0..width as usize)
                    .find(|&c| rgba[(row + c) * 4] > 200)
                    .unwrap();
                x + first as f32 / width as f32 * w
            })
            .unwrap();
        let overlay = rt.state.overlay_image().unwrap();
        let title_right = overlay
            .enumerate_pixels()
            .filter(|(_, _, p)| p.0.iter().all(|&v| v > 240))
            .map(|(x, _, _)| x)
            .max()
            .expect("the title is drawn");
        assert!(
            (title_right as f32) < card_left - 4.0,
            "title to {title_right}, card from {card_left}"
        );
    }

    #[test]
    fn the_metal_colour_popover_opens_beside_its_swatches() {
        use crate::capture::editor::types::FrameStyle;
        let mut state = test_state_sized(400, 300);
        state.select_tool(Tool::Background);
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("appearance-toggle-style");
        rt.frame(0.05);
        rt.click("frame-style-liquid metal");
        rt.frame(0.1);
        rt.frame(0.2);
        let (row_x, row_y) = rt.find("metal-row").expect("the ready metals");
        let (x, y) = rt.find("fill-popover").expect("the colour popover");
        assert!(x > row_x + 100.0, "{x} beside {row_x}");
        assert!((y - row_y).abs() < 260.0, "{y} level with {row_y}");
        assert!(rt.find("fill-tabs").is_none(), "a metal has no gradient");
        rt.click("Gold");
        rt.frame(0.3);
        assert!(rt.find("fill-popover").is_some());
        assert!(rt.state.frame_tint().r > 0.9 && rt.state.frame_tint().b < 0.5);
    }

    #[test]
    fn the_offset_sheet_shows_past_its_border() {
        use crate::capture::editor::types::FrameStyle;
        for (width, height) in [(400, 300), (1920, 1080), (3000, 1800)] {
            let mut state = test_state_sized(width, height);
            state.editor.as_mut().unwrap().background_style =
                BackgroundStyle::PlainColor(DrawColor::new(1.0, 1.0, 1.0, 1.0));
            state.set_frame_style(FrameStyle::Retro);
            let editor = state.editor.as_ref().unwrap();
            let image = editor.render_final_image().unwrap();
            let layout = editor.background_layout_for(&editor.working_image);
            let unit = layout.scale_factor * layout.draw_scale;
            let card = layout.image_rect;
            // Past the border's own edge, on the sheet's side only.
            let past = card.x + card.width + 5.5 * unit;
            let middle = (card.y + card.height / 2.0) as u32;
            let sheet = image.get_pixel(past as u32, middle);
            let other_side = image.get_pixel((card.x - 5.5 * unit) as u32, middle);
            assert!(sheet[0] < 60, "{width}: no sheet {sheet:?}");
            assert!(
                other_side[0] > 200,
                "{width}: sheet on both sides {other_side:?}"
            );
        }
    }

    #[test]
    fn a_curved_arrow_bends_by_its_middle_handle() {
        let mut state = canvas_state(Tool::Arrow);
        state.editor.as_mut().unwrap().arrow_style =
            crate::capture::editor::types::ArrowStyle::Curved;
        drag(&mut state, (0.2, 0.5), (0.8, 0.5));
        assert_eq!(actions(&state).len(), 1);
        // Pressing the arrow selects it, then the middle handle pulls it.
        let (x, y) = at(&state, 0.35, 0.5);
        state.pointer_down(x, y, 1, false);
        state.pointer_up(x, y, false);
        drag(&mut state, (0.5, 0.5), (0.5, 0.2));
        match &actions(&state)[0] {
            AnnotationAction::Arrow {
                control_points: Some(points),
                ..
            } => assert!(points[1].y < 120.0, "{points:?}"),
            other => panic!("expected a bent arrow, got {other:?}"),
        }
    }

    fn click(state: &mut RuneImageEditorState, fx: f32, fy: f32, clicks: u32) {
        let (x, y) = at(state, fx, fy);
        state.pointer_down(x, y, clicks, false);
        state.pointer_up(x, y, false);
    }

    fn press(state: &mut RuneImageEditorState, key: Key, mods: Mods) {
        assert!(state.text_key(&key, mods), "{key:?}");
    }

    fn type_text(state: &mut RuneImageEditorState, text: &str) {
        press(state, Key::Text(text.into()), Mods::default());
    }

    const CTRL: Mods = Mods {
        shift: false,
        cmd: true,
        alt: false,
        ctrl: true,
        logo: false,
    };

    fn written(state: &RuneImageEditorState, index: usize) -> &str {
        match &actions(state)[index] {
            AnnotationAction::Text { text, .. } => text,
            other => panic!("expected text, got {other:?}"),
        }
    }

    fn block(
        state: &RuneImageEditorState,
        index: usize,
    ) -> crate::capture::editor::render::TextBlock {
        state.editor.as_ref().unwrap().text_block(index).unwrap()
    }

    /// Where a point of the picture is on screen.
    fn on_screen(state: &RuneImageEditorState, x: f64, y: f64) -> (f32, f32) {
        let at = state
            .view_transform()
            .unwrap()
            .image_to_view(crate::capture::editor::types::Point { x, y });
        (at.x as f32, at.y as f32)
    }

    fn drag_points(state: &mut RuneImageEditorState, from: (f32, f32), to: (f32, f32)) {
        state.pointer_down(from.0, from.1, 1, false);
        state.pointer_move(to.0, to.1, false);
        state.pointer_up(to.0, to.1, false);
    }

    #[test]
    fn escape_keeps_typed_text_and_one_undo_takes_the_block_back() {
        let mut state = canvas_state(Tool::Text);
        click(&mut state, 0.2, 0.3, 1);
        assert!(state.text_edit_active());
        type_text(&mut state, "godwin");
        press(&mut state, Key::Enter, Mods::default());
        type_text(&mut state, "mayodi");
        press(&mut state, Key::Escape, Mods::default());
        assert!(!state.text_edit_active());
        assert_eq!(written(&state, 0), "godwin\nmayodi");
        state.undo();
        assert!(actions(&state).is_empty());
        state.redo();
        assert_eq!(written(&state, 0), "godwin\nmayodi");

        // A block nothing was typed into leaves no trace and no undo step.
        click(&mut state, 0.2, 0.8, 1);
        click(&mut state, 0.7, 0.8, 1);
        assert!(!state.text_edit_active());
        assert_eq!(actions(&state).len(), 1);
        state.undo();
        assert!(actions(&state).is_empty());
    }

    #[test]
    fn the_selection_box_follows_the_letters_as_they_are_typed() {
        let mut state = canvas_state(Tool::Text);
        state.editor.as_mut().unwrap().text_font_family = "Monospace".into();
        click(&mut state, 0.1, 0.3, 1);
        let narrow = block(&state, 0).frame();
        type_text(&mut state, "godwin mayodi");
        let wide = block(&state, 0).frame();
        assert!(wide.w > narrow.w * 3.0, "{narrow:?} {wide:?}");
        assert_eq!(wide.h, narrow.h, "one line stays one line");
        state.commit_text_edit();
        // Closing the block moves nothing.
        assert_eq!(block(&state, 0).frame(), wide);
    }

    #[test]
    fn an_auto_block_wraps_at_the_right_edge_of_the_picture() {
        let mut state = canvas_state(Tool::Text);
        click(&mut state, 0.6, 0.2, 1);
        type_text(
            &mut state,
            "a sentence far too long for what is left of the row",
        );
        let frame = block(&state, 0).frame();
        assert!(frame.right() <= 400.5, "{frame:?}");
        assert!(frame.h > 40.0, "{frame:?}");
    }

    #[test]
    fn clicking_a_block_edits_it_where_the_pointer_is() {
        let mut state = canvas_state(Tool::Text);
        click(&mut state, 0.1, 0.3, 1);
        type_text(&mut state, "AB");
        press(&mut state, Key::Escape, Mods::default());
        // Between the two letters.
        let (x, top, height) = block(&state, 0).caret(1);
        let (x, y) = on_screen(&state, x, top + height / 2.0);
        state.pointer_down(x, y, 1, false);
        state.pointer_up(x, y, false);
        assert!(state.text_edit_active());
        type_text(&mut state, "-");
        state.commit_text_edit();
        assert_eq!(written(&state, 0), "A-B");
        assert_eq!(actions(&state).len(), 1);
        state.undo();
        assert_eq!(written(&state, 0), "AB");
    }

    #[test]
    fn words_are_selected_copied_cut_and_restored() {
        let mut state = canvas_state(Tool::Text);
        click(&mut state, 0.1, 0.3, 1);
        type_text(&mut state, "hello");
        type_text(&mut state, " ");
        type_text(&mut state, "world");
        press(&mut state, Key::Command('a'), CTRL);
        press(&mut state, Key::Command('c'), CTRL);
        assert_eq!(state.clipboard_out.take().as_deref(), Some("hello world"));
        press(&mut state, Key::End, Mods::default());
        press(
            &mut state,
            Key::Left,
            Mods {
                shift: true,
                ..CTRL
            },
        );
        press(&mut state, Key::Command('x'), CTRL);
        assert_eq!(state.clipboard_out.take().as_deref(), Some("world"));
        assert_eq!(written(&state, 0), "hello ");
        press(&mut state, Key::Command('z'), CTRL);
        assert_eq!(written(&state, 0), "hello world");
        press(
            &mut state,
            Key::Command('z'),
            Mods {
                shift: true,
                ..CTRL
            },
        );
        assert_eq!(written(&state, 0), "hello ");
        press(&mut state, Key::Backspace, CTRL);
        assert_eq!(written(&state, 0), "");
    }

    #[test]
    fn a_dragged_box_fixes_the_width_and_its_handles_resize_and_scale() {
        use crate::capture::editor::types::TextShapeKind;
        let mut state = canvas_state(Tool::Text);
        // A callout's drag leads its pointer instead, so this one is a label.
        state
            .editor
            .as_mut()
            .unwrap()
            .set_text_shape(TextShapeKind::Label);
        drag(&mut state, (0.1, 0.2), (0.4, 0.2));
        type_text(&mut state, "one two three four five");
        let narrow = block(&state, 0).frame();
        assert!(narrow.w < 160.0 && narrow.h > 60.0, "{narrow:?}");
        state.commit_text_edit();

        // The right handle widens it and the lines reflow.
        let from = on_screen(&state, narrow.right(), narrow.y + narrow.h / 2.0);
        drag_points(&mut state, from, (from.0 + 400.0, from.1));
        let wide = block(&state, 0).frame();
        assert!(wide.w > narrow.w + 100.0 && wide.h < narrow.h, "{wide:?}");
        assert!((wide.x - narrow.x).abs() < 0.5);

        // The corner scales the letters from the top left.
        let size = |state: &RuneImageEditorState| match &actions(state)[0] {
            AnnotationAction::Text { font, .. } => font.size,
            _ => unreachable!(),
        };
        let before = size(&state);
        let from = on_screen(&state, wide.right(), wide.bottom());
        drag_points(&mut state, from, (from.0 + 80.0, from.1 + 30.0));
        let scaled = block(&state, 0).frame();
        assert!(size(&state) > before * 1.1);
        assert!((scaled.x - wide.x).abs() < 1.0 && (scaled.y - wide.y).abs() < 1.0);
        assert!((f64::from(state.text_size()) - size(&state)).abs() < 0.5);

        // Each drag is one undo step.
        state.undo();
        assert_eq!(size(&state), before);
        state.undo();
        assert_eq!(block(&state, 0).frame(), narrow);
    }

    #[test]
    fn dragging_a_block_moves_it_without_opening_it() {
        let mut state = canvas_state(Tool::Text);
        click(&mut state, 0.2, 0.3, 1);
        type_text(&mut state, "move me");
        state.commit_text_edit();
        let was = block(&state, 0).frame();
        let from = on_screen(&state, was.x + was.w / 2.0, was.y + was.h / 2.0);
        drag_points(&mut state, from, (from.0 + 100.0, from.1 + 60.0));
        let now = block(&state, 0).frame();
        assert!(!state.text_edit_active());
        assert!(now.x > was.x + 20.0 && now.y > was.y + 10.0, "{now:?}");
        state.undo();
        assert_eq!(block(&state, 0).frame(), was);
    }

    #[test]
    fn a_callout_is_dragged_from_what_it_points_at_and_its_tip_follows() {
        use crate::capture::editor::types::{TextShape, TextShapeKind};
        let mut state = canvas_state(Tool::Text);
        state
            .editor
            .as_mut()
            .unwrap()
            .set_text_shape(TextShapeKind::Callout);
        // Green on the picture's solid red, to find it in the export.
        state.apply_color(DrawColor::new(0.0, 1.0, 0.0, 1.0));
        drag(&mut state, (0.8, 0.8), (0.2, 0.3));
        type_text(&mut state, "Pointy note");
        state.commit_text_edit();
        let tip = |state: &RuneImageEditorState| match &actions(state)[0] {
            AnnotationAction::Text {
                shape: TextShape::Callout { tail },
                ..
            } => *tail,
            other => panic!("expected a callout, got {other:?}"),
        };
        assert!((tip(&state).x - 320.0).abs() < 2.0, "{:?}", tip(&state));
        assert!((tip(&state).y - 240.0).abs() < 2.0);

        let from = on_screen(&state, tip(&state).x, tip(&state).y);
        let to = on_screen(&state, 200.0, 280.0);
        drag_points(&mut state, from, to);
        assert!((tip(&state).x - 200.0).abs() < 2.0 && (tip(&state).y - 280.0).abs() < 2.0);

        // The pointer is painted into the export, below the block.
        let image = state.editor.as_ref().unwrap().render_final_image().unwrap();
        let below = block(&state, 0).frame().bottom() as u32 + 4;
        let painted = image
            .enumerate_pixels()
            .filter(|(_, y, p)| *y > below && p[0] < 100 && p[1] > 150)
            .count();
        assert!(painted > 100, "{painted}");
    }

    #[test]
    fn a_new_label_points_under_itself_until_its_tip_is_dragged() {
        use crate::capture::editor::types::TextShape;
        let mut state = canvas_state(Tool::Text);
        let tip = |state: &RuneImageEditorState| match &actions(state)[0] {
            AnnotationAction::Text {
                shape: TextShape::Callout { tail },
                ..
            } => *tail,
            other => panic!("expected a callout, got {other:?}"),
        };
        click(&mut state, 0.2, 0.3, 1);
        type_text(&mut state, "Hello");
        let below = tip(&state).y - block(&state, 0).frame().bottom();
        press(&mut state, Key::Enter, Mods::default());
        type_text(&mut state, "Guys");
        // The tip stays the same way under the taller block.
        assert!((tip(&state).y - block(&state, 0).frame().bottom() - below).abs() < 0.5);
        state.commit_text_edit();

        let from = on_screen(&state, tip(&state).x, tip(&state).y);
        let to = on_screen(&state, 300.0, 250.0);
        drag_points(&mut state, from, to);
        assert!((tip(&state).x - 300.0).abs() < 2.0 && (tip(&state).y - 250.0).abs() < 2.0);
        // Once dragged it points at that spot, whatever is typed.
        let target = tip(&state);
        click(&mut state, 0.9, 0.9, 1);
        let (x, top, height) = block(&state, 0).caret(0);
        let (x, y) = on_screen(&state, x + 1.0, top + height / 2.0);
        state.pointer_down(x, y, 1, false);
        state.pointer_up(x, y, false);
        type_text(&mut state, "Oh ");
        assert_eq!(tip(&state), target);
    }

    #[test]
    fn markers_carry_a_pointer_that_a_drag_aims() {
        let tail = |state: &RuneImageEditorState, index: usize| match &actions(state)[index] {
            AnnotationAction::Number { tail, position, .. } => (*position, *tail),
            other => panic!("expected a marker, got {other:?}"),
        };
        let mut state = canvas_state(Tool::Number);
        click(&mut state, 0.2, 0.3, 1);
        let (centre, tip) = tail(&state, 0);
        let tip = tip.expect("a new marker points");
        assert!(tip.x > centre.x && tip.y > centre.y);

        // Dragged from what it points at to where it sits.
        drag(&mut state, (0.7, 0.7), (0.5, 0.4));
        let (centre, tip) = tail(&state, 1);
        assert!((centre.x - 200.0).abs() < 2.0 && (centre.y - 120.0).abs() < 2.0);
        let tip = tip.unwrap();
        assert!((tip.x - 280.0).abs() < 2.0 && (tip.y - 210.0).abs() < 2.0);

        // The selected marker's tip drags, as one undo step.
        let from = on_screen(&state, tip.x, tip.y);
        let to = on_screen(&state, 100.0, 250.0);
        drag_points(&mut state, from, to);
        assert!((tail(&state, 1).1.unwrap().x - 100.0).abs() < 2.0);
        state.undo();
        assert!((tail(&state, 1).1.unwrap().x - 280.0).abs() < 2.0);

        // The toggle takes it off the selected marker and the ones after.
        click(&mut state, 0.5, 0.4, 1);
        assert!(state.editor.as_mut().unwrap().set_number_pointer(false));
        assert_eq!(tail(&state, 1).1, None);
        click(&mut state, 0.85, 0.2, 1);
        assert_eq!(tail(&state, 2).1, None);

        // The pointer is painted into the export.
        let image = state.editor.as_ref().unwrap().render_final_image().unwrap();
        let (centre, tip) = tail(&state, 0);
        let tip = tip.unwrap();
        let inside = image.get_pixel(
            ((centre.x + tip.x * 3.0) / 4.0) as u32,
            ((centre.y + tip.y * 3.0) / 4.0) as u32,
        );
        // The picture is solid red and the marker is not.
        assert!(inside[0] < 60, "{inside:?}");
    }

    #[test]
    fn styling_while_typing_belongs_to_the_same_undo_step() {
        use crate::capture::editor::types::{FontStyle, TextShape, TextShapeKind};
        let mut state = canvas_state(Tool::Text);
        click(&mut state, 0.2, 0.4, 1);
        type_text(&mut state, "note");
        state
            .editor
            .as_mut()
            .unwrap()
            .set_text_shape(TextShapeKind::Label);
        press(&mut state, Key::Command('b'), CTRL);
        state.set_text_size(32.0);
        state.apply_color(DrawColor::new(0.0, 0.0, 1.0, 1.0));
        type_text(&mut state, "!");
        state.commit_text_edit();
        match &actions(&state)[0] {
            AnnotationAction::Text {
                shape,
                font,
                color,
                text,
                ..
            } => {
                assert_eq!(*shape, TextShape::Label);
                assert_eq!(font.style, FontStyle::Bold);
                assert_eq!((color.b, color.r), (1.0, 0.0));
                assert_eq!(text, "note!");
            }
            other => panic!("expected text, got {other:?}"),
        }
        state.undo();
        assert!(actions(&state).is_empty());
    }

    #[test]
    fn a_selected_block_opens_with_enter_and_leaves_with_delete() {
        let mut state = canvas_state(Tool::Text);
        click(&mut state, 0.2, 0.3, 1);
        type_text(&mut state, "hi");
        press(&mut state, Key::Escape, Mods::default());
        assert!(state.handle_key(&Key::Enter, Mods::default()));
        assert!(state.text_edit_active());
        press(&mut state, Key::Escape, Mods::default());
        assert!(state.handle_key(&Key::Delete, Mods::default()));
        assert!(actions(&state).is_empty());
        state.undo();
        assert_eq!(written(&state, 0), "hi");
    }

    #[test]
    fn ctrl_v_pastes_into_the_open_text_box() {
        let spec = AppSpec {
            on_key: Some(on_key),
            ..AppSpec::without_init("ApexShot Editor", (DEFAULT_WIDTH, DEFAULT_HEIGHT), view)
        };
        let mut rt = App::new(spec)
            .with_state(canvas_state(Tool::Text))
            .headless_runtime((DEFAULT_WIDTH, DEFAULT_HEIGHT), Env::new(true, 1.0));
        let clipboard = rune::clipboard::memory();
        clipboard.set_text("two\r\nlines");
        rt.use_clipboard(&clipboard);
        rt.frame(0.0);
        rt.update(|s, _| {
            let (x, y) = at(s, 0.2, 0.3);
            s.pointer_down(x, y, 1, false);
            s.pointer_up(x, y, false);
        });
        rt.key(KeyEvent {
            key: Key::Command('v'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        for _ in 0..3 {
            rt.frame(0.1);
        }
        let editor = rt.state.editor.as_ref().unwrap();
        assert_eq!(editor.editing_text(), Some("two\nlines"));
    }

    #[test]
    fn an_input_method_composes_into_the_open_block() {
        let spec = AppSpec {
            on_key: Some(on_key),
            ..AppSpec::without_init("ApexShot Editor", (DEFAULT_WIDTH, DEFAULT_HEIGHT), view)
        };
        let mut rt = wired(App::new(spec).with_state(canvas_state(Tool::Text)))
            .headless_runtime((DEFAULT_WIDTH, DEFAULT_HEIGHT), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, _| {
            let (x, y) = at(s, 0.3, 0.5);
            s.pointer_down(x, y, 1, false);
            s.pointer_up(x, y, false);
        });
        rt.frame(0.1);
        rt.ime(rune::Ime::Preedit("tie".into(), Some((3, 3)), Vec::new()));
        rt.frame(0.2);
        rt.ime(rune::Ime::Preedit("tiế".into(), Some((5, 5)), Vec::new()));
        rt.frame(0.3);
        rt.ime(rune::Ime::Preedit(String::new(), None, Vec::new()));
        rt.ime(rune::Ime::Commit("tiếng".into()));
        rt.frame(0.4);
        let editor = rt.state.editor.as_ref().unwrap();
        assert_eq!(editor.editing_text(), Some("tiếng"));

        // What is still composing when the block closes is kept.
        rt.ime(rune::Ime::Preedit(" Việt".into(), None, Vec::new()));
        rt.frame(0.5);
        rt.update(|s, _| s.commit_text_edit());
        assert!(matches!(
            &actions(&rt.state)[0],
            AnnotationAction::Text { text, .. } if text == "tiếng Việt"
        ));
    }

    #[test]
    fn keys_keep_typing_after_a_toolbar_button_is_used() {
        let spec = AppSpec {
            on_key: Some(on_key),
            ..AppSpec::without_init("ApexShot Editor", (DEFAULT_WIDTH, DEFAULT_HEIGHT), view)
        };
        let mut rt = wired(App::new(spec).with_state(canvas_state(Tool::Text)))
            .headless_runtime((DEFAULT_WIDTH, DEFAULT_HEIGHT), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, _| {
            let (x, y) = at(s, 0.3, 0.5);
            s.pointer_down(x, y, 1, false);
            s.pointer_up(x, y, false);
            assert!(s.text_key(&Key::Text("a".into()), Mods::default()));
        });
        rt.frame(0.1);
        rt.click("option-text-bold");
        rt.frame(0.2);
        for key in [Key::Text(" ".into()), Key::Enter, Key::Text("b".into())] {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.frame(0.3);
        }
        let editor = rt.state.editor.as_ref().unwrap();
        assert_eq!(editor.editing_text(), Some("a \nb"));
    }

    #[test]
    fn numbers_are_placed_and_reselected() {
        let mut state = canvas_state(Tool::Number);
        for (fx, fy) in [(0.25, 0.3), (0.75, 0.7), (0.25, 0.3)] {
            let (x, y) = at(&state, fx, fy);
            state.pointer_down(x, y, 1, false);
            state.pointer_up(x, y, false);
        }
        assert_eq!(actions(&state).len(), 2);
        assert_eq!(
            state.editor.as_ref().unwrap().selected_action_index,
            Some(0)
        );
    }

    #[test]
    fn a_crop_drag_applies_to_the_picture() {
        let mut state = canvas_state(Tool::Crop);
        drag(&mut state, (0.0, 0.0), (0.5, 0.5));
        assert!(state.can_apply_crop());
        state.apply_crop();
        let (width, height) = state.editor.as_ref().unwrap().base_image.dimensions();
        assert!(width < 400 && height < 300);
    }

    #[test]
    fn the_pointer_follows_the_tool_and_what_is_under_it() {
        let mut state = canvas_state(Tool::Box);
        let (x, y) = at(&state, 0.5, 0.5);
        state.hover(x, y);
        assert_eq!(state.cursor, Cursor::Crosshair);
        drag(&mut state, (0.3, 0.3), (0.7, 0.7));
        let (x, y) = at(&state, 0.7, 0.7);
        state.hover(x, y);
        assert_eq!(state.cursor, Cursor::ResizeNwse);
        state.select_tool(Tool::Text);
        let (x, y) = at(&state, 0.1, 0.1);
        state.hover(x, y);
        assert_eq!(state.cursor, Cursor::Text);
        state.select_tool(Tool::Pen);
        state.refresh_cursor();
        assert!(matches!(state.cursor, Cursor::Image(_)));
    }

    #[test]
    fn the_custom_colour_panel_recolours_and_closes() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("tool-pen");
        rt.click("option-color");
        rt.click("palette-custom");
        assert!(rt.find("color-picker").is_some());
        assert!(rt.find("colors-content").is_none());
        rt.click("picker-square");
        rt.click("picker-close");
        assert!(rt.find("color-picker").is_none());
    }

    #[test]
    fn tool_menus_open_apply_and_close() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("tool-arrow");
        rt.click("option-arrow-style");
        rt.click("arrow-style-2");
        assert!(rt.state.menu.is_none());
        assert_eq!(
            rt.state.editor.as_ref().unwrap().arrow_style,
            crate::capture::editor::types::ArrowStyle::Curved
        );
        rt.click("tool-text");
        rt.click("option-text-size");
        rt.click("text-size-2");
        assert_eq!(rt.state.text_size(), 16.0);
        rt.click("frame-ratio");
        rt.click("frame-4");
        assert_eq!(
            rt.state.editor.as_ref().unwrap().background_aspect_ratio,
            crate::capture::editor::types::CropAspectRatio::Square
        );
    }

    #[test]
    fn transform_panel_previews_and_applies_layouts() {
        let mut state = test_state_sized(400, 300);
        state.sync_transform_views();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("color-status").is_none());
        assert!(rt.find("transform-preview").is_some());
        assert!(rt.find("layout-0").is_some());
        assert!(rt.find("layout-7").is_some());
        assert!(rt.find("layout-8").is_none());
        rt.click("layout-0");
        assert_eq!(rt.state.transform().yaw, -15.0);
        rt.click("reset-transform");
        assert!(rt.state.transform().is_identity());
    }

    #[test]
    fn pointer_drag_on_the_canvas_commits_a_pen_stroke() {
        let state = test_state();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("tool-pen");
        rt.pointer_move(600.0, 400.0);
        rt.pointer_down(600.0, 400.0);
        rt.frame(0.016);
        rt.pointer_move(700.0, 450.0);
        rt.frame(0.016);
        rt.pointer_move(800.0, 500.0);
        rt.frame(0.016);
        rt.pointer_up(800.0, 500.0);
        rt.frame(0.016);
        assert_eq!(rt.state.editor.as_ref().unwrap().actions.len(), 1);
    }

    #[test]
    fn pointer_click_on_the_canvas_places_a_number_marker() {
        let state = test_state_sized(400, 300);
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("tool-number");
        let (x, y, width, height) = rt.state.image_rect().unwrap();
        let px = theme::SIDEBAR_WIDTH + x + width * 0.4;
        let py = y + height * 0.4;
        rt.pointer_move(px, py);
        rt.pointer_down(px, py);
        rt.frame(0.016);
        rt.pointer_up(px, py);
        rt.frame(0.016);
        assert_eq!(rt.state.editor.as_ref().unwrap().actions.len(), 1);
    }

    #[test]
    fn left_sidebar_keeps_appearance_across_tools() {
        let state = test_state();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("appearance-content").is_some());
        assert!(rt.find("tab-background").is_none());
        assert!(rt.find("tab-colors").is_none());
        rt.click("tool-text");
        assert!(rt.find("appearance-content").is_some());
        assert!(rt.find("text-size-24").is_none());
        rt.click("tool-pen");
        assert!(rt.find("appearance-content").is_some());
    }

    #[test]
    fn appearance_sections_and_controls_match_the_gtk_sidebar() {
        let mut state = test_state();
        state.wallpapers = test_wallpapers(20);
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("wallpaper-0").is_some());
        assert!(rt.find("wallpaper-14").is_some());
        assert!(rt.find("wallpaper-15").is_none());
        assert!(rt.find("wallpaper-more").is_some());
        rt.click("wallpaper-more");
        assert!(rt.find("wallpaper-19").is_some());
        rt.click("wallpaper-more");
        assert!(rt.find("wallpaper-15").is_none());
        rt.click("appearance-toggle-border");
        assert!(rt.find("radius-slider").is_some());
        rt.click("appearance-toggle-style");
        assert!(rt.find("frame-style-prism").is_some());
        rt.click("frame-style-prism");
        assert_eq!(rt.state.frame_style(), FrameStyle::Liquid);
        rt.update(|_, tx| tx.scroll_to_instant("left-sidebar-scroll", 0.0, 640.0));
        rt.frame(0.016);
        rt.click("appearance-toggle-shadow");
        assert!(rt.find("shadow-light-pad").is_some());
        rt.click("shadow-preset-spread");
        assert_eq!(
            rt.state.scene_shadow_preset(),
            MotionSceneShadowPreset::Spread
        );
        rt.update(|_, tx| tx.scroll_to_instant("left-sidebar-scroll", 0.0, 1200.0));
        rt.frame(0.016);
        rt.click("appearance-toggle-watermark");
        assert!(rt.find("watermark-image").is_some());
        assert!(rt.find("watermark-pad").is_some());
        assert!(rt.find("watermark-text").is_some());
        assert!(rt.find("watermark-style-badge").is_some());
        rt.click("watermark-mode-text");
        assert!(rt.find("watermark-text").is_some());
        rt.state.watermark_text.insert("Mark");
        rt.state.sync_watermark_text();
        rt.frame(0.016);
        rt.update(|_, tx| tx.scroll_to_instant("left-sidebar-scroll", 0.0, 1500.0));
        rt.frame(0.016);
        assert!(rt.find("watermark-pad").is_some());
        rt.update(|_, tx| tx.scroll_to_instant("left-sidebar-scroll", 0.0, 1900.0));
        rt.frame(0.016);
        rt.click("watermark-style-glass");
        assert_eq!(rt.state.watermark_style(), WatermarkStyle::Glass);
    }

    #[test]
    fn drawing_settings_shape_what_is_drawn() {
        let config = crate::config::AppConfig {
            annotate_inverse_arrow: true,
            annotate_smooth_drawing: false,
            annotate_draw_shadow: true,
            annotate_auto_expand: true,
            ..Default::default()
        };
        let mut state = canvas_state(Tool::Arrow);
        apply_drawing_settings(state.editor.as_mut().unwrap(), &config);
        drag(&mut state, (0.2, 0.5), (0.8, 0.5));
        let editor = state.editor.as_ref().unwrap();
        assert!(editor.auto_expand_canvas && !editor.smooth_drawing_enabled);
        assert!(matches!(
            &editor.actions[0],
            AnnotationAction::Arrow {
                shadow: true,
                reversed: true,
                ..
            }
        ));
    }

    #[test]
    fn a_studio_look_wears_the_preview_mark_until_licensed() {
        let mut rt = Runtime::new(
            test_state_sized(400, 300),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.state.preview_mark.assume_license(false);
        rt.frame(0.0);
        assert!(rt.find("studio-mark").is_none());
        rt.state.set_frame_style(FrameStyle::Retro);
        rt.invalidate();
        rt.frame(0.1);
        let (x, y) = rt.find("studio-mark").expect("the mark over a Studio look");
        let (left, top, width, height) = rt.state.image_rect().unwrap();
        assert!((x - theme::SIDEBAR_WIDTH - left - width / 2.0).abs() < 40.0);
        assert!((y - top - height / 2.0).abs() < 40.0);
        let mark = rt.state.studio_mark().unwrap();
        let (_, _, pixels) = mark.pixels.to_rgba().unwrap();
        assert!(
            pixels.chunks(4).any(|pixel| pixel[3] > 200),
            "it is painted"
        );
        // Cropping hides it, and so does a licence.
        rt.state.select_tool(Tool::Crop);
        assert!(rt.state.studio_mark().is_none());
        rt.state.select_tool(Tool::Pen);
        rt.state.preview_mark.assume_license(true);
        assert!(rt.state.studio_mark().is_none());
        // Motion is Studio content whatever the still's look.
        rt.state.set_frame_style(FrameStyle::Default);
        rt.state.preview_mark.assume_license(false);
        rt.click("switch-motion");
        assert!(rt.state.studio_mark().is_some());
    }

    #[test]
    fn keyboard_shortcuts_select_tools_and_undo() {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        assert!(state.handle_key(&Key::Text("p".to_string()), Mods::default()));
        assert_eq!(state.active_tool(), Tool::Pen);
        let (x, y, width, height) = state.image_rect().unwrap();
        state.pointer_down(x + width * 0.2, y + height * 0.2, 1, false);
        state.pointer_move(x + width * 0.5, y + height * 0.5, false);
        state.pointer_up(x + width * 0.5, y + height * 0.5, false);
        assert_eq!(state.editor.as_ref().unwrap().actions.len(), 1);
        assert!(state.handle_key(
            &Key::Command('z'),
            Mods {
                cmd: true,
                ..Mods::default()
            }
        ));
        assert!(state.editor.as_ref().unwrap().actions.is_empty());
        assert!(state.handle_key(
            &Key::Command('z'),
            Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            }
        ));
        assert_eq!(state.editor.as_ref().unwrap().actions.len(), 1);
        assert!(state.handle_key(&Key::Text("t".to_string()), Mods::default()));
        assert_eq!(state.active_tool(), Tool::Text);
        state.zoom = 2.0;
        assert!(state.handle_key(
            &Key::Command('0'),
            Mods {
                cmd: true,
                ..Mods::default()
            }
        ));
        assert_eq!(state.zoom, 1.0);
    }

    #[test]
    fn dropped_image_paths_load_the_editor() {
        let mut state = test_state();
        let path =
            std::env::temp_dir().join(format!("apexshot-rune-drop-{}.png", std::process::id()));
        RgbaImage::from_pixel(24, 16, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .unwrap();
        assert!(is_supported_image(&path));
        state.load_dropped_paths(&[path.clone()]);
        let editor = state.editor.as_ref().unwrap();
        assert_eq!(editor.base_image.dimensions(), (24, 16));
        assert_eq!(state.preview_size, (24.0, 16.0));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn selecting_a_bundled_wallpaper_renders_the_preview() {
        let mut state = test_state_sized(980, 650);
        state.wallpapers = load_wallpapers();
        assert_eq!(state.wallpapers.len(), 70);
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("wallpaper-0");
        assert!(rt.state.background_is_image());
        assert!(rt.state.wallpaper_selected(0));
        assert!(rt.state.preview_size.0 > 0.0);
    }

    #[test]
    fn dragging_the_padding_slider_previews_without_replacing_pixels() {
        let state = test_state_sized(200, 150);
        let pixels_id = state.pixels.id();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (x, y) = rt.find("padding-slider").unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.frame(0.016);
        for step in 1..=12 {
            rt.pointer_move(x + step as f32 * 4.0, y);
            rt.frame(0.016);
        }
        rt.pointer_up(x + 48.0, y);
        rt.frame(0.016);
        let (padding, _, _, _) = rt.state.background_values();
        assert!(
            padding > 50.0,
            "expected slider drag to change padding, got {padding}"
        );
        assert_eq!(rt.state.pixels.id(), pixels_id);
        assert!(rt.state.preview_size.0 > 0.0);
    }

    #[test]
    fn slider_previews_are_coalesced_and_reuse_the_pixels_handle() {
        let mut state = test_state_sized(200, 150);
        let pixels_id = state.pixels.id();
        state.preview_size = (0.0, 0.0);
        state.set_background_padding(40.0);
        assert_eq!(state.preview_size, (0.0, 0.0));
        assert!(state.poll_preview(1.0));
        assert!(state.preview_size.0 > 0.0);
        assert_eq!(state.pixels.id(), pixels_id);
        state.set_background_padding(60.0);
        assert!(!state.poll_preview(1.01));
        assert!(state.poll_preview(1.04));
    }

    #[test]
    fn zoom_scales_around_the_fit_rect() {
        let mut state = test_state();
        state.preview_size = (1000.0, 500.0);
        state.canvas_size = [1000.0, 700.0];
        let (x, y, width, height) = state.image_rect().unwrap();
        assert!((width - 952.0).abs() < 0.01);
        assert!((height - 476.0).abs() < 0.01);
        assert!((x - 24.0).abs() < 0.01);
        assert!((y - 112.0).abs() < 0.01);
        state.zoom = 2.0;
        let (_, _, width, height) = state.image_rect().unwrap();
        assert!((width - 1904.0).abs() < 0.01);
        assert!((height - 952.0).abs() < 0.01);
        state.zoom_fit();
        assert_eq!(state.zoom, 1.0);
        assert_eq!(state.pan, [0.0, 0.0]);
    }

    fn modal_runtime() -> Runtime<RuneImageEditorState> {
        Runtime::new(
            test_state(),
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        )
    }

    #[test]
    fn the_right_button_drags_the_view() {
        let mut rt = modal_runtime();
        rt.frame(0.0);
        let (x, y) = (DEFAULT_WIDTH / 2.0, DEFAULT_HEIGHT / 2.0);
        rt.secondary_down(x, y);
        rt.invalidate();
        rt.frame(0.1);
        rt.pointer_move(x + 40.0, y + 25.0);
        rt.invalidate();
        rt.frame(0.2);
        rt.secondary_up(x + 40.0, y + 25.0);
        rt.invalidate();
        rt.frame(0.3);
        assert_eq!(rt.state.pan, [40.0, 25.0]);
    }

    #[test]
    fn the_confirm_card_skips_and_runs_its_action() {
        let mut rt = modal_runtime();
        rt.frame(0.0);
        let seen = std::rc::Rc::new(std::cell::Cell::new(None::<bool>));
        let flag = seen.clone();
        rt.state.open_modal(modal::Modal::confirm(
            modal::ConfirmKind::Destructive,
            "Delete motion clip?",
            "This cannot be undone.",
            "Delete",
            Some("Don't show this again"),
            move |_, skip, _| flag.set(Some(skip)),
        ));
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.find("confirm-modal").is_some());
        assert!(rt.find("modal-skip").is_some());
        rt.click("modal-skip");
        rt.frame(0.032);
        rt.click("confirm-primary");
        rt.frame(0.048);
        assert_eq!(seen.get(), Some(true));
        assert!(rt.find("confirm-modal").is_none());
    }

    #[test]
    fn the_confirm_card_cancels_without_running_its_action() {
        let mut rt = modal_runtime();
        rt.frame(0.0);
        let ran = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = ran.clone();
        rt.state.open_modal(modal::Modal::confirm(
            modal::ConfirmKind::Warning,
            "Switch to Motion?",
            "Motion uses a snapshot.",
            "Continue",
            None,
            move |_, _, _| flag.set(true),
        ));
        rt.invalidate();
        rt.frame(0.016);
        rt.click("confirm-cancel");
        rt.frame(0.032);
        assert!(!ran.get());
        assert!(rt.find("confirm-modal").is_none());

        let flag = ran.clone();
        rt.state.open_modal(modal::Modal::confirm(
            modal::ConfirmKind::Warning,
            "Switch to Motion?",
            "Motion uses a snapshot.",
            "Continue",
            None,
            move |_, _, _| flag.set(true),
        ));
        rt.invalidate();
        rt.frame(0.048);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.064);
        assert!(!ran.get());
        assert!(rt.find("confirm-modal").is_none());
    }

    #[test]
    fn a_modal_blocks_editor_shortcuts_behind_it() {
        let mut rt = modal_runtime();
        rt.frame(0.0);
        rt.state.open_modal(modal::Modal::output(
            "Export complete",
            "/tmp/apexshot-export.png",
            None,
            "Open folder",
            modal::OutputAction::OpenFolder(PathBuf::from("/tmp/apexshot-export.png")),
        ));
        rt.invalidate();
        rt.frame(0.016);
        rt.key(KeyEvent {
            key: Key::Text("p".into()),
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.active_tool(), Tool::Background);
    }

    #[test]
    fn the_output_card_names_the_result_and_closes() {
        let mut rt = modal_runtime();
        rt.frame(0.0);
        rt.state.open_modal(modal::Modal::output(
            "Export complete",
            "/tmp/apexshot-export.png",
            Some(2),
            "Open folder",
            modal::OutputAction::OpenFolder(PathBuf::from("/tmp/apexshot-export.png")),
        ));
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.find("output-modal").is_some());
        assert!(rt.find("output-action").is_some());
        rt.click("output-done");
        rt.frame(0.032);
        assert!(rt.find("output-modal").is_none());

        rt.state.open_modal(modal::Modal::output(
            "Link copied",
            "https://apexshot.org/s/abc",
            None,
            "Copy link",
            modal::OutputAction::CopyLink("https://apexshot.org/s/abc".to_string()),
        ));
        rt.invalidate();
        rt.frame(0.048);
        assert!(rt.find("output-modal").is_some());
        rt.click("modal-close");
        rt.frame(0.064);
        assert!(rt.find("output-modal").is_none());
    }

    #[test]
    fn the_studio_gate_raises_the_offer_card_for_studio_styles() {
        let mut rt = modal_runtime();
        rt.frame(0.0);
        rt.state.editor.as_mut().unwrap().border_thickness = 2.0;
        rt.click("export-button");
        rt.frame(0.016);
        assert!(rt.find("studio-modal").is_some());
        assert!(rt.find("studio-cta").is_some());
        rt.click("studio-have-license");
        rt.frame(0.032);
        assert!(rt.find("studio-license").is_some());
        rt.click("studio-keep");
        rt.frame(0.048);
        assert!(rt.find("studio-modal").is_none());
    }

    #[test]
    fn the_studio_license_entry_reports_an_unverifiable_license() {
        let mut rt = modal_runtime();
        rt.frame(0.0);
        rt.state.open_modal(modal::Modal::studio(
            crate::studio_entitlement::StudioEntitlementError::InvalidEntitlement,
            crate::studio_entitlement::StudioCapabilities::default(),
            None,
            None,
        ));
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.find("studio-license").is_some());
        if let Some(modal::Modal::Studio(studio)) = rt.state.modals.current_mut() {
            studio.license.text = "not-a-license".to_string();
        }
        rt.invalidate();
        rt.frame(0.032);
        rt.click("studio-activate");
        rt.frame(0.048);
        let feedback = match rt.state.modals.current() {
            Some(modal::Modal::Studio(studio)) => studio.feedback.clone(),
            _ => None,
        };
        assert!(feedback.is_some(), "activation should report the failure");
        assert!(rt.find("studio-modal").is_some());
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;

    #[test]
    fn a_titled_card_plays_its_entrance() {
        use crate::recording::editor::model::MotionEdgeAnimation;
        let source = image::RgbaImage::from_pixel(400, 300, image::Rgba([200, 40, 40, 255]));
        let editor = EditorState::new(source);
        let mut motion = crate::recording::editor::model::MotionState::default();
        motion.add_text_at(0.0).unwrap();
        let scene = editor.pose_scene(400, true).unwrap();
        let draw = |edge| {
            scene.edge.set(edge);
            scene
                .render_titled(Default::default(), 400, 300, false, Some(&motion))
                .unwrap()
        };
        let hidden = draw(Some((MotionEdgeAnimation::Fade, false, 0.0)));
        let shown = draw(None);
        assert_ne!(hidden, shown);
    }
}

#[cfg(test)]
mod motion_continuity_tests {
    use super::*;

    /// Plays a camera move and its release in fine steps: the card's outline
    /// may travel, but it must never jump.
    #[test]
    fn a_camera_move_never_jumps_between_frames() {
        use crate::recording::editor::model::{MotionState, MotionTransform};
        let source = image::RgbaImage::from_pixel(800, 500, image::Rgba([200, 40, 40, 255]));
        for framed in [false, true] {
            let mut editor = EditorState::new(source.clone());
            if framed {
                editor.frame_style = FrameStyle::Retro;
                editor.border_thickness = 3.0;
                editor
                    .scene_shadow
                    .select_preset(MotionSceneShadowPreset::Spread);
                editor.sync_shadow_fields();
            }
            let scene = editor.pose_scene(800, true).unwrap();
            let mut motion = MotionState::default();
            let clip = motion.add_segment_at(1.45).unwrap();
            motion.selected = Some(clip);
            motion.set_camera_poses(
                None,
                MotionTransform {
                    rotation_x: -5.0,
                    rotation_y: -15.0,
                    rotation_z: -7.0,
                    ..Default::default()
                },
                None,
                false,
            );
            motion.set_selected_transition_ms(2000);
            let outline = |time: f64| {
                let pose = motion.sample(time);
                let pose = StaticImageTransform {
                    zoom: pose.scale,
                    yaw: pose.rotation_y,
                    pitch: pose.rotation_x,
                    roll: pose.rotation_z,
                    pos_x: pose.pos_x,
                    pos_y: pose.pos_y,
                    perspective: motion.perspective_intensity,
                };
                let frame = scene.render(pose, 800, 500, false).unwrap();
                let mut edges = [800_i64, 500, 0, 0];
                for (x, y, pixel) in frame.enumerate_pixels() {
                    if pixel[3] > 128 {
                        let (x, y) = (i64::from(x), i64::from(y));
                        edges = [
                            edges[0].min(x),
                            edges[1].min(y),
                            edges[2].max(x),
                            edges[3].max(y),
                        ];
                    }
                }
                edges
            };
            let mut previous = outline(0.0);
            for step in 1..=1920 {
                let time = f64::from(step) / 240.0;
                let next = outline(time);
                let jump = (0..4).map(|i| (next[i] - previous[i]).abs()).max().unwrap();
                assert!(
                    jump <= 6,
                    "framed {framed}: {jump}px jump at {time:.3}s: {previous:?} -> {next:?}"
                );
                previous = next;
            }
        }
    }
}
