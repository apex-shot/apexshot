//! Moving titles around the card: the ease after a new placement, and grabbing
//! a title on the canvas. Layout and drop stops come from the GTK renderer.

use std::cell::Cell;

use rune::{Cursor, Phase, Tx};

use super::{Inspector, State, Tool};
use crate::capture::editor::composition::CompositionLayout;
use crate::capture::editor::window::motion_render::{
    paint_title_hover, paint_title_overlay, title_at, title_card_shift, CardShift, MotionStage,
    TitleDrag,
};
use crate::recording::editor::model::MotionState;

const EASE_SECONDS: f64 = 0.32;
/// Pointer travel under this is a click.
const CLICK_SLOP: f64 = 4.0;

#[derive(Default)]
pub(in crate::capture::editor::rune_image_editor) struct Title {
    ease_start: Option<f64>,
    hover: Option<(usize, [f64; 4])>,
    drag: Option<Grab>,
    /// Where the card stood in the last frame, and where an ease set off from.
    shown: Cell<Option<CardShift>>,
    from: Option<CardShift>,
}

struct Grab {
    title: TitleDrag,
    moved: bool,
    last_tick: Option<f64>,
    shift: CardShift,
    goal: CardShift,
}

/// The frame and composition the titles are laid out in, in canvas points.
#[derive(Clone, Copy)]
pub(in crate::capture::editor::rune_image_editor) struct Scene {
    stage: MotionStage,
    composition: CompositionLayout,
    /// The camera pose the card is shown in.
    pose: crate::recording::editor::model::MotionTransform,
}

impl Scene {
    fn shift(&self, context: &cairo::Context, motion: Option<&MotionState>) -> CardShift {
        motion.map_or_else(CardShift::default, |motion| {
            title_card_shift(context, self.stage, self.composition, motion, self.pose)
        })
    }
}

fn scratch() -> Option<cairo::Context> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok()?;
    cairo::Context::new(&surface).ok()
}

impl Inspector {
    /// The anchor and alignment of the selected title clip.
    pub(super) fn placement(&self) -> (u8, u8) {
        self.model
            .text_group_indices()
            .next()
            .map_or((1, 1), |index| {
                let format = &self.model.text_segments[index].format;
                (format.outside_anchor, format.outside_alignment)
            })
    }

    fn settle_title(&mut self) {
        for line in &mut self.model.text_segments {
            let format = &mut line.format;
            format.outside_from_anchor = None;
            format.outside_from_alignment = None;
            format.outside_card_start = None;
            format.outside_drag_offset = (0.0, 0.0);
            format.outside_mix = 1.0;
        }
        self.title.ease_start = None;
    }

    /// Sends the clip to another stop and eases there from where the card
    /// stands now. A `dragged` title is already at its stop.
    pub(super) fn move_title(&mut self, target: (u8, u8), dragged: bool) {
        self.settle_title();
        let from = self.placement();
        if from == target && !dragged {
            return;
        }
        let from = if dragged { target } else { from };
        self.title.from = self.title.shown.get();
        self.edit_placement(|format| {
            format.free_position = false;
            format.outside_from_anchor = Some(from.0);
            format.outside_from_alignment = Some(from.1);
            format.outside_mix = 0.0;
            (format.outside_anchor, format.outside_alignment) = target;
        });
    }

    /// Advances the ease and a live drag; true when the canvas must repaint.
    pub(in crate::capture::editor::rune_image_editor) fn poll_title(
        &mut self,
        now: f64,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = false;
        if let Some(grab) = &mut self.title.drag {
            if grab.shift != grab.goal {
                let elapsed = grab
                    .last_tick
                    .map_or(1.0 / 60.0, |last| (now - last).min(0.05));
                grab.last_tick = Some(now);
                grab.shift = grab.shift.lerp(grab.goal, 1.0 - (-elapsed / 0.085).exp());
                if (grab.shift.x - grab.goal.x).hypot(grab.shift.y - grab.goal.y) < 0.3 {
                    grab.shift = grab.goal;
                }
                tx.request_poll();
                changed = true;
            } else {
                grab.last_tick = None;
            }
        }
        let easing = self
            .model
            .text_segments
            .iter()
            .any(|line| line.format.outside_from_anchor.is_some());
        if !easing {
            self.title.ease_start = None;
            return changed;
        }
        let start = *self.title.ease_start.get_or_insert(now);
        let progress = ((now - start) / EASE_SECONDS).clamp(0.0, 1.0);
        if progress >= 1.0 {
            self.settle_title();
        } else {
            let mix = progress * progress * (3.0 - 2.0 * progress);
            for line in &mut self.model.text_segments {
                if line.format.outside_from_anchor.is_some() {
                    line.format.outside_mix = mix;
                }
            }
            tx.request_poll();
        }
        true
    }

    /// How far the canvas moves the card to clear the titles, in canvas points.
    pub(in crate::capture::editor::rune_image_editor) fn card_shift(
        &self,
        scene: Option<Scene>,
    ) -> Option<CardShift> {
        // A played frame arrives already laid out.
        let scene = scene.filter(|_| self.active() && !self.live())?;
        let shift = match &self.title.drag {
            Some(grab) if grab.moved => grab.shift,
            _ => {
                let context = scratch()?;
                let to = scene.shift(&context, self.settled_titles().as_ref());
                let easing = self
                    .model
                    .text_segments
                    .iter()
                    .find(|line| line.format.outside_from_anchor.is_some());
                match (easing, self.title.from) {
                    (Some(line), Some(from)) => from.lerp(to, line.format.outside_mix),
                    _ => to,
                }
            }
        };
        self.title.shown.set(Some(shift));
        Some(shift)
    }

    pub(in crate::capture::editor::rune_image_editor) fn paint_titles(
        &self,
        context: &cairo::Context,
        scene: Scene,
    ) {
        let Some(model) = &self.canvas_titles() else {
            return;
        };
        match &self.title.drag {
            Some(grab) if grab.moved => {
                grab.title
                    .paint(context, scene.stage, scene.composition, model)
            }
            _ => {
                paint_title_overlay(context, scene.stage, scene.composition, model);
                if let Some((_, bounds)) = self.title.hover {
                    paint_title_hover(context, bounds);
                }
            }
        }
    }

    pub(in crate::capture::editor::rune_image_editor) fn title_cursor(&self) -> Cursor {
        match (&self.title.drag, self.title.hover) {
            (Some(grab), _) if grab.moved => Cursor::Grabbing,
            (_, Some(_)) => Cursor::Grab,
            _ => Cursor::Default,
        }
    }
}

impl State {
    pub(in crate::capture::editor::rune_image_editor) fn title_scene(&self) -> Option<Scene> {
        let editor = self.editor.as_ref()?;
        let (x, y, w, h) = self.image_rect()?;
        Some(Scene {
            stage: MotionStage::filled_rect(x.into(), y.into(), w.into(), h.into()),
            composition: editor.background_layout_for(&editor.working_image),
            pose: self.transform().motion_transform(),
        })
    }

    /// Tracks the title under the pointer; true when the view changed.
    pub(in crate::capture::editor::rune_image_editor) fn hover_title(
        &mut self,
        x: f32,
        y: f32,
    ) -> bool {
        let hover = match (self.title_scene(), self.motion.canvas_titles(), scratch()) {
            (Some(scene), Some(model), Some(context)) if self.motion.title.drag.is_none() => {
                title_at(
                    &context,
                    scene.stage,
                    scene.composition,
                    &model,
                    (x.into(), y.into()),
                )
            }
            _ => None,
        };
        let changed = hover != self.motion.title.hover;
        self.motion.title.hover = hover;
        changed
    }

    pub(in crate::capture::editor::rune_image_editor) fn drag_title(
        &mut self,
        phase: Phase,
        (x, y): (f32, f32),
        (dx, dy): (f32, f32),
        cancelled: bool,
        tx: &mut Tx,
    ) {
        let (Some(scene), Some(context)) = (self.title_scene(), scratch()) else {
            return;
        };
        match phase {
            Phase::Down => {
                self.motion.settle_title();
                let Some(model) = self.motion.canvas_titles() else {
                    return;
                };
                self.motion.title.drag = TitleDrag::begin(
                    &context,
                    scene.stage,
                    scene.composition,
                    &model,
                    (x.into(), y.into()),
                )
                .map(|title| {
                    let shift = scene.shift(&context, Some(&model));
                    let shift = self.motion.title.shown.get().unwrap_or(shift);
                    Grab {
                        title,
                        moved: false,
                        last_tick: None,
                        shift,
                        goal: shift,
                    }
                });
            }
            Phase::Move => {
                let Some(model) = self.motion.canvas_titles() else {
                    return;
                };
                let Some(grab) = &mut self.motion.title.drag else {
                    return;
                };
                let (dx, dy) = (f64::from(dx), f64::from(dy));
                if !grab.moved && dx.hypot(dy) < CLICK_SLOP {
                    return;
                }
                grab.moved = true;
                self.motion.title.hover = None;
                grab.title
                    .update(&context, scene.stage, scene.composition, &model, dx, dy);
                // Make room at the stop the title has snapped to.
                let mut moved = model;
                for line in &mut moved.text_segments {
                    line.format.outside_from_anchor = None;
                    (line.format.outside_anchor, line.format.outside_alignment) =
                        grab.title.target();
                }
                grab.goal = scene.shift(&context, Some(&moved));
                tx.request_poll();
            }
            Phase::Up => {
                let Some(grab) = self.motion.title.drag.take() else {
                    return;
                };
                if cancelled {
                    return;
                }
                let index = grab.title.index();
                let playhead = self.motion.model.playhead;
                if self.motion.tool != Some(Tool::Text)
                    || self.motion.model.selected_text != Some(index)
                {
                    self.motion.tool = Some(Tool::Text);
                    self.motion.select_text(index);
                    self.motion.model.playhead = playhead;
                    self.reset_inspectors(tx);
                }
                if grab.moved {
                    self.motion.title.shown.set(Some(grab.shift));
                    self.motion.move_title(grab.title.target(), true);
                    tx.request_poll();
                }
            }
        }
    }
}
