//! Experimental Rune shell for the image editor.
//!
//! This module is gated behind the `rune-image-editor` feature and selected with
//! `APEXSHOT_IMAGE_EDITOR_BACKEND=rune`; the GTK editor remains the default while the
//! Rune implementation is brought to parity.

#[path = "rune_image_editor/appearance.rs"]
mod appearance;
#[path = "rune_image_editor/canvas.rs"]
mod canvas;
#[path = "rune_image_editor/colors.rs"]
mod colors;
#[path = "rune_image_editor/icons.rs"]
mod icons;
#[path = "rune_image_editor/sidebar.rs"]
mod sidebar;
#[path = "rune_image_editor/theme.rs"]
mod theme;
#[path = "rune_image_editor/toolbar.rs"]
mod toolbar;
#[path = "rune_image_editor/widgets.rs"]
mod widgets;

use rune::{
    el, row, text, App, AppSpec, Color, Cx, El, FileDialogOptions, Key, KeyEvent, Mods, Pixels,
    TextEdit, TextStyle, Titlebar, Tx,
};
use std::path::PathBuf;

use super::color::{load_persisted_custom_slot_colors, save_persisted_custom_slot_colors};
use super::image_transform::StaticImageTransform;
use super::numbering_style::{NumberSize, NumberingStyle};
use super::state::EditorState;
use super::types::{
    AnnotationAction, BackgroundStyle, CropAspectRatio, DrawColor, FrameStyle, ObfuscateMethod,
    Point, Rect, Tool, ViewTransform,
};
use super::window::background_panel;
use super::EditorError;
use crate::recording::editor::model::{MotionSceneShadowPreset, WatermarkMode, WatermarkStyle};

const DEFAULT_WIDTH: f32 = 1560.0;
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

pub(super) struct Wallpaper {
    pub pixels: Pixels,
    pub path: PathBuf,
}

pub(super) struct RuneImageEditorState {
    editor: Option<EditorState>,
    pub pixels: Pixels,
    pub preview_size: (f32, f32),
    pub title: String,
    pub empty: bool,
    pub path: Option<PathBuf>,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub pan_start: [f32; 2],
    pub canvas_size: [f32; 2],
    checker_dark: Pixels,
    checker_light: Pixels,
    pub wallpapers: Vec<Wallpaper>,
    pub frame_previews: Vec<Pixels>,
    pub shadow_previews: Vec<Pixels>,
    transform_tab: TransformTab,
    drag_active: bool,
    pub(super) text_edit: TextEdit,
    text_edit_active: bool,
    text_edit_point: Option<Point>,
    text_edit_width: f64,
    text_edit_height: f64,
    select_drag_active: bool,
    color_picker_open: bool,
    crop_drag_active: bool,
    preview_dirty: bool,
    last_preview_render: f64,
    wallpaper_expanded: bool,
    open_section: Option<AppearanceSection>,
    custom_colors: Vec<Option<DrawColor>>,
    pub(super) watermark_text: TextEdit,
    eyedropper_active: bool,
    eyedropper_dragging: bool,
}

impl RuneImageEditorState {
    fn load(path: Option<PathBuf>) -> Result<Self, EditorError> {
        let checker_dark = make_checker([0x1b, 0x1b, 0x1b], [0x25, 0x25, 0x25]);
        let checker_light = make_checker([0xee, 0xee, 0xee], [0xf8, 0xf8, 0xf8]);
        let wallpapers = load_wallpapers();
        let (frame_previews, shadow_previews) = load_material_previews();
        let Some(path) = path else {
            return Ok(Self {
                editor: None,
                pixels: Pixels::new(),
                preview_size: (0.0, 0.0),
                title: "ApexShot Editor".to_string(),
                empty: true,
                path: None,
                zoom: 1.0,
                pan: [0.0, 0.0],
                pan_start: [0.0, 0.0],
                canvas_size: [DEFAULT_WIDTH - 2.0 * theme::SIDEBAR_WIDTH, DEFAULT_HEIGHT],
                checker_dark,
                checker_light,
                wallpapers,
                frame_previews,
                shadow_previews,
                transform_tab: TransformTab::Zoom,
                drag_active: false,
                text_edit: TextEdit::default(),
                text_edit_active: false,
                text_edit_point: None,
                text_edit_width: 0.0,
                text_edit_height: 0.0,
                select_drag_active: false,
                color_picker_open: false,
                crop_drag_active: false,
                preview_dirty: false,
                last_preview_render: 0.0,
                wallpaper_expanded: false,
                open_section: None,
                custom_colors: load_persisted_custom_slot_colors(10),
                watermark_text: TextEdit::default(),
                eyedropper_active: false,
                eyedropper_dragging: false,
            });
        };
        let (editor, pixels, preview_size) = load_editor_state(&path)?;
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| format!("{name} — ApexShot Editor"))
            .unwrap_or_else(|| "ApexShot Editor".to_string());
        let mut state = Self {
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
            wallpapers,
            frame_previews,
            shadow_previews,
            transform_tab: TransformTab::Zoom,
            drag_active: false,
            text_edit: TextEdit::default(),
            text_edit_active: false,
            text_edit_point: None,
            text_edit_width: 0.0,
            text_edit_height: 0.0,
            select_drag_active: false,
            color_picker_open: false,
            crop_drag_active: false,
            preview_dirty: false,
            last_preview_render: 0.0,
            wallpaper_expanded: false,
            open_section: None,
            custom_colors: load_persisted_custom_slot_colors(10),
            watermark_text: TextEdit::default(),
            eyedropper_active: false,
            eyedropper_dragging: false,
        };
        state.watermark_text.text = state
            .editor
            .as_ref()
            .map(|e| e.watermark.text.clone())
            .unwrap_or_default();
        Ok(state)
    }

    fn load_dropped_paths(&mut self, paths: &[PathBuf]) {
        if let Some(path) = paths.iter().find(|path| is_supported_image(path)) {
            self.load_path(path.clone());
        }
    }

    fn load_path(&mut self, path: PathBuf) {
        match load_editor_state(&path) {
            Ok((editor, pixels, preview_size)) => {
                let mut watermark_text = TextEdit::default();
                watermark_text.text = editor.watermark.text.clone();
                self.watermark_text = watermark_text;
                self.editor = Some(editor);
                self.pixels = pixels;
                self.preview_size = preview_size;
                self.path = Some(path.clone());
                self.empty = false;
                self.title = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| format!("{name} — ApexShot Editor"))
                    .unwrap_or_else(|| "ApexShot Editor".to_string());
                self.zoom = 1.0;
                self.pan = [0.0, 0.0];
                self.pan_start = [0.0, 0.0];
            }
            Err(error) => eprintln!("Failed to load image for editing: {error}"),
        }
    }

    fn request_preview(&mut self) {
        self.preview_dirty = true;
    }

    fn poll_preview(&mut self, now: f64) -> bool {
        if !self.preview_dirty || now - self.last_preview_render < 1.0 / 30.0 {
            return false;
        }
        self.preview_dirty = false;
        self.last_preview_render = now;
        self.refresh_preview();
        true
    }

    fn refresh_preview(&mut self) {
        let Some(editor) = &self.editor else {
            return;
        };
        match editor.render_final_image() {
            Ok(image) => {
                let (width, height) = image.dimensions();
                self.pixels.set(width, height, image.into_raw());
                self.preview_size = (width as f32, height as f32);
            }
            Err(error) => eprintln!("Failed to render editor preview: {error}"),
        }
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
        if self.text_edit_active && tool != Tool::Text {
            self.commit_text_edit();
        }
        if let Some(editor) = &mut self.editor {
            editor.set_tool(tool);
        }
    }

    pub(super) fn is_drawing_tool(&self) -> bool {
        matches!(
            self.active_tool(),
            Tool::Pen
                | Tool::Highlighter
                | Tool::Arrow
                | Tool::Line
                | Tool::Box
                | Tool::Circle
                | Tool::Obfuscate
                | Tool::Focus
        )
    }

    pub(super) fn is_dragging_annotation(&self) -> bool {
        self.drag_active
    }

    pub(super) fn tool_panel_visible(&self) -> bool {
        self.is_drawing_tool() || matches!(self.active_tool(), Tool::Text | Tool::Number)
    }

    pub(super) fn tool_title(&self) -> &'static str {
        match self.active_tool() {
            Tool::Pen => "Pen",
            Tool::Highlighter => "Highlighter",
            Tool::Arrow => "Arrow",
            Tool::Line => "Line",
            Tool::Box => "Box",
            Tool::Circle => "Circle",
            Tool::Obfuscate => "Obfuscate",
            Tool::Focus => "Focus",
            Tool::Text => "Text",
            Tool::Number => "Number",
            Tool::Crop => "Crop",
            Tool::Select => "Select",
            Tool::Background => "Background",
        }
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

    pub(super) fn inverse_arrow_direction(&self) -> bool {
        self.editor
            .as_ref()
            .map(|editor| editor.inverse_arrow_direction)
            .unwrap_or(false)
    }

    pub(super) fn toggle_inverse_arrow_direction(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.inverse_arrow_direction = !editor.inverse_arrow_direction;
        }
    }

    fn view_to_image(&self, x: f32, y: f32) -> Option<Point> {
        let (rx, ry, rw, rh) = self.image_rect()?;
        if rw <= 0.0 || rh <= 0.0 {
            return None;
        }
        let editor = self.editor.as_ref()?;
        if !editor.static_image_transform.is_identity() {
            return None;
        }
        let layout = editor.background_layout_for(&editor.working_image);
        let preview_x = f64::from(((x - rx) / rw).clamp(0.0, 1.0)) * layout.canvas_width;
        let preview_y = f64::from(((y - ry) / rh).clamp(0.0, 1.0)) * layout.canvas_height;
        let image_x =
            ((preview_x - layout.image_rect.x) / layout.image_rect.width.max(1.0)).clamp(0.0, 1.0);
        let image_y =
            ((preview_y - layout.image_rect.y) / layout.image_rect.height.max(1.0)).clamp(0.0, 1.0);
        let (width, height) = editor.working_image.dimensions();
        Some(Point {
            x: image_x * f64::from(width),
            y: image_y * f64::from(height),
        })
    }

    fn image_to_view(&self, point: Point) -> Option<(f32, f32)> {
        let (rx, ry, rw, rh) = self.image_rect()?;
        let editor = self.editor.as_ref()?;
        if !editor.static_image_transform.is_identity() {
            return None;
        }
        let layout = editor.background_layout_for(&editor.working_image);
        let (width, height) = editor.working_image.dimensions();
        let image_x = (point.x / f64::from(width)).clamp(0.0, 1.0);
        let image_y = (point.y / f64::from(height)).clamp(0.0, 1.0);
        let preview_x = layout.image_rect.x + image_x * layout.image_rect.width;
        let preview_y = layout.image_rect.y + image_y * layout.image_rect.height;
        let x = rx + (preview_x / layout.canvas_width) as f32 * rw;
        let y = ry + (preview_y / layout.canvas_height) as f32 * rh;
        Some((x, y))
    }

    fn image_to_view_scale(&self) -> Option<f32> {
        let (_, _, rw, _) = self.image_rect()?;
        let editor = self.editor.as_ref()?;
        let layout = editor.background_layout_for(&editor.working_image);
        let (width, _) = editor.working_image.dimensions();
        if width == 0 || layout.canvas_width <= 0.0 {
            return None;
        }
        Some((rw as f64 / layout.canvas_width * layout.image_rect.width / width as f64) as f32)
    }

    pub(super) fn text_edit_active(&self) -> bool {
        self.text_edit_active
    }

    pub(super) fn text_overlay_rect(&self) -> Option<(f32, f32, f32, f32)> {
        if !self.text_edit_active {
            return None;
        }
        let editor = self.editor.as_ref()?;
        let bounds = editor.active_text_bounds.as_ref()?;
        let scale = self.image_to_view_scale()?;
        let (x, y) = self.image_to_view(Point {
            x: f64::from(bounds.rect.x),
            y: f64::from(bounds.rect.y),
        })?;
        Some((
            x,
            y,
            (bounds.rect.width as f32 * scale).max(220.0),
            (bounds.rect.height as f32 * scale).max(44.0),
        ))
    }

    pub(super) fn click_text(&mut self, x: f32, y: f32) {
        let Some(point) = self.view_to_image(x, y) else {
            return;
        };
        if self.text_edit_active {
            self.commit_text_edit();
        }
        let view_scale = self.image_to_view_scale().map(f64::from).unwrap_or(1.0);
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.begin_select_drag_with_scale(point, view_scale) {
            if matches!(
                editor.selected_action(),
                Some(AnnotationAction::Text { .. })
            ) {
                self.select_drag_active = true;
                self.refresh_preview();
                return;
            }
            editor.end_select_drag_without_rebuild();
        }
        editor.clear_selection();
        let text_px = editor.text_pixel_size();
        let initial_width = (text_px * 3.2).max(220.0);
        let initial_height = (text_px * 1.45 + 16.0).max(44.0);
        editor.begin_text_input(point, initial_width, initial_height);
        self.text_edit = TextEdit::default();
        self.text_edit_active = true;
        self.text_edit_point = Some(point);
        self.text_edit_width = initial_width;
        self.text_edit_height = initial_height;
    }

    pub(super) fn commit_text_edit(&mut self) {
        if !self.text_edit_active {
            return;
        }
        let text = self.text_edit.text.clone();
        let point = self.text_edit_point;
        let width = self.text_edit_width;
        let height = self.text_edit_height;
        self.text_edit_active = false;
        self.text_edit = TextEdit::default();
        self.text_edit_point = None;
        if let Some(editor) = &mut self.editor {
            editor.cancel_text_input();
            if let Some(point) = point {
                if !text.trim().is_empty() {
                    editor.begin_text_input(point, width, height);
                    editor.insert_text_input_str(&text);
                    editor.commit_active_text_input();
                }
            }
        }
        self.refresh_preview();
    }

    pub(super) fn cancel_text_edit(&mut self) {
        self.text_edit_active = false;
        self.text_edit = TextEdit::default();
        self.text_edit_point = None;
        if let Some(editor) = &mut self.editor {
            editor.cancel_text_input();
        }
    }

    fn crop_view_transform(&self) -> Option<ViewTransform> {
        let (rx, ry, rw, rh) = self.image_rect()?;
        let editor = self.editor.as_ref()?;
        if !editor.static_image_transform.is_identity() {
            return None;
        }
        let layout = editor.background_layout_for(&editor.working_image);
        let (width, height) = editor.working_image.dimensions();
        if width == 0 || height == 0 || layout.canvas_width <= 0.0 || layout.canvas_height <= 0.0 {
            return None;
        }
        let scale = rw as f64 / layout.canvas_width * layout.image_rect.width / width as f64;
        let origin_x = rx as f64 + layout.image_rect.x / layout.canvas_width * rw as f64;
        let origin_y = ry as f64 + layout.image_rect.y / layout.canvas_height * rh as f64;
        Some(ViewTransform {
            scale,
            offset_x: origin_x,
            offset_y: origin_y,
            image_width: width as f64,
            image_height: height as f64,
            has_background: false,
            canvas_offset_x: origin_x,
            canvas_offset_y: origin_y,
            canvas_scale: scale,
            canvas_width: width as f64,
            canvas_height: height as f64,
            image_rect_x: 0.0,
            image_rect_y: 0.0,
            canvas_draw_scale: 1.0,
            static_preview: None,
        })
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

    pub(super) fn crop_screen_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let rect = self.crop_rect()?;
        let (x0, y0) = self.image_to_view(Point {
            x: f64::from(rect.x),
            y: f64::from(rect.y),
        })?;
        let (x1, y1) = self.image_to_view(Point {
            x: f64::from(rect.x + rect.width),
            y: f64::from(rect.y + rect.height),
        })?;
        Some((x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)))
    }

    pub(super) fn begin_crop_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(t) = self.crop_view_transform() else {
            return false;
        };
        let Some(editor) = &mut self.editor else {
            return false;
        };
        editor.begin_crop_drag_in_view(
            Point {
                x: f64::from(x),
                y: f64::from(y),
            },
            t,
        );
        self.crop_drag_active = true;
        true
    }

    pub(super) fn update_crop_drag(&mut self, x: f32, y: f32, shift: bool) {
        if !self.crop_drag_active {
            return;
        }
        let Some(t) = self.crop_view_transform() else {
            return;
        };
        let Some(editor) = &mut self.editor else {
            return;
        };
        let point = t.view_to_image_clamped(Point {
            x: f64::from(x),
            y: f64::from(y),
        });
        editor.update_crop_drag(point, shift);
    }

    pub(super) fn finish_crop_drag(&mut self) {
        if !self.crop_drag_active {
            return;
        }
        self.crop_drag_active = false;
        if let Some(editor) = &mut self.editor {
            editor.end_crop_drag();
        }
    }

    pub(super) fn is_crop_dragging(&self) -> bool {
        self.crop_drag_active
    }

    pub(super) fn selection_overlay(&self) -> Option<(f32, f32, f32, f32, Vec<(f32, f32)>)> {
        let editor = self.editor.as_ref()?;
        let action = editor.selected_action()?;
        let rect = super::selection::action_bounds_with_padding(action, 0.0)?;
        let (x0, y0) = self.image_to_view(Point {
            x: f64::from(rect.x),
            y: f64::from(rect.y),
        })?;
        let (x1, y1) = self.image_to_view(Point {
            x: f64::from(rect.x + rect.width),
            y: f64::from(rect.y + rect.height),
        })?;
        let handles = super::selection::action_resize_handles(action)
            .into_iter()
            .filter_map(|(_, point)| self.image_to_view(point))
            .collect();
        Some((x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0), handles))
    }

    pub(super) fn begin_selection_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(point) = self.view_to_image(x, y) else {
            return false;
        };
        let view_scale = self.image_to_view_scale().map(f64::from).unwrap_or(1.0);
        let Some(editor) = &mut self.editor else {
            return false;
        };
        self.select_drag_active = editor.begin_select_drag_with_scale(point, view_scale);
        self.refresh_preview();
        self.select_drag_active
    }

    pub(super) fn update_selection_drag(&mut self, x: f32, y: f32) {
        if !self.select_drag_active {
            return;
        }
        let Some(point) = self.view_to_image(x, y) else {
            return;
        };
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.update_select_drag(point) {
            self.refresh_preview();
        }
    }

    pub(super) fn finish_selection_drag(&mut self) {
        if !self.select_drag_active {
            return;
        }
        self.select_drag_active = false;
        if let Some(editor) = &mut self.editor {
            if editor.end_select_drag_without_rebuild_and_check_effect() {
                editor.rebuild_effect_layer();
            }
        }
        self.refresh_preview();
    }

    pub(super) fn is_selection_dragging(&self) -> bool {
        self.select_drag_active
    }

    pub(super) fn click_number(&mut self, x: f32, y: f32) {
        let Some(point) = self.view_to_image(x, y) else {
            return;
        };
        let view_scale = self.image_to_view_scale().map(f64::from).unwrap_or(1.0);
        let Some(editor) = &mut self.editor else {
            return;
        };
        if !editor.select_number_action_at_point_with_scale(point, view_scale) {
            editor.add_number_marker(point);
        }
        self.refresh_preview();
    }

    pub(super) fn begin_drawing(&mut self, x: f32, y: f32) -> bool {
        let Some(point) = self.view_to_image(x, y) else {
            return false;
        };
        if let Some(editor) = &mut self.editor {
            editor.begin_drag(point);
            self.drag_active = true;
            self.refresh_preview_with_draft();
            return true;
        }
        false
    }

    pub(super) fn update_drawing(&mut self, x: f32, y: f32) {
        if !self.drag_active {
            return;
        }
        let Some(point) = self.view_to_image(x, y) else {
            return;
        };
        if let Some(editor) = &mut self.editor {
            editor.update_drag(point);
            self.refresh_preview_with_draft();
        }
    }

    pub(super) fn finish_drawing(&mut self, cancelled: bool) {
        if !self.drag_active {
            return;
        }
        self.drag_active = false;
        if let Some(editor) = &mut self.editor {
            if cancelled {
                editor.clear_drag();
            } else if let Some(action) = editor.finalize_drag_action() {
                let needs_rebuild = EditorState::action_requires_effect_rebuild(&action);
                editor.push_action(action);
                if needs_rebuild {
                    editor.rebuild_effect_layer();
                }
            }
            self.refresh_preview();
        }
    }

    fn refresh_preview_with_draft(&mut self) {
        let Some(editor) = &self.editor else {
            return;
        };
        let draft = editor.draft_action();
        match editor.render_preview_with_draft(draft.as_ref()) {
            Ok(image) => {
                let (width, height) = image.dimensions();
                self.pixels.set(width, height, image.into_raw());
                self.preview_size = (width as f32, height as f32);
            }
            Err(error) => eprintln!("Failed to render editor draft: {error}"),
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

    pub(super) fn color_picker_open(&self) -> bool {
        self.color_picker_open
    }

    pub(super) fn toggle_color_picker(&mut self) {
        self.color_picker_open = !self.color_picker_open;
    }

    pub(super) fn set_color_index(&mut self, index: usize) {
        if let Some(color) = super::color::DRAW_COLORS.get(index).copied() {
            self.apply_color(color);
        }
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
            if editor.active_text_input.is_some() {
                let _ = editor.set_selected_action_color(color);
            }
        }
        self.request_preview();
    }

    pub(super) fn set_color_opacity(&mut self, value: f32) {
        let color = self
            .active_color()
            .with_alpha(f64::from(value).clamp(0.0, 1.0));
        self.apply_color(color);
    }

    pub(super) fn custom_colors(&self) -> &[Option<DrawColor>] {
        &self.custom_colors
    }

    pub(super) fn add_current_color(&mut self) {
        let color = self.active_color();
        if let Some(slot) = self.custom_colors.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(color);
            save_persisted_custom_slot_colors(&self.custom_colors);
        }
    }

    pub(super) fn remove_custom_color(&mut self, index: usize) {
        if let Some(slot) = self.custom_colors.get_mut(index) {
            *slot = None;
            save_persisted_custom_slot_colors(&self.custom_colors);
        }
    }

    pub(super) fn apply_custom_color(&mut self, index: usize) {
        if let Some(Some(color)) = self.custom_colors.get(index).copied() {
            self.apply_color(color);
        }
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
        if spec.liquid && editor.background_corner_radius < 12.0 {
            editor.background_corner_radius = 20.0;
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
            title: "Choose Watermark Image".to_string(),
            ..FileDialogOptions::default()
        }
        .filter("Images", &["png", "jpg", "jpeg", "webp"]);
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

    pub(super) fn eyedropper_active(&self) -> bool {
        self.eyedropper_active
    }

    pub(super) fn start_eyedropper(&mut self) {
        self.eyedropper_active = true;
        self.eyedropper_dragging = false;
    }

    pub(super) fn eyedropper_dragging(&self) -> bool {
        self.eyedropper_dragging
    }

    pub(super) fn begin_eyedropper_sample(&mut self, x: f32, y: f32) {
        self.eyedropper_dragging = true;
        self.sample_color_at(x, y);
    }

    pub(super) fn end_eyedropper(&mut self) {
        self.eyedropper_dragging = false;
        self.eyedropper_active = false;
    }

    pub(super) fn sample_color_at(&mut self, x: f32, y: f32) {
        let Some((rx, ry, rw, rh)) = self.image_rect() else {
            return;
        };
        if x < rx || y < ry || x >= rx + rw || y >= ry + rh {
            return;
        }
        let Some((width, height, bytes)) = self.pixels.to_rgba() else {
            return;
        };
        let px = (((x - rx) / rw) * width as f32).clamp(0.0, width as f32 - 1.0) as u32;
        let py = (((y - ry) / rh) * height as f32).clamp(0.0, height as f32 - 1.0) as u32;
        let offset = ((py * width + px) * 4) as usize;
        if let Some(pixel) = bytes.get(offset..offset + 4) {
            let color = DrawColor::new(
                f64::from(pixel[0]) / 255.0,
                f64::from(pixel[1]) / 255.0,
                f64::from(pixel[2]) / 255.0,
                f64::from(pixel[3]) / 255.0,
            );
            self.apply_color(color);
        }
    }

    pub(super) fn selected_color_hex(&self) -> String {
        let color = self
            .editor
            .as_ref()
            .map(|editor| editor.selected_color)
            .unwrap_or_else(|| DrawColor::new(1.0, 1.0, 1.0, 1.0));
        format!(
            "#{:02X}{:02X}{:02X}",
            (color.r.clamp(0.0, 1.0) * 255.0) as u8,
            (color.g.clamp(0.0, 1.0) * 255.0) as u8,
            (color.b.clamp(0.0, 1.0) * 255.0) as u8
        )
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
        let Some(path) = self
            .wallpapers
            .get(index)
            .map(|wallpaper| wallpaper.path.clone())
        else {
            return;
        };
        if let Some(editor) = &mut self.editor {
            editor.background_style = BackgroundStyle::Wallpaper(path);
            self.request_preview();
        }
    }

    fn set_wallpaper_path(&mut self, path: PathBuf) {
        if let Some(editor) = &mut self.editor {
            editor.background_style = BackgroundStyle::Wallpaper(path);
            self.request_preview();
        }
    }

    pub(super) fn choose_background_image(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose background image".to_string(),
            ..FileDialogOptions::default()
        }
        .filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"]);
        tx.open_file(
            options,
            |s: &mut RuneImageEditorState, result, _: &mut Tx| {
                if let Ok(Some(path)) = result {
                    s.set_wallpaper_path(path);
                }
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
    }

    fn set_transform(&mut self, transform: StaticImageTransform) {
        if let Some(editor) = &mut self.editor {
            if editor.set_static_image_transform(transform) {
                self.request_preview();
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
            if editor.undo() {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some(editor) = &mut self.editor {
            if editor.redo() {
                self.refresh_preview();
            }
        }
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
        if key == &Key::Escape {
            if self.color_picker_open {
                self.color_picker_open = false;
                return true;
            }
            if self.select_drag_active {
                self.finish_selection_drag();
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
            if editor.remove_selected_action() {
                self.refresh_preview();
            }
        }
    }

    pub(super) fn choose_image(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Open image".to_string(),
            ..FileDialogOptions::default()
        }
        .filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"]);
        tx.open_file(
            options,
            |s: &mut RuneImageEditorState, result, _: &mut Tx| {
                if let Ok(Some(path)) = result {
                    s.load_path(path);
                }
            },
        );
    }

    pub(super) fn export_dialog(&mut self, tx: &mut Tx) {
        let file_name = self
            .path
            .as_ref()
            .and_then(|path| path.file_stem())
            .and_then(|stem| stem.to_str())
            .map(|stem| format!("{stem}-edited.png"))
            .unwrap_or_else(|| "apexshot-export.png".to_string());
        let options = FileDialogOptions {
            title: "Export image".to_string(),
            file_name: Some(file_name),
            confirm_label: Some("Export".to_string()),
            ..FileDialogOptions::default()
        }
        .filter("PNG image", &["png"]);
        tx.save_file(
            options,
            |s: &mut RuneImageEditorState, result, _: &mut Tx| {
                if let Ok(Some(path)) = result {
                    s.save_export(path);
                }
            },
        );
    }

    fn save_export(&self, path: PathBuf) {
        let Some(editor) = &self.editor else {
            return;
        };
        match editor.to_final_image() {
            Ok(image) => {
                if let Err(error) = image.save(&path) {
                    eprintln!("Failed to export image to {}: {error}", path.display());
                }
            }
            Err(error) => eprintln!("Failed to render image for export: {error}"),
        }
    }
}

fn is_supported_image(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "bmp")
    )
}

fn load_editor_state(
    path: &std::path::Path,
) -> Result<(EditorState, Pixels, (f32, f32)), EditorError> {
    let image = super::window::load_editor_image(path).map_err(EditorError::ImageLoad)?;
    let editor = EditorState::new(image);
    let rendered = editor.render_final_image()?;
    let (width, height) = rendered.dimensions();
    Ok((
        editor,
        Pixels::from_rgba(width, height, rendered.into_raw()),
        (width as f32, height as f32),
    ))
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

fn load_wallpapers() -> Vec<Wallpaper> {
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

fn load_sheet(bytes: &[u8], columns: u32, rows: u32) -> Vec<Pixels> {
    let Ok(image) = image::load_from_memory(bytes) else {
        return Vec::new();
    };
    let image = image.into_rgba8();
    let (width, height) = image.dimensions();
    let cell_w = width / columns.max(1);
    let cell_h = height / rows.max(1);
    let mut tiles = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            let cell =
                image::imageops::crop_imm(&image, column * cell_w, row * cell_h, cell_w, cell_h)
                    .to_image();
            tiles.push(Pixels::from_rgba(cell_w, cell_h, cell.into_raw()));
        }
    }
    tiles
}

fn load_material_previews() -> (Vec<Pixels>, Vec<Pixels>) {
    let frame = load_sheet(
        include_bytes!("window/motion_mode/frame-materials.png"),
        3,
        4,
    );
    let shadow = load_sheet(
        include_bytes!("window/motion_mode/shadow-materials.png"),
        4,
        1,
    );
    (frame, shadow)
}

fn close_button(t: &theme::Theme) -> El {
    widgets::plain_icon_button("window-close", icons::Icon::Close, "Close", t)
        .on_press(|_: &mut RuneImageEditorState, tx: &mut Tx| tx.close_window())
}

fn view(s: &RuneImageEditorState, cx: &mut Cx<RuneImageEditorState>) -> El {
    let dark = cx.system_dark();
    let t = theme::theme(dark);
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
            );
    }
    row()
        .key("root")
        .w_full()
        .h_full()
        .fill(t.bg)
        .accepts_files(is_supported_image)
        .on_drop_files(|s: &mut RuneImageEditorState, paths, _: &mut Tx| {
            s.load_dropped_paths(paths)
        })
        .child(appearance::appearance_sidebar(s, &t))
        .child(canvas::canvas_area(s, &t, dark))
        .child(sidebar::transform_sidebar(s, &t))
}

fn poll(s: &mut RuneImageEditorState, now: f64, tx: &mut Tx) -> bool {
    let changed = s.poll_preview(now);
    if s.preview_dirty && !changed {
        tx.request_poll();
    }
    changed
}

fn on_key(s: &mut RuneImageEditorState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    if s.text_edit_active() {
        return false;
    }
    s.handle_key(&ev.key, ev.mods)
}

pub(super) fn open_image_editor(path: Option<PathBuf>) -> Result<(), EditorError> {
    crate::usage_telemetry::record_editor_opened();
    let state = RuneImageEditorState::load(path)?;
    let spec = AppSpec {
        min_size: Some((MIN_WIDTH, MIN_HEIGHT)),
        on_key: Some(on_key),
        poll: Some(poll),
        ..AppSpec::without_init("ApexShot Editor", (DEFAULT_WIDTH, DEFAULT_HEIGHT), view)
    };
    App::new(spec)
        .with_state(state)
        .titlebar(
            Titlebar::new(theme::TOP_CHROME_HEIGHT)
                .own_frame(true)
                .controls(false),
        )
        .run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;
    use rune::{Env, Runtime};

    fn test_state() -> RuneImageEditorState {
        test_state_sized(2, 2)
    }

    fn test_state_sized(image_width: u32, image_height: u32) -> RuneImageEditorState {
        let image = RgbaImage::from_pixel(image_width, image_height, image::Rgba([255, 0, 0, 255]));
        let editor = EditorState::new(image);
        let rendered = editor.render_final_image().unwrap();
        let (width, height) = rendered.dimensions();
        RuneImageEditorState {
            editor: Some(editor),
            pixels: Pixels::from_rgba(width, height, rendered.into_raw()),
            preview_size: (width as f32, height as f32),
            title: "test.png — ApexShot Editor".to_string(),
            empty: false,
            path: None,
            zoom: 1.0,
            pan: [0.0, 0.0],
            pan_start: [0.0, 0.0],
            canvas_size: [1000.0, 700.0],
            checker_dark: make_checker([0x1b, 0x1b, 0x1b], [0x25, 0x25, 0x25]),
            checker_light: make_checker([0xee, 0xee, 0xee], [0xf8, 0xf8, 0xf8]),
            wallpapers: Vec::new(),
            frame_previews: load_material_previews().0,
            shadow_previews: load_material_previews().1,
            transform_tab: TransformTab::Zoom,
            drag_active: false,
            text_edit: TextEdit::default(),
            text_edit_active: false,
            text_edit_point: None,
            text_edit_width: 0.0,
            text_edit_height: 0.0,
            select_drag_active: false,
            color_picker_open: false,
            crop_drag_active: false,
            preview_dirty: false,
            last_preview_render: 0.0,
            wallpaper_expanded: false,
            open_section: None,
            custom_colors: vec![None; 10],
            watermark_text: TextEdit::default(),
            eyedropper_active: false,
            eyedropper_dragging: false,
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
        assert!(rt.state.background_is_color());
        rt.click("background-none");
        assert!(rt.state.background_is_none());
        rt.click("tab-tilt");
        assert_eq!(rt.state.transform_tab(), TransformTab::Tilt);
        rt.click("tab-zoom");
        assert_eq!(rt.state.transform_tab(), TransformTab::Zoom);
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
    fn pen_drag_commits_an_annotation() {
        let mut state = test_state();
        state.preview_size = (200.0, 200.0);
        state.canvas_size = [1000.0, 700.0];
        state.select_tool(Tool::Pen);
        let (x, y, width, height) = state.image_rect().unwrap();
        assert!(state.begin_drawing(x + width * 0.2, y + height * 0.2));
        state.update_drawing(x + width * 0.5, y + height * 0.5);
        state.update_drawing(x + width * 0.7, y + height * 0.6);
        state.finish_drawing(false);
        let editor = state.editor.as_ref().unwrap();
        assert_eq!(editor.actions.len(), 1);
        assert!(matches!(
            editor.actions[0],
            super::super::types::AnnotationAction::Pen { .. }
        ));
        assert!(editor.history_availability().0);
    }

    #[test]
    fn text_click_commits_an_annotation() {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        state.select_tool(Tool::Text);
        let (x, y, width, height) = state.image_rect().unwrap();
        state.click_text(x + width * 0.3, y + height * 0.4);
        assert!(state.text_edit_active());
        assert!(state.text_overlay_rect().is_some());
        state.text_edit.insert("Hello");
        state.commit_text_edit();
        assert!(!state.text_edit_active());
        let editor = state.editor.as_ref().unwrap();
        assert_eq!(editor.actions.len(), 1);
        match &editor.actions[0] {
            AnnotationAction::Text { text, .. } => assert_eq!(text, "Hello"),
            other => panic!("expected text action, got {other:?}"),
        }
        assert!(editor.history_availability().0);
    }

    #[test]
    fn cancelling_text_edit_discards_the_annotation() {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        state.select_tool(Tool::Text);
        let (x, y, width, height) = state.image_rect().unwrap();
        state.click_text(x + width * 0.3, y + height * 0.4);
        state.text_edit.insert("Discard me");
        state.cancel_text_edit();
        assert!(!state.text_edit_active());
        assert!(state.editor.as_ref().unwrap().actions.is_empty());
    }

    #[test]
    fn number_click_places_and_reselects_markers() {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        state.select_tool(Tool::Number);
        let (x, y, width, height) = state.image_rect().unwrap();
        state.click_number(x + width * 0.25, y + height * 0.3);
        state.click_number(x + width * 0.75, y + height * 0.7);
        let editor = state.editor.as_ref().unwrap();
        assert_eq!(editor.actions.len(), 2);
        assert!(matches!(
            editor.actions[0],
            AnnotationAction::Number { number: 1, .. }
        ));
        assert!(matches!(
            editor.actions[1],
            AnnotationAction::Number { number: 2, .. }
        ));
        state.click_number(x + width * 0.25, y + height * 0.3);
        let editor = state.editor.as_ref().unwrap();
        assert_eq!(editor.actions.len(), 2);
        assert_eq!(editor.selected_action_index, Some(0));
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
        assert!(rt.find("watermark-pad").is_none());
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
    fn color_picker_adds_and_removes_custom_colors() {
        let state = test_state();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("tool-pen");
        rt.click("color-status");
        assert!(rt.find("custom-color-remove-0").is_none());
        rt.click("add-current-color");
        assert!(rt.state.custom_colors()[0].is_some());
        assert!(rt.find("custom-color-remove-0").is_some());
        rt.click("custom-color-remove-0");
        assert!(rt.state.custom_colors()[0].is_none());
    }

    #[test]
    fn color_picker_applies_a_palette_swatch() {
        let state = test_state();
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("tool-pen");
        rt.click("color-status");
        assert!(rt.find("colors-palette-1").is_some());
        rt.click("colors-palette-1");
        assert_eq!(rt.state.selected_color_hex(), "#0A84FF");
    }

    #[test]
    fn select_drag_moves_a_number_marker() {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        state.select_tool(Tool::Number);
        let (x, y, width, height) = state.image_rect().unwrap();
        let start_x = x + width * 0.3;
        let start_y = y + height * 0.3;
        state.click_number(start_x, start_y);
        let before = match &state.editor.as_ref().unwrap().actions[0] {
            AnnotationAction::Number { position, .. } => *position,
            other => panic!("expected number marker, got {other:?}"),
        };
        state.select_tool(Tool::Select);
        assert!(state.begin_selection_drag(start_x, start_y));
        assert!(state.selection_overlay().is_some());
        state.update_selection_drag(start_x + 40.0, start_y + 20.0);
        state.finish_selection_drag();
        let editor = state.editor.as_ref().unwrap();
        let after = match &editor.actions[0] {
            AnnotationAction::Number { position, .. } => *position,
            other => panic!("expected number marker, got {other:?}"),
        };
        assert!(after.x > before.x);
        assert!(after.y > before.y);
        assert!(editor.history_availability().0);
    }

    #[test]
    fn keyboard_shortcuts_select_tools_and_undo() {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        assert!(state.handle_key(&Key::Text("p".to_string()), Mods::default()));
        assert_eq!(state.active_tool(), Tool::Pen);
        let (x, y, width, height) = state.image_rect().unwrap();
        assert!(state.begin_drawing(x + width * 0.2, y + height * 0.2));
        state.update_drawing(x + width * 0.5, y + height * 0.5);
        state.finish_drawing(false);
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
    fn crop_drag_and_apply_resize_the_image() {
        let mut state = test_state_sized(400, 300);
        state.canvas_size = [1000.0, 700.0];
        state.select_tool(Tool::Crop);
        let (x, y, width, height) = state.image_rect().unwrap();
        assert!(state.begin_crop_drag(x + width * 0.25, y + height * 0.25));
        state.update_crop_drag(x + width * 0.75, y + height * 0.75, false);
        state.finish_crop_drag();
        let rect = state.crop_rect().expect("crop rect should exist");
        assert_eq!((rect.width, rect.height), (200, 151));
        assert!(state.can_apply_crop());
        state.apply_crop();
        let editor = state.editor.as_ref().unwrap();
        assert_eq!(editor.base_image.dimensions(), (200, 151));
        assert_eq!(state.preview_size, (200.0, 151.0));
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
}
