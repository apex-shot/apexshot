//! Titles on the canvas: the ease after a new placement, grabbing a title, and
//! the blinking caret of the one being typed. Layout and drop stops come from
//! the GTK renderer.

use std::cell::Cell;
use std::time::Duration;

use rune::{Cursor, Phase, Tx};

use super::{Inspector, State, Tool};
use crate::capture::editor::composition::CompositionLayout;
use crate::capture::editor::window::motion_render::{
    paint_title_caret, paint_title_hover, paint_title_overlay, title_at, title_card_shift,
    title_caret_line, CardShift, MotionStage, TitleDrag,
};
use crate::recording::editor::model::MotionState;

const EASE_SECONDS: f64 = 0.32;
/// Pointer travel under this is a click.
const CLICK_SLOP: f64 = 4.0;
/// How long the title caret stays shown, and then hidden.
const BLINK_SECONDS: f64 = 0.5;
const CARET_WAKE: rune::WakeKey = rune::WakeKey::new(0x6361_7265);

#[derive(Default)]
pub(in crate::capture::editor::rune_image_editor) struct Title {
    ease_start: Option<f64>,
    hover: Option<(usize, [f64; 4])>,
    drag: Option<Grab>,
    /// Where the card stood in the last frame, and where an ease set off from.
    shown: Cell<Option<CardShift>>,
    from: Option<CardShift>,
    blink: Blink,
}

#[derive(Default)]
struct Blink {
    /// The line, caret byte and text length last seen, so that typing or
    /// moving the caret shows it at once.
    at: Option<(usize, usize, usize)>,
    since: f64,
    hidden: bool,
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

    /// Advances the title caret's blink; true when the canvas must repaint.
    fn blink_caret(&mut self, now: f64, tx: &mut Tx) -> bool {
        let at = self
            .title_caret()
            .map(|(line, byte)| (line, byte, self.model.text_segments[line].text.len()));
        let blink = &mut self.title.blink;
        let moved = at != blink.at;
        if moved {
            *blink = Blink {
                at,
                since: now,
                hidden: false,
            };
        }
        if at.is_none() {
            return moved;
        }
        let toggled = now - blink.since >= BLINK_SECONDS;
        if toggled {
            blink.hidden = !blink.hidden;
            blink.since = now;
        }
        let wait = (BLINK_SECONDS - (now - blink.since)).max(0.0);
        tx.wake_after_key(CARET_WAKE, Duration::from_secs_f64(wait));
        moved || toggled
    }

    /// A blank line draws nothing and holds no room. While it is typed, a
    /// zero-width stand-in keeps its place beside the card for the caret.
    fn hold_caret_line(&self, model: &mut MotionState) {
        if let Some((index, _)) = self.title_caret() {
            let text = &mut model.text_segments[index].text;
            if text.trim().is_empty() {
                text.push('\u{200B}');
            }
        }
    }

    /// The typed line's caret, in canvas points.
    fn caret_line(
        &self,
        context: &cairo::Context,
        scene: Scene,
        model: &MotionState,
    ) -> Option<((f64, f64), (f64, f64))> {
        let (index, byte) = self.title_caret()?;
        title_caret_line(context, scene.stage, scene.composition, model, index, byte)
    }

    /// Advances the ease, a live drag and the caret; true when the canvas must
    /// repaint.
    pub(in crate::capture::editor::rune_image_editor) fn poll_title(
        &mut self,
        now: f64,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = self.blink_caret(now, tx);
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
                let settled = self.settled_titles().map(|mut model| {
                    self.hold_caret_line(&mut model);
                    model
                });
                let to = scene.shift(&context, settled.as_ref());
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
        let Some(mut model) = self.canvas_titles() else {
            return;
        };
        self.hold_caret_line(&mut model);
        let model = &model;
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
                if !self.title.blink.hidden {
                    if let Some(line) = self.caret_line(context, scene, model) {
                        paint_title_caret(context, line);
                    }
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
                // A press off the titles leaves the line being typed.
                if self.motion.title.drag.is_none() && self.motion.text.content.focused {
                    tx.blur();
                }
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
                } else {
                    // A click goes on to type in the line it picked.
                    self.motion.edit_content(tx);
                    self.preview_dirty = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Ime, Key, KeyEvent, Mods, Pixels, Runtime};

    use super::*;
    use crate::capture::editor::rune_image_editor::{view, DEFAULT_HEIGHT, DEFAULT_WIDTH};
    use crate::capture::editor::state::EditorState;

    type Line = ((f64, f64), (f64, f64));

    /// The editor in Motion with one title just added.
    fn titled() -> Runtime<State> {
        let image = image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 0, 0, 255]));
        let editor = EditorState::new(image);
        let rendered = editor.render_final_image().unwrap();
        let (width, height) = rendered.dimensions();
        let mut state = State::load(None).unwrap();
        state.pixels = Pixels::from_rgba(width, height, rendered.into_raw());
        state.preview_size = (width as f32, height as f32);
        state.editor = Some(editor);
        state.empty = false;
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        for key in ["switch-motion", "motion-text-tab", "motion-text-add"] {
            rt.click(key);
        }
        rt.frame(0.1);
        rt
    }

    fn caret(s: &State) -> Option<Line> {
        let mut model = s.motion.canvas_titles()?;
        s.motion.hold_caret_line(&mut model);
        s.motion.caret_line(&scratch()?, s.title_scene()?, &model)
    }

    fn poll(rt: &mut Runtime<State>, now: f64) {
        rt.update(|s, tx| {
            s.motion.poll_title(now, tx);
        });
        rt.frame(now);
    }

    fn overlay(rt: &Runtime<State>) -> Vec<u8> {
        rt.state.overlay_image().unwrap().into_raw()
    }

    /// A bottom corner of the canvas, away from titles and toolbars.
    fn nowhere(s: &State) -> (f32, f32) {
        (4.0, s.canvas_size[1] - 4.0)
    }

    /// Presses and releases on the canvas, in its own points.
    fn press(rt: &mut Runtime<State>, (x, y): (f32, f32)) {
        let (cx, cy) = rt.find("canvas").unwrap();
        let [width, height] = rt.state.canvas_size;
        let (x, y) = (cx - width / 2.0 + x, cy - height / 2.0 + y);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.frame(0.2);
        rt.pointer_up(x, y);
        rt.frame(0.3);
    }

    /// The middle of a line's caret, which is on that line's text.
    fn on_line(rt: &Runtime<State>, index: usize) -> (f32, f32) {
        let s = &rt.state;
        let model = s.motion.canvas_titles().unwrap();
        let scene = s.title_scene().unwrap();
        let ((x0, y0), (x1, y1)) = title_caret_line(
            &scratch().unwrap(),
            scene.stage,
            scene.composition,
            &model,
            index,
            2,
        )
        .unwrap();
        (((x0 + x1) / 2.0) as f32, ((y0 + y1) / 2.0) as f32)
    }

    fn content_end(s: &State) -> (usize, usize) {
        let index = s.motion.model.selected_text.unwrap();
        (index, s.motion.model.text_segments[index].text.len())
    }

    #[test]
    fn a_clicked_title_line_is_typed_in_with_a_blinking_caret() {
        let mut rt = titled();
        rt.click("text-new");
        rt.frame(0.15);
        assert_eq!(rt.state.motion.model.selected_text, Some(1));
        assert_eq!(rt.state.motion.title_caret(), Some(content_end(&rt.state)));

        let first = on_line(&rt, 0);
        press(&mut rt, first);
        assert_eq!(rt.state.motion.model.selected_text, Some(0));
        assert!(rt.state.motion.text.content.focused);
        assert_eq!(rt.state.motion.title_caret(), Some(content_end(&rt.state)));

        poll(&mut rt, 1.0);
        let shown = overlay(&rt);
        poll(&mut rt, 1.2);
        assert!(!rt.state.motion.title.blink.hidden);
        poll(&mut rt, 1.5);
        assert!(rt.state.motion.title.blink.hidden);
        assert_ne!(overlay(&rt), shown, "the caret goes out");
        poll(&mut rt, 2.0);
        assert_eq!(overlay(&rt), shown, "and comes back");
        poll(&mut rt, 2.5);

        let before = caret(&rt.state).unwrap();
        rt.key(KeyEvent {
            key: Key::Text("W".into()),
            mods: Mods::default(),
        });
        rt.frame(2.6);
        poll(&mut rt, 2.6);
        let text = rt.state.motion.model.text_segments[0].text.clone();
        assert!(text.ends_with('W'), "{text}");
        assert_eq!(rt.state.motion.text.content.text, text);
        assert!(
            !rt.state.motion.title.blink.hidden,
            "typing shows the caret"
        );
        let after = caret(&rt.state).unwrap();
        assert!(after.0 .0 > before.0 .0, "{before:?} to {after:?}");

        // Input methods commit into the same field.
        rt.ime(Ime::Commit("é".into()));
        rt.frame(2.7);
        assert!(rt.state.motion.model.text_segments[0].text.ends_with("Wé"));
        assert_eq!(rt.state.motion.title_caret(), Some(content_end(&rt.state)));
    }

    #[test]
    fn a_line_tab_puts_the_caret_in_that_line() {
        let mut rt = titled();
        rt.click("text-new");
        rt.click("text-line-0");
        rt.frame(0.2);
        assert!(rt.state.motion.text.content.focused);
        assert_eq!(rt.state.motion.title_caret(), Some(content_end(&rt.state)));
        assert_eq!(content_end(&rt.state).0, 0);
    }

    #[test]
    fn the_caret_leaves_with_the_selection_and_during_playback() {
        let mut rt = titled();
        assert!(rt.state.motion.title_caret().is_some());

        let blank = nowhere(&rt.state);
        press(&mut rt, blank);
        assert!(!rt.state.motion.text.content.focused);
        assert_eq!(rt.state.motion.title_caret(), None);

        let line = on_line(&rt, 0);
        press(&mut rt, line);
        assert!(rt.state.motion.title_caret().is_some());
        rt.update(|s, tx| s.toggle_playback(tx));
        assert_eq!(rt.state.motion.title_caret(), None);
        assert!(rt.state.overlay_image().is_none());

        rt.update(|s, _| s.motion.stop_playback());
        assert!(rt.state.motion.title_caret().is_some());
        rt.click("motion-tab");
        rt.frame(0.5);
        assert_eq!(rt.state.motion.title_caret(), None);
        let without = overlay(&rt);
        rt.update(|s, _| s.motion.title.blink.hidden = true);
        assert_eq!(overlay(&rt), without);
    }

    #[test]
    fn an_emptied_line_keeps_its_caret_and_its_room() {
        let mut rt = titled();
        let length = content_end(&rt.state).1;
        for _ in 0..length {
            rt.key(KeyEvent {
                key: Key::Backspace,
                mods: Mods::default(),
            });
        }
        rt.frame(0.2);
        assert_eq!(rt.state.motion.model.text_segments[0].text, "");
        assert_eq!(rt.state.motion.title_caret(), Some((0, 0)));
        assert!(caret(&rt.state).is_some());
        let shift = rt.state.motion.card_shift(rt.state.title_scene()).unwrap();
        assert_ne!(shift, CardShift::default(), "the card stays clear");
        // The stand-in is the canvas's alone.
        let still = rt.state.motion.still_titles().unwrap();
        assert_eq!(still.text_segments[0].text, "");
    }
}
