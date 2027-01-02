//! The right sidebar's Transform panel: Zoom/Tilt tabs, the draggable preview
//! card, the sliders and the layout tiles.

use crate::i18n;
use rune::{col, el, row, Color, Cursor, El, Phase, Pixels, SurfaceFit, Tx};

use super::icons::{self, Icon};
use super::theme::{Theme, SIDEBAR_WIDTH};
use super::widgets;
use super::Sample;
use super::{RuneImageEditorState, TransformTab};
use crate::capture::editor::image_transform::StaticImageTransform;
use crate::capture::editor::state::export::PoseScene;
use crate::capture::editor::state::EditorState;
use crate::capture::editor::window::static_transform_preview::TRANSFORM_LAYOUTS;
use crate::recording::editor::model::{
    MotionState, MotionTextSegment, MAX_MOTION_ZOOM, MIN_MOTION_ZOOM,
};

const WIDTH: f32 = SIDEBAR_WIDTH - 32.0;
/// The preview takes the frame's shape, no taller than this.
const PREVIEW_MAX_HEIGHT: f32 = 160.0;
const RADIUS: f32 = 6.0;
/// Two layout tiles and a 6px gap across the content column.
const TILE_WIDTH: f32 = (WIDTH - 1.0 - 6.0) / 2.0;
/// Longest edge of the card texture behind the thumbnails.
const CARD_EDGE: u32 = 640;
const KNOB: f64 = 12.0;
/// Device pixels per logical point in the rendered thumbnails, moving or not.
const DENSITY: f64 = 2.0;

type Raster = (u32, u32, Vec<u8>);
type SceneRect = (f32, f32, f32, f32);

/// What of a Motion project shows in a thumbnail.
pub(super) type Titles = (Vec<MotionTextSegment>, f64);

pub(super) fn titles_of(motion: &MotionState) -> Titles {
    (motion.text_segments.clone(), motion.playhead)
}

/// Draws the thumbnails. It runs on the render worker, or inline in tests.
#[derive(Default)]
pub(super) struct ViewBuilder {
    scene: Option<PoseScene>,
    drawn_preview: Option<StaticImageTransform>,
    drawn_titles: Option<Titles>,
}

/// The thumbnails that changed.
pub(super) struct ViewUpdate {
    preview: Option<(Raster, SceneRect)>,
    tiles: Option<(Vec<Raster>, f32)>,
}

impl ViewBuilder {
    /// Draws what changed, sending the preview ahead of the layout tiles.
    pub(super) fn build(
        &mut self,
        editor: &EditorState,
        rebuild: bool,
        pose: StaticImageTransform,
        motion: Option<&MotionState>,
        emit: &mut dyn FnMut(ViewUpdate),
    ) {
        let rebuilt = rebuild || self.scene.is_none();
        if rebuilt {
            match editor.pose_scene(CARD_EDGE, true) {
                Ok(scene) => self.scene = Some(scene),
                Err(error) => {
                    eprintln!("Failed to render transform previews: {error}");
                    return;
                }
            }
        }
        let titles = motion.map(titles_of);
        let retitled = self.drawn_titles != titles;
        self.drawn_titles = titles;
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        if rebuilt || retitled || self.drawn_preview != Some(pose) {
            if let Some(preview) = preview_card(scene, pose, motion) {
                self.drawn_preview = Some(pose);
                emit(ViewUpdate {
                    preview: Some(preview),
                    tiles: None,
                });
            }
        }
        // A pose step leaves the preset tiles alone.
        if rebuilt || retitled {
            let width = (f64::from(TILE_WIDTH) * DENSITY) as u32;
            let height = (f64::from(width) * scene.aspect()).round().max(1.0) as u32;
            let tiles = TRANSFORM_LAYOUTS
                .iter()
                .filter_map(|layout| {
                    let mut image =
                        scene.render_titled(layout.pose(), width, height, true, motion)?;
                    round_corners(&mut image, f64::from(RADIUS) * DENSITY);
                    Some((width, height, image.into_raw()))
                })
                .collect();
            emit(ViewUpdate {
                preview: None,
                tiles: Some((tiles, (f64::from(height) / DENSITY) as f32)),
            });
        }
    }
}

#[derive(Default)]
pub(super) struct TransformViews {
    /// Used only when there is no render worker.
    builder: ViewBuilder,
    stale: bool,
    pub(super) requested_pose: Option<StaticImageTransform>,
    pub(super) dragging: bool,
    preview: Pixels,
    /// Where the scene sits inside the preview, in logical points.
    scene_rect: SceneRect,
    /// One per preset.
    tiles: Vec<Pixels>,
    tile_height: f32,
}

impl TransformViews {
    /// The document behind the thumbnails changed.
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
    }

    pub(super) fn stale(&self) -> bool {
        self.stale
    }

    pub(super) fn take_stale(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    /// Writes into the existing images, so a redraw never blanks a thumbnail.
    pub(super) fn apply(&mut self, update: ViewUpdate) {
        if let Some(((width, height, bytes), rect)) = update.preview {
            self.preview.set(width, height, bytes);
            self.scene_rect = rect;
        }
        if let Some((tiles, tile_height)) = update.tiles {
            self.tiles.resize_with(tiles.len(), Pixels::new);
            for (tile, (width, height, bytes)) in self.tiles.iter_mut().zip(tiles) {
                tile.set(width, height, bytes);
            }
            self.tile_height = tile_height;
        }
    }
}

impl RuneImageEditorState {
    /// Tilt mirrors the camera. Zoom shows the entire scene under its viewport.
    pub(super) fn preview_pose(&self) -> StaticImageTransform {
        let pose = self.transform();
        match self.transform_tab {
            TransformTab::Tilt => pose,
            TransformTab::Zoom => StaticImageTransform {
                zoom: 1.0,
                pos_x: 0.0,
                pos_y: 0.0,
                ..pose
            },
        }
    }

    /// Draws the thumbnails inline, for when there is no render worker.
    pub(super) fn build_transform_views(&mut self) {
        let Some(editor) = &self.editor else {
            return;
        };
        let pose = self.preview_pose();
        let rebuild = self.transform_views.take_stale();
        let titles = self.motion.settled_titles();
        let mut updates = Vec::new();
        self.transform_views
            .builder
            .build(editor, rebuild, pose, titles.as_ref(), &mut |update| {
                updates.push(update)
            });
        for update in updates {
            self.transform_views.apply(update);
        }
    }

    /// Moves the preview knob to a point in the well: the zoom viewport in the
    /// Zoom tab, the tilt in the Tilt tab.
    fn drag_transform_knob(&mut self, x: f32, y: f32) {
        self.transform_views.dragging = true;
        let (left, top, width, height) = self.transform_views.scene_rect;
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let axis = |point: f32, extent: f32| {
            let half = f64::from(extent) * 0.5;
            ((f64::from(point) - half) / (half - KNOB - 2.0).max(1.0)).clamp(-1.0, 1.0)
        };
        let (x, y) = (axis(x - left, width), axis(y - top, height));
        let mut pose = self.transform();
        match self.transform_tab {
            TransformTab::Tilt => pose.tilt_to(x, y),
            TransformTab::Zoom => {
                pose.pos_x = x;
                pose.pos_y = y;
            }
        }
        self.set_transform(pose);
    }
}

fn preview_card(
    scene: &PoseScene,
    pose: StaticImageTransform,
    motion: Option<&MotionState>,
) -> Option<(Raster, SceneRect)> {
    let (well_w, well_h) = (f64::from(WIDTH - 1.0), f64::from(PREVIEW_MAX_HEIGHT));
    let fit_w = well_w.min(well_h / scene.aspect().max(0.001));
    let fit_h = fit_w * scene.aspect();
    let mut image = scene.render_titled(
        pose,
        (fit_w * DENSITY).round().max(1.0) as u32,
        (fit_h * DENSITY).round().max(1.0) as u32,
        false,
        motion,
    )?;
    round_corners(&mut image, f64::from(RADIUS) * DENSITY);
    let (width, height) = image.dimensions();
    let left = (well_w - fit_w) * 0.5;
    Some((
        (width, height, image.into_raw()),
        (left as f32, 0.0, fit_w as f32, fit_h as f32),
    ))
}

/// The knob, and in the Zoom tab the lit viewport. These are
/// elements rather than pixels so they follow the pointer at once.
fn controller(s: &RuneImageEditorState) -> Vec<El> {
    let (left, top, width, height) = s.transform_views.scene_rect;
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let pose = s.transform();
    let zooming = s.transform_tab() == TransformTab::Zoom;
    let (x, y) = if zooming {
        (pose.pos_x, pose.pos_y)
    } else {
        (
            pose.yaw / StaticImageTransform::MAX_TILT,
            pose.pitch / StaticImageTransform::MAX_TILT,
        )
    };
    let knob = KNOB as f32;
    let cx = width * 0.5 + x as f32 * (width * 0.5 - knob - 2.0).max(0.0);
    let cy = height * 0.5 + y as f32 * (height * 0.5 - knob - 2.0).max(0.0);
    let mut parts = Vec::new();
    if zooming {
        let (vw, vh) = (width / pose.zoom as f32, height / pose.zoom as f32);
        let x0 = (cx - vw * 0.5).clamp(0.0, width);
        let x1 = (cx + vw * 0.5).clamp(0.0, width);
        let y0 = (cy - vh * 0.5).clamp(0.0, height);
        let y1 = (cy + vh * 0.5).clamp(0.0, height);
        parts.push(
            el().absolute(left + x0, top + y0)
                .size(x1 - x0, y1 - y0)
                .radius(RADIUS)
                .fill(Color::WHITE.alpha(0.16))
                .inert(),
        );
    }
    parts.push(
        el().key("transform-knob")
            .absolute(left + cx - knob, top + cy - knob)
            .size(knob * 2.0, knob * 2.0)
            .radius(knob)
            .fill(Color::srgb(0xD9D9D9).alpha(0.86))
            .border(1.4, Color::srgb(0xFF670D))
            .inert(),
    );
    parts
}

fn round_corners(image: &mut image::RgbaImage, radius: f64) {
    let (width, height) = image.dimensions();
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let dx = (radius - x).max(x - (f64::from(width) - radius)).max(0.0);
        let dy = (radius - y).max(y - (f64::from(height) - radius)).max(0.0);
        let coverage = (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
        pixel[3] = (f64::from(pixel[3]) * coverage).round() as u8;
    }
}

pub(super) fn transform_panel(s: &RuneImageEditorState, t: &Theme) -> El {
    let pose = s.transform();
    let tab = s.transform_tab();
    let tilt = tab == TransformTab::Tilt;

    let tabs = widgets::segment_tray("transform-tabs", t)
        .child(mode_tab(
            "tab-zoom",
            &i18n::t("Zoom"),
            Icon::Zoom,
            TransformTab::Zoom,
            tab,
            t,
        ))
        .child(mode_tab(
            "tab-tilt",
            &i18n::t("Tilt"),
            Icon::Tilt,
            TransformTab::Tilt,
            tab,
            t,
        ));
    let identity = pose.is_identity();
    let reset = widgets::icon_button(
        "reset-transform",
        Icon::Reset,
        &i18n::t("Reset transforms"),
        false,
        t,
    )
    .size(22.0, 22.0)
    .disabled(identity)
    .opacity(if identity { 0.35 } else { 1.0 })
    .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.reset_transform());

    let (key, title, value, min, max, text, apply): (_, _, _, _, _, _, fn(&mut _, f32)) = if tilt {
        (
            "rotation-slider",
            &i18n::t("Rotation"),
            pose.roll,
            -StaticImageTransform::MAX_ROLL,
            StaticImageTransform::MAX_ROLL,
            format!("{:.0}°", pose.roll),
            RuneImageEditorState::set_transform_roll,
        )
    } else {
        (
            "zoom-slider",
            &i18n::t("Zoom"),
            pose.zoom,
            MIN_MOTION_ZOOM,
            MAX_MOTION_ZOOM,
            format!("{:.0}%", pose.zoom * 100.0),
            RuneImageEditorState::set_transform_zoom,
        )
    };

    let controls = widgets::panel_section("transform-section", t)
        .pb(12.0)
        .gap(8.0)
        .child(
            widgets::section_header(&i18n::t("Transform"), t)
                .h(32.0)
                .child(reset),
        )
        .child(tabs)
        .child(preview_well(s, t))
        .child(widgets::field_slider(
            key,
            title,
            value as f32,
            min as f32,
            max as f32,
            text,
            t,
            apply,
            true,
            true,
        ))
        .child(widgets::field_slider(
            "perspective-slider",
            &i18n::t("Perspective"),
            pose.perspective as f32,
            0.0,
            1.0,
            format!("{:.0}%", pose.perspective * 100.0),
            t,
            RuneImageEditorState::set_transform_perspective,
            tilt,
            true,
        ));

    col()
        .key("transform-controls")
        .w_full()
        .child(controls)
        .child(widgets::group_divider(t))
        .child(layouts(s, t))
}

fn mode_tab(
    key: &'static str,
    title: &str,
    kind: Icon,
    tab: TransformTab,
    current: TransformTab,
    t: &Theme,
) -> El {
    let active = tab == current;
    let color = if active { t.text } else { t.text_muted };
    widgets::segment(key, title, active, t)
        .grow(1.0)
        .w_full()
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_transform_tab(tab))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(icons::icon(kind, 14.0, color))
                .child(widgets::label(title, 12.0, 500.0, color)),
        )
}

fn preview_well(s: &RuneImageEditorState, t: &Theme) -> El {
    let (left, top, width, height) = s.transform_views.scene_rect;
    let tilting = s.transform_tab() == TransformTab::Tilt;
    let well = el()
        .key("transform-preview")
        .role("slider")
        .label(if tilting {
            i18n::t("Drag the knob or click anywhere to tilt")
        } else {
            i18n::t("Drag to move the zoom viewport")
        })
        .focusable(true)
        .w_full()
        .h(height.max(1.0))
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut RuneImageEditorState, d, _: &mut Tx| {
            if d.phase == Phase::Down {
                s.begin_gesture();
            }
            s.drag_transform_knob(d.x, d.y);
            if d.phase == Phase::Up {
                s.end_gesture();
            }
        })
        // The frame itself, so a transparent background still reads as one.
        .child(
            el().absolute(left, top)
                .size(width, height)
                .radius(RADIUS)
                .fill(t.selected)
                .inert(),
        )
        .child(
            el().absolute(left, top)
                .size(width, height)
                .pixels_fit(&s.transform_views.preview, SurfaceFit::Fill)
                .inert(),
        )
        .children(controller(s));
    col()
        .w_full()
        .gap(4.0)
        .items_center()
        .child(well)
        .child(widgets::label(
            &if tilting {
                i18n::t("Drag the knob or click anywhere")
            } else {
                i18n::t("Drag to move the view")
            },
            10.0,
            400.0,
            t.text_muted,
        ))
}

fn layouts(s: &RuneImageEditorState, t: &Theme) -> El {
    let pose = s.transform();
    let views = &s.transform_views;
    let choices: Vec<_> = TRANSFORM_LAYOUTS.iter().zip(&views.tiles).collect();
    let mut grid = col().w_full().gap(6.0);
    for (line_index, pair) in choices.chunks(2).enumerate() {
        let mut line = row().w_full().gap(6.0);
        for (column, &(layout, pixels)) in pair.iter().enumerate() {
            let index = line_index * 2 + column;
            let name = i18n::t(layout.label);
            let target = layout.pose();
            let active = target == pose;
            let mut tile = el()
                .key(format!("layout-{index}"))
                .role("button")
                .label(name.clone())
                .help(name)
                .checked(active)
                .focusable(true)
                .size(TILE_WIDTH, views.tile_height)
                .radius(RADIUS)
                .fill(widgets::field_fill(t))
                .border(
                    1.0,
                    if active {
                        t.text.alpha(0.85)
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_transform(target));
            // The preview has transparent parts, so the still must not sit under it.
            let sample = Sample::Layout(index);
            match s.motion.hover_frame(sample) {
                Some(frame) => {
                    tile = tile.child(
                        el().key("layout-hover-preview")
                            .absolute(0.0, 0.0)
                            .w_full()
                            .h_full()
                            .pixels_fit(frame, SurfaceFit::Fill)
                            .inert(),
                    );
                }
                None => {
                    tile = tile.child(
                        el().absolute(0.0, 0.0)
                            .w_full()
                            .h_full()
                            .pixels_fit(pixels, SurfaceFit::Fill)
                            .inert(),
                    );
                }
            }
            // In Motion a preset plays the move it would make while hovered.
            if s.motion.active() {
                let light = t.bg == Color::WHITE;
                tile =
                    tile.on_hover_change(move |s: &mut RuneImageEditorState, over, tx: &mut Tx| {
                        s.hover_layout(sample, target, over, light, tx)
                    });
            }
            line = line.child(tile);
        }
        grid = grid.child(line);
    }
    widgets::panel_section("transform-layouts", t)
        .pb(12.0)
        .child(widgets::section_header(&i18n::t("Layouts"), t))
        .child(grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::editor::rune_image_editor::{render, tests::test_state_sized};
    use crate::capture::editor::types::CropAspectRatio;

    #[test]
    fn tilt_drag_repaints_the_preview_before_release_in_both_modes() {
        let mut state = test_state_sized(640, 336);
        state.editor.as_mut().unwrap().background_aspect_ratio = CropAspectRatio::FourThree;
        state.renderer = Some(render::Renderer::new());
        let settle = |state: &mut RuneImageEditorState| {
            let start = std::time::Instant::now();
            while state.renderer.as_ref().unwrap().busy {
                assert!(start.elapsed().as_secs() < 30, "render worker stalled");
                std::thread::sleep(std::time::Duration::from_millis(5));
                state.receive_renders();
            }
            state.transform_views.preview.to_rgba().unwrap()
        };
        for motion in [false, true] {
            if motion {
                state.switch_mode(&mut Tx::default());
                assert!(state.motion.active());
            }
            state.set_transform_tab(TransformTab::Tilt);
            let before = settle(&mut state);
            let (x, y, w, h) = state.transform_views.scene_rect;
            state.begin_gesture();
            state.drag_transform_knob(x + w * 0.8, y + h * 0.5);
            state.poll_preview(1.0);
            let after = settle(&mut state);
            assert!(state.overlay_image().is_none());
            assert!(before.2 != after.2, "stale tilt preview in motion={motion}");
            let (canvas_width, _, canvas) = state.pixels.to_rgba().unwrap();
            let bounds = |rgba: &[u8], width: u32| {
                let mut rect = [1.0_f64, 1.0, 0.0, 0.0];
                let height = rgba.len() / (4 * width as usize);
                for (index, pixel) in rgba.chunks_exact(4).enumerate() {
                    if pixel[3] > 128 {
                        let x = (index % width as usize) as f64 / f64::from(width);
                        let y = (index / width as usize) as f64 / height as f64;
                        rect = [
                            rect[0].min(x),
                            rect[1].min(y),
                            rect[2].max(x),
                            rect[3].max(y),
                        ];
                    }
                }
                rect
            };
            let preview = bounds(&after.2, after.0);
            let canvas = bounds(&canvas, canvas_width);
            for (actual, expected) in preview.into_iter().zip(canvas) {
                assert!(
                    (actual - expected).abs() < 0.01,
                    "{preview:?} vs {canvas:?}"
                );
                assert!((0.04..0.96).contains(&actual));
            }
            state.end_gesture();
            assert!(state.preview_dirty);
            state.poll_preview(1.5);
            settle(&mut state);
            if motion {
                let mut project = state.motion.model().clone();
                project.playhead = project.selected_segment().unwrap().end;
                state.motion.restore(project);
                state.toggle_playback(&mut Tx::default());
                state.poll_preview(2.0);
                settle(&mut state);
                let (width, _, frame) = state.pixels.to_rgba().unwrap();
                let played = bounds(&frame, width);
                for (actual, expected) in played.into_iter().zip(canvas) {
                    assert!((actual - expected).abs() < 0.01, "{played:?} vs {canvas:?}");
                }
            }
            state.reset_transform();
        }
    }
}
