//! Rendering off the UI thread. The UI hands over the latest document; anything
//! superseded before the worker reaches it is skipped, so input never waits.

use crate::recording::editor::model::{MotionEdgeAnimation, MotionState};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

use image::RgbaImage;

use super::motion::export;
use super::transform::{ViewBuilder, ViewUpdate};
use crate::capture::editor::image_transform::StaticImageTransform;
use crate::capture::editor::state::export::PoseScene;
use crate::capture::editor::state::EditorState;
use crate::capture::editor::types::{AnnotationAction, BackgroundStyle};
use crate::capture::editor::window::motion_render::motion_canvas;
use crate::recording::editor::model::background_render::render_gradient;

/// Bounds on the source edge composited for the canvas. Export stays full size.
/// The padding around the source comes on top, at the same density.
const MIN_PREVIEW_EDGE: u32 = 640;
pub(super) const MAX_PREVIEW_EDGE: u32 = 2048;
/// Sizes are rounded up to this, so a small resize keeps the cached layers.
const EDGE_STEP: u32 = 64;

/// Moving and settled frames share the same source edge so a drag can reuse
/// the cached card even when its display raster is smaller.
pub(super) fn preview_edge(wanted: f32) -> u32 {
    (wanted.max(0.0).ceil() as u32)
        .next_multiple_of(EDGE_STEP)
        .clamp(MIN_PREVIEW_EDGE, MAX_PREVIEW_EDGE)
}
pub(super) const THUMBNAIL_EDGE: u32 = 640;

/// A camera that zooms in shows the card larger than the frame's source edge,
/// so its card comes from a larger copy, up to this.
const MAX_DETAIL_EDGE: u32 = 4096;
/// Zoom is rounded up to this, so dragging it seldom redraws the card.
const ZOOM_STEP: f64 = 0.25;

/// The source edge of the card for a camera at `zoom`, from a source `longest`
/// pixels long.
fn detail_edge(edge: u32, zoom: f64, longest: u32) -> u32 {
    let stepped = (zoom.max(1.0) / ZOOM_STEP - 1e-6).ceil() * ZOOM_STEP;
    ((f64::from(edge) * stepped).ceil() as u32)
        .min(MAX_DETAIL_EDGE)
        .max(edge)
        .min(longest)
}

/// A card entrance or exit being shown over the still.
#[derive(Clone)]
pub(super) struct Frame {
    /// The card's entrance or exit just then.
    pub edge: Option<(MotionEdgeAnimation, bool, f64)>,
    /// The titles, with the playhead at the moment.
    pub titles: Option<MotionState>,
}

pub(super) struct Job {
    pub preview_pose: StaticImageTransform,
    pub dragging: bool,
    pub snapshot: Box<dyn FnOnce() -> EditorState + Send>,
    pub draft: Option<AnnotationAction>,
    /// Source edge for the canvas frame, from `preview_edge`.
    pub edge: u32,
    /// The layers behind the thumbnails changed.
    pub rebuild_views: bool,
    /// An obfuscate or focus region is being edited: redo the effects first.
    pub rebuild_effects: bool,
    /// The UI put its own backdrop up, so the next one must be sent.
    pub resend_backdrop: bool,
    /// Set while a card entrance or exit is shown.
    pub frame: Option<Frame>,
    /// Set while the timeline plays or is scrubbed: the frame as the video
    /// will have it.
    pub video: Option<MotionState>,
    /// The still is posed as Motion poses it.
    pub motion: bool,
    /// How far the card stands aside for the titles, as a part of the canvas.
    pub shift: (f64, f64),
    /// The Motion project whose titles the thumbnails show.
    pub titles: Option<MotionState>,
}

/// The fill, drawn as its own layer under the card.
pub(super) enum Backdrop {
    /// A screen copy of a wallpaper, stretched to the canvas by the GPU.
    Wallpaper(std::path::PathBuf),
    Raster(RgbaImage),
}

/// How a canvas frame is to be shown.
pub(super) enum Layering {
    /// The image is the whole picture.
    Single,
    /// The image goes over the backdrop already on screen.
    Keep,
    Over(Backdrop),
}

/// Identifies a backdrop, so an unchanged one is not sent again.
pub(super) fn backdrop_key(editor: &EditorState) -> String {
    let layout = editor.background_layout_for(&editor.working_image);
    format!(
        "{:?} {} {} {:.4}",
        editor.background_style,
        editor.background_blur,
        editor.background_noise,
        layout.canvas_width / layout.canvas_height.max(1.0)
    )
}

/// A gradient is smooth enough to stretch from this, and a small one draws in
/// a couple of milliseconds, so a drag keeps up with the pointer.
const GRADIENT_WIDTH: u32 = 160;

/// Draws the fill alone. Plain fills and clean gradients are tiny rasters the
/// GPU stretches; only blur and grain need the full-size pass.
pub(super) fn backdrop(editor: &EditorState) -> Option<Backdrop> {
    let clean = editor.background_blur <= 0.0 && editor.background_noise <= 0.0;
    match &editor.background_style {
        BackgroundStyle::PlainColor(color) if editor.background_noise <= 0.0 => {
            let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0) as u8;
            let pixel = [byte(color.r), byte(color.g), byte(color.b), byte(color.a)];
            Some(Backdrop::Raster(RgbaImage::from_pixel(
                1,
                1,
                image::Rgba(pixel),
            )))
        }
        BackgroundStyle::Wallpaper(path) if clean => {
            crate::capture::editor::state::export::screen_background(path)
                .ok()
                .map(|_| Backdrop::Wallpaper(path.clone()))
        }
        BackgroundStyle::Gradient(gradient) if clean => {
            let layout = editor.background_layout_for(&editor.working_image);
            let aspect = layout.canvas_width / layout.canvas_height.max(1.0);
            let height = (f64::from(GRADIENT_WIDTH) / aspect).round().max(1.0) as u32;
            let bitmap = render_gradient(gradient, GRADIENT_WIDTH, height);
            let rgba = bitmap
                .pixels
                .chunks_exact(3)
                .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 255])
                .collect();
            RgbaImage::from_raw(bitmap.width, bitmap.height, rgba).map(Backdrop::Raster)
        }
        _ => match editor.render_backdrop() {
            Ok(image) => Some(Backdrop::Raster(image)),
            Err(error) => {
                eprintln!("Failed to render the background: {error}");
                None
            }
        },
    }
}

/// A canvas frame, layered over its fill where that looks the same. `baked`
/// keeps the annotations in the picture, for when no layer can draw them.
pub(super) fn compose(
    editor: &EditorState,
    draft: Option<&AnnotationAction>,
    last: &mut Option<String>,
    resend: bool,
    baked: bool,
) -> Option<(RgbaImage, Layering)> {
    let mut base = editor.export_snapshot()();
    if !baked {
        strip_overlay_annotations(&mut base);
    }
    let image =
        if draft.is_none() && base.static_image_transform.is_identity() && editor.layerable() {
            let key = backdrop_key(editor);
            let layering = if !resend && last.as_ref() == Some(&key) {
                Layering::Keep
            } else {
                Layering::Over(backdrop(&editor.export_snapshot()().for_screen())?)
            };
            *last = Some(key);
            base.for_screen()
                .into_foreground()
                .map(|image| (image, layering))
        } else {
            *last = None;
            base.for_screen()
                .render_preview_with_draft(draft)
                .map(|image| (image, Layering::Single))
        };
    image
        .map_err(|error| eprintln!("Failed to render editor preview: {error}"))
        .ok()
}

pub(super) enum Output {
    Canvas {
        layering: Layering,
        /// The camera pose the picture was drawn at.
        pose: StaticImageTransform,
        image: RgbaImage,
        /// The size the image stands for on the canvas.
        size: (f32, f32),
    },
    Views(ViewUpdate),
}

#[derive(Default)]
struct Slot {
    /// Runs the UI's poll; without it a result waits for the next input.
    waker: Option<rune::Waker>,
    job: Option<Job>,
    working: bool,
    closed: bool,
}

/// One worker thread and the latest job waiting for it.
type Lane = Arc<(Mutex<Slot>, Condvar)>;

/// The canvas and the sidebar thumbnails render on their own threads, so
/// neither waits for the other.
pub(super) struct Renderer {
    canvas: Lane,
    views: Lane,
    results: Receiver<Output>,
    pub busy: bool,
}

fn post(lane: &Lane, mut job: Job) {
    let (lock, ready) = &**lane;
    let Ok(mut slot) = lock.lock() else {
        return;
    };
    if let Some(superseded) = slot.job.take() {
        job.rebuild_views |= superseded.rebuild_views;
        job.rebuild_effects |= superseded.rebuild_effects;
        job.resend_backdrop |= superseded.resend_backdrop;
    }
    slot.job = Some(job);
    ready.notify_one();
}

impl Renderer {
    pub(super) fn new() -> Self {
        let (sender, results) = channel();
        let canvas = Lane::default();
        let views = Lane::default();
        let (lane, output) = (canvas.clone(), sender.clone());
        std::thread::spawn(move || canvas_work(&lane, &output));
        let lane = views.clone();
        std::thread::spawn(move || view_work(&lane, &sender));
        Self {
            canvas,
            views,
            results,
            busy: false,
        }
    }

    pub(super) fn set_waker(&self, waker: rune::Waker) {
        for lane in [&self.canvas, &self.views] {
            if let Ok(mut slot) = lane.0.lock() {
                slot.waker = Some(waker.clone());
            }
        }
    }

    pub(super) fn submit_canvas(&mut self, job: Job) {
        post(&self.canvas, job);
        self.busy = true;
    }

    pub(super) fn submit_views(&mut self, job: Job) {
        post(&self.views, job);
        self.busy = true;
    }

    pub(super) fn take(&mut self) -> Vec<Output> {
        // Read before draining: a lane marks itself idle after it has sent.
        let busy = [&self.canvas, &self.views].iter().any(|lane| {
            lane.0
                .lock()
                .is_ok_and(|slot| slot.job.is_some() || slot.working)
        });
        let outputs = self.results.try_iter().collect();
        self.busy = busy;
        outputs
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        for lane in [&self.canvas, &self.views] {
            if let Ok(mut slot) = lane.0.lock() {
                slot.closed = true;
            }
            lane.1.notify_one();
        }
    }
}

/// Blocks for the next job; None once the editor is gone.
fn next_job(lane: &Lane) -> Option<Job> {
    let (lock, ready) = &**lane;
    let mut slot = lock.lock().ok()?;
    loop {
        if slot.closed {
            return None;
        }
        if let Some(job) = slot.job.take() {
            slot.working = true;
            return Some(job);
        }
        slot = ready.wait(slot).ok()?;
    }
}

fn wake(lane: &Lane) {
    let waker = lane.0.lock().ok().and_then(|slot| slot.waker.clone());
    if let Some(waker) = waker {
        waker();
    }
}

fn finish(lane: &Lane) {
    if let Ok(mut slot) = lane.0.lock() {
        slot.working = false;
    }
    wake(lane);
}

pub(super) type Proxies = Vec<(u32, Arc<RgbaImage>, Arc<RgbaImage>)>;

#[derive(Default)]
struct Worker {
    proxies: Proxies,
    /// Layers of a posed canvas for each size in use, so a tilt or zoom only
    /// redraws the card, including when the sharp frame follows a rough one.
    /// The flag says whether the annotations are in the card, and the second
    /// size is the source edge the card was last drawn from.
    posed: Vec<(u32, bool, u32, PoseScene)>,
    /// The larger copy of the source a zoomed camera takes its card from.
    detail: Proxies,
    /// The source edge the player's layers were built for.
    player_edge: u32,
    /// The backdrop last sent.
    backdrop: Option<String>,
    player: export::Player,
}

impl Worker {
    /// The canvas frame for `job`, drawn from its full-size `document`.
    fn draw(&mut self, job: &Job, document: EditorState) -> Option<Output> {
        // Playing and still frames share a size, so nothing pops when one ends.
        let edge = job.edge;
        let sharp = self.sharp_copy(job, &document);
        let (editor, scale) = preview_proxy(document, edge, &mut self.proxies);
        self.canvas(job, &editor, sharp.as_ref(), scale, edge)
    }

    /// The copy of the still a zoomed, posed card is drawn from.
    fn sharp_copy(&mut self, job: &Job, document: &EditorState) -> Option<EditorState> {
        let zoom = document.static_image_transform.zoom;
        if job.video.is_some() || job.draft.is_some() || zoom <= 1.0 {
            return None;
        }
        let (width, height) = document.working_image.dimensions();
        let detail = detail_edge(job.edge, zoom, width.max(height));
        if detail <= job.edge {
            return None;
        }
        // One large copy is enough to keep.
        if !self.detail.iter().any(|(built, ..)| *built == detail) {
            self.detail.clear();
        }
        Some(preview_proxy(document.export_snapshot()(), detail, &mut self.detail).0)
    }

    fn canvas(
        &mut self,
        job: &Job,
        editor: &EditorState,
        sharp: Option<&EditorState>,
        scale: f64,
        edge: u32,
    ) -> Option<Output> {
        let pose = editor.static_image_transform;
        let size = |width: f64, height: f64| ((width / scale) as f32, (height / scale) as f32);
        if let Some(motion) = &job.video {
            self.backdrop = None;
            if self.player_edge != edge {
                self.player.reset();
                self.player_edge = edge;
            } else if job.resend_backdrop {
                self.player.invalidate();
            }
            // The player bounds the whole composition. Given its length, the
            // source keeps `edge` pixels, as it does in a still.
            let (source_w, source_h) = editor.working_image.dimensions();
            let canvas = motion_canvas(
                f64::from(source_w) / scale,
                f64::from(source_h) / scale,
                &motion.appearance,
                &motion.frame,
            );
            let whole = (canvas.canvas_width.max(canvas.canvas_height) * scale).ceil() as u32;
            let (image, width, height) =
                self.player.frame(editor, scale, whole.max(edge), motion)?;
            return Some(Output::Canvas {
                pose,
                layering: Layering::Single,
                image,
                size: size(width, height),
            });
        }
        self.player.invalidate();
        // An entrance or exit takes this path even when the camera is level.
        // So does a card moved aside that is one picture with its backdrop:
        // sliding that picture would take the backdrop with it.
        let shift = if editor.layerable() {
            (0.0, 0.0)
        } else {
            job.shift
        };
        let posed = !pose.is_identity() || job.frame.is_some() || shift != (0.0, 0.0);
        // Motion's camera and a shown entrance have no layer over them.
        let baked = job.frame.is_some() || (job.motion && !pose.is_identity());
        if job.draft.is_none() && posed && editor.source_upscale.factor() == 1 {
            let long = |still: &EditorState| {
                still
                    .working_image
                    .width()
                    .max(still.working_image.height())
            };
            let built = self
                .posed
                .iter()
                .position(|(size, kept, ..)| *size == edge && *kept == baked);
            let at = match built {
                Some(at) => at,
                None => {
                    let backdrop = !editor.layerable();
                    let scene = if baked {
                        editor.pose_scene(edge, backdrop)
                    } else {
                        let mut bare = editor.export_snapshot()();
                        strip_overlay_annotations(&mut bare);
                        bare.pose_scene(edge, backdrop)
                    };
                    match scene {
                        Ok(scene) => self.posed.push((edge, baked, long(editor), scene)),
                        Err(error) => {
                            eprintln!("Failed to render editor preview: {error}");
                            return None;
                        }
                    }
                    self.posed.len() - 1
                }
            };
            let (_, _, card, scene) = &mut self.posed[at];
            let source = sharp.unwrap_or(editor);
            if *card != long(source) {
                let mut still = source.export_snapshot()();
                if !baked {
                    strip_overlay_annotations(&mut still);
                }
                match scene.set_card_source(&still) {
                    Ok(()) => *card = long(source),
                    Err(error) => eprintln!("Failed to render editor preview: {error}"),
                }
            }
            let frame = job.frame.as_ref();
            let (width, height) = scene.canvas_size();
            // A drag sends the display a smaller raster from the same cached
            // source. The logical canvas size stays the same across release.
            let fit = if job.dragging {
                (960.0 / width.max(height)).min(1.0)
            } else {
                1.0
            };
            scene.edge.set(frame.and_then(|frame| frame.edge));
            scene.playing.set(job.dragging || frame.is_some());
            scene.shift.set(shift);
            // At rest this is the size `compose` gives the level still, so a
            // pose or a title never changes the picture's density.
            let image = scene.render_titled(
                pose,
                (width * fit).max(1.0) as u32,
                (height * fit).max(1.0) as u32,
                false,
                frame.and_then(|frame| frame.titles.as_ref()),
            )?;
            let layering = if editor.layerable() {
                let key = backdrop_key(editor);
                let layering = if !job.resend_backdrop && self.backdrop.as_ref() == Some(&key) {
                    Layering::Keep
                } else {
                    Layering::Over(backdrop(editor)?)
                };
                self.backdrop = Some(key);
                layering
            } else {
                self.backdrop = None;
                Layering::Single
            };
            return Some(Output::Canvas {
                pose,
                layering,
                image,
                size: size(width, height),
            });
        }
        let (image, layering) = compose(
            editor,
            job.draft.as_ref(),
            &mut self.backdrop,
            job.resend_backdrop,
            baked,
        )?;
        // A layered frame is laid out like the whole one, so its size holds.
        let size = size(f64::from(image.width()), f64::from(image.height()));
        Some(Output::Canvas {
            pose,
            layering,
            image,
            size,
        })
    }
}

/// The canvas draws vector annotations on its own layer, so the composed
/// picture keeps only the effects baked into it.
pub(super) fn strip_overlay_annotations(editor: &mut EditorState) {
    editor.actions.retain(|action| {
        matches!(
            action,
            AnnotationAction::Obfuscate { .. } | AnnotationAction::Focus { .. }
        )
    });
}

/// The document to draw, with its effects redone if a gesture changed them.
fn current(
    snapshot: Box<dyn FnOnce() -> EditorState + Send>,
    rebuild_effects: bool,
) -> EditorState {
    let mut editor = snapshot().for_screen();
    if rebuild_effects {
        editor.rebuild_effect_layer();
    }
    editor
}

fn canvas_work(lane: &Lane, sender: &Sender<Output>) {
    let mut worker = Worker::default();
    let trace = std::env::var_os("APEXSHOT_RUNE_PERF").is_some();
    while let Some(mut job) = next_job(lane) {
        let started = std::time::Instant::now();
        if job.rebuild_views {
            worker.posed.clear();
            worker.player.reset();
        }
        let snapshot = std::mem::replace(&mut job.snapshot, Box::new(|| unreachable!()));
        if let Some(output) = worker.draw(&job, current(snapshot, job.rebuild_effects)) {
            if sender.send(output).is_err() {
                return;
            }
        }
        if trace {
            eprintln!("rune-perf canvas edge={} {:?}", job.edge, started.elapsed());
        }
        finish(lane);
    }
}

fn view_work(lane: &Lane, sender: &Sender<Output>) {
    let mut proxies = Proxies::default();
    let mut views = ViewBuilder::default();
    let trace = std::env::var_os("APEXSHOT_RUNE_PERF").is_some();
    while let Some(mut job) = next_job(lane) {
        let started = std::time::Instant::now();
        let snapshot = std::mem::replace(&mut job.snapshot, Box::new(|| unreachable!()));
        // Thumbnails are small, so their layers are built from a small source.
        let (editor, _) = preview_proxy(
            current(snapshot, job.rebuild_effects),
            THUMBNAIL_EDGE,
            &mut proxies,
        );
        let titles = job.titles.as_ref();
        views.build(
            &editor,
            job.rebuild_views,
            job.preview_pose,
            titles,
            &mut |update| {
                if sender.send(Output::Views(update)).is_ok() {
                    wake(lane);
                }
            },
        );
        if trace {
            eprintln!(
                "rune-perf views rebuild={} {:?}",
                job.rebuild_views,
                started.elapsed()
            );
        }
        finish(lane);
    }
}

/// Swaps in a smaller copy of the source. `export_scale` keeps the layout and
/// annotations where they are, so only the pixel count changes.
pub(super) fn preview_proxy(
    editor: EditorState,
    edge: u32,
    cache: &mut Proxies,
) -> (EditorState, f64) {
    let source = editor.working_image.clone();
    let longest = source.width().max(source.height());
    if longest <= edge {
        return (editor, 1.0);
    }
    let scale = f64::from(edge) / f64::from(longest);
    let cached = cache
        .iter()
        .find(|(built, full, _)| *built == edge && Arc::ptr_eq(full, &source));
    let small = match cached {
        Some((_, _, small)) => small.clone(),
        None => {
            let small = Arc::new(image::imageops::thumbnail(
                &*source,
                (f64::from(source.width()) * scale).round().max(1.0) as u32,
                (f64::from(source.height()) * scale).round().max(1.0) as u32,
            ));
            cache.retain(|(built, full, _)| *built != edge && Arc::ptr_eq(full, &source));
            cache.push((edge, source, small.clone()));
            small
        }
    };
    (editor.with_preview_source(small, scale), scale)
}

#[cfg(test)]
mod sharpness_tests {
    use super::*;
    use crate::capture::editor::types::DrawColor;

    /// A still of upright stripes `stripe` pixels wide, on a padded fill.
    fn striped(width: u32, height: u32, stripe: u32) -> EditorState {
        let mut editor = EditorState::new(RgbaImage::from_fn(width, height, |x, _| {
            let value = if (x / stripe) % 2 == 0 { 0 } else { 255 };
            image::Rgba([value, value, value, 255])
        }));
        editor.background_style = BackgroundStyle::PlainColor(DrawColor::new(0.0, 0.0, 0.0, 1.0));
        editor.background_padding = 40.0;
        editor
    }

    fn job(edge: u32, frame: Option<Frame>, video: Option<MotionState>) -> Job {
        Job {
            preview_pose: StaticImageTransform::default(),
            dragging: false,
            snapshot: Box::new(|| unreachable!()),
            draft: None,
            edge,
            rebuild_views: false,
            rebuild_effects: false,
            resend_backdrop: false,
            frame,
            video,
            motion: true,
            shift: (0.0, 0.0),
            titles: None,
        }
    }

    fn drawn(worker: &mut Worker, editor: &EditorState, job: &Job) -> RgbaImage {
        let document = editor.export_snapshot()().for_screen();
        let Some(Output::Canvas { image, .. }) = worker.draw(job, document) else {
            panic!("no canvas frame");
        };
        image
    }

    /// The mean step between neighbouring pixels in the middle of the card.
    fn contrast(image: &RgbaImage) -> f64 {
        let (x, y) = (image.width() / 2 - 40, image.height() / 2 - 40);
        let mut total = 0.0;
        for row in y..y + 80 {
            for column in x..x + 80 {
                let here = i32::from(image.get_pixel(column, row)[0]);
                let next = i32::from(image.get_pixel(column + 1, row)[0]);
                total += f64::from((here - next).abs());
            }
        }
        total / 6400.0
    }

    #[test]
    fn posed_entering_and_played_frames_are_as_sharp_as_the_level_still() {
        let mut editor = striped(640, 400, 1);
        let mut worker = Worker::default();
        let level = drawn(&mut worker, &editor, &job(640, None, None));
        assert!(contrast(&level) > 230.0, "level {}", contrast(&level));

        let entering = Frame {
            edge: None,
            titles: None,
        };
        let entering = drawn(&mut worker, &editor, &job(640, Some(entering), None));
        let video = export::project(&editor, &MotionState::default());
        let played = drawn(&mut worker, &editor, &job(640, None, Some(video)));
        // Too small a move to see, but enough to take the posed path.
        editor.static_image_transform.pos_x = 1e-6;
        let posed = drawn(&mut worker, &editor, &job(640, None, None));

        for (name, image) in [("entering", entering), ("played", played), ("posed", posed)] {
            assert!(
                image.width().abs_diff(level.width()) <= 1
                    && image.height().abs_diff(level.height()) <= 1,
                "{name} {:?}, level {:?}",
                image.dimensions(),
                level.dimensions()
            );
            assert!(
                contrast(&image) > contrast(&level) * 0.9,
                "{name} {} against {}",
                contrast(&image),
                contrast(&level)
            );
        }
    }

    #[test]
    fn a_zoomed_camera_takes_its_card_from_more_of_the_source() {
        let mut editor = striped(1280, 800, 2);
        editor.static_image_transform.zoom = 2.0;
        let mut worker = Worker::default();
        let zoomed = drawn(&mut worker, &editor, &job(640, None, None));
        // Two source pixels a stripe, one screen pixel each: half the steps
        // are full ones.
        assert!(contrast(&zoomed) > 114.0, "{}", contrast(&zoomed));

        // Back at 1x the card returns to the frame's own size.
        editor.static_image_transform.zoom = 1.0;
        editor.static_image_transform.pos_x = 1e-6;
        let level = drawn(&mut worker, &editor, &job(640, None, None));
        assert!(contrast(&level) > 230.0, "{}", contrast(&level));
    }

    #[test]
    fn the_card_detail_follows_the_zoom_in_steps() {
        assert_eq!(detail_edge(640, 1.0, 5000), 640);
        assert_eq!(detail_edge(640, 1.1, 5000), 800);
        assert_eq!(detail_edge(640, 1.25, 5000), 800);
        assert_eq!(detail_edge(640, 2.0, 1000), 1000);
        assert_eq!(detail_edge(2048, 4.0, 8000), MAX_DETAIL_EDGE);
        assert_eq!(detail_edge(640, 3.0, 300), 300);
    }
}
