//! The right sidebar's Transform panel: Zoom/Tilt tabs, the draggable preview
//! card, the sliders and the layout tiles.

use rune::{col, el, row, Color, Cursor, El, Phase, Pixels, SurfaceFit, Tx};

use super::icons::{self, Icon};
use super::theme::{Theme, SIDEBAR_WIDTH};
use super::widgets;
use super::{RuneImageEditorState, TransformTab};
use crate::capture::editor::image_transform::StaticImageTransform;
use crate::capture::editor::state::export::PoseScene;
use crate::capture::editor::state::EditorState;
use crate::capture::editor::window::static_transform_preview::TRANSFORM_LAYOUTS;
use crate::recording::editor::model::{MAX_MOTION_ZOOM, MIN_MOTION_ZOOM};

const WIDTH: f32 = SIDEBAR_WIDTH - 32.0;
const PREVIEW_HEIGHT: f32 = 96.0;
const RADIUS: f32 = 12.0;
/// Longest edge of the card texture behind the thumbnails.
const CARD_EDGE: u32 = 640;
const KNOB: f64 = 12.0;
/// Device pixels per logical point in the rendered thumbnails.
const DENSITY: f64 = 2.0;

type Raster = (u32, u32, Vec<u8>);
type SceneRect = (f32, f32, f32, f32);

fn pixels((width, height, bytes): Raster) -> Pixels {
    Pixels::from_rgba(width, height, bytes)
}

/// Draws the thumbnails. It runs on the render worker, or inline in tests.
#[derive(Default)]
pub(super) struct ViewBuilder {
    scene: Option<PoseScene>,
    custom_pose: StaticImageTransform,
    /// The pose and pixel density of the thumbnails last drawn.
    drawn: Option<(StaticImageTransform, f64)>,
    drawn_preview: Option<StaticImageTransform>,
}

/// The thumbnails that changed.
pub(super) struct ViewUpdate {
    preview: Option<(Raster, SceneRect)>,
    tiles: Option<Vec<Raster>>,
    first_tile: Option<Raster>,
    custom_pose: StaticImageTransform,
    tile_height: f32,
}

impl ViewBuilder {
    /// Draws what changed, sending the preview card and first tile ahead of
    /// the rest. A lower `density` is for frames made during a gesture.
    pub(super) fn build(
        &mut self,
        editor: &EditorState,
        rebuild: bool,
        density: f64,
        emit: &mut dyn FnMut(ViewUpdate),
    ) {
        let pose = editor.static_image_transform;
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
        if !rebuilt && self.drawn == Some((pose, density)) {
            return;
        }
        let Some(scene) = self.scene.as_ref() else {
            return;
        };

        let custom = !TRANSFORM_LAYOUTS.iter().any(|layout| layout.pose() == pose)
            && pose != StaticImageTransform::default();
        let custom_changed = custom && self.custom_pose != pose;
        if custom {
            self.custom_pose = pose;
        }
        // A pose step leaves the preset tiles alone.
        let all_tiles = rebuilt || self.drawn.is_none_or(|(_, drawn)| drawn != density);

        let width = (f64::from(WIDTH) * density) as u32;
        let height = (f64::from(width) * scene.aspect()).round().max(1.0) as u32;
        let tile_height = (f64::from(height) / density) as f32;
        let tile = |pose| {
            let mut image = scene.render(pose, width, height, true)?;
            round_corners(&mut image, f64::from(RADIUS) * density);
            Some((width, height, image.into_raw()))
        };
        // The card shows the whole frame; the knob over it marks the viewport.
        let overview = StaticImageTransform {
            zoom: 1.0,
            pos_x: 0.0,
            pos_y: 0.0,
            ..pose
        };
        let preview = (all_tiles || self.drawn_preview != Some(overview))
            .then(|| preview_card(scene, overview, density))
            .flatten();
        self.drawn = Some((pose, density));
        self.drawn_preview = Some(overview);
        let custom_pose = self.custom_pose;
        emit(ViewUpdate {
            preview,
            tiles: None,
            first_tile: (all_tiles || custom_changed)
                .then(|| tile(custom_pose))
                .flatten(),
            custom_pose,
            tile_height,
        });
        if all_tiles {
            let tiles = std::iter::once(custom_pose)
                .chain(TRANSFORM_LAYOUTS.iter().map(|layout| layout.pose()))
                .filter_map(tile)
                .collect();
            emit(ViewUpdate {
                preview: None,
                tiles: Some(tiles),
                first_tile: None,
                custom_pose,
                tile_height,
            });
        }
    }
}

#[derive(Default)]
pub(super) struct TransformViews {
    /// Used only when there is no render worker.
    builder: ViewBuilder,
    stale: bool,
    preview: Pixels,
    /// Where the scene sits inside the preview well, in logical points.
    scene_rect: SceneRect,
    /// The custom layout first, then one per preset.
    tiles: Vec<Pixels>,
    tile_height: f32,
    custom_pose: StaticImageTransform,
}

impl TransformViews {
    /// The document behind the thumbnails changed.
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
    }

    pub(super) fn take_stale(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    pub(super) fn apply(&mut self, update: ViewUpdate) {
        if let Some((raster, rect)) = update.preview {
            self.preview = pixels(raster);
            self.scene_rect = rect;
        }
        if let Some(tiles) = update.tiles {
            self.tiles = tiles.into_iter().map(pixels).collect();
        }
        if let (Some(raster), Some(first)) = (update.first_tile, self.tiles.first_mut()) {
            *first = pixels(raster);
        }
        self.custom_pose = update.custom_pose;
        self.tile_height = update.tile_height;
    }
}

impl RuneImageEditorState {
    /// Draws the thumbnails inline, for when there is no render worker.
    pub(super) fn build_transform_views(&mut self) {
        let Some(editor) = &self.editor else {
            return;
        };
        let rebuild = self.transform_views.take_stale();
        let mut updates = Vec::new();
        self.transform_views
            .builder
            .build(editor, rebuild, DENSITY, &mut |update| updates.push(update));
        for update in updates {
            self.transform_views.apply(update);
        }
    }

    /// Moves the preview knob to a point in the well: the zoom viewport in the
    /// Zoom tab, the tilt in the Tilt tab.
    fn drag_transform_knob(&mut self, x: f32, y: f32) {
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
    density: f64,
) -> Option<(Raster, SceneRect)> {
    let (well_w, well_h) = (f64::from(WIDTH), f64::from(PREVIEW_HEIGHT));
    let fit_w = well_w.min(well_h / scene.aspect().max(0.001));
    let fit_h = fit_w * scene.aspect();
    let (left, top) = ((well_w - fit_w) * 0.5, (well_h - fit_h) * 0.5);
    let image = scene.render(
        pose,
        (fit_w * density).round().max(1.0) as u32,
        (fit_h * density).round().max(1.0) as u32,
        false,
    )?;
    let (width, height) = image.dimensions();
    Some((
        (width, height, image.into_raw()),
        (left as f32, top as f32, fit_w as f32, fit_h as f32),
    ))
}

/// The knob, and in the Zoom tab the dimmed area outside the viewport. These are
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
        for (x, y, w, h) in [
            (0.0, 0.0, width, y0),
            (0.0, y1, width, height - y1),
            (0.0, y0, x0, y1 - y0),
            (x1, y0, width - x1, y1 - y0),
        ] {
            if w > 0.5 && h > 0.5 {
                parts.push(
                    el().absolute(left + x, top + y)
                        .size(w, h)
                        .fill(Color::BLACK.alpha(0.51))
                        .inert(),
                );
            }
        }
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

    let tabs = row()
        .key("transform-tabs")
        .grow(1.0)
        .px(3.0)
        .py(3.0)
        .radius(8.0)
        .fill(t.hover)
        .child(mode_tab(
            "tab-zoom",
            "Zoom",
            Icon::Zoom,
            TransformTab::Zoom,
            tab,
            t,
        ))
        .child(mode_tab(
            "tab-tilt",
            "Tilt",
            Icon::Tilt,
            TransformTab::Tilt,
            tab,
            t,
        ));
    let identity = pose.is_identity();
    let reset = widgets::icon_button("reset-transform", Icon::Reset, "Reset transforms", false, t)
        .disabled(identity)
        .opacity(if identity { 0.35 } else { 1.0 })
        .on_press(|s: &mut RuneImageEditorState, _: &mut Tx| s.reset_transform());

    let mut panel = col()
        .key("transform-controls")
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(tabs)
                .child(reset),
        )
        .child(preview_well(s, t));

    panel = panel.child(if tilt {
        widgets::history_slider_row(
            "rotation-slider",
            "Rotation",
            pose.roll as f32,
            -StaticImageTransform::MAX_ROLL as f32,
            StaticImageTransform::MAX_ROLL as f32,
            format!("{:.0}°", pose.roll),
            t,
            RuneImageEditorState::set_transform_roll,
            true,
        )
    } else {
        widgets::history_slider_row(
            "zoom-slider",
            "Zoom",
            pose.zoom as f32,
            MIN_MOTION_ZOOM as f32,
            MAX_MOTION_ZOOM as f32,
            format!("{:.0}%", pose.zoom * 100.0),
            t,
            RuneImageEditorState::set_transform_zoom,
            true,
        )
    });
    panel
        .child(widgets::history_slider_row(
            "perspective-slider",
            "Perspective",
            pose.perspective as f32,
            0.0,
            1.0,
            format!("{:.0}%", pose.perspective * 100.0),
            t,
            RuneImageEditorState::set_transform_perspective,
            tilt,
        ))
        .child(layouts(s, t))
}

fn mode_tab(
    key: &'static str,
    title: &'static str,
    kind: Icon,
    tab: TransformTab,
    current: TransformTab,
    t: &Theme,
) -> El {
    let active = tab == current;
    let color = if active { t.text } else { t.text_secondary };
    row()
        .key(key)
        .role("button")
        .label(title)
        .checked(active)
        .focusable(true)
        .grow(1.0)
        .h(26.0)
        .gap(6.0)
        .radius(6.0)
        .items_center()
        .justify_center()
        .fill(if active {
            t.selected
        } else {
            Color::TRANSPARENT
        })
        .hover(if active { t.selected_hover } else { t.hover })
        .press(t.press)
        .cursor(Cursor::Pointer)
        .child(icons::icon(kind, 15.0, color))
        .child(widgets::label(title, 13.0, 500.0, color))
        .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_transform_tab(tab))
}

fn preview_well(s: &RuneImageEditorState, t: &Theme) -> El {
    el().key("transform-preview")
        .role("slider")
        .label(match s.transform_tab() {
            TransformTab::Zoom => "Drag to move the zoom viewport",
            TransformTab::Tilt => "Drag the knob or click anywhere to tilt",
        })
        .focusable(true)
        .w_full()
        .h(PREVIEW_HEIGHT)
        .radius(RADIUS)
        .fill(t.hover)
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
        .child({
            let (left, top, width, height) = s.transform_views.scene_rect;
            el().absolute(left, top)
                .size(width, height)
                .pixels_fit(&s.transform_views.preview, SurfaceFit::Fill)
                .inert()
        })
        .children(controller(s))
}

fn layouts(s: &RuneImageEditorState, t: &Theme) -> El {
    let pose = s.transform();
    let views = &s.transform_views;
    let on_preset = TRANSFORM_LAYOUTS.iter().any(|layout| layout.pose() == pose);
    let mut section = col()
        .key("transform-layouts")
        .w_full()
        .pt(6.0)
        .gap(9.0)
        .child(widgets::label("Layouts", 14.0, 600.0, t.text));
    let choices = std::iter::once(None).chain(TRANSFORM_LAYOUTS.iter().map(Some));
    for (index, (layout, pixels)) in choices.zip(&views.tiles).enumerate() {
        let preset = layout.map(|layout| layout.pose());
        let name = layout.map_or("Custom Layout", |layout| layout.label);
        let target = preset.unwrap_or(views.custom_pose);
        let active = preset.map_or(!on_preset, |preset| preset == pose);
        let mut tile = el()
            .key(format!("layout-{index}"))
            .role("button")
            .label(name)
            .help(name)
            .checked(active)
            .focusable(true)
            .w_full()
            .h(views.tile_height)
            .radius(RADIUS)
            .fill(Color::WHITE.alpha(0.18))
            .border(
                1.0,
                if active {
                    t.text.alpha(0.86)
                } else {
                    Color::TRANSPARENT
                },
            )
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut RuneImageEditorState, _: &mut Tx| s.set_transform(target))
            .child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(pixels, SurfaceFit::Fill)
                    .inert(),
            );
        if preset.is_none() {
            tile = tile.child(
                row()
                    .pin(Some(0.0), None, Some(0.0), Some(9.0))
                    .justify_center()
                    .inert()
                    .child(
                        el().px(8.0)
                            .py(4.0)
                            .radius(7.0)
                            .fill(Color::BLACK.alpha(0.54))
                            .child(widgets::label(name, 12.0, 600.0, Color::WHITE)),
                    ),
            );
        }
        section = section.child(tile);
    }
    section
}
