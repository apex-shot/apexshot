//! The camera clip: importing one recorded elsewhere, its layouts and
//! settings, its timeline lane and its place on the preview. Linux does not
//! record a camera, so a clip is always a file the user brings. Decoding,
//! layout geometry and export are the ones the GTK editor uses.
use super::{
    dialogs::Delete,
    raster,
    redact::tile,
    theme::Theme,
    transport::{selection, tone, CLIP},
    view::slider,
    widgets as w, Clip, Editor, VideoEditState,
};
use crate::recording::editor::webcam::{
    screen_cover_rect_anchored, zoom_shrink_at, CameraLayout, LayerSettings, LayoutCue,
    LayoutSettings, Rect, WebcamModel, MAX_CAMERA_DELAY_SECONDS, MAX_CUTOUT_INSET, MAX_CUTOUT_SIZE,
    MAX_OVERLAY_SIZE_RATIO, MAX_SILENCE_SECONDS, MAX_SPLIT_RATIO, MIN_CUTOUT_SIZE,
    MIN_OVERLAY_SIZE_RATIO, MIN_SILENCE_SECONDS, MIN_SPLIT_RATIO, MIN_ZOOMED_CAMERA_SCALE,
    OVERLAY_ASPECTS,
};
use rune::{col, el, row, Cursor, El, FileDialogOptions, Phase, Pixels, SurfaceFit, Tx};
use std::{
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

/// The selection that means the camera itself rather than a layout change.
pub(super) const WHOLE_CLIP: usize = usize::MAX;

const VIDEO_TYPES: [&str; 5] = ["mp4", "webm", "mov", "mkv", "m4v"];
const LANE_GOLD: u32 = 0x5c4310;
/// How long to keep looking for a still frame after the picture changes.
const STILL_WAIT: Duration = Duration::from_secs(3);

const LAYOUTS: [(CameraLayout, &str, &str, &str); 5] = [
    (
        CameraLayout::CameraOverlay,
        "layout-overlay",
        "Overlay",
        "Bubble on screen",
    ),
    (
        CameraLayout::SplitScreen,
        "layout-split",
        "Split",
        "Side by side",
    ),
    (
        CameraLayout::CameraCutout,
        "layout-cutout",
        "Cutout",
        "Person only",
    ),
    (
        CameraLayout::FullscreenCamera,
        "layout-fullscreen",
        "Full camera",
        "Fills the frame",
    ),
    (
        CameraLayout::ScreenOnly,
        "layout-screen",
        "Screen only",
        "Camera hidden",
    ),
];

fn layout_name(layout: CameraLayout) -> &'static str {
    LAYOUTS
        .iter()
        .find(|(each, ..)| *each == layout)
        .map_or("Overlay", |(_, _, name, _)| name)
}

/// What the drawn layer was drawn from.
#[derive(PartialEq)]
struct Key {
    stamp: Option<u64>,
    composition: u64,
    source: u64,
    size: (u32, u32),
    settings: Option<LayerSettings>,
    layouts: LayoutSettings,
}

pub(super) struct Camera {
    pub(super) model: Rc<WebcamModel>,
    layer: Option<Pixels>,
    drawn: Option<Key>,
    changed_at: Instant,
    /// Where inside the bubble a drag holds it, as fractions of the frame.
    grab: Option<(f64, f64)>,
}

impl Camera {
    /// Load the clip the project names, or the track recorded beside the video.
    pub(super) fn open(m: &mut VideoEditState) -> Self {
        let model = Rc::new(WebcamModel::polled());
        let footage = m.footage_path();
        let duration = m.metadata.duration_seconds;
        if let Some(clip) = m.webcam_clip.clone() {
            model.load_clip(Some(&footage), &clip);
            if model.has_track() {
                m.webcam_settings = m.webcam_settings.or(model.settings());
                if m.webcam_layouts.is_none() {
                    m.webcam_layouts = Some(model.layouts());
                }
            }
        } else {
            model.load(Some(&footage), duration);
        }
        if let Some(settings) = m.webcam_settings {
            model.set_settings(settings);
        }
        if let Some(layouts) = m.webcam_layouts.clone() {
            model.set_layouts(layouts);
        }
        Self {
            model,
            layer: None,
            drawn: None,
            changed_at: Instant::now(),
            grab: None,
        }
    }

    /// Bring the camera to the playhead, and redraw its layer over a frame of
    /// `size` when anything about the picture changed.
    pub(super) fn sync(
        &mut self,
        m: &VideoEditState,
        source: f64,
        playing: bool,
        size: (u32, u32),
    ) -> bool {
        if !self.model.has_track() || size.0 < 2 || size.1 < 2 {
            self.drawn = None;
            return self.layer.take().is_some();
        }
        let composition = m.playhead_seconds;
        self.model.set_composition_time(composition);
        self.model.set_zoom_shrink(zoom_shrink_at(
            &m.zoom_clips,
            composition,
            m.zoom_camera.lead_in_seconds(),
        ));
        let (width, height) = m.output_dimensions();
        self.model
            .set_stage_aspect(f64::from(width) / f64::from(height.max(1)));
        self.model.request(source, playing);
        let key = Key {
            stamp: self.model.frame_stamp(),
            composition: composition.to_bits(),
            source: source.to_bits(),
            size,
            settings: self.model.settings(),
            layouts: self.model.layouts(),
        };
        if self.drawn.as_ref() == Some(&key) {
            return false;
        }
        self.drawn = Some(key);
        self.changed_at = Instant::now();
        // What the export leaves out, the preview leaves out too.
        self.layer = self.model.export().and_then(|_| {
            raster(size.0, size.1, |cr| {
                self.model.draw(
                    cr,
                    size.0 as i32,
                    size.1 as i32,
                    Some((m.metadata.width, m.metadata.height)),
                    Some(Rect {
                        x: 0.0,
                        y: 0.0,
                        width: f64::from(size.0),
                        height: f64::from(size.1),
                    }),
                );
            })
        });
        true
    }

    /// A frame or the silence analysis may still be on its way.
    pub(super) fn waiting(&self) -> bool {
        self.model.has_track()
            && (self.changed_at.elapsed() < STILL_WAIT || self.model.silence_pending())
    }

    pub(super) fn layer(&self) -> Option<El> {
        self.layer.as_ref().map(|pixels| {
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(pixels, SurfaceFit::Stretch)
                .inert()
        })
    }

    /// The pane the screen shrinks into, the square the whole picture is drawn
    /// into to cover it, and the pane's corner radius. All in frame fractions,
    /// and `None` while the screen fills the frame.
    pub(super) fn screen(&self, m: &VideoEditState) -> Option<(Rect, Rect, f64)> {
        self.model.export()?;
        let frame = self
            .model
            .layout_frame(Some((m.metadata.width, m.metadata.height)))?;
        let full = frame.screen.x <= 1e-4
            && frame.screen.y <= 1e-4
            && frame.screen.width >= 1.0 - 1e-4
            && frame.screen.height >= 1.0 - 1e-4;
        (!full).then(|| {
            (
                frame.screen,
                screen_cover_rect_anchored(frame.screen, frame.screen_anchor),
                frame.screen_radius,
            )
        })
    }
}

impl Clip {
    fn edit_camera(&mut self, change: impl FnOnce(&mut LayerSettings)) {
        let Some(mut settings) = self.camera.model.settings() else {
            return;
        };
        change(&mut settings);
        self.camera.model.set_settings(settings.clamped());
        self.model.webcam_settings = self.camera.model.settings();
        self.model.webcam_layouts = Some(self.camera.model.layouts());
    }

    fn edit_layouts(&mut self, change: impl FnOnce(&mut LayoutSettings)) {
        if !self.camera.model.has_track() {
            return;
        }
        let mut layouts = self.camera.model.layouts();
        change(&mut layouts);
        self.camera.model.set_layouts(layouts.clamped());
        self.model.webcam_layouts = Some(self.camera.model.layouts());
        self.model.webcam_settings = self.camera.model.settings();
    }

    /// The selected layout change, if one is selected.
    fn picked_change(&self) -> Option<usize> {
        self.model
            .webcam_selected_cue
            .filter(|&i| i < self.camera.model.layouts().cues.len())
    }

    /// The layout the controls edit: the selected change's, else the default.
    fn edited_layout(&self) -> CameraLayout {
        let layouts = self.camera.model.layouts();
        self.picked_change()
            .map_or(layouts.default_layout, |i| layouts.cues[i].layout)
    }

    fn choose_layout(&mut self, layout: CameraLayout) {
        self.pause();
        let change = self.picked_change();
        self.edit_layouts(|layouts| match change {
            Some(i) => layouts.cues[i].layout = layout,
            None => layouts.default_layout = layout,
        });
        if change.is_none() {
            self.select_camera(WHOLE_CLIP);
        }
    }

    /// Show the camera, or one of its changes, in the inspector.
    pub(super) fn select_camera(&mut self, selection: usize) {
        self.pause();
        if let Some(cue) = self.camera.model.layouts().cues.get(selection) {
            self.seek_edit(cue.at);
        }
        self.clear_picks();
        self.model.set_add_zoom_tool(false);
        self.model.redact.drawing = false;
        self.model.selected_segment = None;
        self.model.selected_zoom = None;
        self.model.webcam_selected_cue = Some(selection);
    }

    fn add_change(&mut self) {
        self.pause();
        let at = self.model.playhead_seconds.max(0.0);
        let near = |cue: &LayoutCue| (cue.at - at).abs() < 0.05;
        let layouts = self.camera.model.layouts();
        if !layouts.cues.iter().any(near) {
            let layout = layouts.layout_at(at);
            self.edit_layouts(|layouts| {
                layouts.cues.push(LayoutCue {
                    at,
                    layout,
                    position: None,
                    cutout_x: None,
                });
            });
        }
        if let Some(i) = self.camera.model.layouts().cues.iter().position(near) {
            self.select_camera(i);
        }
    }

    pub(super) fn delete_change(&mut self, index: usize) {
        self.pause();
        self.edit_layouts(|layouts| {
            if index < layouts.cues.len() {
                layouts.cues.remove(index);
            }
        });
        self.model.webcam_selected_cue = None;
    }

    /// Use `path` as the camera clip. Replacing one keeps its settings and
    /// layout changes.
    pub(super) fn install_camera(&mut self, path: PathBuf) -> Result<(), String> {
        self.pause();
        let kept = self
            .camera
            .model
            .has_track()
            .then(|| (self.camera.model.settings(), self.camera.model.layouts()));
        let footage = self.model.footage_path();
        self.camera.model.load_clip(Some(&footage), &path);
        if !self.camera.model.has_track() {
            let error = self
                .camera
                .model
                .error()
                .unwrap_or_else(|| "Could not read the camera clip".into());
            // Put back what was there.
            self.camera = Camera::open(&mut self.model);
            return Err(error);
        }
        self.model.webcam_clip = Some(path);
        if let Some((settings, layouts)) = kept {
            if let Some(settings) = settings {
                self.camera.model.set_settings(settings);
            }
            self.camera.model.set_layouts(layouts);
        }
        self.model.webcam_settings = self.camera.model.settings();
        self.model.webcam_layouts = Some(self.camera.model.layouts());
        self.camera.drawn = None;
        self.select_camera(WHOLE_CLIP);
        Ok(())
    }

    pub(super) fn remove_camera(&mut self) {
        self.pause();
        self.model.webcam_clip = None;
        self.model.webcam_settings = None;
        self.model.webcam_layouts = None;
        self.model.webcam_selected_cue = None;
        self.camera = Camera::open(&mut self.model);
    }

    /// Hold or move the bubble from a drag over the whole frame.
    fn drag_bubble(&mut self, phase: Phase, x: f64, y: f64) {
        let size = (self.model.metadata.width, self.model.metadata.height);
        let Some(frame) = self.camera.model.layout_frame(Some(size)) else {
            return;
        };
        let rect = frame.camera;
        if phase == Phase::Down {
            self.pause();
            let inside =
                x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height;
            self.camera.grab = inside.then(|| (x - rect.x, y - rect.y));
            return;
        }
        let Some((dx, dy)) = self.camera.grab else {
            return;
        };
        let Some(settings) = self.camera.model.settings() else {
            return;
        };
        // Where the bubble's corner lands, as a fraction of the room it has.
        let along = |at: f64, length: f64| (at / (1.0 - length).max(1e-6)).clamp(0.0, 1.0);
        let to = (along(x - dx, settings.w), along(y - dy, settings.h));
        self.place_bubble(to.0, to.1);
        if phase == Phase::Up {
            self.camera.grab = None;
        }
    }

    /// Align the bubble, for the selected change alone when one is selected.
    fn place_bubble(&mut self, x: f64, y: f64) {
        match self.picked_change() {
            Some(i) => self.edit_layouts(|layouts| layouts.cues[i].position = Some([x, y])),
            None => self.edit_camera(|settings| settings.set_overlay_alignment(x, y)),
        }
    }

    /// Width over height of the exported frame.
    fn frame_aspect(&self) -> f64 {
        let (width, height) = self.model.output_dimensions();
        f64::from(width) / f64::from(height.max(1))
    }
}

/// The layer that takes drags while the bubble is being edited.
pub(super) fn drag_layer(c: &Clip) -> Option<El> {
    c.model.webcam_selected_cue?;
    let settings = c.camera.model.settings()?;
    if !settings.enabled || c.edited_layout() != CameraLayout::CameraOverlay {
        return None;
    }
    Some(
        el().key("webcam-drag")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .cursor(Cursor::Pointer)
            .on_drag(|s: &mut Editor, d, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    if d.w > 0.0 && d.h > 0.0 {
                        c.drag_bubble(d.phase, f64::from(d.x / d.w), f64::from(d.y / d.h));
                    }
                }
            }),
    )
}

/// The selection under a press on the lane at `at` composition seconds.
pub(super) fn lane_selection(c: &Clip, at: f64) -> usize {
    c.camera
        .model
        .layouts()
        .cues
        .iter()
        .rposition(|cue| cue.at <= at)
        .unwrap_or(WHOLE_CLIP)
}

/// One block per stretch of a layout: the default, then each change.
pub(super) fn lane(mut tracks: El, c: &Clip, top: f32, scale: f32, t: &Theme) -> El {
    let layouts = c.camera.model.layouts();
    let end = c.model.composition_duration();
    let selected = c.model.webcam_selected_cue;
    let starts = std::iter::once((WHOLE_CLIP, 0.0, layouts.default_layout)).chain(
        layouts
            .cues
            .iter()
            .enumerate()
            .map(|(i, cue)| (i, cue.at, cue.layout)),
    );
    for (index, start, layout) in starts {
        let next = layouts
            .cues
            .iter()
            .enumerate()
            .find(|&(i, _)| index == WHOLE_CLIP || i > index)
            .map_or(end, |(_, cue)| cue.at);
        let width = (next.min(end) - start) as f32 * scale - 1.0;
        if width < 2.0 {
            continue;
        }
        let tone = tone(LANE_GOLD, t);
        let mut block = el()
            .absolute(start as f32 * scale, top)
            .size(width, CLIP)
            .fill(tone.fill)
            .clip_rounded(4.0)
            .inert();
        if width > 48.0 {
            block = block.child(row().h_full().px(9.0).items_center().child(w::label(
                layout_name(layout),
                12.0,
                600.0,
                tone.ink,
            )));
        }
        if selected == Some(index) {
            block = block.children(selection(width, LANE_GOLD, false, t));
        }
        tracks = tracks.child(block);
    }
    tracks
}

impl Editor {
    fn choose_camera(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose camera clip".into(),
            ..Default::default()
        }
        .filter("Video", &VIDEO_TYPES);
        tx.open_file(options, |s: &mut Editor, result, _: &mut Tx| match result {
            Ok(Some(path)) => {
                if let Some(c) = &mut s.clip {
                    if let Err(error) = c.install_camera(path) {
                        s.status = error;
                    }
                }
            }
            Ok(None) => {}
            Err(e) => s.status = format!("Camera picker: {e}"),
        });
    }
}

fn problem(c: &Clip, t: &Theme) -> Option<El> {
    c.camera
        .model
        .error()
        .map(|error| w::label(&error, 12., 400., t.danger).w_full().wrap())
}

/// The Webcam tab.
pub(super) fn panel(c: &Clip, t: &Theme) -> El {
    let mut section = w::panel_section("webcam", t)
        .gap(6.)
        .child(w::section_header("Webcam", t))
        .children(problem(c, t));
    if !c.camera.model.has_track() {
        return section
            .child(
                w::label(
                    "Add a camera video recorded elsewhere. It plays along with the recording.",
                    12.,
                    400.,
                    t.text_secondary,
                )
                .w_full()
                .wrap(),
            )
            .child(
                w::text_button("webcam-import", "Import camera clip…", t, true)
                    .on_press(Editor::choose_camera),
            );
    }
    let editing = c.edited_layout();
    for pair in LAYOUTS.chunks(2) {
        let mut line = row().w_full().gap(6.);
        for &(layout, key, name, detail) in pair {
            line = line.child(tile(key, name, detail, layout == editing, t).on_press(
                move |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.choose_layout(layout);
                    }
                },
            ));
        }
        if pair.len() == 1 {
            line = line.child(el().grow(1.).w(0.));
        }
        section = section.child(line);
    }
    section
        .child(
            w::text_button("webcam-add-change", "Change layout at playhead", t, false).on_press(
                |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.add_change();
                    }
                },
            ),
        )
        .child(
            w::text_button("webcam-settings", "Camera settings", t, false).on_press(
                |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.select_camera(WHOLE_CLIP);
                    }
                },
            ),
        )
}

fn toggle(
    key: &'static str,
    title: &'static str,
    on: bool,
    t: &Theme,
    set: fn(&mut Clip, bool),
) -> El {
    w::toggle_button(key, title, on, t).on_press(move |s: &mut Editor, _: &mut Tx| {
        if let Some(c) = &mut s.clip {
            set(c, !on);
        }
    })
}

fn percent_slider(
    key: &'static str,
    title: &'static str,
    value: f64,
    range: (f64, f64),
    t: &Theme,
    apply: fn(&mut Clip, f64),
) -> El {
    let text = format!("{:.0}%", value * 100.0);
    slider(key, title, value, range, text, t, apply)
}

fn clip_card(c: &Clip, t: &Theme) -> El {
    let name = c
        .camera
        .model
        .track_path()
        .and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let length = c
        .camera
        .model
        .clip_duration()
        .map_or_else(String::new, |s| {
            crate::recording::editor::window::tool_sidebar::format_clip_length(s)
        });
    w::panel_section("webcam-clip", t)
        .gap(6.)
        .child(w::section_header("Camera clip", t))
        .child(
            w::label(&format!("{name}  ·  {length}"), 12., 500., t.text)
                .w_full()
                .wrap(),
        )
        .children(problem(c, t))
        .child(
            row()
                .w_full()
                .gap(6.)
                .child(
                    w::text_button("webcam-replace", "Replace…", t, false)
                        .grow(1.)
                        .on_press(Editor::choose_camera),
                )
                // Removing an imported clip brings back the recorded camera,
                // which itself can only be hidden.
                .children(c.model.webcam_clip.is_some().then(|| {
                    w::text_button("webcam-remove", "Remove", t, false)
                        .grow(1.)
                        .on_press(|s: &mut Editor, _: &mut Tx| s.confirm_delete(Delete::Camera))
                })),
        )
}

fn change_controls(c: &Clip, index: usize, t: &Theme) -> El {
    let layouts = c.camera.model.layouts();
    let at =
        crate::recording::editor::window::tool_sidebar::format_clip_length(layouts.cues[index].at);
    w::panel_section("webcam-change", t)
        .gap(6.)
        .child(w::section_header(
            &format!("Change {} of {}  ·  {at}", index + 1, layouts.cues.len()),
            t,
        ))
        .child(slider(
            "webcam-transition",
            "Transition",
            layouts.transition_seconds,
            (0.0, 3.0),
            format!("{:.2}s", layouts.transition_seconds),
            t,
            |c, v| c.edit_layouts(|l| l.transition_seconds = (v * 20.0).round() / 20.0),
        ))
        .child(
            w::text_button("webcam-delete-change", "Delete this change", t, false).on_press(
                move |s: &mut Editor, _: &mut Tx| s.confirm_delete(Delete::CameraChange(index)),
            ),
        )
}

fn anchors(c: &Clip, settings: LayerSettings, t: &Theme) -> El {
    let at = c
        .picked_change()
        .and_then(|i| c.camera.model.layouts().cues[i].position)
        .map_or_else(|| settings.overlay_alignment(), |[x, y]| (x, y));
    const NAMES: [[&str; 3]; 3] = [
        ["Top left", "Top", "Top right"],
        ["Left", "Centre", "Right"],
        ["Bottom left", "Bottom", "Bottom right"],
    ];
    let mut grid = col().w_full().gap(4.);
    for (j, names) in NAMES.iter().enumerate() {
        let mut line = row().w_full().gap(4.);
        for (i, name) in names.iter().enumerate() {
            let (x, y) = (i as f64 / 2.0, j as f64 / 2.0);
            let on = (at.0 - x).abs() < 0.02 && (at.1 - y).abs() < 0.02;
            line = line.child(
                el().key(format!("anchor-{i}-{j}"))
                    .role("button")
                    .label(*name)
                    .checked(on)
                    .focusable(true)
                    .grow(1.)
                    .w(0.)
                    .h(22.)
                    .radius(6.)
                    .fill(if on { t.selected } else { t.hover })
                    .hover(t.press)
                    .cursor(Cursor::Pointer)
                    .center()
                    .child(
                        el().size(6., 6.)
                            .radius(3.)
                            .fill(if on { t.text } else { t.text_muted })
                            .inert(),
                    )
                    .on_press(move |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.place_bubble(x, y);
                        }
                    }),
            );
        }
        grid = grid.child(line);
    }
    grid
}

fn overlay_controls(c: &Clip, settings: LayerSettings, t: &Theme) -> El {
    let aspect = c.frame_aspect();
    let shape = settings.pixel_aspect(aspect);
    let mut shapes = w::segment_tray("webcam-shape", t);
    for (name, value) in OVERLAY_ASPECTS {
        shapes = shapes.child(
            w::segment_button(
                format!("webcam-shape-{name}"),
                name,
                (shape - value).abs() < 0.02,
                t,
            )
            .grow(1.)
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    let aspect = c.frame_aspect();
                    c.edit_camera(|s| s.set_overlay_aspect(value, aspect));
                }
            }),
        );
    }
    w::panel_section("webcam-bubble", t)
        .gap(6.)
        .child(w::section_header("Bubble", t))
        .child(anchors(c, settings, t))
        .child(percent_slider(
            "webcam-size",
            "Size",
            settings.overlay_size_ratio(aspect),
            (MIN_OVERLAY_SIZE_RATIO, MAX_OVERLAY_SIZE_RATIO),
            t,
            |c, v| {
                let aspect = c.frame_aspect();
                c.edit_camera(|s| s.set_overlay_size(v, aspect));
            },
        ))
        .child(shapes)
        .child(percent_slider(
            "webcam-radius",
            "Corners",
            settings.radius,
            (0.0, 1.0),
            t,
            |c, v| c.edit_camera(|s| s.radius = v),
        ))
        .child(percent_slider(
            "webcam-zoomed",
            "While zoomed",
            settings.zoomed_scale,
            (MIN_ZOOMED_CAMERA_SCALE, 1.0),
            t,
            |c, v| c.edit_camera(|s| s.zoomed_scale = v),
        ))
}

fn split_controls(layouts: &LayoutSettings, t: &Theme) -> El {
    let mut section = w::panel_section("webcam-split", t)
        .gap(6.)
        .child(w::section_header("Split", t))
        .child(toggle(
            "webcam-split-auto",
            "Automatic split",
            layouts.split_auto,
            t,
            |c, on| c.edit_layouts(|l| l.split_auto = on),
        ));
    if !layouts.split_auto {
        section = section.child(percent_slider(
            "webcam-split-share",
            "Screen share",
            layouts.split_ratio,
            (MIN_SPLIT_RATIO, MAX_SPLIT_RATIO),
            t,
            |c, v| c.edit_layouts(|l| l.split_ratio = v),
        ));
    }
    section
        .child(toggle(
            "webcam-split-flip",
            "Swap sides",
            layouts.split_flip,
            t,
            |c, on| c.edit_layouts(|l| l.split_flip = on),
        ))
        .child(toggle(
            "webcam-split-padded",
            "Padded panes",
            layouts.split_padded,
            t,
            |c, on| c.edit_layouts(|l| l.split_padded = on),
        ))
}

fn cutout_controls(layouts: &LayoutSettings, t: &Theme) -> El {
    w::panel_section("webcam-cutout", t)
        .gap(6.)
        .child(w::section_header("Cutout", t))
        .child(percent_slider(
            "webcam-cutout-x",
            "Position",
            layouts.cutout_position_x,
            (0.0, 1.0),
            t,
            |c, v| c.edit_layouts(|l| l.cutout_position_x = v),
        ))
        .child(percent_slider(
            "webcam-cutout-size",
            "Size",
            layouts.cutout_size,
            (MIN_CUTOUT_SIZE, MAX_CUTOUT_SIZE),
            t,
            |c, v| c.edit_layouts(|l| l.cutout_size = v),
        ))
        .child(percent_slider(
            "webcam-cutout-soft",
            "Edge softness",
            layouts.cutout_softness,
            (0.0, 1.0),
            t,
            |c, v| c.edit_layouts(|l| l.cutout_softness = v),
        ))
        .child(slider(
            "webcam-cutout-inset",
            "Edge inset",
            layouts.cutout_inset,
            (0.0, MAX_CUTOUT_INSET),
            format!("{:.1}px", layouts.cutout_inset),
            t,
            |c, v| c.edit_layouts(|l| l.cutout_inset = v),
        ))
}

fn camera_controls(settings: LayerSettings, t: &Theme) -> El {
    let mut section = w::panel_section("webcam-camera", t)
        .gap(6.)
        .child(w::section_header("Camera", t))
        .child(toggle(
            "webcam-show",
            "Show camera",
            settings.enabled,
            t,
            |c, on| c.edit_camera(|s| s.enabled = on),
        ))
        .child(toggle(
            "webcam-mirror",
            "Mirror camera",
            settings.mirror,
            t,
            |c, on| c.edit_camera(|s| s.mirror = on),
        ))
        .child(toggle(
            "webcam-silence",
            "Hide during silence",
            settings.hide_during_silence.is_some(),
            t,
            |c, on| {
                c.edit_camera(|s| {
                    s.hide_during_silence =
                        on.then_some(crate::recording::editor::webcam::DEFAULT_SILENCE_SECONDS)
                })
            },
        ));
    if let Some(seconds) = settings.hide_during_silence {
        section = section.child(slider(
            "webcam-silence-length",
            "Silence length",
            seconds,
            (MIN_SILENCE_SECONDS, MAX_SILENCE_SECONDS),
            format!("{seconds:.0}s"),
            t,
            |c, v| c.edit_camera(|s| s.hide_during_silence = Some(v.round())),
        ));
    }
    section.child(slider(
        "webcam-delay",
        "Delay",
        settings.delay_seconds,
        (-MAX_CAMERA_DELAY_SECONDS, MAX_CAMERA_DELAY_SECONDS),
        format!("{:+.0}ms", settings.delay_seconds * 1000.0),
        t,
        |c, v| c.edit_camera(|s| s.delay_seconds = (v * 200.0).round() / 200.0),
    ))
}

/// The camera's controls, while it or one of its changes is selected.
pub(super) fn inspector(c: &Clip, t: &Theme) -> Option<El> {
    c.model.webcam_selected_cue?;
    let settings = c.camera.model.settings()?;
    let layouts = c.camera.model.layouts();
    let mut panel = col().w_full().gap(12.).child(clip_card(c, t));
    if let Some(index) = c.picked_change() {
        panel = panel.child(change_controls(c, index, t));
    }
    panel = match c.edited_layout() {
        CameraLayout::CameraOverlay => panel.child(overlay_controls(c, settings, t)),
        CameraLayout::SplitScreen => panel.child(split_controls(&layouts, t)),
        CameraLayout::CameraCutout => panel.child(cutout_controls(&layouts, t)),
        CameraLayout::FullscreenCamera | CameraLayout::ScreenOnly => panel,
    };
    Some(panel.child(camera_controls(settings, t)))
}
