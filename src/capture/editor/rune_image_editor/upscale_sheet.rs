//! Upscaling at export: the question before the save dialog, then the
//! before/after comparison. The comparison is drawn by the same code as the
//! GTK editor's, the Studio mark included.

use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

use cairo::{Context, Format, ImageSurface};
use image::RgbaImage;
use rune::{col, el, row, Align, Color, Cursor, El, Phase, Pixels, SurfaceFit, Tx};

use super::icons::{self, Icon};
use super::modal::{self, ButtonKind};
use super::theme::Theme;
use super::widgets;
use super::RuneImageEditorState;
use crate::capture::editor::render::{cairo_argb_to_rgba_image, rgba_image_to_surface};
use crate::capture::editor::studio_watermark as mark;
use crate::capture::editor::upscale::{tile_count, SourceUpscale};
use crate::capture::editor::window::motion_mode::{
    draw_comparison, input_unavailable_reason, mode_label, placement, progress_message,
    render_comparison, worth_enlarging, Look, Placement, Zoom,
};
use crate::capture::editor::window::motion_render::motion_frame_output_size;
use crate::i18n::{t as tr, tfmt};
use crate::recording::editor::model::MotionState;
use crate::studio_entitlement::{StudioAccess, StudioCapabilities};

const PANEL: f32 = 272.0;
/// How close to the seam a press grabs it while the view can also be panned.
const REACH: f64 = 16.0;

pub(super) enum Upscale {
    /// Offer to enhance before any neural work starts.
    Ask {
        detail: String,
    },
    Compare(Box<Compare>),
}

pub(super) struct Compare {
    /// The video being exported; the frame keeps its size whatever the mode.
    motion: Option<MotionState>,
    mode: SourceUpscale,
    zoom: Zoom,
    divider: f64,
    pan: [f64; 2],
    grab: Option<Grab>,
    results: [Option<(ImageSurface, ImageSurface)>; 2],
    jobs: [Option<Job>; 2],
    cancel: Arc<AtomicBool>,
    error: Option<String>,
    progress: String,
    source: (u32, u32),
    outputs: [(u32, u32); 2],
    /// Why 4× cannot run on this image.
    four_unavailable: Option<String>,
    note: Option<String>,
    locked: bool,
}

#[derive(Clone, Copy)]
enum Grab {
    Divider,
    Pan { from: [f64; 2], press: [f64; 2] },
}

struct Job {
    result: mpsc::Receiver<Result<(RgbaImage, RgbaImage), String>>,
    done: Arc<AtomicUsize>,
    total: usize,
    started: Instant,
}

impl Drop for Compare {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn index(mode: SourceUpscale) -> usize {
    usize::from(mode == SourceUpscale::Neural4x)
}

fn capabilities() -> StudioCapabilities {
    StudioCapabilities {
        image_upscale: true,
        ..Default::default()
    }
}

impl RuneImageEditorState {
    /// Raises the question when this export is small enough to be worth
    /// enhancing. Returns whether it did.
    pub(super) fn offer_upscale(&mut self) -> bool {
        let motion = self.video_project();
        let Some(editor) = &self.editor else {
            return false;
        };
        let source = editor.working_image.dimensions();
        let frame = motion.as_ref().map(|motion| video_size(source, motion));
        if source.0 == 0
            || !worth_enlarging(source, frame)
            || input_unavailable_reason(source).is_some()
            || (motion.is_none()
                && editor
                    .validate_upscale_export(SourceUpscale::Neural2x)
                    .is_err())
        {
            return false;
        }
        let size = |mode| {
            let (w, h) = editor.export_dimensions(mode);
            format!("{w} × {h} px")
        };
        let detail = if motion.is_some() {
            tfmt(
                "Studio can enhance your {size} image without changing the video frame size.",
                &[("size", &format!("{} × {} px", source.0, source.1))],
            )
        } else {
            tfmt(
                "Studio can enlarge your edited image from {before} to {after} at 2×.",
                &[
                    ("before", &size(SourceUpscale::Off)),
                    ("after", &size(SourceUpscale::Neural2x)),
                ],
            )
        };
        self.close_menu();
        self.upscale = Some(Upscale::Ask { detail });
        true
    }

    fn compare_upscale(&mut self) {
        let motion = self.video_project();
        let Some(editor) = &self.editor else { return };
        let access = crate::studio_entitlement::studio_access(capabilities());
        let licensed = matches!(access, StudioAccess::Licensed);
        let compare = Compare {
            mode: SourceUpscale::Neural2x,
            zoom: Zoom::Fit,
            divider: 0.5,
            pan: [0.0, 0.0],
            grab: None,
            results: [None, None],
            jobs: [None, None],
            cancel: Default::default(),
            error: None,
            progress: tr("Preparing before / after preview…"),
            source: editor.working_image.dimensions(),
            outputs: match &motion {
                Some(motion) => [video_size(editor.working_image.dimensions(), motion); 2],
                None => [
                    editor.export_dimensions(SourceUpscale::Neural2x),
                    editor.export_dimensions(SourceUpscale::Neural4x),
                ],
            },
            four_unavailable: editor
                .validate_upscale_export(SourceUpscale::Neural4x)
                .err()
                .filter(|_| motion.is_none())
                .map(|reason| tr(&reason)),
            motion,
            note: (!licensed).then(|| {
                crate::studio_trial::tooltip_text(access)
                    .unwrap_or_else(|| tr("Upscaling requires Studio. Previewing is free."))
            }),
            locked: !crate::studio_entitlement::studio_unlocked(),
        };
        self.upscale = Some(Upscale::Compare(Box::new(compare)));
        self.render_upscale();
    }

    /// Start the render for the chosen size unless it is ready or running.
    fn render_upscale(&mut self) {
        let Some(wake) = self.waker.clone() else {
            return;
        };
        let (Some(Upscale::Compare(c)), Some(editor)) = (&mut self.upscale, &self.editor) else {
            return;
        };
        let slot = index(c.mode);
        c.error = None;
        if c.results[slot].is_some() || c.jobs[slot].is_some() {
            return;
        }
        c.progress = tr("Preparing before / after preview…");
        let snapshot = editor.export_snapshot();
        let (width, height) = c.source;
        let (mode, cancel, motion) = (c.mode, c.cancel.clone(), c.motion.clone());
        let prefers_dark = self.forced_dark.unwrap_or(true);
        let done = Arc::new(AtomicUsize::new(0));
        let tiles = done.clone();
        let (send, result) = mpsc::channel();
        std::thread::spawn(move || {
            let rendered = render_comparison(
                snapshot(),
                mode,
                motion.as_ref(),
                prefers_dark,
                &cancel,
                &tiles,
            );
            if send.send(rendered).is_ok() {
                wake();
            }
        });
        c.jobs[slot] = Some(Job {
            result,
            done,
            total: tile_count(width, height),
            started: Instant::now(),
        });
    }

    pub(super) fn poll_upscale(&mut self, tx: &mut Tx) -> bool {
        let Some(Upscale::Compare(c)) = &mut self.upscale else {
            return false;
        };
        let mut changed = false;
        for slot in 0..2 {
            let Some(job) = &c.jobs[slot] else { continue };
            let result = match job.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(tr("The upscaling preview worker stopped unexpectedly."))
                }
                Err(mpsc::TryRecvError::Empty) => continue,
            };
            c.jobs[slot] = None;
            changed = true;
            match result.and_then(|(before, after)| {
                rgba_image_to_surface(&before)
                    .zip(rgba_image_to_surface(&after))
                    .ok_or_else(|| tr("Could not prepare the comparison image."))
            }) {
                Ok(pair) => c.results[slot] = Some(pair),
                Err(error) if slot == index(c.mode) => c.error = Some(error),
                Err(_) => {}
            }
        }
        if let Some(job) = &c.jobs[index(c.mode)] {
            let done = job.done.load(Ordering::Relaxed);
            let line = if done < job.total {
                progress_message(done, job.total, job.started.elapsed())
            } else {
                c.progress.clone()
            };
            changed |= line != c.progress;
            c.progress = line;
            tx.wake_after(Duration::from_millis(250));
        }
        changed
    }

    /// Escape or a close button: nothing is written.
    pub(super) fn dismiss_upscale(&mut self) {
        self.upscale = None;
    }

    fn finish_upscale(&mut self, scale: SourceUpscale, tx: &mut Tx) {
        self.upscale = None;
        self.export_scaled(scale, tx);
    }
}

fn video_size((width, height): (u32, u32), motion: &MotionState) -> (u32, u32) {
    let (width, height) = motion_frame_output_size(f64::from(width), f64::from(height), motion);
    (width.max(0) as u32, height.max(0) as u32)
}

fn compare(s: &mut RuneImageEditorState) -> Option<&mut Compare> {
    match &mut s.upscale {
        Some(Upscale::Compare(compare)) => Some(compare),
        _ => None,
    }
}

fn close_button(key: &'static str, name: &'static str, dark: bool) -> El {
    el().key(key)
        .role("button")
        .label(name)
        .help(name)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .hover(if dark {
            Color::WHITE.alpha(0.10)
        } else {
            Color::srgb(0x111827).alpha(0.07)
        })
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
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.dismiss_upscale())
}

fn scrim(card: El) -> El {
    el().key("upscale-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.45))
        .center()
        .on_press(|_: &mut RuneImageEditorState, _: &mut Tx| {})
        .child(card)
}

fn ask(detail: &str, t: &Theme, dark: bool) -> El {
    let header = el()
        .w_full()
        .h(32.0)
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .center()
                .child(icons::icon(
                    Icon::Zoom,
                    32.0,
                    if dark {
                        Color::srgb(0xFF8039)
                    } else {
                        Color::srgb(0xC2410C)
                    },
                )),
        )
        .child(close_button("upscale-dismiss", "Cancel export", dark).pin(
            None,
            Some(-4.0),
            Some(-4.0),
            None,
        ));
    modal::dialog_card(dark, 320.0, 12.0)
        .key("upscale-ask")
        .role("dialog")
        .label(tr("Upscale this export?"))
        .modal(false, |s: &mut RuneImageEditorState| s.dismiss_upscale())
        .child(header)
        .child(modal::dialog_title(&tr("Upscale this export?"), dark))
        .child(modal::dialog_body(detail, dark))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .child(
                    modal::dialog_button(
                        "upscale-preview",
                        &tr("Preview upscale"),
                        ButtonKind::Secondary,
                        t,
                        dark,
                    )
                    .grow(1.0)
                    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.compare_upscale()),
                )
                .child(
                    modal::dialog_button(
                        "upscale-as-is",
                        &tr("Export as is"),
                        ButtonKind::Primary,
                        t,
                        dark,
                    )
                    .grow(1.0)
                    .autofocus()
                    .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| {
                        s.finish_upscale(SourceUpscale::Off, tx)
                    }),
                ),
        )
}

/// Where the comparison sits in a stage of `size`, panned.
fn placed(c: &Compare, size: (f64, f64), device: f64) -> Option<(Placement, [f64; 2])> {
    let (_, after) = c.results[index(c.mode)].as_ref()?;
    let place = placement(c.zoom, device, size, (after.width(), after.height()));
    let pan = [
        c.pan[0].clamp(0.0, (place.width - size.0).max(0.0)),
        c.pan[1].clamp(0.0, (place.height - size.1).max(0.0)),
    ];
    Some((place, pan))
}

fn stage_pixels(c: &Compare, (w, h): (f64, f64), device: f64, dark: bool) -> Option<Pixels> {
    let (place, pan) = placed(c, (w, h), device)?;
    let (before, after) = c.results[index(c.mode)].as_ref()?;
    let (width, height) = ((w * device).round() as i32, (h * device).round() as i32);
    if width < 1 || height < 1 {
        return None;
    }
    let mut surface = ImageSurface::create(Format::ARgb32, width, height).ok()?;
    {
        let context = Context::new(&surface).ok()?;
        context.scale(device, device);
        context.translate(-pan[0], -pan[1]);
        let locked_ratio = c.locked.then(|| mark::text_ratio(&context));
        draw_comparison(
            &context,
            (before, after),
            place,
            Look {
                divider: c.divider,
                mode: c.mode,
                dark,
                device,
                locked_ratio,
            },
            mark::ScreenRect {
                x: pan[0],
                y: pan[1],
                width: w,
                height: h,
            },
        );
    }
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let image = cairo_argb_to_rgba_image(width as u32, height as u32, stride, data.as_ref());
    Some(Pixels::from_rgba(
        width as u32,
        height as u32,
        image.into_raw(),
    ))
}

fn stage(c: &Compare, size: (f32, f32), device: f64, dark: bool) -> El {
    let stage = (f64::from(size.0), f64::from(size.1));
    let mut area = el()
        .key("upscale-stage")
        .size(size.0, size.1)
        .clip_rounded(0.0)
        .fill(if dark {
            Color::srgb(0x101010)
        } else {
            Color::srgb(0xEEF0F5)
        });
    let Some(pixels) = stage_pixels(c, stage, device, dark) else {
        let line = c.error.clone().unwrap_or_else(|| c.progress.clone());
        return area.center().child(
            widgets::label(
                &line,
                13.0,
                500.0,
                if dark {
                    Color::WHITE.alpha(0.68)
                } else {
                    Color::srgb(0x1D2129).alpha(0.70)
                },
            )
            .w((size.0 - 64.0).min(420.0))
            .wrap()
            .align(Align::Center),
        );
    };
    area = area
        .pixels_fit(&pixels, SurfaceFit::Stretch)
        .cursor(Cursor::ResizeColumn)
        .label("Before / after divider")
        .on_drag(move |s: &mut RuneImageEditorState, d, _: &mut Tx| {
            let Some(c) = compare(s) else { return };
            let Some((place, pan)) = placed(c, stage, device) else {
                return;
            };
            let at = [f64::from(d.x), f64::from(d.y)];
            if d.phase == Phase::Down {
                let seam = place.x - pan[0] + c.divider * place.width;
                let pannable = place.width > stage.0 || place.height > stage.1;
                c.grab = Some(if !pannable || (at[0] - seam).abs() <= REACH {
                    Grab::Divider
                } else {
                    Grab::Pan {
                        from: pan,
                        press: at,
                    }
                });
            }
            match c.grab {
                Some(Grab::Divider) => {
                    c.divider = ((at[0] + pan[0] - place.x) / place.width).clamp(0.0, 1.0);
                }
                Some(Grab::Pan { from, press }) => {
                    c.pan = [from[0] - (at[0] - press[0]), from[1] - (at[1] - press[1])];
                }
                None => {}
            }
            if d.phase == Phase::Up {
                c.grab = None;
            }
        });
    area
}

fn size_option(
    key: &'static str,
    mode: SourceUpscale,
    size: (u32, u32),
    active: bool,
    t: &Theme,
) -> El {
    row()
        .key(key)
        .role("radio")
        .label(mode_label(mode))
        .checked(active)
        .focusable(true)
        .w_full()
        .h(44.0)
        .px(10.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .fill(if active { t.selected } else { t.hover })
        .cursor(Cursor::Pointer)
        .child(el().size(14.0, 14.0).radius(7.0).border(
            if active { 4.0 } else { 1.0 },
            if active { t.accent } else { t.text_muted },
        ))
        .child(
            col()
                .gap(1.0)
                .child(widgets::label(&mode_label(mode), 12.0, 600.0, t.text))
                .child(widgets::label(
                    &format!("{} × {} px", size.0, size.1),
                    11.0,
                    400.0,
                    t.text_muted,
                )),
        )
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
            if let Some(c) = compare(s) {
                c.mode = mode;
                c.pan = [0.0, 0.0];
            }
            s.render_upscale();
        })
}

fn comparison(c: &Compare, window: (f32, f32), device: f64, t: &Theme, dark: bool) -> El {
    // Big enough to judge detail, small enough that the editor stays around it.
    let width = (window.0 * 0.66).clamp(680.0, 940.0);
    let height = (window.1 * 0.70).clamp(440.0, 600.0);
    let eyebrow = |words: &str| widgets::label(words, 11.0, 600.0, t.text_muted);

    let head = row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(widgets::label(
                    &tr("Compare enhancement"),
                    15.0,
                    600.0,
                    t.text,
                ))
                .child(
                    widgets::label(
                        &tr("Drag the divider across the image."),
                        12.0,
                        400.0,
                        t.text_muted,
                    )
                    .wrap()
                    .w_full(),
                ),
        )
        .child(close_button("upscale-close", "Close", dark));

    let mut four = size_option(
        "upscale-4x",
        SourceUpscale::Neural4x,
        c.outputs[1],
        c.mode == SourceUpscale::Neural4x,
        t,
    );
    if let Some(reason) = &c.four_unavailable {
        four = four.disabled(true).opacity(0.45).help(reason.clone());
    }

    let mut zooms = widgets::segment_tray("upscale-zoom", t);
    for (key, name, zoom) in [
        ("zoom-fit", "Fit", Zoom::Fit),
        ("zoom-100", "100%", Zoom::Actual),
        ("zoom-200", "200%", Zoom::Double),
    ] {
        zooms = zooms.child(
            widgets::segment_button(key, name, c.zoom == zoom, t)
                .grow(1.0)
                .center()
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| {
                    if let Some(c) = compare(s) {
                        c.zoom = zoom;
                        c.pan = [0.0, 0.0];
                    }
                }),
        );
    }

    let ready = c.results[index(c.mode)].is_some();
    let mut panel = col()
        .w(PANEL)
        .h_full()
        .px(16.0)
        .py(16.0)
        .gap(10.0)
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border)
        .child(head)
        .child(eyebrow(&tr("Output size")))
        .child(size_option(
            "upscale-2x",
            SourceUpscale::Neural2x,
            c.outputs[0],
            c.mode == SourceUpscale::Neural2x,
            t,
        ))
        .child(four)
        .child(
            row()
                .w_full()
                .justify_between()
                .child(widgets::label(&tr("Source"), 12.0, 400.0, t.text_muted))
                .child(widgets::label(
                    &format!("{} × {} px", c.source.0, c.source.1),
                    12.0,
                    500.0,
                    t.text,
                )),
        )
        .child(eyebrow(&tr("Zoom")))
        .child(zooms)
        .child(el().grow(1.0));
    if let Some(note) = &c.note {
        panel = panel.child(
            widgets::label(note, 11.0, 400.0, t.text_muted)
                .wrap()
                .w_full(),
        );
    }
    let export = if c.mode == SourceUpscale::Neural4x {
        tr("Export 4×")
    } else {
        tr("Export 2×")
    };
    panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .child(
                modal::dialog_button(
                    "upscale-cancel",
                    &tr("Export as is"),
                    ButtonKind::Secondary,
                    t,
                    dark,
                )
                .grow(1.0)
                .w(0.0)
                .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| {
                    s.finish_upscale(SourceUpscale::Off, tx)
                }),
            )
            .child(
                modal::dialog_button("upscale-apply", &export, ButtonKind::Primary, t, dark)
                    .grow(1.0)
                    .w(0.0)
                    .disabled(!ready)
                    .opacity(if ready { 1.0 } else { 0.45 })
                    .on_press(|s: &mut RuneImageEditorState, tx: &mut Tx| {
                        let Some(mode) = compare(s).map(|c| c.mode) else {
                            return;
                        };
                        s.finish_upscale(mode, tx);
                    }),
            ),
    );

    row()
        .key("upscale-compare")
        .role("dialog")
        .label(tr("Compare enhancement"))
        .size(width, height)
        .radius(22.0)
        .clip_rounded(22.0)
        .fill(if dark {
            Color::srgb(0x1B1B1B)
        } else {
            Color::srgb(0xFFFFFF)
        })
        .border(1.0, t.border)
        .modal(false, |s: &mut RuneImageEditorState| s.dismiss_upscale())
        .child(stage(c, (width - PANEL, height), device, dark))
        .child(panel)
}

pub(super) fn view(
    s: &RuneImageEditorState,
    window: (f32, f32),
    t: &Theme,
    dark: bool,
) -> Option<El> {
    let card = match s.upscale.as_ref()? {
        Upscale::Ask { detail } => ask(detail, t, dark),
        Upscale::Compare(c) => comparison(c, window, f64::from(s.display_scale.max(1.0)), t, dark),
    };
    Some(scrim(card))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::rune_image_editor::{view, DEFAULT_HEIGHT, DEFAULT_WIDTH};
    use rune::{Env, Runtime};

    fn picture() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("apexshot-rune-upscale-{}.png", std::process::id()))
    }

    fn comparing(s: &mut RuneImageEditorState) -> &mut Compare {
        compare(s).expect("the comparison is up")
    }

    /// A comparison whose render has already arrived.
    fn runtime() -> Runtime<RuneImageEditorState> {
        let path = picture();
        image::RgbaImage::from_pixel(320, 200, image::Rgba([40, 90, 160, 255]))
            .save(&path)
            .unwrap();
        let mut state = RuneImageEditorState::load(Some(path)).unwrap();
        assert!(
            state.offer_upscale(),
            "a small image is offered enhancement"
        );
        state.compare_upscale();
        let side = |shade| {
            let image = RgbaImage::from_pixel(640, 400, image::Rgba([shade, shade, shade, 255]));
            rgba_image_to_surface(&image).unwrap()
        };
        comparing(&mut state).results[0] = Some((side(40), side(200)));
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    }

    fn drag(rt: &mut Runtime<RuneImageEditorState>, from: (f32, f32), by: f32) {
        rt.pointer_down(from.0, from.1);
        rt.invalidate();
        rt.frame(0.1);
        rt.pointer_move(from.0 + by, from.1);
        rt.invalidate();
        rt.frame(0.2);
        rt.pointer_up(from.0 + by, from.1);
        rt.invalidate();
        rt.frame(0.3);
    }

    #[test]
    fn dragging_the_comparison_moves_its_divider() {
        let mut rt = runtime();
        assert!(rt.find("upscale-apply").is_some());
        let stage = rt.find("upscale-stage").unwrap();
        assert_eq!(comparing(&mut rt.state).divider, 0.5);
        drag(&mut rt, stage, 150.0);
        let right = comparing(&mut rt.state).divider;
        assert!(right > 0.6, "{right}");
        drag(&mut rt, stage, -250.0);
        let left = comparing(&mut rt.state).divider;
        assert!(left < 0.4, "{left}");
        assert!(comparing(&mut rt.state).grab.is_none());
    }
}
