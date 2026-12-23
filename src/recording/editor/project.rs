//! Edit-list sidecar for the recording editor.
//!
//! Stored under `~/.local/share/apexshot/video-projects/{sha256(source path)}.json`.
//! Pointer samples stay under `~/.local/share/apexshot/pointer-sidecars/`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::model::{
    AudioMode, ClickEffect, CropSelection, CursorRotationMode, CursorSettings, CursorTheme,
    DimensionPreset, ExportQuality, GradientKind, GradientStop, ProjectMedia, ProjectMediaKind,
    VideoBackground, VideoEditState, VideoGradient, VideoMetadata, ZoomAnchor, ZoomCameraSettings,
    ZoomClip, ZoomEasing, ZoomMode, ZoomOrigin, ZoomStyle, DEFAULT_CLICK_COLOR,
    DEFAULT_CLICK_DURATION_MS, DEFAULT_CLICK_INTENSITY, DEFAULT_CLICK_OPACITY, DEFAULT_CLICK_SCALE,
    DEFAULT_CURSOR_IDLE_MS, DEFAULT_CURSOR_SHADOW, DEFAULT_CURSOR_SIZE, DEFAULT_CURSOR_SMOOTH,
    DEFAULT_CURSOR_SPEED, DEFAULT_ROTATE_ON_X_MOVEMENT_RATIO, DEFAULT_ZOOM_EASE_MS,
};
use super::sound::SoundSettings;
use super::webcam::{CameraLayout, LayerSettings, LayoutSettings};

pub const VIDEO_PROJECT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoProjectFile {
    pub version: u32,
    pub source_path: PathBuf,
    pub source_size: u64,
    pub source_mtime_secs: i64,
    pub title: String,
    pub trim_start_seconds: f64,
    pub trim_end_seconds: f64,
    pub cuts: Vec<f64>,
    /// Held-last-frame tail. 0 = no freeze, so old projects load clean.
    #[serde(default)]
    pub freeze_tail: f64,
    #[serde(default)]
    pub frozen_segment: Option<usize>,
    pub segments_kept: Vec<bool>,
    pub segment_order: Vec<usize>,
    pub segment_starts: Vec<f64>,
    pub segment_speeds: Vec<f64>,
    pub segment_muted: Vec<bool>,
    #[serde(default)]
    pub segment_cursor_hidden: Vec<bool>,
    pub timeline_offset_seconds: f64,
    pub zoom_clips: Vec<ZoomClipFile>,
    #[serde(default)]
    pub zoom_camera: ZoomCameraSettings,
    pub zoom_classic: bool,
    pub zoom_hidden: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redactions: Vec<crate::recording::editor::redaction::RedactionMask>,
    /// Mask appearance. Defaults to pixelate so projects written before the
    /// look existed load with the same sensible style.
    #[serde(default)]
    pub redaction_look: crate::recording::editor::redaction::RedactionLook,
    pub zoom_locked: bool,
    /// Whether the automatic zoom pass has run. Persisted apart from the clip
    /// list so an empty (rejected) timeline is not re-suggested on reopen.
    #[serde(default)]
    pub zoom_suggestions_reviewed: bool,
    /// Style the last zoom edit settled on, applied to new zooms.
    #[serde(default)]
    pub last_edited_zoom_style: Option<ZoomStyleFile>,
    pub crop: Option<CropFile>,
    pub background: BackgroundFile,
    pub background_padding: f64,
    /// Master volume, microphone mode, background music and click sound.
    #[serde(default)]
    pub sound: SoundSettings,
    // The radius was persisted but never rendered, so older sidecars carry
    // non-zero values that were never visible. It defaults to 0 rather than
    // inheriting the old default, which would round every existing project.
    //
    // `background_stroke` and `background_shadow` were in the same spot and
    // are gone: nothing ever read them, and an inert control is worse than no
    // control. Serde ignores unknown keys, so sidecars that still carry them
    // load unchanged.
    #[serde(default)]
    pub background_corner_radius: f64,
    pub dimension_preset: DimensionFile,
    pub custom_width: u32,
    pub custom_height: u32,
    pub quality: u8,
    pub audio_mode: AudioFile,
    pub audio_removed: bool,
    pub audio_locked: bool,
    pub video_locked: bool,
    pub video_hidden: bool,
    pub extra_media: Vec<MediaFile>,
    pub playhead_seconds: f64,
    pub timeline_scale: f64,
    pub timeline_scroll_seconds: f64,
    #[serde(default)]
    pub selected_zoom: Option<usize>,
    #[serde(default)]
    pub cursor_theme: CursorThemeFile,
    #[serde(default = "default_cursor_size")]
    pub cursor_size: f64,
    #[serde(default = "default_cursor_speed")]
    pub cursor_speed: f64,
    #[serde(default = "default_cursor_shadow")]
    pub cursor_shadow: f64,
    #[serde(default = "default_cursor_smooth")]
    pub cursor_smooth: f64,
    #[serde(default)]
    pub cursor_hidden: bool,
    #[serde(default)]
    pub cursor_hide_idle: bool,
    #[serde(default = "default_cursor_idle_ms")]
    pub cursor_idle_ms: f64,
    #[serde(default)]
    pub cursor_click_effect: ClickEffectFile,
    #[serde(default = "default_click_intensity")]
    pub cursor_click_intensity: f64,
    #[serde(default = "default_click_color")]
    pub cursor_click_color: (u8, u8, u8),
    #[serde(default = "default_click_scale")]
    pub cursor_click_scale: f64,
    #[serde(default = "default_click_opacity")]
    pub cursor_click_opacity: f64,
    #[serde(default = "default_click_duration_ms")]
    pub cursor_click_duration_ms: u32,
    #[serde(default)]
    pub cursor_rotation_mode: CursorRotationModeFile,
    #[serde(default = "default_rotate_on_x_movement_ratio")]
    pub cursor_rotate_on_x_movement_ratio: f64,
    #[serde(default)]
    pub cursor_base_rotation_deg: f64,
    #[serde(default)]
    pub cursor_always_use_default: bool,
    #[serde(default = "default_cursor_remove_shake_threshold")]
    pub cursor_remove_shake_threshold: f64,
    #[serde(default)]
    pub cursor_stop_movement_in_last_part_ms: f64,
    #[serde(default)]
    pub cursor_loop_position_before_end_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webcam_clip: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webcam_settings: Option<crate::recording::editor::webcam::LayerSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webcam_layouts: Option<crate::recording::editor::webcam::LayoutSettings>,
}

/// What a window's autosave tick has to do, decided from that window's own
/// baseline rather than the file on disk.
#[derive(Debug, PartialEq)]
pub enum ProjectPersistAction {
    Idle,
    Write(VideoProjectFile),
    Delete,
}

/// The project this window last loaded or wrote.
///
/// The autosave compares the live state against this baseline instead of the
/// project file on disk. Two editors open on one recording therefore cannot
/// mistake each other's save for a local change and write their stale state
/// back: an editor that has not changed anything since it loaded is idle,
/// whatever another window wrote meanwhile.
#[derive(Debug, Clone, Default)]
pub struct ProjectSync {
    baseline: Option<VideoProjectFile>,
}

impl ProjectSync {
    /// The project last loaded or written by this window, if any.
    pub fn baseline(&self) -> Option<&VideoProjectFile> {
        self.baseline.as_ref()
    }

    /// Take `file` as the baseline: nothing is worth writing until the state
    /// changes again. `None` when nothing was ever written for this window.
    pub fn adopt(&mut self, file: Option<VideoProjectFile>) {
        self.baseline = file;
    }

    /// Decide what the persist tick should do, without touching the disk.
    pub fn plan(&self, state: &VideoEditState) -> ProjectPersistAction {
        plan_project_persist(self.baseline.as_ref(), state)
    }
}

/// The persist decision. The baseline belongs to the window, so an idle editor
/// stays idle even when another editor changed the file on disk.
pub fn plan_project_persist(
    baseline: Option<&VideoProjectFile>,
    state: &VideoEditState,
) -> ProjectPersistAction {
    let current = state.to_project();
    if baseline == Some(&current) {
        return ProjectPersistAction::Idle;
    }
    if state.session_is_default() {
        return if baseline.is_some() {
            ProjectPersistAction::Delete
        } else {
            ProjectPersistAction::Idle
        };
    }
    ProjectPersistAction::Write(current)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoomClipFile {
    pub start: f64,
    pub end: f64,
    pub scale: f64,
    pub center: (f64, f64),
    pub ease_ms: u32,
    #[serde(default)]
    pub easing: ZoomEasingFile,
    pub mode: ZoomModeFile,
    #[serde(default)]
    pub rotation_x: f64,
    #[serde(default)]
    pub rotation_y: f64,
    #[serde(default)]
    pub rotation_z: f64,
    #[serde(default)]
    pub perspective: f64,
    /// Per-zoom instant snap. Missing in older projects, where it defaults to
    /// `false` so existing zooms keep their eased motion.
    #[serde(default)]
    pub instant: bool,
    #[serde(default)]
    pub hidden: bool,
    /// Ownership. Missing in older projects, where it defaults to `legacy`:
    /// an unknown clip is treated as the user's work, never safe to replace.
    #[serde(default)]
    pub origin: ZoomOriginFile,
    /// Footage the clip follows. Missing in older projects and absent for a
    /// clip the user placed, both of which keep the span they were saved at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<ZoomAnchorFile>,
}

/// The footage a clip is anchored to, as written to disk. See `ZoomAnchor`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoomAnchorFile {
    pub source_start: f64,
    pub source_end: f64,
}

/// Ownership of a zoom clip as written to disk. See `ZoomOrigin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomOriginFile {
    Generated,
    User,
    #[default]
    Legacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomEasingFile {
    #[default]
    Glide,
    Smooth,
    Snappy,
    Linear,
}

/// The style a newly placed zoom opens with, remembered across sessions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoomStyleFile {
    pub scale: f64,
    #[serde(default)]
    pub easing: ZoomEasingFile,
    pub ease_ms: u32,
    /// Remembered snap choice. Missing in older projects, where it defaults
    /// to animated.
    #[serde(default)]
    pub instant: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomModeFile {
    Auto,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorThemeFile {
    #[default]
    #[serde(
        alias = "classic",
        alias = "crosshair",
        alias = "hand",
        alias = "circle"
    )]
    Adwaita,
    Yaru,
    #[serde(alias = "windows")]
    White,
    #[serde(alias = "inverted", alias = "dark")]
    Black,
    Macos,
    Tahoe,
    #[serde(alias = "tahoe-inverted")]
    TahoeInverted,
    Dot,
    #[serde(alias = "figma")]
    Minimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorRotationModeFile {
    #[default]
    Velocity,
    Directional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickEffectFile {
    None,
    #[serde(alias = "pulse")]
    Spotlight,
    #[default]
    Ripple,
    Circle,
    Echo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CropFile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackgroundFile {
    None,
    Plain {
        r: u8,
        g: u8,
        b: u8,
    },
    /// Legacy preset reference. Gradients are drawn by hand now, so this is
    /// only read — it deserializes to a default two-stop gradient.
    Gradient {
        #[serde(default)]
        index: usize,
    },
    /// A hand-drawn gradient. `stops` carries the exact positions so a dragged
    /// stop round-trips instead of snapping to an even distribution.
    GradientSpec {
        #[serde(default)]
        stops: Vec<GradientStopFile>,
        #[serde(default)]
        angle_degrees: f64,
        #[serde(default)]
        reversed: bool,
        /// Added after the first hand-drawn gradients shipped, so older files
        /// default to linear.
        #[serde(default)]
        kind: GradientKindFile,
    },
    Wallpaper {
        path: PathBuf,
    },
}

/// One gradient stop as stored on disk. `position` is 0..=1 along the ramp.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GradientStopFile {
    #[serde(default)]
    pub position: f64,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// Straight alpha. Files written before per-stop opacity existed have no
    /// alpha and must stay fully opaque.
    #[serde(default = "opaque_alpha")]
    pub a: u8,
    /// A points gradient's point height; absent for the other kinds.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub y: f64,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

fn opaque_alpha() -> u8 {
    u8::MAX
}

/// How a hand-drawn gradient travels, mirroring the model's `GradientKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientKindFile {
    #[default]
    Linear,
    Radial,
    Angular,
    Diamond,
    Points,
}

impl From<GradientKind> for GradientKindFile {
    fn from(kind: GradientKind) -> Self {
        match kind {
            GradientKind::Linear => Self::Linear,
            GradientKind::Radial => Self::Radial,
            GradientKind::Angular => Self::Angular,
            GradientKind::Diamond => Self::Diamond,
            GradientKind::Points => Self::Points,
        }
    }
}

impl From<GradientKindFile> for GradientKind {
    fn from(kind: GradientKindFile) -> Self {
        match kind {
            GradientKindFile::Linear => Self::Linear,
            GradientKindFile::Radial => Self::Radial,
            GradientKindFile::Angular => Self::Angular,
            GradientKindFile::Diamond => Self::Diamond,
            GradientKindFile::Points => Self::Points,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimensionFile {
    Original,
    P1080,
    P720,
    P480,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioFile {
    Unchanged,
    Mono,
    Muted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFile {
    pub path: PathBuf,
    pub display_name: String,
    pub kind: MediaKindFile,
    pub duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKindFile {
    Video,
    Audio,
    Image,
}

fn video_projects_directory() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("apexshot")
        .join("video-projects")
}

fn canonical_video_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

pub fn project_path_for_video(path: &Path) -> PathBuf {
    let canonical = canonical_video_path(path);
    let path_str = canonical.to_string_lossy();
    let mut hasher = Sha256::new();
    hasher.update(path_str.as_bytes());
    let hash = format!("{:x}", hasher.finalize());
    video_projects_directory().join(format!("{hash}.json"))
}

fn source_fingerprint(path: &Path) -> Option<(u64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    Some((meta.len(), mtime))
}

fn legacy_windows_projects_directory() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("apexshot")
        .join("video-projects-windows")
}

fn legacy_project_path_for_video(path: &Path) -> PathBuf {
    let canonical = canonical_video_path(path);
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let hash = format!("{:x}", hasher.finalize());
    legacy_windows_projects_directory().join(format!("{hash}.json"))
}

#[derive(Debug, Default, Deserialize)]
struct LegacyStageFile {
    #[serde(default)]
    selection: Option<String>,
    #[serde(default)]
    fill: Option<LegacyFillSpec>,
}

#[derive(Debug, Deserialize)]
enum LegacyFillSpec {
    Color {
        rgb: [u8; 3],
    },
    Gradient {
        kind: LegacyGradientKind,
        stops: Vec<LegacyGradientStop>,
        #[serde(default)]
        angle: f64,
    },
    Image {
        path: PathBuf,
    },
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LegacyGradientKind {
    Linear,
    Radial,
    Angular,
    Diamond,
}

#[derive(Debug, Deserialize)]
struct LegacyGradientStop {
    #[serde(default)]
    position: f64,
    color: (u8, u8, u8),
}

#[derive(Debug, Deserialize)]
struct LegacyWebcamLayerFile {
    #[serde(default = "legacy_true")]
    enabled: bool,
    #[serde(default)]
    fullscreen: bool,
    #[serde(default = "legacy_default_x")]
    x: f64,
    #[serde(default = "legacy_default_y")]
    y: f64,
    #[serde(default = "legacy_default_w")]
    w: f64,
    #[serde(default = "legacy_default_h")]
    h: f64,
    #[serde(default = "legacy_default_radius")]
    radius: f64,
    #[serde(default)]
    mirror: bool,
    #[serde(default)]
    delay_seconds: f64,
    #[serde(default = "legacy_default_zoomed")]
    zoomed_scale: f64,
    #[serde(default)]
    hide_during_silence: Option<f64>,
    #[serde(default)]
    layouts: Option<LayoutSettings>,
}

impl LegacyWebcamLayerFile {
    fn resolved_settings(&self) -> LayerSettings {
        LayerSettings {
            enabled: self.enabled,
            fullscreen: self.fullscreen,
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            radius: self.radius,
            mirror: self.mirror,
            delay_seconds: self.delay_seconds,
            zoomed_scale: self.zoomed_scale,
            hide_during_silence: self.hide_during_silence,
        }
        .clamped()
    }

    fn resolved_layouts(&self) -> LayoutSettings {
        if let Some(layouts) = &self.layouts {
            return layouts.clone().clamped();
        }
        LayoutSettings {
            default_layout: if !self.enabled {
                CameraLayout::ScreenOnly
            } else if self.fullscreen {
                CameraLayout::FullscreenCamera
            } else {
                CameraLayout::CameraOverlay
            },
            ..LayoutSettings::default()
        }
    }
}

fn legacy_true() -> bool {
    true
}
fn legacy_default_x() -> f64 {
    LayerSettings::default().x
}
fn legacy_default_y() -> f64 {
    LayerSettings::default().y
}
fn legacy_default_w() -> f64 {
    LayerSettings::default().w
}
fn legacy_default_h() -> f64 {
    LayerSettings::default().h
}
fn legacy_default_radius() -> f64 {
    LayerSettings::default().radius
}
fn legacy_default_zoomed() -> f64 {
    LayerSettings::default().zoomed_scale
}

#[derive(Debug, Deserialize)]
struct LegacyZoomClipFile {
    start: f64,
    end: f64,
    scale: f64,
    center: (f64, f64),
    #[serde(default)]
    mode: LegacyZoomMode,
    #[serde(default)]
    instant: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    anchor: Option<ZoomAnchorFile>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LegacyZoomMode {
    Auto,
    #[default]
    Manual,
}

#[derive(Debug, Deserialize)]
struct LegacyProjectFile {
    #[serde(default)]
    source_path: PathBuf,
    #[serde(default)]
    source_size: u64,
    #[serde(default)]
    source_mtime_secs: i64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    trim_start_seconds: f64,
    #[serde(default)]
    trim_end_seconds: f64,
    #[serde(default)]
    cuts: Vec<f64>,
    #[serde(default)]
    segment_starts: Vec<f64>,
    #[serde(default)]
    segment_speeds: Vec<f64>,
    #[serde(default)]
    freeze_tail: f64,
    #[serde(default)]
    zoom_clips: Vec<LegacyZoomClipFile>,
    #[serde(default)]
    zoom_camera: ZoomCameraSettings,
    #[serde(default)]
    cursor_hidden: bool,
    #[serde(default)]
    webcam: Option<LegacyWebcamLayerFile>,
    #[serde(default)]
    background: LegacyStageFile,
    #[serde(default = "legacy_default_padding")]
    background_padding: f64,
    #[serde(default)]
    background_radius: f64,
    #[serde(default)]
    playhead_seconds: f64,
    #[serde(default)]
    timeline_scale: f64,
    #[serde(default)]
    timeline_scroll_seconds: f64,
    #[serde(default)]
    cursor_click_sound: Option<String>,
    #[serde(default = "legacy_default_click_volume")]
    cursor_click_sound_volume: f64,
    #[serde(default)]
    sound: LegacySoundSettings,
    #[serde(default)]
    redactions: Vec<crate::recording::editor::redaction::RedactionMask>,
    #[serde(default)]
    redaction_look: crate::recording::editor::redaction::RedactionLook,
    #[serde(default)]
    quality: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LegacySoundSettings {
    #[serde(default = "legacy_sound_volume")]
    volume: f64,
    #[serde(default)]
    mute_microphone: bool,
    #[serde(default)]
    mute_system: bool,
    #[serde(default)]
    microphone_preset: super::sound::MicPreset,
    #[serde(default)]
    background_file: Option<PathBuf>,
    #[serde(default = "legacy_background_volume")]
    background_volume: f64,
    #[serde(default)]
    mute_background: bool,
}

impl Default for LegacySoundSettings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            mute_microphone: false,
            mute_system: false,
            microphone_preset: super::sound::MicPreset::Standard,
            background_file: None,
            background_volume: 0.05,
            mute_background: false,
        }
    }
}

fn legacy_sound_volume() -> f64 {
    1.0
}
fn legacy_background_volume() -> f64 {
    0.05
}

fn legacy_default_padding() -> f64 {
    24.0
}
fn legacy_default_click_volume() -> f64 {
    0.25
}

fn legacy_background(stage: &LegacyStageFile) -> BackgroundFile {
    if let Some(fill) = &stage.fill {
        return match fill {
            LegacyFillSpec::Color { rgb } => BackgroundFile::Plain {
                r: rgb[0],
                g: rgb[1],
                b: rgb[2],
            },
            LegacyFillSpec::Gradient { kind, stops, angle } => BackgroundFile::GradientSpec {
                stops: stops
                    .iter()
                    .map(|stop| GradientStopFile {
                        position: stop.position,
                        r: stop.color.0,
                        g: stop.color.1,
                        b: stop.color.2,
                        a: u8::MAX,
                        y: 0.0,
                    })
                    .collect(),
                angle_degrees: *angle,
                reversed: false,
                kind: match kind {
                    LegacyGradientKind::Linear => GradientKindFile::Linear,
                    LegacyGradientKind::Radial => GradientKindFile::Radial,
                    LegacyGradientKind::Angular => GradientKindFile::Angular,
                    LegacyGradientKind::Diamond => GradientKindFile::Diamond,
                },
            },
            LegacyFillSpec::Image { path } => BackgroundFile::Wallpaper { path: path.clone() },
        };
    }
    if let Some(selection) = &stage.selection {
        let path = crate::capture::editor::window::background_panel::background_gradient_asset_path(
            selection,
        );
        if path.is_file() {
            return BackgroundFile::Wallpaper { path };
        }
    }
    BackgroundFile::None
}

fn convert_legacy_project(legacy: LegacyProjectFile) -> VideoProjectFile {
    let metadata = VideoMetadata {
        path: legacy.source_path.clone(),
        duration_seconds: 0.0,
        width: 0,
        height: 0,
        file_size_bytes: legacy.source_size,
        has_audio: false,
        frame_rate: 30.0,
    };
    let mut out = VideoEditState::new(metadata).to_project();
    out.title = legacy.title;
    out.source_size = legacy.source_size;
    out.source_mtime_secs = legacy.source_mtime_secs;
    out.trim_start_seconds = legacy.trim_start_seconds;
    out.trim_end_seconds = legacy.trim_end_seconds;
    out.cuts = legacy.cuts;
    let segments = out.cuts.len() + 1;
    out.segments_kept = vec![true; segments];
    out.segment_order = (0..segments).collect();
    let mut starts = legacy.segment_starts;
    starts.resize(segments, 0.0);
    out.segment_starts = starts;
    let mut speeds = legacy.segment_speeds;
    speeds.resize(segments, 1.0);
    out.segment_speeds = speeds;
    out.segment_muted = vec![false; segments];
    out.segment_cursor_hidden = vec![false; segments];
    out.freeze_tail = legacy.freeze_tail;
    out.zoom_clips = legacy
        .zoom_clips
        .into_iter()
        .map(|clip| ZoomClipFile {
            start: clip.start,
            end: clip.end,
            scale: clip.scale,
            center: clip.center,
            ease_ms: DEFAULT_ZOOM_EASE_MS,
            easing: ZoomEasingFile::Glide,
            mode: match clip.mode {
                LegacyZoomMode::Auto => ZoomModeFile::Auto,
                LegacyZoomMode::Manual => ZoomModeFile::Manual,
            },
            rotation_x: 0.0,
            rotation_y: 0.0,
            rotation_z: 0.0,
            perspective: 0.0,
            instant: clip.instant,
            hidden: clip.hidden,
            origin: ZoomOriginFile::Legacy,
            anchor: clip.anchor,
        })
        .collect();
    out.zoom_camera = legacy.zoom_camera;
    out.cursor_hidden = legacy.cursor_hidden;
    if let Some(webcam) = legacy.webcam {
        out.webcam_settings = Some(webcam.resolved_settings());
        out.webcam_layouts = Some(webcam.resolved_layouts());
    }
    out.background = legacy_background(&legacy.background);
    out.background_padding = legacy.background_padding;
    out.background_corner_radius = legacy.background_radius;
    out.playhead_seconds = legacy.playhead_seconds;
    out.timeline_scale = if legacy.timeline_scale > 0.0 {
        legacy.timeline_scale
    } else {
        out.timeline_scale
    };
    out.timeline_scroll_seconds = legacy.timeline_scroll_seconds;
    let legacy_sound = legacy.sound;
    out.sound = SoundSettings {
        volume: if legacy_sound.mute_microphone && legacy_sound.mute_system {
            0.0
        } else {
            legacy_sound.volume
        },
        microphone_preset: legacy_sound.microphone_preset,
        background_file: legacy_sound.background_file,
        background_volume: legacy_sound.background_volume,
        mute_background: legacy_sound.mute_background,
        click_sound: legacy.cursor_click_sound.filter(|sound| sound == "soft"),
        click_sound_volume: legacy.cursor_click_sound_volume,
    }
    .clamped();
    out.redactions = legacy.redactions;
    out.redaction_look = legacy.redaction_look;
    out.quality = match legacy.quality.as_deref() {
        Some("maximum") => 18,
        Some("balanced") => 34,
        Some("compact") => 40,
        _ => 26,
    };
    out
}

fn load_legacy_project(video: &Path) -> Option<VideoProjectFile> {
    let path = legacy_project_path_for_video(video);
    let json = std::fs::read_to_string(path).ok()?;
    let legacy: LegacyProjectFile = serde_json::from_str(&json).ok()?;
    let file = convert_legacy_project(legacy);
    let (size, mtime) = source_fingerprint(video)?;
    if size == file.source_size && mtime == file.source_mtime_secs {
        Some(file)
    } else {
        None
    }
}

pub fn load_project(path: &Path) -> Option<VideoProjectFile> {
    let project_path = project_path_for_video(path);
    if !project_path.exists() {
        return load_legacy_project(path);
    }
    let json = match std::fs::read_to_string(&project_path) {
        Ok(json) => json,
        Err(err) => {
            eprintln!(
                "[recording-editor] failed to read project {}: {err}",
                project_path.display()
            );
            return None;
        }
    };
    let file: VideoProjectFile = match serde_json::from_str(&json) {
        Ok(file) => file,
        Err(err) => {
            eprintln!(
                "[recording-editor] failed to parse project {}: {err}",
                project_path.display()
            );
            return None;
        }
    };
    match source_fingerprint(path) {
        Some((size, mtime)) if size == file.source_size && mtime == file.source_mtime_secs => {
            Some(file)
        }
        _ => None,
    }
}

pub fn save_project(path: &Path, file: &VideoProjectFile) -> std::io::Result<()> {
    let project_path = project_path_for_video(path);
    if let Some(dir) = project_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(file)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let temp_path = project_path.with_extension("json.tmp");
    let mut handle = std::fs::File::create(&temp_path)?;
    handle.write_all(json.as_bytes())?;
    handle.sync_all()?;
    std::fs::rename(&temp_path, &project_path)?;
    Ok(())
}

pub fn delete_project(path: &Path) {
    let project_path = project_path_for_video(path);
    if project_path.exists() {
        if let Err(err) = std::fs::remove_file(&project_path) {
            eprintln!(
                "[recording-editor] failed to delete project {}: {err}",
                project_path.display()
            );
        }
    }
}

impl VideoProjectFile {
    /// A display name for a History card: the persisted title, falling back
    /// to the source file's stem.
    pub fn display_name(&self) -> String {
        let title = self.title.trim();
        if !title.is_empty() {
            return title.to_string();
        }
        self.source_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    /// The source recording is still on disk and unchanged, so the edit still
    /// applies to it.
    pub fn source_is_current(&self) -> bool {
        match source_fingerprint(&self.source_path) {
            Some((size, mtime)) => size == self.source_size && mtime == self.source_mtime_secs,
            None => false,
        }
    }
}

/// Every persisted video project, newest source first, for the History window.
///
/// Unreadable or corrupt files are skipped rather than failing the listing,
/// and entries whose source recording is gone or changed are dropped: those
/// edits can no longer be applied to anything.
pub fn list_projects() -> Vec<VideoProjectFile> {
    let mut projects: Vec<VideoProjectFile> = std::fs::read_dir(video_projects_directory())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .filter_map(|json| serde_json::from_str::<VideoProjectFile>(&json).ok())
        .filter(VideoProjectFile::source_is_current)
        .collect();
    let shared_sources: std::collections::HashSet<PathBuf> = projects
        .iter()
        .map(|file| file.source_path.clone())
        .collect();
    if let Ok(read_dir) = std::fs::read_dir(legacy_windows_projects_directory()) {
        for file in read_dir.flatten() {
            if file.path().extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(json) = std::fs::read_to_string(file.path()).ok() else {
                continue;
            };
            let Some(legacy) = serde_json::from_str::<LegacyProjectFile>(&json).ok() else {
                continue;
            };
            if shared_sources.contains(&legacy.source_path) {
                continue;
            }
            let converted = convert_legacy_project(legacy);
            if converted.source_is_current() {
                projects.push(converted);
            }
        }
    }
    projects.sort_by(|a, b| b.source_mtime_secs.cmp(&a.source_mtime_secs));
    projects
}

fn zoom_to_file(clip: &ZoomClip) -> ZoomClipFile {
    ZoomClipFile {
        start: clip.start,
        end: clip.end,
        scale: clip.scale,
        center: clip.center,
        ease_ms: clip.ease_ms,
        easing: zoom_easing_to_file(clip.easing),
        mode: match clip.mode {
            ZoomMode::Auto => ZoomModeFile::Auto,
            ZoomMode::Manual => ZoomModeFile::Manual,
        },
        rotation_x: clip.rotation_x,
        rotation_y: clip.rotation_y,
        rotation_z: clip.rotation_z,
        perspective: clip.perspective,
        instant: clip.instant,
        hidden: clip.hidden,
        origin: match clip.origin {
            ZoomOrigin::Generated => ZoomOriginFile::Generated,
            ZoomOrigin::User => ZoomOriginFile::User,
            ZoomOrigin::Legacy => ZoomOriginFile::Legacy,
        },
        anchor: clip.anchor.map(|anchor| ZoomAnchorFile {
            source_start: anchor.source_start,
            source_end: anchor.source_end,
        }),
    }
}

fn zoom_from_file(clip: &ZoomClipFile) -> ZoomClip {
    ZoomClip {
        start: clip.start,
        end: clip.end,
        scale: clip.scale,
        center: clip.center,
        ease_ms: clip.ease_ms,
        easing: zoom_easing_from_file(clip.easing),
        mode: match clip.mode {
            ZoomModeFile::Auto => ZoomMode::Auto,
            ZoomModeFile::Manual => ZoomMode::Manual,
        },
        rotation_x: clip.rotation_x,
        rotation_y: clip.rotation_y,
        rotation_z: clip.rotation_z,
        perspective: clip.perspective,
        instant: clip.instant,
        hidden: clip.hidden,
        origin: match clip.origin {
            ZoomOriginFile::Generated => ZoomOrigin::Generated,
            ZoomOriginFile::User => ZoomOrigin::User,
            ZoomOriginFile::Legacy => ZoomOrigin::Legacy,
        },
        anchor: clip.anchor.map(|anchor| ZoomAnchor {
            source_start: anchor.source_start,
            source_end: anchor.source_end,
        }),
    }
}

fn zoom_easing_to_file(easing: ZoomEasing) -> ZoomEasingFile {
    match easing {
        ZoomEasing::Glide => ZoomEasingFile::Glide,
        ZoomEasing::Smooth => ZoomEasingFile::Smooth,
        ZoomEasing::Snappy => ZoomEasingFile::Snappy,
        ZoomEasing::Linear => ZoomEasingFile::Linear,
    }
}

fn zoom_easing_from_file(easing: ZoomEasingFile) -> ZoomEasing {
    match easing {
        ZoomEasingFile::Glide => ZoomEasing::Glide,
        ZoomEasingFile::Smooth => ZoomEasing::Smooth,
        ZoomEasingFile::Snappy => ZoomEasing::Snappy,
        ZoomEasingFile::Linear => ZoomEasing::Linear,
    }
}

fn zoom_style_to_file(style: ZoomStyle) -> ZoomStyleFile {
    ZoomStyleFile {
        scale: style.scale,
        easing: zoom_easing_to_file(style.easing),
        ease_ms: style.ease_ms,
        instant: style.instant,
    }
}

fn zoom_style_from_file(style: ZoomStyleFile) -> ZoomStyle {
    ZoomStyle {
        scale: style.scale,
        easing: zoom_easing_from_file(style.easing),
        ease_ms: style.ease_ms,
        instant: style.instant,
    }
}

fn crop_to_file(crop: CropSelection) -> CropFile {
    CropFile {
        x: crop.x,
        y: crop.y,
        width: crop.width,
        height: crop.height,
    }
}

fn crop_from_file(crop: CropFile) -> CropSelection {
    CropSelection {
        x: crop.x,
        y: crop.y,
        width: crop.width,
        height: crop.height,
    }
}

fn background_to_file(bg: &VideoBackground) -> BackgroundFile {
    match bg {
        VideoBackground::None => BackgroundFile::None,
        VideoBackground::Plain { r, g, b } => BackgroundFile::Plain {
            r: *r,
            g: *g,
            b: *b,
        },
        VideoBackground::Gradient(gradient) => {
            let gradient = gradient.normalized();
            BackgroundFile::GradientSpec {
                stops: gradient
                    .stops
                    .iter()
                    .map(|stop| GradientStopFile {
                        position: stop.position,
                        r: stop.r,
                        g: stop.g,
                        b: stop.b,
                        a: stop.a,
                        y: stop.y,
                    })
                    .collect(),
                angle_degrees: gradient.angle_degrees,
                reversed: gradient.reversed,
                kind: gradient.kind.into(),
            }
        }
        VideoBackground::Wallpaper(path) => BackgroundFile::Wallpaper { path: path.clone() },
    }
}

/// True when `path` looks like a bundled wallpaper reference rather than a
/// user-picked file. Bundled entries are stored as a bare file name with no
/// directory, so anything carrying a parent is a real user path and must be
/// left alone when it goes missing.
fn bundled_wallpaper_name(path: &Path) -> Option<String> {
    if path
        .parent()
        .is_some_and(|parent| !parent.as_os_str().is_empty())
    {
        return None;
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_owned())
}

pub(crate) fn background_from_file(bg: BackgroundFile) -> VideoBackground {
    match bg {
        BackgroundFile::None => VideoBackground::None,
        BackgroundFile::Plain { r, g, b } => VideoBackground::Plain { r, g, b },
        // Legacy preset references predating the hand-drawn gradient editor.
        // There is no preset table any more, so they open as the default
        // two-stop gradient rather than being dropped.
        BackgroundFile::Gradient { .. } => VideoBackground::Gradient(VideoGradient::default()),
        BackgroundFile::GradientSpec {
            stops,
            angle_degrees,
            reversed,
            kind,
        } => VideoBackground::Gradient(
            VideoGradient {
                kind: kind.into(),
                stops: stops
                    .iter()
                    .map(|stop| GradientStop {
                        y: stop.y,
                        ..GradientStop::rgba(stop.position, stop.r, stop.g, stop.b, stop.a)
                    })
                    .collect(),
                angle_degrees,
                reversed,
            }
            .normalized(),
        ),
        BackgroundFile::Wallpaper { path } => {
            // Bundled wallpapers are stored by bare file name and resolve
            // against the asset directory. A user-picked image stores its real
            // path, and must NOT be retried as a bundled name: if the user
            // later moved or deleted it, that fallback would silently swap in
            // an unrelated stock wallpaper. Those keep their path and fall
            // through to the renderer's own missing-file handling instead.
            let resolved = if path.is_file() {
                path
            } else {
                match bundled_wallpaper_name(&path) {
                    Some(name) => {
                        let candidate =
                            crate::capture::editor::window::background_panel::background_gradient_asset_path(
                                &name,
                            );
                        if candidate.is_file() {
                            candidate
                        } else {
                            path
                        }
                    }
                    None => path,
                }
            };
            VideoBackground::Wallpaper(resolved)
        }
    }
}

fn dimension_to_file(preset: DimensionPreset) -> DimensionFile {
    match preset {
        DimensionPreset::Original => DimensionFile::Original,
        DimensionPreset::P1080 => DimensionFile::P1080,
        DimensionPreset::P720 => DimensionFile::P720,
        DimensionPreset::P480 => DimensionFile::P480,
        DimensionPreset::Custom => DimensionFile::Custom,
    }
}

fn dimension_from_file(preset: DimensionFile) -> DimensionPreset {
    match preset {
        DimensionFile::Original => DimensionPreset::Original,
        DimensionFile::P1080 => DimensionPreset::P1080,
        DimensionFile::P720 => DimensionPreset::P720,
        DimensionFile::P480 => DimensionPreset::P480,
        DimensionFile::Custom => DimensionPreset::Custom,
    }
}

fn cursor_theme_to_file(theme: CursorTheme) -> CursorThemeFile {
    match theme {
        CursorTheme::Adwaita => CursorThemeFile::Adwaita,
        CursorTheme::Yaru => CursorThemeFile::Yaru,
        CursorTheme::White => CursorThemeFile::White,
        CursorTheme::Black => CursorThemeFile::Black,
        CursorTheme::Macos => CursorThemeFile::Macos,
        CursorTheme::Tahoe => CursorThemeFile::Tahoe,
        CursorTheme::TahoeInverted => CursorThemeFile::TahoeInverted,
        CursorTheme::Dot => CursorThemeFile::Dot,
        CursorTheme::Minimal => CursorThemeFile::Minimal,
    }
}

fn cursor_theme_from_file(theme: CursorThemeFile) -> CursorTheme {
    match theme {
        CursorThemeFile::Adwaita => CursorTheme::Adwaita,
        CursorThemeFile::Yaru => CursorTheme::Yaru,
        CursorThemeFile::White => CursorTheme::White,
        CursorThemeFile::Black => CursorTheme::Black,
        CursorThemeFile::Macos => CursorTheme::Macos,
        CursorThemeFile::Tahoe => CursorTheme::Tahoe,
        CursorThemeFile::TahoeInverted => CursorTheme::TahoeInverted,
        CursorThemeFile::Dot => CursorTheme::Dot,
        CursorThemeFile::Minimal => CursorTheme::Minimal,
    }
}

fn rotation_mode_to_file(mode: CursorRotationMode) -> CursorRotationModeFile {
    match mode {
        CursorRotationMode::Velocity => CursorRotationModeFile::Velocity,
        CursorRotationMode::Directional => CursorRotationModeFile::Directional,
    }
}

fn rotation_mode_from_file(mode: CursorRotationModeFile) -> CursorRotationMode {
    match mode {
        CursorRotationModeFile::Velocity => CursorRotationMode::Velocity,
        CursorRotationModeFile::Directional => CursorRotationMode::Directional,
    }
}

fn default_rotate_on_x_movement_ratio() -> f64 {
    DEFAULT_ROTATE_ON_X_MOVEMENT_RATIO
}

fn default_cursor_size() -> f64 {
    DEFAULT_CURSOR_SIZE
}

fn default_cursor_speed() -> f64 {
    DEFAULT_CURSOR_SPEED
}

fn default_cursor_shadow() -> f64 {
    DEFAULT_CURSOR_SHADOW
}

fn default_cursor_smooth() -> f64 {
    DEFAULT_CURSOR_SMOOTH
}

fn default_cursor_idle_ms() -> f64 {
    DEFAULT_CURSOR_IDLE_MS
}

fn default_cursor_remove_shake_threshold() -> f64 {
    crate::recording::editor::cursor_shake::DEFAULT_REMOVE_SHAKE_THRESHOLD
}

fn default_click_intensity() -> f64 {
    DEFAULT_CLICK_INTENSITY
}

fn default_click_color() -> (u8, u8, u8) {
    DEFAULT_CLICK_COLOR
}

fn default_click_scale() -> f64 {
    DEFAULT_CLICK_SCALE
}

fn default_click_opacity() -> f64 {
    DEFAULT_CLICK_OPACITY
}

fn default_click_duration_ms() -> u32 {
    DEFAULT_CLICK_DURATION_MS
}

fn click_effect_to_file(effect: ClickEffect) -> ClickEffectFile {
    match effect {
        ClickEffect::None => ClickEffectFile::None,
        ClickEffect::Spotlight => ClickEffectFile::Spotlight,
        ClickEffect::Ripple => ClickEffectFile::Ripple,
        ClickEffect::Circle => ClickEffectFile::Circle,
        ClickEffect::Echo => ClickEffectFile::Echo,
    }
}

fn click_effect_from_file(effect: ClickEffectFile) -> ClickEffect {
    match effect {
        ClickEffectFile::None => ClickEffect::None,
        ClickEffectFile::Spotlight => ClickEffect::Spotlight,
        ClickEffectFile::Ripple => ClickEffect::Ripple,
        ClickEffectFile::Circle => ClickEffect::Circle,
        ClickEffectFile::Echo => ClickEffect::Echo,
    }
}

fn audio_to_file(mode: AudioMode) -> AudioFile {
    match mode {
        AudioMode::Unchanged => AudioFile::Unchanged,
        AudioMode::Mono => AudioFile::Mono,
        AudioMode::Muted => AudioFile::Muted,
    }
}

fn audio_from_file(mode: AudioFile) -> AudioMode {
    match mode {
        AudioFile::Unchanged => AudioMode::Unchanged,
        AudioFile::Mono => AudioMode::Mono,
        AudioFile::Muted => AudioMode::Muted,
    }
}

/// Tier index from a project file. Pre-tier files stored the 0-100 slider
/// value (always 70, the only value the old code ever wrote); those mean the
/// default tier, same as any other unknown value.
fn quality_from_file(quality: u8) -> ExportQuality {
    match quality {
        0 => ExportQuality::Balanced,
        2 => ExportQuality::Ultra,
        _ => ExportQuality::High,
    }
}

fn media_to_file(item: &ProjectMedia) -> MediaFile {
    MediaFile {
        path: item.path.clone(),
        display_name: item.display_name.clone(),
        kind: match item.kind {
            ProjectMediaKind::Video => MediaKindFile::Video,
            ProjectMediaKind::Audio => MediaKindFile::Audio,
            ProjectMediaKind::Image => MediaKindFile::Image,
        },
        duration_seconds: item.duration_seconds,
    }
}

fn media_from_file(item: &MediaFile) -> ProjectMedia {
    ProjectMedia {
        path: item.path.clone(),
        display_name: item.display_name.clone(),
        kind: match item.kind {
            MediaKindFile::Video => ProjectMediaKind::Video,
            MediaKindFile::Audio => ProjectMediaKind::Audio,
            MediaKindFile::Image => ProjectMediaKind::Image,
        },
        duration_seconds: item.duration_seconds,
    }
}

fn extra_media(state: &VideoEditState) -> Vec<MediaFile> {
    state
        .project_media
        .iter()
        .filter(|item| item.path != state.metadata.path)
        .map(media_to_file)
        .collect()
}

fn edits_for_compare(file: &VideoProjectFile) -> VideoProjectFile {
    let mut file = file.clone();
    file.playhead_seconds = 0.0;
    file.timeline_scroll_seconds = 0.0;
    file
}

impl VideoEditState {
    pub fn to_project(&self) -> VideoProjectFile {
        let (source_size, source_mtime_secs) =
            source_fingerprint(&self.metadata.path).unwrap_or((self.metadata.file_size_bytes, 0));
        VideoProjectFile {
            version: VIDEO_PROJECT_VERSION,
            source_path: canonical_video_path(&self.metadata.path),
            source_size,
            source_mtime_secs,
            title: self.title.clone(),
            trim_start_seconds: self.trim_start_seconds,
            trim_end_seconds: self.trim_end_seconds,
            cuts: self.cuts.clone(),
            freeze_tail: self.freeze_tail,
            frozen_segment: self.frozen_segment,
            segments_kept: self.segments_kept.clone(),
            segment_order: self.segment_order.clone(),
            segment_starts: self.segment_starts.clone(),
            segment_speeds: self.segment_speeds.clone(),
            segment_muted: self.segment_muted.clone(),
            segment_cursor_hidden: self.segment_cursor_hidden.clone(),
            timeline_offset_seconds: self.timeline_offset_seconds,
            zoom_clips: self.zoom_clips.iter().map(zoom_to_file).collect(),
            zoom_camera: self.zoom_camera.clamped(),
            zoom_classic: self.zoom_classic,
            zoom_hidden: self.zoom_hidden,
            redactions: self.redactions.clone(),
            redaction_look: self.redaction_look,
            zoom_locked: self.zoom_locked,
            zoom_suggestions_reviewed: self.zoom_suggestions_reviewed,
            last_edited_zoom_style: self.last_edited_zoom_style.map(zoom_style_to_file),
            crop: self.crop.map(crop_to_file),
            background: background_to_file(&self.background),
            background_padding: self.background_padding,
            sound: self.sound.clone().clamped(),
            background_corner_radius: self.background_corner_radius,
            dimension_preset: dimension_to_file(self.dimension_preset),
            custom_width: self.custom_width,
            custom_height: self.custom_height,
            quality: self.quality.tier(),
            audio_mode: audio_to_file(self.audio_mode),
            audio_removed: self.audio_removed,
            audio_locked: self.audio_locked,
            video_locked: self.video_locked,
            video_hidden: self.video_hidden,
            extra_media: extra_media(self),
            playhead_seconds: self.playhead_seconds,
            timeline_scale: self.timeline_scale,
            timeline_scroll_seconds: self.timeline_scroll_seconds,
            selected_zoom: self.selected_zoom,
            cursor_theme: cursor_theme_to_file(self.cursor.theme),
            cursor_size: self.cursor.size,
            cursor_speed: self.cursor.speed,
            cursor_shadow: self.cursor.shadow,
            cursor_smooth: self.cursor.smooth,
            cursor_hidden: self.cursor.hidden,
            cursor_hide_idle: self.cursor.hide_idle,
            cursor_idle_ms: self.cursor.idle_ms,
            cursor_click_effect: click_effect_to_file(self.cursor.click_effect),
            cursor_click_intensity: self.cursor.click_intensity,
            cursor_click_color: self.cursor.click_color,
            cursor_click_scale: self.cursor.click_scale,
            cursor_click_opacity: self.cursor.click_opacity,
            cursor_click_duration_ms: self.cursor.click_duration_ms,
            cursor_rotation_mode: rotation_mode_to_file(self.cursor.rotation_mode),
            cursor_rotate_on_x_movement_ratio: self.cursor.rotate_on_x_movement_ratio,
            cursor_base_rotation_deg: self.cursor.base_rotation_deg,
            cursor_always_use_default: self.cursor.always_use_default,
            cursor_remove_shake_threshold: self.cursor.remove_shake_threshold,
            cursor_stop_movement_in_last_part_ms: self.cursor.stop_movement_in_last_part_ms,
            cursor_loop_position_before_end_ms: self.cursor.loop_position_before_end_ms,
            webcam_clip: self.webcam_clip.clone(),
            webcam_settings: self.webcam_settings,
            webcam_layouts: self.webcam_layouts.clone(),
        }
    }

    pub fn apply_project(&mut self, file: VideoProjectFile) {
        self.title = file.title;
        self.trim_start_seconds = file.trim_start_seconds;
        self.trim_end_seconds = file.trim_end_seconds;
        self.cuts = file.cuts;
        // A tail is only meaningful with a final segment to hold; a project
        // saved before a re-trim can name a segment that no longer exists.
        self.frozen_segment = file.frozen_segment;
        self.freeze_tail = if self.frozen_segment.is_some() {
            file.freeze_tail.max(0.0)
        } else {
            0.0
        };
        self.segments_kept = file.segments_kept;
        self.segment_order = file.segment_order;
        self.segment_starts = file.segment_starts;
        self.segment_speeds = file.segment_speeds;
        self.segment_muted = file.segment_muted;
        self.segment_cursor_hidden = if file.segment_cursor_hidden.len() == self.segments_kept.len()
        {
            file.segment_cursor_hidden
        } else {
            vec![false; self.segments_kept.len()]
        };
        self.timeline_offset_seconds = file.timeline_offset_seconds;
        self.zoom_clips = file.zoom_clips.iter().map(zoom_from_file).collect();
        self.zoom_camera = file.zoom_camera.clamped();
        self.zoom_classic = file.zoom_classic;
        self.zoom_hidden = file.zoom_hidden;
        self.redactions = file.redactions;
        self.redaction_look = file.redaction_look;
        self.zoom_locked = file.zoom_locked;
        self.zoom_suggestions_reviewed = file.zoom_suggestions_reviewed;
        self.last_edited_zoom_style = file.last_edited_zoom_style.map(zoom_style_from_file);
        self.crop = file.crop.map(crop_from_file);
        self.background = background_from_file(file.background);
        self.background_padding = file.background_padding;
        self.sound = file.sound.clamped();
        self.background_corner_radius = file.background_corner_radius;
        self.dimension_preset = dimension_from_file(file.dimension_preset);
        self.custom_width = file.custom_width;
        self.custom_height = file.custom_height;
        self.quality = quality_from_file(file.quality);
        self.audio_mode = audio_from_file(file.audio_mode);
        self.audio_removed = file.audio_removed;
        self.audio_locked = file.audio_locked;
        self.video_locked = file.video_locked;
        self.video_hidden = file.video_hidden;
        self.playhead_seconds = file.playhead_seconds;
        self.timeline_scale = file.timeline_scale;
        self.timeline_scroll_seconds = file.timeline_scroll_seconds;
        self.selected_zoom = file
            .selected_zoom
            .filter(|index| *index < self.zoom_clips.len());
        self.cursor = CursorSettings {
            theme: cursor_theme_from_file(file.cursor_theme),
            size: file.cursor_size,
            speed: file.cursor_speed,
            shadow: file.cursor_shadow,
            smooth: file.cursor_smooth,
            hidden: file.cursor_hidden,
            hide_idle: file.cursor_hide_idle,
            idle_ms: file.cursor_idle_ms,
            click_effect: click_effect_from_file(file.cursor_click_effect),
            click_intensity: file.cursor_click_intensity,
            click_color: file.cursor_click_color,
            click_scale: file.cursor_click_scale,
            click_opacity: file.cursor_click_opacity,
            click_duration_ms: file.cursor_click_duration_ms,
            rotation_mode: rotation_mode_from_file(file.cursor_rotation_mode),
            rotate_on_x_movement_ratio: file.cursor_rotate_on_x_movement_ratio,
            base_rotation_deg: file.cursor_base_rotation_deg,
            always_use_default: file.cursor_always_use_default,
            remove_shake_threshold: file.cursor_remove_shake_threshold,
            stop_movement_in_last_part_ms: file.cursor_stop_movement_in_last_part_ms,
            loop_position_before_end_ms: file.cursor_loop_position_before_end_ms,
        }
        .clamped();
        self.webcam_clip = file.webcam_clip;
        self.webcam_settings = file.webcam_settings;
        self.webcam_layouts = file.webcam_layouts;
        self.project_media
            .retain(|item| item.path == self.metadata.path);
        for item in file.extra_media {
            self.add_project_media(media_from_file(&item));
        }
        // The restored cuts must reach the cursor plan, which stops a lead at
        // a cut, before the preview or an export reads it.
        self.sync_sidecar_cuts();
        // The same goes for the cursor's shake filter and tail behaviours: the
        // project is the only place they are stored.
        self.sync_sidecar_cursor_filters();
        // This window's baseline is the project it just applied, so an open
        // the user never touches writes nothing back.
        let baseline = self.to_project();
        self.project_sync.adopt(Some(baseline));
    }

    pub fn session_is_default(&self) -> bool {
        let current = edits_for_compare(&self.to_project());
        let fresh = edits_for_compare(&VideoEditState::new(self.metadata.clone()).to_project());
        current == fresh
    }

    pub fn session_is_dirty(&self, last: Option<&VideoProjectFile>) -> bool {
        if last.is_none() && self.session_is_default() {
            return false;
        }
        match last {
            None => true,
            Some(saved) => saved != &self.to_project(),
        }
    }
}

/// Apply this video's saved project, when there is one. Returns whether a
/// saved project was applied, so a caller can tell a first open from a
/// reopened edit.
pub fn restore_into(state: &mut VideoEditState) -> bool {
    let Some(project) = load_project(&state.metadata.path) else {
        state.project_sync.adopt(None);
        return false;
    };
    state.apply_project(project);
    true
}

pub fn persist_video_session(state: &mut VideoEditState) {
    if !state.has_source_video() {
        return;
    }
    match plan_project_persist(state.project_sync.baseline(), state) {
        ProjectPersistAction::Idle => {}
        ProjectPersistAction::Delete => {
            delete_project(&state.metadata.path);
            state.project_sync.adopt(None);
        }
        ProjectPersistAction::Write(file) => match save_project(&state.metadata.path, &file) {
            Ok(()) => state.project_sync.adopt(Some(file)),
            Err(err) => {
                eprintln!(
                    "[recording-editor] failed to save project for {}: {err}",
                    state.metadata.path.display()
                );
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::model::VideoMetadata;
    use crate::recording::editor::model::MIN_GRADIENT_STOPS;
    use std::fs;
    use std::time::{Duration, SystemTime};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "apexshot-video-project-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_video(dir: &Path, name: &str, bytes: usize) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, vec![b'v'; bytes]).unwrap();
        path
    }

    fn metadata_for(path: &Path, size: u64) -> VideoMetadata {
        VideoMetadata {
            path: path.to_path_buf(),
            duration_seconds: 10.0,
            width: 1920,
            height: 1080,
            file_size_bytes: size,
            has_audio: true,
            frame_rate: 30.0,
        }
    }

    fn cleanup_project(path: &Path) {
        delete_project(path);
    }

    #[test]
    fn different_paths_do_not_share_a_project_file() {
        assert_ne!(
            project_path_for_video(Path::new("/tmp/a.mp4")),
            project_path_for_video(Path::new("/tmp/b.mp4"))
        );
    }

    #[test]
    fn legacy_figma_cursor_theme_key_still_loads() {
        // Projects saved before the rename stored "figma" for the Minimal
        // theme. New saves write "minimal", which older builds already accept
        // through the alias they carried for that key.
        let legacy: CursorThemeFile = serde_json::from_str("\"figma\"").unwrap();
        assert_eq!(legacy, CursorThemeFile::Minimal);
        assert_eq!(cursor_theme_from_file(legacy), CursorTheme::Minimal);
        assert_eq!(
            serde_json::to_string(&CursorThemeFile::Minimal).unwrap(),
            "\"minimal\""
        );
        assert_eq!(CursorTheme::parse("figma"), CursorTheme::Minimal);
        assert_eq!(CursorTheme::Minimal.as_str(), "minimal");
        assert_eq!(CursorTheme::Minimal.label(), "Minimal");
    }

    #[test]
    fn redactions_roundtrip_through_the_project_file() {
        let dir = scratch("redactions-roundtrip");
        let video = write_video(&dir, "clip.mp4", 32);
        let mut state = VideoEditState::new(metadata_for(&video, 32));
        state
            .redactions
            .push(crate::recording::editor::redaction::RedactionMask {
                kind: crate::recording::editor::redaction::RedactionKind::Manual,
                spans: vec![crate::recording::editor::redaction::RedactionSpan {
                    start: 1.0,
                    end: 2.0,
                    rect: crate::recording::editor::redaction::RedactionRect {
                        left: 0.25,
                        top: 0.25,
                        right: 0.75,
                        bottom: 0.75,
                    },
                }],
            });
        save_project(&video, &state.to_project()).unwrap();

        let loaded = load_project(&video).expect("project should load");
        assert_eq!(loaded.redactions, state.redactions);
        let mut restored = VideoEditState::new(metadata_for(&video, 32));
        restored.apply_project(loaded);
        assert_eq!(restored.redactions, state.redactions);
        assert_eq!(
            edits_for_compare(&restored.to_project()),
            edits_for_compare(&state.to_project())
        );

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_project_json_without_redactions_defaults_to_none() {
        let dir = scratch("redactions-old-format");
        let video = write_video(&dir, "clip.mp4", 16);
        let state = VideoEditState::new(metadata_for(&video, 16));
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        json.as_object_mut().unwrap().remove("redactions");
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert!(file.redactions.is_empty());

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert!(restored.redactions.is_empty());
        assert!(restored.session_is_default());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn redaction_look_roundtrips_and_old_projects_default_to_pixelate() {
        let dir = scratch("redaction-look");
        let video = write_video(&dir, "clip.mp4", 32);
        let mut state = VideoEditState::new(metadata_for(&video, 32));
        state.redaction_look = crate::recording::editor::redaction::RedactionLook {
            style: crate::recording::editor::redaction::RedactionStyle::Blur,
            strength: 0.75,
        };
        save_project(&video, &state.to_project()).unwrap();

        let loaded = load_project(&video).expect("project should load");
        assert_eq!(loaded.redaction_look, state.redaction_look);
        let mut restored = VideoEditState::new(metadata_for(&video, 32));
        restored.apply_project(loaded);
        assert_eq!(restored.redaction_look, state.redaction_look);

        let mut json = serde_json::to_value(state.to_project()).unwrap();
        json.as_object_mut().unwrap().remove("redaction_look");
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert_eq!(
            file.redaction_look,
            crate::recording::editor::redaction::RedactionLook::default()
        );

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_trim_zoom_crop_background_and_extra_media() {
        let dir = scratch("roundtrip");
        let video = write_video(&dir, "clip.mp4", 32);
        let extra = dir.join("b-roll.mp4");
        fs::write(&extra, b"extra").unwrap();
        let mut state = VideoEditState::new(metadata_for(&video, 32));
        state.trim_start_seconds = 1.0;
        state.trim_end_seconds = 8.0;
        state.zoom_clips.push(ZoomClip {
            start: 2.0,
            end: 3.8,
            scale: 1.8,
            center: (0.4, 0.6),
            ease_ms: 200,
            easing: ZoomEasing::Glide,
            mode: ZoomMode::Manual,
            ..Default::default()
        });
        state.crop = Some(CropSelection {
            x: 10,
            y: 20,
            width: 800,
            height: 600,
        });
        state.background = VideoBackground::Plain {
            r: 12,
            g: 24,
            b: 36,
        };
        state.background_padding = 40.0;
        state.cursor.theme = CursorTheme::White;
        state.cursor.size = 1.5;
        state.cursor.speed = 2.0;
        state.cursor.shadow = 0.7;
        state.cursor.hidden = true;
        state.add_project_media(ProjectMedia {
            path: extra.clone(),
            display_name: "B-roll".into(),
            kind: ProjectMediaKind::Video,
            duration_seconds: Some(4.0),
        });
        let project = state.to_project();
        save_project(&video, &project).unwrap();

        let loaded = load_project(&video).expect("project should load");
        assert!(loaded.cursor_hidden, "the hide switch must be saved");
        let mut restored = VideoEditState::new(metadata_for(&video, 32));
        restored.apply_project(loaded);
        assert!(restored.cursor.hidden);
        assert_eq!(
            edits_for_compare(&restored.to_project()),
            edits_for_compare(&state.to_project())
        );
        assert!(restored.sidecar.is_none());

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_zoom_camera_settings() {
        let dir = scratch("zoom-camera-roundtrip");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.set_zoom_camera_speed(1.75);
        state.set_zoom_camera_smoothness(0.8);
        state.set_zoom_camera_start_early(true);
        state.set_zoom_camera_motion_blur(0.6);
        save_project(&video, &state.to_project()).unwrap();

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(load_project(&video).expect("project should load"));
        assert_eq!(restored.zoom_camera, state.zoom_camera);
        assert!(!restored.undo_zoom_edit());
        assert!(!restored.redo_zoom_edit());

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_project_json_without_zoom_camera_defaults_to_shared_motion() {
        let dir = scratch("zoom-camera-old-format");
        let video = write_video(&dir, "clip.mp4", 16);
        let state = VideoEditState::new(metadata_for(&video, 16));
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        json.as_object_mut().unwrap().remove("zoom_camera");
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert_eq!(file.zoom_camera, ZoomCameraSettings::default());

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert_eq!(restored.zoom_camera, ZoomCameraSettings::default());
        assert!(restored.session_is_default());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_zoom_camera_settings_keep_defaults_for_missing_fields() {
        let dir = scratch("zoom-camera-partial");
        let video = write_video(&dir, "clip.mp4", 16);
        let state = VideoEditState::new(metadata_for(&video, 16));
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        json["zoom_camera"] = serde_json::json!({"start_early": true});
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert_eq!(
            file.zoom_camera,
            ZoomCameraSettings {
                start_early: true,
                ..Default::default()
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zoom_camera_settings_are_clamped_when_loading_and_saving() {
        let dir = scratch("zoom-camera-clamped");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        let mut file = state.to_project();
        file.zoom_camera = ZoomCameraSettings {
            speed: 12.0,
            smoothness: -0.5,
            start_early: true,
            motion_blur: 4.0,
        };
        state.apply_project(file);
        assert_eq!(
            state.zoom_camera,
            ZoomCameraSettings {
                speed: 3.0,
                smoothness: 0.0,
                start_early: true,
                motion_blur: 1.0,
            }
        );

        state.zoom_camera = ZoomCameraSettings {
            speed: f64::NAN,
            smoothness: f64::INFINITY,
            start_early: false,
            motion_blur: f64::NEG_INFINITY,
        };
        let saved = state.to_project();
        assert_eq!(saved.zoom_camera, ZoomCameraSettings::default());
        serde_json::to_string(&saved).expect("saved camera settings must be finite");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_zoom_camera_setting_makes_the_session_dirty_and_undo_restores_default() {
        let dir = scratch("zoom-camera-dirty");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        let saved_default = state.to_project();
        let edits: [fn(&mut VideoEditState); 4] = [
            |state| state.set_zoom_camera_speed(2.0),
            |state| state.set_zoom_camera_smoothness(0.8),
            |state| state.set_zoom_camera_start_early(true),
            |state| state.set_zoom_camera_motion_blur(0.5),
        ];
        for edit in edits {
            assert!(state.session_is_default());
            assert!(!state.session_is_dirty(None));
            edit(&mut state);
            assert!(!state.session_is_default());
            assert!(state.session_is_dirty(None));
            assert!(state.session_is_dirty(Some(&saved_default)));
            let saved_edit = state.to_project();
            assert!(!state.session_is_dirty(Some(&saved_edit)));
            assert!(state.undo_zoom_edit());
            assert!(state.session_is_default());
            assert!(!state.session_is_dirty(Some(&saved_default)));
            assert!(state.redo_zoom_edit());
            assert!(!state.session_is_default());
            assert!(state.undo_zoom_edit());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_session_is_not_dirty_trim_or_zoom_is() {
        let dir = scratch("dirty");
        let video = write_video(&dir, "clip.mp4", 16);
        let state = VideoEditState::new(metadata_for(&video, 16));
        assert!(state.session_is_default());
        assert!(!state.session_is_dirty(None));

        let mut trimmed = state.clone();
        trimmed.trim_start_seconds = 1.5;
        assert!(trimmed.session_is_dirty(None));

        let mut zoomed = VideoEditState::new(metadata_for(&video, 16));
        zoomed.zoom_clips.push(ZoomClip {
            start: 0.0,
            end: 1.8,
            scale: 2.0,
            center: (0.5, 0.5),
            ease_ms: 200,
            easing: ZoomEasing::Glide,
            mode: ZoomMode::Auto,
            ..Default::default()
        });
        assert!(zoomed.session_is_dirty(None));

        // The whole-edit hide is an edit of its own.
        let mut hidden = state.clone();
        hidden.cursor.hidden = true;
        assert!(!hidden.session_is_default());
        assert!(hidden.session_is_dirty(None));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_replaces_removed_manual_zoom_with_auto_zoom() {
        let dir = scratch("replace-manual-with-auto");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.zoom_clips.push(ZoomClip {
            start: 1.0,
            end: 2.8,
            scale: 1.8,
            center: (960.0, 540.0),
            ease_ms: 400,
            easing: ZoomEasing::Glide,
            mode: ZoomMode::Manual,
            ..Default::default()
        });
        persist_video_session(&mut state);

        state.zoom_clips.clear();
        state.zoom_clips.push(ZoomClip {
            start: 4.0,
            end: 6.0,
            scale: 1.5,
            center: (1200.0, 600.0),
            ease_ms: 400,
            easing: ZoomEasing::Glide,
            mode: ZoomMode::Auto,
            ..Default::default()
        });
        persist_video_session(&mut state);

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restore_into(&mut restored);
        assert_eq!(restored.zoom_clips.len(), 1);
        assert_eq!(restored.zoom_clips[0].mode, ZoomMode::Auto);
        assert!((restored.zoom_clips[0].start - 4.0).abs() < 1e-9);

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_project_that_recorded_hide_ranges_still_loads() {
        let dir = scratch("old-hide-clips");
        let video = write_video(&dir, "clip.mp4", 16);
        let state = VideoEditState::new(metadata_for(&video, 16));
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        // Projects saved before the whole-edit switch carried the ranges as a
        // list. They are dropped on load rather than failing the parse.
        json["cursor_hide_clips"] = serde_json::json!([
            {"start": 1.0, "end": 2.0, "hidden": false}
        ]);
        json.as_object_mut().unwrap().remove("cursor_hidden");
        let file: VideoProjectFile =
            serde_json::from_value(json).expect("old projects still parse");
        assert!(!file.cursor_hidden, "the switch defaults to off");

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert!(!restored.cursor.hidden);
        assert!(restored.session_is_default());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_persist_decision_uses_this_windows_baseline_not_the_disk() {
        let dir = scratch("baseline-decision");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.trim_start_seconds = 1.0;
        state.project_sync.adopt(Some(state.to_project()));

        // Another window saves a different edit to the same recording.
        let mut other = VideoEditState::new(metadata_for(&video, 16));
        other.trim_end_seconds = 7.0;
        save_project(&video, &other.to_project()).unwrap();

        assert_eq!(state.project_sync.plan(&state), ProjectPersistAction::Idle);
        persist_video_session(&mut state);
        assert_eq!(
            load_project(&video)
                .expect("the other window's save stays")
                .trim_end_seconds,
            7.0,
            "an unchanged window must not overwrite another window's save"
        );

        // A real edit is written, and becomes the new baseline.
        state.trim_start_seconds = 2.0;
        assert!(matches!(
            state.project_sync.plan(&state),
            ProjectPersistAction::Write(_)
        ));
        persist_video_session(&mut state);
        assert_eq!(
            load_project(&video)
                .expect("the edit was saved")
                .trim_start_seconds,
            2.0
        );
        assert_eq!(state.project_sync.plan(&state), ProjectPersistAction::Idle);

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn returning_to_the_default_session_deletes_the_file() {
        let dir = scratch("baseline-default");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.trim_start_seconds = 2.0;
        persist_video_session(&mut state);
        assert!(load_project(&video).is_some());

        // Back to a freshly opened edit: the file has nothing left to hold.
        state.trim_start_seconds = 0.0;
        assert!(state.session_is_default());
        assert_eq!(
            state.project_sync.plan(&state),
            ProjectPersistAction::Delete
        );
        persist_video_session(&mut state);
        assert!(load_project(&video).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprint_mismatch_returns_none() {
        let dir = scratch("fingerprint");
        let video = write_video(&dir, "clip.mp4", 16);
        let state = VideoEditState::new(metadata_for(&video, 16));
        save_project(&video, &state.to_project()).unwrap();
        assert!(load_project(&video).is_some());

        fs::write(&video, vec![b'v'; 64]).unwrap();
        let touched = SystemTime::now() + Duration::from_secs(2);
        let _ = fs::File::options()
            .write(true)
            .open(&video)
            .unwrap()
            .set_modified(touched);
        assert!(load_project(&video).is_none());

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_json_does_not_contain_pointer_samples() {
        let dir = scratch("without-samples");
        let video = write_video(&dir, "clip.mp4", 8);
        let mut state = VideoEditState::new(metadata_for(&video, 8));
        attach_dummy_pointer(&mut state);
        let json = serde_json::to_string(&state.to_project()).unwrap();
        assert!(!json.contains("pointer"));
        // Match the sidecar's array keys, not the word shapes.
        assert!(!json.contains("\"clicks\":"));
        assert!(!json.contains("t0_monotonic"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn attach_dummy_pointer(state: &mut VideoEditState) {
        let mut sidecar = crate::recording::editor::sidecar::PointerSidecar::new(
            0,
            crate::recording::editor::sidecar::CaptureRegion {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
        );
        sidecar
            .pointer
            .push(crate::recording::editor::sidecar::PointerSample {
                t: 0.0,
                x: 1.0,
                y: 2.0,
                kind: crate::recording::editor::sidecar::CursorKind::Default,
                cursor_id: None,
            });
        sidecar
            .clicks
            .push(crate::recording::editor::sidecar::ClickSample {
                t: 0.4,
                x: 1.0,
                y: 2.0,
                button: 1,
                cursor_id: None,
            });
        state.sidecar = Some(sidecar);
    }

    #[test]
    fn reset_video_edits_plus_delete_project_loads_default() {
        let dir = scratch("reset");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.trim_start_seconds = 2.0;
        save_project(&video, &state.to_project()).unwrap();
        assert!(load_project(&video).is_some());

        state.reset_video_edits();
        delete_project(&video);
        assert!(load_project(&video).is_none());
        let restored = VideoEditState::new(metadata_for(&video, 16));
        assert!(restored.session_is_default());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_project_json_defaults_click_settings_and_zoom_easing() {
        let dir = scratch("old-defaults");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.zoom_clips.push(ZoomClip {
            start: 1.0,
            end: 2.8,
            scale: 1.8,
            center: (0.5, 0.5),
            ease_ms: 400,
            easing: ZoomEasing::Snappy,
            mode: ZoomMode::Manual,
            ..Default::default()
        });
        state.cursor.click_color = (12, 34, 56);
        state.cursor.click_scale = 1.6;
        state.cursor.click_opacity = 0.4;
        state.cursor.click_duration_ms = 900;
        state.cursor.rotation_mode = CursorRotationMode::Directional;
        state.cursor.rotate_on_x_movement_ratio = 0.8;
        state.cursor.base_rotation_deg = 45.0;
        state.cursor.always_use_default = true;
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        let object = json.as_object_mut().unwrap();
        object.remove("cursor_click_color");
        object.remove("cursor_click_scale");
        object.remove("cursor_click_opacity");
        object.remove("cursor_click_duration_ms");
        object.remove("cursor_rotation_mode");
        object.remove("cursor_rotate_on_x_movement_ratio");
        object.remove("cursor_base_rotation_deg");
        object.remove("cursor_always_use_default");
        object.remove("cursor_remove_shake_threshold");
        object.remove("cursor_stop_movement_in_last_part_ms");
        object.remove("cursor_loop_position_before_end_ms");
        for clip in json
            .get_mut("zoom_clips")
            .and_then(|value| value.as_array_mut())
            .unwrap()
        {
            clip.as_object_mut().unwrap().remove("easing");
        }
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert_eq!(file.cursor_click_color, DEFAULT_CLICK_COLOR);
        assert!((file.cursor_click_scale - DEFAULT_CLICK_SCALE).abs() < 1e-12);
        assert!((file.cursor_click_opacity - DEFAULT_CLICK_OPACITY).abs() < 1e-12);
        assert_eq!(file.cursor_click_duration_ms, DEFAULT_CLICK_DURATION_MS);
        assert_eq!(file.cursor_rotation_mode, CursorRotationModeFile::Velocity);
        assert!(
            (file.cursor_rotate_on_x_movement_ratio - DEFAULT_ROTATE_ON_X_MOVEMENT_RATIO).abs()
                < 1e-12
        );
        assert_eq!(file.cursor_base_rotation_deg, 0.0);
        assert!(!file.cursor_always_use_default);
        assert_eq!(file.cursor_remove_shake_threshold, 500.0);
        assert_eq!(file.cursor_stop_movement_in_last_part_ms, 0.0);
        assert_eq!(file.cursor_loop_position_before_end_ms, None);
        assert_eq!(file.zoom_clips[0].easing, ZoomEasingFile::Glide);

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert_eq!(restored.cursor.click_color, DEFAULT_CLICK_COLOR);
        assert_eq!(restored.cursor.rotation_mode, CursorRotationMode::Velocity);
        assert_eq!(restored.zoom_clips[0].easing, ZoomEasing::Glide);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_click_effect_styling_and_zoom_easing() {
        let dir = scratch("click-style");
        let video = write_video(&dir, "clip.mp4", 24);
        let mut state = VideoEditState::new(metadata_for(&video, 24));
        state.cursor.click_color = (32, 160, 240);
        state.cursor.click_scale = 1.4;
        state.cursor.click_opacity = 0.55;
        state.cursor.click_duration_ms = 800;
        state.cursor.rotation_mode = CursorRotationMode::Directional;
        state.cursor.rotate_on_x_movement_ratio = 0.35;
        state.cursor.base_rotation_deg = -30.0;
        state.cursor.always_use_default = true;
        state.cursor.remove_shake_threshold = 0.0;
        state.cursor.stop_movement_in_last_part_ms = 1500.0;
        state.cursor.loop_position_before_end_ms = Some(2000.0);
        state.zoom_clips.push(ZoomClip {
            start: 0.5,
            end: 2.3,
            scale: 2.0,
            center: (0.4, 0.6),
            ease_ms: 480,
            easing: ZoomEasing::Snappy,
            mode: ZoomMode::Manual,
            ..Default::default()
        });
        save_project(&video, &state.to_project()).unwrap();
        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 24));
        restored.apply_project(loaded);
        assert_eq!(restored.cursor.click_color, (32, 160, 240));
        assert!((restored.cursor.click_scale - 1.4).abs() < 1e-12);
        assert!((restored.cursor.click_opacity - 0.55).abs() < 1e-12);
        assert_eq!(restored.cursor.click_duration_ms, 800);
        assert_eq!(
            restored.cursor.rotation_mode,
            CursorRotationMode::Directional
        );
        assert!((restored.cursor.rotate_on_x_movement_ratio - 0.35).abs() < 1e-12);
        assert!((restored.cursor.base_rotation_deg + 30.0).abs() < 1e-12);
        assert!(restored.cursor.always_use_default);
        assert_eq!(restored.cursor.remove_shake_threshold, 0.0);
        assert_eq!(restored.cursor.stop_movement_in_last_part_ms, 1500.0);
        assert_eq!(restored.cursor.loop_position_before_end_ms, Some(2000.0));
        assert_eq!(restored.zoom_clips[0].easing, ZoomEasing::Snappy);
        assert_eq!(restored.zoom_clips[0].ease_ms, 480);
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_restored_project_pushes_its_cursor_filters_into_the_plan() {
        use crate::recording::editor::sidecar::{
            CaptureRegion, CursorKind, PointerSample, PointerSidecar,
        };
        let dir = scratch("cursor-filters");
        let video = write_video(&dir, "clip.mp4", 24);
        let mut state = VideoEditState::new(metadata_for(&video, 24));
        state.cursor.remove_shake_threshold = 0.0;
        save_project(&video, &state.to_project()).unwrap();

        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 24));
        let mut sidecar = PointerSidecar::new(
            0,
            CaptureRegion {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
        );
        for index in 0..=150 {
            let (x, y) = if index == 63 {
                (1800.0, 900.0)
            } else {
                (300.0, 300.0)
            };
            sidecar.pointer.push(PointerSample {
                t: index as f64 * 0.016,
                x,
                y,
                kind: CursorKind::Default,
                cursor_id: None,
            });
        }
        restored.sidecar = Some(sidecar);
        restored.apply_project(loaded);

        // The project's threshold reached the pointer plan the preview and
        // the export draw from, so the spike is drawn again.
        let (x, _) = restored
            .sidecar
            .as_ref()
            .unwrap()
            .motion_position_at(1.008, 0.0, 1.0)
            .unwrap();
        assert!(
            (x - 1800.0).abs() < 1.0,
            "the restored filter must reach the plan, got {x}"
        );
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_click_effect_files_load_and_persist_unchanged() {
        for (effect, raw) in [
            (ClickEffect::Spotlight, "\"spotlight\""),
            (ClickEffect::Echo, "\"echo\""),
        ] {
            let file = click_effect_to_file(effect);
            assert_eq!(serde_json::to_string(&file).unwrap(), raw);
            let parsed: ClickEffectFile = serde_json::from_str(raw).unwrap();
            assert_eq!(click_effect_from_file(parsed), effect);
        }
        assert_eq!(
            serde_json::to_string(&click_effect_to_file(ClickEffect::Circle)).unwrap(),
            "\"circle\""
        );
    }

    #[test]
    fn old_project_json_without_zoom_origin_defaults_to_legacy() {
        let dir = scratch("old-zoom-origin");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.zoom_clips.push(ZoomClip {
            start: 0.5,
            end: 2.3,
            scale: 2.0,
            center: (0.4, 0.6),
            ease_ms: 480,
            easing: ZoomEasing::Glide,
            mode: ZoomMode::Auto,
            ..Default::default()
        });
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        for clip in json
            .get_mut("zoom_clips")
            .and_then(|value| value.as_array_mut())
            .unwrap()
        {
            clip.as_object_mut().unwrap().remove("origin");
        }
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert_eq!(file.zoom_clips[0].origin, ZoomOriginFile::Legacy);

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert_eq!(restored.zoom_clips[0].origin, ZoomOrigin::Legacy);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_a_generated_zoom_anchor() {
        let dir = scratch("zoom-anchor");
        let video = write_video(&dir, "clip.mp4", 24);
        let mut state = VideoEditState::new(metadata_for(&video, 24));
        state.zoom_clips.push(ZoomClip {
            start: 0.5,
            end: 2.3,
            scale: 1.5,
            center: (0.4, 0.6),
            mode: ZoomMode::Auto,
            origin: ZoomOrigin::Generated,
            anchor: Some(ZoomAnchor {
                source_start: 1.25,
                source_end: 3.05,
            }),
            ..Default::default()
        });
        save_project(&video, &state.to_project()).unwrap();
        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 24));
        restored.apply_project(loaded);
        assert_eq!(
            restored.zoom_clips[0].anchor,
            Some(ZoomAnchor {
                source_start: 1.25,
                source_end: 3.05,
            })
        );
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zoom_without_an_anchor_writes_no_anchor_field() {
        // Existing projects must not gain a key for clips that have no anchor,
        // and a project written before anchors existed reads back unanchored:
        // its span is the composition time it was saved with.
        let dir = scratch("no-zoom-anchor");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.zoom_clips.push(ZoomClip {
            start: 0.5,
            end: 2.3,
            scale: 2.0,
            center: (0.4, 0.6),
            mode: ZoomMode::Manual,
            ..Default::default()
        });
        let json = serde_json::to_value(state.to_project()).unwrap();
        let clip = json
            .get("zoom_clips")
            .and_then(|value| value.as_array())
            .and_then(|clips| clips.first())
            .expect("the clip is serialized");
        assert!(clip.get("anchor").is_none());

        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert!(file.zoom_clips[0].anchor.is_none());
        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert!(restored.zoom_clips[0].anchor.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_zoom_origin() {
        let dir = scratch("zoom-origin");
        let video = write_video(&dir, "clip.mp4", 24);
        let mut state = VideoEditState::new(metadata_for(&video, 24));
        state.zoom_clips.push(ZoomClip {
            start: 0.5,
            end: 2.3,
            scale: 1.5,
            center: (0.4, 0.6),
            mode: ZoomMode::Auto,
            origin: ZoomOrigin::Generated,
            ..Default::default()
        });
        state.zoom_clips.push(ZoomClip {
            start: 3.0,
            end: 4.8,
            scale: 1.8,
            center: (0.6, 0.4),
            mode: ZoomMode::Auto,
            origin: ZoomOrigin::User,
            ..Default::default()
        });
        save_project(&video, &state.to_project()).unwrap();
        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 24));
        restored.apply_project(loaded);
        assert_eq!(restored.zoom_clips[0].origin, ZoomOrigin::Generated);
        assert_eq!(restored.zoom_clips[1].origin, ZoomOrigin::User);
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_zoom_instant_flag() {
        let dir = scratch("zoom-instant");
        let video = write_video(&dir, "clip.mp4", 24);
        let mut state = VideoEditState::new(metadata_for(&video, 24));
        state.zoom_clips.push(ZoomClip {
            start: 0.5,
            end: 2.3,
            scale: 2.0,
            center: (400.0, 300.0),
            mode: ZoomMode::Auto,
            instant: true,
            ..Default::default()
        });
        save_project(&video, &state.to_project()).unwrap();
        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 24));
        restored.apply_project(loaded);
        assert!(restored.zoom_clips[0].instant);
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_project_json_without_zoom_instant_defaults_to_animated() {
        let dir = scratch("old-zoom-instant");
        let video = write_video(&dir, "clip.mp4", 16);
        let mut state = VideoEditState::new(metadata_for(&video, 16));
        state.zoom_clips.push(ZoomClip {
            start: 0.5,
            end: 2.3,
            scale: 2.0,
            center: (400.0, 300.0),
            mode: ZoomMode::Auto,
            ..Default::default()
        });
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        let clip = json
            .get_mut("zoom_clips")
            .and_then(|value| value.as_array_mut())
            .and_then(|clips| clips.first_mut())
            .expect("the clip is serialized");
        clip.as_object_mut().unwrap().remove("instant");
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert!(!file.zoom_clips[0].instant);
        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert!(!restored.zoom_clips[0].instant);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_zoom_suggestion_review() {
        let dir = scratch("zoom-review");
        let video = write_video(&dir, "clip.mp4", 24);
        let mut state = VideoEditState::new(metadata_for(&video, 24));
        state.mark_zoom_suggestions_reviewed();
        save_project(&video, &state.to_project()).unwrap();
        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 24));
        restored.apply_project(loaded);
        assert!(restored.zoom_suggestions_reviewed());
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_the_last_edited_zoom_style() {
        let dir = scratch("zoom-style");
        let video = write_video(&dir, "clip.mp4", 8);
        let mut state = VideoEditState::new(metadata_for(&video, 8));
        let index = state.add_zoom_at(1.0).expect("zoom fits");
        state.selected_zoom = Some(index);
        state.set_selected_zoom_scale(2.2);
        state.set_selected_zoom_instant(true);
        save_project(&video, &state.to_project()).unwrap();
        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 8));
        restored.apply_project(loaded);
        let style = restored
            .last_edited_zoom_style
            .expect("the edited style is remembered");
        assert!((style.scale - 2.2).abs() < 1e-9);
        assert!(style.instant);
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_project_json_without_zoom_suggestion_review_defaults_unreviewed() {
        let dir = scratch("old-zoom-review");
        let video = write_video(&dir, "clip.mp4", 16);
        let state = VideoEditState::new(metadata_for(&video, 16));
        let mut json = serde_json::to_value(state.to_project()).unwrap();
        json.as_object_mut()
            .unwrap()
            .remove("zoom_suggestions_reviewed");
        let file: VideoProjectFile = serde_json::from_value(json).unwrap();
        assert!(!file.zoom_suggestions_reviewed);

        let mut restored = VideoEditState::new(metadata_for(&video, 16));
        restored.apply_project(file);
        assert!(!restored.zoom_suggestions_reviewed());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_preserves_wallpaper_background_and_padding() {
        let dir = scratch("wallpaper-bg");
        let video = write_video(&dir, "clip.mp4", 24);
        let wallpaper = dir.join("wallpaper-001.jpg");
        fs::write(&wallpaper, b"fake-jpg").unwrap();
        let mut state = VideoEditState::new(metadata_for(&video, 24));
        state.background = VideoBackground::Wallpaper(wallpaper.clone());
        state.background_padding = 40.0;
        save_project(&video, &state.to_project()).unwrap();
        let loaded = load_project(&video).expect("project should load");
        let mut restored = VideoEditState::new(metadata_for(&video, 24));
        restored.apply_project(loaded);
        assert_eq!(restored.background, VideoBackground::Wallpaper(wallpaper));
        assert!((restored.background_padding - 40.0).abs() < 1e-12);
        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn display_name_prefers_the_title_over_the_file_stem() {
        let dir = scratch("display-name");
        let video = write_video(&dir, "clip.mp4", 8);
        let state = VideoEditState::new(metadata_for(&video, 8));
        let mut project = state.to_project();

        project.title = "My zoom".into();
        assert_eq!(project.display_name(), "My zoom");

        project.title = "   ".into();
        assert_eq!(project.display_name(), "clip");

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_changed_source_is_not_current() {
        let dir = scratch("source-current");
        let video = write_video(&dir, "clip.mp4", 8);
        let state = VideoEditState::new(metadata_for(&video, 8));
        let project = state.to_project();
        assert!(project.source_is_current());

        fs::write(&video, vec![b'v'; 64]).unwrap();
        let touched = SystemTime::now() + Duration::from_secs(2);
        let _ = fs::File::options()
            .write(true)
            .open(&video)
            .unwrap()
            .set_modified(touched);
        assert!(!project.source_is_current());

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_project_appears_in_the_listing() {
        let dir = scratch("listing");
        let video = write_video(&dir, "clip.mp4", 8);
        let mut state = VideoEditState::new(metadata_for(&video, 8));
        state.trim_start_seconds = 1.0;
        persist_video_session(&mut state);

        let listed = list_projects();
        assert!(
            listed
                .iter()
                .any(|project| project.source_path == video.canonicalize().unwrap()),
            "the saved project should be listed"
        );

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_whose_source_changed_is_left_out_of_the_listing() {
        let dir = scratch("listing-stale");
        let video = write_video(&dir, "clip.mp4", 8);
        let mut state = VideoEditState::new(metadata_for(&video, 8));
        state.trim_start_seconds = 1.0;
        persist_video_session(&mut state);

        fs::write(&video, vec![b'v'; 64]).unwrap();
        let touched = SystemTime::now() + Duration::from_secs(2);
        let _ = fs::File::options()
            .write(true)
            .open(&video)
            .unwrap()
            .set_modified(touched);

        let listed = list_projects();
        assert!(
            !listed
                .iter()
                .any(|project| project.source_path == video.canonicalize().unwrap()),
            "an edit whose source changed can no longer be applied, so it must not be listed"
        );

        cleanup_project(&video);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hand_drawn_gradient_survives_the_json_round_trip() {
        // Uneven stop positions are the whole point of the new type — an even
        // distribution would not prove they are actually persisted.
        let gradient = VideoGradient {
            kind: GradientKind::Diamond,
            stops: vec![
                GradientStop::new(0.0, 0x00, 0x90, 0xFF),
                GradientStop::rgba(0.37, 0x12, 0x34, 0x56, 0x80),
                GradientStop::new(1.0, 0xFF, 0xFF, 0xFF),
            ],
            angle_degrees: 42.0,
            reversed: true,
        };
        let file = background_to_file(&VideoBackground::Gradient(gradient.clone()));
        let json = serde_json::to_string(&file).expect("gradient serializes");
        let parsed: BackgroundFile = serde_json::from_str(&json).expect("gradient deserializes");
        assert_eq!(
            background_from_file(parsed),
            VideoBackground::Gradient(gradient)
        );
    }

    #[test]
    fn a_legacy_gradient_index_still_loads() {
        // Projects written before the gradient editor stored a preset index.
        // There is no preset table any more, so it must open as a usable
        // default rather than failing to deserialize.
        let legacy: BackgroundFile = serde_json::from_str(r#"{"type":"gradient","index":3}"#)
            .expect("legacy gradient loads");
        match background_from_file(legacy) {
            VideoBackground::Gradient(gradient) => {
                assert_eq!(gradient.stops.len(), MIN_GRADIENT_STOPS);
            }
            other => panic!("expected a gradient, got {other:?}"),
        }
    }

    #[test]
    fn a_gradient_without_a_kind_loads_as_linear() {
        // `kind` arrived after the first hand-drawn gradients, so a sidecar
        // that predates it must keep opening as the linear gradient it was.
        let legacy: BackgroundFile = serde_json::from_str(
            r#"{"type":"gradient_spec","stops":[{"position":0.0,"r":0,"g":144,"b":255},{"position":1.0,"r":255,"g":255,"b":255}],"angle_degrees":0.0,"reversed":false}"#,
        )
        .expect("a spec without kind loads");
        match background_from_file(legacy) {
            VideoBackground::Gradient(gradient) => {
                assert_eq!(gradient.kind, GradientKind::Linear)
            }
            other => panic!("expected a gradient, got {other:?}"),
        }
    }

    #[test]
    fn a_project_without_the_new_background_fields_defaults_them_to_zero() {
        // Older sidecars carry an inert non-zero radius. It must load as 0 so
        // no existing project silently gains rounded corners the first time
        // it is opened.
        let project = VideoEditState::new(metadata_for(Path::new("/tmp/clip.mp4"), 8)).to_project();
        let mut value = serde_json::to_value(&project).expect("project serializes");
        let object = value.as_object_mut().expect("project is an object");
        object.remove("background_corner_radius");

        let restored: VideoProjectFile =
            serde_json::from_value(value).expect("project without the new fields loads");
        assert_eq!(restored.background_corner_radius, 0.0);
    }

    #[test]
    fn sidecars_carrying_the_removed_stroke_and_shadow_still_load() {
        // Both fields were dropped once it was clear nothing rendered them.
        // Every project written while they existed must keep opening, so the
        // loader has to tolerate the keys rather than reject the file.
        let project = VideoEditState::new(metadata_for(Path::new("/tmp/clip.mp4"), 8)).to_project();
        let mut value = serde_json::to_value(&project).expect("project serializes");
        let object = value.as_object_mut().expect("project is an object");
        object.insert("background_stroke".into(), serde_json::json!(12.0));
        object.insert("background_shadow".into(), serde_json::json!(15.0));

        serde_json::from_value::<VideoProjectFile>(value)
            .expect("a sidecar written with stroke and shadow still loads");
    }

    #[test]
    fn a_missing_user_image_is_not_replaced_by_a_bundled_wallpaper() {
        // Bundled wallpapers are stored as a bare file name; user-picked images
        // keep a real path. Retrying a moved user image against the asset
        // directory would silently swap in unrelated stock art.
        let moved = PathBuf::from("/home/someone/Pictures/my-photo.jpg");
        let resolved = background_from_file(BackgroundFile::Wallpaper {
            path: moved.clone(),
        });
        assert_eq!(resolved, VideoBackground::Wallpaper(moved));
    }

    #[test]
    fn webcam_fields_round_trip_through_the_project() {
        let mut state = VideoEditState::new(metadata_for(Path::new("/tmp/clip.mp4"), 8));
        state.webcam_clip = Some(PathBuf::from("/tmp/camera.mp4"));
        state.webcam_settings = Some(LayerSettings {
            x: 0.1,
            y: 0.2,
            w: 0.3,
            h: 0.4,
            delay_seconds: 0.25,
            hide_during_silence: Some(3.0),
            ..LayerSettings::default()
        });
        state.webcam_layouts = Some(LayoutSettings {
            default_layout: CameraLayout::SplitScreen,
            cues: vec![crate::recording::editor::webcam::LayoutCue {
                at: 1.0,
                layout: CameraLayout::CameraCutout,
                position: None,
                cutout_x: Some(0.4),
            }],
            ..LayoutSettings::default()
        });
        let file = state.to_project();
        let json = serde_json::to_string(&file).unwrap();
        let loaded: VideoProjectFile = serde_json::from_str(&json).unwrap();
        let mut restored = VideoEditState::new(metadata_for(Path::new("/tmp/clip.mp4"), 8));
        restored.apply_project(loaded);
        assert_eq!(restored.webcam_clip, state.webcam_clip);
        assert_eq!(restored.webcam_settings, state.webcam_settings);
        assert_eq!(restored.webcam_layouts, state.webcam_layouts);
    }

    #[test]
    fn legacy_windows_projects_read_their_camera_sound_and_zoom() {
        let legacy = r#"{
            "version": 3,
            "source_path": "/tmp/clip.mp4",
            "source_size": 8,
            "source_mtime_secs": 0,
            "trim_start_seconds": 0.0,
            "trim_end_seconds": 5.0,
            "cuts": [2.0],
            "segment_starts": [0.0, 2.0],
            "zoom_clips": [
                {"start": 0.5, "end": 2.0, "scale": 1.5, "center": [0.2, 0.3], "mode": "auto"}
            ],
            "zoom_camera": {"speed": 1.2, "smoothness": 0.4, "start_early": true},
            "webcam": {
                "enabled": true,
                "fullscreen": false,
                "x": 0.1,
                "y": 0.2,
                "w": 0.3,
                "h": 0.4,
                "radius": 0.5,
                "mirror": true,
                "delay_seconds": 0.15,
                "zoomed_scale": 0.7,
                "hide_during_silence": 3.0
            },
            "background": {"fill": {"Color": {"rgb": [10, 20, 30]}}},
            "background_padding": 16.0,
            "background_radius": 8.0,
            "cursor_click_sound": "soft",
            "cursor_click_sound_volume": 0.4,
            "sound": {
                "volume": 0.5,
                "mute_microphone": false,
                "microphone_preset": "standard",
                "mute_system": false,
                "background_volume": 0.05,
                "mute_background": false
            },
            "quality": "balanced"
        }"#;
        let parsed: LegacyProjectFile = serde_json::from_str(legacy).unwrap();
        let converted = convert_legacy_project(parsed);
        let settings = converted.webcam_settings.expect("webcam layer survives");
        assert!(settings.mirror);
        assert_eq!(settings.delay_seconds, 0.15);
        assert_eq!(settings.hide_during_silence, Some(3.0));
        let layouts = converted.webcam_layouts.expect("layouts fall back");
        assert_eq!(layouts.default_layout, CameraLayout::CameraOverlay);
        assert_eq!(converted.zoom_clips.len(), 1);
        assert_eq!(converted.zoom_clips[0].ease_ms, DEFAULT_ZOOM_EASE_MS);
        assert_eq!(converted.zoom_clips[0].mode, ZoomModeFile::Auto);
        assert_eq!(converted.sound.volume, 0.5);
        assert_eq!(converted.sound.click_sound.as_deref(), Some("soft"));
        assert_eq!(
            converted.background,
            BackgroundFile::Plain {
                r: 10,
                g: 20,
                b: 30
            }
        );
        assert_eq!(converted.background_padding, 16.0);
        assert_eq!(converted.background_corner_radius, 8.0);
        assert_eq!(converted.quality, 34);
    }
}
