//! A single active tile drives polling. Inactive text tiles reuse one raster;
//! camera tiles share the existing preview and only sample it on hover.
use super::{Edge, Effect, Inspector, State, Theme};
use crate::capture::editor::image_transform::StaticImageTransform;
use crate::capture::editor::rune_image_editor::render::{preview_proxy, Proxies, THUMBNAIL_EDGE};
use crate::capture::editor::state::export::PoseScene;
use crate::capture::editor::{
    render::{apply_background_blur, cairo_argb_to_rgba_image, rgba_image_to_surface},
    window::{
        font_previews::preview_lines,
        motion_render::{paint_edge_animation, paint_text_tile, MotionStage},
    },
};
use crate::recording::editor::model::MotionTextSegment;
use crate::recording::editor::model::{
    MotionEffectTransformTiming, MotionState, MotionTextScope, MotionTimingKind,
};
use cairo::{Context, Format, ImageSurface};
use rune::{el, Color, El, LineCap, Pixels, Shape, Tx};
use std::cell::RefCell;

const WIDTH: i32 = 233;
const HEIGHT: i32 = 126;
const EDGE_SECONDS: f64 = 0.9;
/// The picture area of a two-to-a-row tile.
const SCOPE_SIZE: (i32, i32) = (132, 48);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::capture::editor::rune_image_editor) enum Sample {
    Text(Effect, u8),
    Edge(Edge, bool),
    /// The current text effect, applied by letter, word, line or block.
    Scope(Effect, u8, MotionTextScope),
    /// The dot that shows a clip's timing.
    Timing,
    Layout(usize),
}

/// Rest at the end of a looping preview.
const HOLD_SECONDS: f64 = 0.55;

/// A preset tile's scene and the move it plays.
pub(super) struct Move {
    scene: PoseScene,
    titles: Option<MotionState>,
    from: StaticImageTransform,
    to: StaticImageTransform,
    timing: MotionEffectTransformTiming,
}

fn between(a: StaticImageTransform, b: StaticImageTransform, p: f64) -> StaticImageTransform {
    let mix = |a: f64, b: f64| a + (b - a) * p;
    StaticImageTransform {
        zoom: mix(a.zoom, b.zoom),
        yaw: mix(a.yaw, b.yaw),
        pitch: mix(a.pitch, b.pitch),
        roll: mix(a.roll, b.roll),
        pos_x: mix(a.pos_x, b.pos_x),
        pos_y: mix(a.pos_y, b.pos_y),
        perspective: mix(a.perspective, b.perspective),
    }
}

/// How far back toward the clip's start the preview draws before it replays
/// the move. It never cuts away from the pose the tile shows.
const DRAW_BACK: f64 = 0.55;
const DRAW_BACK_SECONDS: f64 = 0.6;

/// The move's frame at `elapsed`: ease back from the layout, then travel into
/// it on the clip's curve, resting there before the next pass.
fn render_move(frame: &Pixels, motion: &Move, elapsed: f64) -> Option<()> {
    let duration = motion.timing.transition_duration.clamp(0.4, 2.0);
    let at = elapsed % (DRAW_BACK_SECONDS + duration + HOLD_SECONDS);
    let back = between(motion.to, motion.from, DRAW_BACK);
    let pose = if at < DRAW_BACK_SECONDS {
        let p = at / DRAW_BACK_SECONDS;
        between(motion.to, back, p * p * (3.0 - 2.0 * p))
    } else {
        let p = ((at - DRAW_BACK_SECONDS) / duration).min(1.0);
        between(back, motion.to, motion.timing.apply(p))
    };
    let width = 530;
    let height = (f64::from(width) * motion.scene.aspect()).round().max(1.0) as u32;
    let mut image =
        motion
            .scene
            .render_titled(pose, width, height, true, motion.titles.as_ref())?;
    // Match the tile's rounded corners.
    let radius = f64::from(width) * 12.0 / 265.0;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let dx = (radius - x).max(x - (f64::from(width) - radius)).max(0.0);
        let dy = (radius - y).max(y - (f64::from(height) - radius)).max(0.0);
        let cover = (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
        pixel[3] = (f64::from(pixel[3]) * cover).round() as u8;
    }
    frame.set(width, height, image.into_raw());
    Some(())
}

#[derive(Default)]
pub(super) struct TextCache {
    source: RefCell<Option<(Vec<MotionTextSegment>, bool, Pixels)>>,
}

pub(super) struct Hover {
    pub sample: Sample,
    pub frame: Pixels,
    start: Option<f64>,
    last: f64,
    card: Option<ImageSurface>,
    light: bool,
    layout: Option<Move>,
}

fn render(
    frame: &Pixels,
    (width, height): (i32, i32),
    paint: impl FnOnce(&Context) -> f64,
) -> Option<()> {
    let mut surface = ImageSurface::create(Format::ARgb32, width * 2, height * 2).ok()?;
    let cr = Context::new(&surface).ok()?;
    cr.scale(2.0, 2.0);
    let softness = paint(&cr);
    drop(cr);
    let stride = surface.stride() as usize;
    // At thumbnail resolution the normal Focus resampling becomes sharp
    // before the fade is visible. Keep the blur legible through the middle
    // of the preview. Filter premultiplied channels together to avoid halos.
    if softness > 0.0 {
        let mut pixels = image::RgbaImage::from_raw(
            (width * 2) as u32,
            (height * 2) as u32,
            surface.data().ok()?.to_vec(),
        )?;
        apply_background_blur(&mut pixels, softness, 0.30);
        surface.data().ok()?.copy_from_slice(pixels.as_raw());
    }
    let image = cairo_argb_to_rgba_image(
        (width * 2) as u32,
        (height * 2) as u32,
        stride,
        surface.data().ok()?.as_ref(),
    );
    frame.set(image.width(), image.height(), image.into_raw());
    Some(())
}

fn ink(light: bool) -> gtk4::gdk::RGBA {
    let v = if light { 0.14 } else { 0.94 };
    gtk4::gdk::RGBA::new(v, v, v, 1.0)
}

pub(super) fn text_background(m: &Inspector, t: &Theme) -> Pixels {
    let light = t.bg == Color::WHITE;
    let lines = preview_lines(&m.model.text_segments, m.model.selected_text.unwrap_or(0));
    let mut cached = m.text_cache.source.borrow_mut();
    if let Some((old, theme, frame)) = cached.as_ref() {
        if *old == lines && *theme == light {
            return frame.clone();
        }
    }
    let frame = Pixels::new();
    render(&frame, (WIDTH, HEIGHT), |cr| {
        paint_text_tile(cr, WIDTH, HEIGHT, &lines, None, ink(light));
        0.0
    });
    *cached = Some((lines, light, frame.clone()));
    frame
}

fn card_snapshot(pixels: &Pixels) -> Option<ImageSurface> {
    pixels.with_rgba(|w, h, data| {
        if w == 0 || h == 0 {
            return None;
        }
        let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, data)?;
        let scale = (WIDTH as f64 / w as f64).min(HEIGHT as f64 / h as f64);
        let thumb = image::imageops::thumbnail(
            &source,
            (w as f64 * scale).round().max(1.0) as u32,
            (h as f64 * scale).round().max(1.0) as u32,
        );
        rgba_image_to_surface(&thumb)
    })?
}

impl State {
    pub(super) fn hover_effect(&mut self, sample: Sample, over: bool, light: bool, tx: &mut Tx) {
        if !over {
            if self
                .motion
                .hover
                .as_ref()
                .is_some_and(|hover| hover.sample == sample)
            {
                self.motion.hover = None;
            }
            return;
        }
        let card = match sample {
            Sample::Edge(..) => {
                let Some(card) = card_snapshot(&self.pixels) else {
                    return;
                };
                Some(card)
            }
            _ => None,
        };
        self.motion.hover = Some(Hover {
            sample,
            frame: Pixels::new(),
            start: None,
            last: -1.0,
            card,
            light,
            layout: None,
        });
        tx.request_poll();
    }

    /// Plays the move from where the clip starts to a preset.
    pub(in crate::capture::editor::rune_image_editor) fn hover_layout(
        &mut self,
        sample: Sample,
        to: StaticImageTransform,
        over: bool,
        light: bool,
        tx: &mut Tx,
    ) {
        if !over {
            self.hover_effect(sample, false, light, tx);
            return;
        }
        let Some(editor) = &self.editor else { return };
        let (proxy, _) = preview_proxy(
            editor.export_snapshot()(),
            THUMBNAIL_EDGE,
            &mut Proxies::default(),
        );
        let Ok(scene) = proxy.pose_scene(THUMBNAIL_EDGE, true) else {
            return;
        };
        let clip = self.motion.model.selected_segment();
        let timing = clip.map_or_else(Default::default, |clip| clip.timing);
        let mut from = StaticImageTransform {
            perspective: to.perspective,
            ..Default::default()
        };
        if let Some(clip) = clip {
            let pose = clip.incoming_pose();
            from = StaticImageTransform {
                zoom: pose.scale,
                yaw: pose.rotation_y,
                pitch: pose.rotation_x,
                roll: pose.rotation_z,
                pos_x: pose.pos_x,
                pos_y: pose.pos_y,
                perspective: to.perspective,
            };
        }
        self.motion.hover = Some(Hover {
            sample,
            frame: Pixels::new(),
            start: None,
            last: -1.0,
            card: None,
            light,
            layout: Some(Move {
                scene,
                titles: self.motion.settled_titles(),
                from,
                to,
                timing,
            }),
        });
        tx.request_poll();
    }
}

impl Inspector {
    /// How far through its move the hovered timing dot is.
    pub(super) fn timing_progress(&self, seconds: f64) -> Option<f64> {
        let hover = self.hover.as_ref()?;
        (hover.sample == Sample::Timing).then(|| {
            let seconds = seconds.max(0.05);
            (hover.last.max(0.0) % (seconds + HOLD_SECONDS) / seconds).min(1.0)
        })
    }

    pub(in crate::capture::editor::rune_image_editor) fn poll_hover(
        &mut self,
        now: f64,
        tx: &mut Tx,
    ) -> bool {
        let Some(hover) = self.hover.as_mut() else {
            return false;
        };
        let start = *hover.start.get_or_insert(now);
        let elapsed = now - start;
        if matches!(hover.sample, Sample::Edge(..)) && elapsed >= EDGE_SECONDS {
            self.hover = None;
            return true;
        }
        let due = start + hover.last + 1.0 / 30.0;
        if now < due {
            tx.wake_at(due);
            return false;
        }
        hover.last = elapsed;
        tx.wake_at(now + 1.0 / 30.0);
        let model = &self.model;
        // The timing dot is drawn by the view; only its clock advances here.
        if hover.sample == Sample::Timing {
            return true;
        }
        if let Some(motion) = &hover.layout {
            return render_move(&hover.frame, motion, elapsed).is_some();
        }
        let size = match hover.sample {
            Sample::Scope(..) => SCOPE_SIZE,
            _ => (WIDTH, HEIGHT),
        };
        render(&hover.frame, size, |cr| match hover.sample {
            Sample::Layout(_) => 0.0,
            Sample::Timing => 0.0,
            Sample::Scope(effect, phase, scope) => {
                let mut lines =
                    preview_lines(&model.text_segments, model.selected_text.unwrap_or(0));
                for line in &mut lines {
                    super::text::choose_effect(line, phase, effect);
                    line.set_phase_scope(phase, scope);
                }
                paint_text_tile(
                    cr,
                    SCOPE_SIZE.0,
                    SCOPE_SIZE.1,
                    &lines,
                    Some((effect, phase, elapsed)),
                    ink(hover.light),
                );
                0.0
            }
            Sample::Text(effect, phase) => {
                let mut lines =
                    preview_lines(&model.text_segments, model.selected_text.unwrap_or(0));
                for line in &mut lines {
                    super::text::choose_effect(line, phase, effect);
                }
                paint_text_tile(
                    cr,
                    WIDTH,
                    HEIGHT,
                    &lines,
                    Some((effect, phase, elapsed)),
                    ink(hover.light),
                );
                if effect != Effect::Focus {
                    return 0.0;
                }
                let duration = lines[0].phase_duration(phase).max(0.05);
                let hold = if phase == 2 { 0.45 } else { 0.5 };
                let cycle = elapsed % (duration + hold);
                if cycle >= duration {
                    return 0.0;
                }
                let p = cycle / duration;
                if phase == 2 {
                    p
                } else {
                    1.0 - p
                }
            }
            Sample::Edge(effect, exit) => {
                let Some(card) = &hover.card else { return 0.0 };
                let stage = MotionStage::output(WIDTH.into(), HEIGHT.into());
                paint_edge_animation(cr, stage, effect, exit, elapsed / EDGE_SECONDS, || {
                    let _ = cr.set_source_surface(
                        card,
                        (WIDTH - card.width()) as f64 / 2.0,
                        (HEIGHT - card.height()) as f64 / 2.0,
                    );
                    let _ = cr.paint();
                });
                if effect != Edge::Focus {
                    return 0.0;
                }
                let p = elapsed / EDGE_SECONDS;
                if exit {
                    p
                } else {
                    1.0 - p
                }
            }
        })
        .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hovering_fade_changes_the_tile_but_never_the_project() {
        let mut m = Inspector::default();
        let pixels = Pixels::from_rgba(32, 18, vec![255; 32 * 18 * 4]);
        m.hover = Some(Hover {
            sample: Sample::Edge(Edge::Fade, false),
            card: Some(card_snapshot(&pixels).unwrap()),
            frame: Pixels::new(),
            start: None,
            last: -1.0,
            light: false,
            layout: None,
        });
        let mut tx = Tx::default();
        assert!(m.poll_hover(0.0, &mut tx));
        let first = m.hover.as_ref().unwrap().frame.rgba();
        assert!(!m.poll_hover(0.01, &mut tx));
        assert!(m.poll_hover(0.45, &mut tx));
        assert_ne!(first, m.hover.as_ref().unwrap().frame.rgba());
        assert!(m.poll_hover(0.91, &mut tx));
        assert!(m.hover.is_none());
        assert_eq!(m.model.enter_animation, Edge::None);
    }
}
