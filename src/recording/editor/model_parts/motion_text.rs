#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionTextAnimation {
    None,
    Typewriter,
    SlideFromLeft,
    SlideFromRight,
    SlideTop,
    SlideBottom,
    Fade,
    Focus,
    Pop,
    Cascade,
    ScatterIn,
    Reveal,
    FadeUp,
    FadeDown,
    ZoomIn,
    ZoomOut,
    LettersRise,
    Wave,
    Shimmer,
    Twinkle,
    Pulse,
    Grow,
    TypewriterOut,
    PopOut,
    CascadeOut,
    ScatterOut,
    Sink,
    Lift,
    Shrink,
    Expand,
    LettersSink,
}

impl MotionTextAnimation {
    /// The Enter animation list, also the historical shared list.
    pub const ALL: [Self; 17] = [
        Self::None,
        Self::Fade,
        Self::Typewriter,
        Self::Focus,
        Self::Pop,
        Self::Cascade,
        Self::ScatterIn,
        Self::Reveal,
        Self::FadeUp,
        Self::FadeDown,
        Self::SlideFromRight,
        Self::SlideFromLeft,
        Self::SlideBottom,
        Self::SlideTop,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::LettersRise,
    ];

    pub const EMPHASIS: [Self; 7] = [
        Self::None,
        Self::Wave,
        Self::Shimmer,
        Self::Twinkle,
        Self::Pulse,
        Self::Grow,
        Self::Shrink,
    ];

    pub const EXIT: [Self; 17] = [
        Self::None,
        Self::Fade,
        Self::TypewriterOut,
        Self::Reveal,
        Self::Focus,
        Self::PopOut,
        Self::CascadeOut,
        Self::ScatterOut,
        Self::FadeDown,
        Self::FadeUp,
        Self::SlideFromLeft,
        Self::SlideFromRight,
        Self::Sink,
        Self::Lift,
        Self::Shrink,
        Self::Expand,
        Self::LettersSink,
    ];

    /// Every card the gallery builds, grouped so each phase keeps its own
    /// section and order.
    pub const GALLERY: [Self; 31] = [
        Self::None,
        Self::Fade,
        Self::Typewriter,
        Self::Focus,
        Self::Pop,
        Self::Cascade,
        Self::ScatterIn,
        Self::Reveal,
        Self::FadeUp,
        Self::FadeDown,
        Self::SlideFromRight,
        Self::SlideFromLeft,
        Self::SlideBottom,
        Self::SlideTop,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::LettersRise,
        Self::Wave,
        Self::Shimmer,
        Self::Twinkle,
        Self::Pulse,
        Self::Grow,
        Self::Shrink,
        Self::TypewriterOut,
        Self::PopOut,
        Self::CascadeOut,
        Self::ScatterOut,
        Self::Sink,
        Self::Lift,
        Self::Expand,
        Self::LettersSink,
    ];

    pub fn phase_animations(phase: u8) -> &'static [Self] {
        match phase {
            1 => &Self::EMPHASIS,
            2 => &Self::EXIT,
            _ => &Self::ALL,
        }
    }

    /// Which Animate By choices a preset supports in each phase. Presets that
    /// split naturally (letters/words or lines/blocks) do not offer the other
    /// grouping.
    pub fn supports_scope_in_phase(self, phase: u8, scope: MotionTextScope) -> bool {
        use MotionTextScope::{Block, Character, Line, Word};
        let allowed: &[MotionTextScope] = match (phase, self) {
            (1, Self::Wave | Self::Twinkle) => &[Character, Word],
            (1, Self::Shimmer | Self::Grow | Self::Shrink) => &[Block, Line],
            (1, Self::Pulse) => &[Block, Line, Word],
            (
                _,
                Self::Typewriter
                | Self::TypewriterOut
                | Self::Pop
                | Self::PopOut
                | Self::Cascade
                | Self::CascadeOut
                | Self::ScatterIn
                | Self::ScatterOut
                | Self::LettersRise
                | Self::LettersSink,
            ) => &[Character, Word],
            (_, Self::Reveal) => &[Block, Line],
            (_, Self::SlideTop | Self::SlideBottom | Self::Sink | Self::Lift) => {
                &[Word, Line, Character]
            }
            _ => &[Character, Word, Line, Block],
        };
        allowed.contains(&scope)
    }

    pub fn default_scope_for_phase(self, phase: u8) -> MotionTextScope {
        use MotionTextScope::{Block, Character, Word};
        match (phase, self) {
            (
                _,
                Self::Typewriter
                | Self::TypewriterOut
                | Self::Pop
                | Self::PopOut
                | Self::Cascade
                | Self::CascadeOut
                | Self::ScatterIn
                | Self::ScatterOut
                | Self::LettersRise
                | Self::LettersSink,
            ) => Character,
            (_, Self::Focus | Self::SlideTop | Self::SlideBottom | Self::Sink | Self::Lift) => {
                Word
            }
            (1, Self::Wave | Self::Twinkle) => Character,
            (1, Self::Shimmer | Self::Grow | Self::Shrink | Self::Pulse) => Block,
            (_, Self::Reveal) => Block,
            _ => Block,
        }
    }

    /// Default loop period for looping Emphasis presets. Grow and Shrink run
    /// once across the clip instead of looping.
    pub fn emphasis_loop_period(self) -> Option<f64> {
        match self {
            Self::Wave => Some(1.2),
            Self::Shimmer => Some(2.4),
            Self::Twinkle => Some(1.6),
            Self::Pulse => Some(2.0),
            _ => None,
        }
    }

    /// The Exit card that shows the same move as an Enter animation when the
    /// exit is mirrored from the entrance.
    pub fn exit_counterpart(self) -> Self {
        match self {
            Self::Typewriter => Self::TypewriterOut,
            Self::Pop => Self::PopOut,
            Self::Cascade => Self::CascadeOut,
            Self::ScatterIn => Self::ScatterOut,
            Self::LettersRise => Self::LettersSink,
            Self::SlideTop => Self::Sink,
            Self::SlideBottom => Self::Lift,
            Self::ZoomIn => Self::Shrink,
            Self::ZoomOut => Self::Expand,
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Typewriter => "Typewriter",
            Self::SlideFromLeft => "Slide Right",
            Self::SlideFromRight => "Slide Left",
            Self::SlideTop => "Drop",
            Self::SlideBottom => "Rise",
            Self::Fade => "Fade",
            Self::Focus => "Focus",
            Self::Pop => "Pop",
            Self::Cascade => "Cascade",
            Self::ScatterIn => "Scatter In",
            Self::Reveal => "Reveal",
            Self::FadeUp => "Fade Up",
            Self::FadeDown => "Fade Down",
            Self::ZoomIn => "Zoom In",
            Self::ZoomOut => "Zoom Out",
            Self::LettersRise => "Letters Rise",
            Self::Wave => "Wave",
            Self::Shimmer => "Shimmer",
            Self::Twinkle => "Twinkle",
            Self::Pulse => "Pulse",
            Self::Grow => "Grow",
            Self::TypewriterOut => "Typewriter Out",
            Self::PopOut => "Pop Out",
            Self::CascadeOut => "Cascade Out",
            Self::ScatterOut => "Scatter",
            Self::Sink => "Sink",
            Self::Lift => "Lift",
            Self::Shrink => "Shrink",
            Self::Expand => "Expand",
            Self::LettersSink => "Letters Sink",
        }
    }
}

/// This is stored as the text effect `scope` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionTextScope {
    Character,
    Word,
    Line,
    Block,
}

impl MotionTextScope {
    /// Cases recovered from the `TextEffectScope` metadata.
    pub const ALL: [Self; 4] = [Self::Character, Self::Word, Self::Line, Self::Block];

    pub fn label(self) -> &'static str {
        match self {
            Self::Character => "Letter",
            Self::Word => "Word",
            Self::Line => "Line",
            Self::Block => "Block",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionTextStyle {
    pub alpha: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub reveal: f64,
}

/// Where a Motion text annotation is authored. These are the two coordinate
/// spaces named by `MotionTextSegment.annotationCoordinateSpace`, extended
/// with an independent composition canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MotionTextCoordinateSpace {
    /// Coordinates are normalized to the moving image card.
    #[default]
    MotionCanvasLocal,
    /// Coordinates are normalized to the untransformed source image.
    CanonicalSource,
    /// Coordinates are normalized to the whole composition, so the title
    /// stands beside the image instead of travelling with it.
    Canvas,
}

impl MotionTextCoordinateSpace {
    /// Both original cases lay a title on the moving card; they keep that
    /// meaning so files written before the Canvas space existed render
    /// exactly where they did.
    pub fn is_canvas(self) -> bool {
        matches!(self, Self::Canvas)
    }

    /// The attachment switch's card-relative case. CanonicalSource also means
    /// "on the card", so Image maps every legacy case to one entry.
    pub fn image() -> Self {
        Self::MotionCanvasLocal
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MotionTextAlignment {
    Left,
    #[default]
    Center,
    Right,
}

impl MotionTextAlignment {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextOrder {
    #[default]
    Forward,
    Reverse,
    Center,
    Shuffle,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextScale {
    #[default]
    None,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDirection {
    #[default]
    None,
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextMovement {
    pub order: TextOrder,
    pub stagger_ms: u16,
    pub scale: TextScale,
    pub direction: TextDirection,
    pub strength: u8,
}

impl TextMovement {
    /// The same move played backwards.
    pub fn reversed(mut self) -> Self {
        self.scale = match self.scale {
            TextScale::None => TextScale::None,
            TextScale::Up => TextScale::Down,
            TextScale::Down => TextScale::Up,
        };
        self.direction = match self.direction {
            TextDirection::None => TextDirection::None,
            TextDirection::Left => TextDirection::Right,
            TextDirection::Right => TextDirection::Left,
            TextDirection::Up => TextDirection::Down,
            TextDirection::Down => TextDirection::Up,
        };
        self
    }
}

/// Per-word typography layered over the title's base format. `None`
/// inherits the base value, so untouched words follow whole-title edits.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MotionTextWordStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// Multiplier over the title's `size`; `None` inherits the title size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    /// RGB colour override; alpha always follows the title's opacity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<bool>,
}

/// Typography for one title. The defaults are the legacy card title: bold
/// white text centred on its anchor with a soft shadow and natural width.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionTextFormat {
    pub exit_animation: MotionTextAnimation,
    pub emphasis_animation: MotionTextAnimation,
    pub movement: [TextMovement; 3],
    pub mirror_enter_exit: bool,
    pub exit_duration: f64,
    pub emphasis_duration: f64,
    /// Animate By choices per phase beyond Enter (`scope` on the segment).
    pub emphasis_scope: Option<MotionTextScope>,
    pub exit_scope: Option<MotionTextScope>,
    pub font_family: String,
    pub bold: bool,
    /// Extra weight for the regular (unbolded) face: 300 light, 400 regular,
    /// 500 medium. 700 or above renders bold.
    pub weight: u16,
    pub italic: bool,
    /// RGB with alpha as the title's opacity.
    pub color: [f64; 4],
    pub alignment: MotionTextAlignment,
    /// Paragraph-box width as a fraction of the coordinate reference width;
    /// 0 is the legacy natural width.
    pub wrap_width: f64,
    /// Explicit canvas or image placement bypasses the outside title layout.
    pub free_position: bool,
    /// Outside placement: left, top, right, bottom.
    pub outside_anchor: u8,
    /// Transient inspector transition; never written to a project.
    pub outside_from_anchor: Option<u8>,
    pub outside_from_alignment: Option<u8>,
    /// Drag displacement in fractions of the scene, independent of preview DPI.
    pub outside_drag_offset: (f64, f64),
    /// Card displacement at release, in stage fractions, for the settling animation.
    pub outside_card_start: Option<(f64, f64)>,
    pub outside_mix: f64,
    /// Space to the image in percent of the composition text size.
    pub outside_gap: f64,
    /// Cross-axis group alignment: start, center, end.
    pub outside_alignment: u8,
    pub line_spacing: f64,
    /// Letter spacing in em.
    pub letter_spacing: f64,
    pub rotation: f64,
    /// Outline width in em; 0 draws no outline.
    pub outline_width: f64,
    pub shadow: bool,
    /// Optional overrides indexed by whitespace-separated word.
    pub word_styles: Vec<MotionTextWordStyle>,
}

impl Default for MotionTextFormat {
    fn default() -> Self {
        Self {
            exit_animation: MotionTextAnimation::None,
            emphasis_animation: MotionTextAnimation::None,
            movement: Default::default(),
            mirror_enter_exit: false,
            exit_duration: 0.5,
            emphasis_duration: 0.5,
            emphasis_scope: None,
            exit_scope: None,
            font_family: crate::typography::UI_FONT_FAMILY.to_string(),
            bold: true,
            weight: 400,
            italic: false,
            color: [1.0, 1.0, 1.0, 1.0],
            alignment: MotionTextAlignment::Center,
            wrap_width: 0.0,
            free_position: false,
            outside_anchor: 0,
            outside_from_anchor: None,
            outside_from_alignment: None,
            outside_drag_offset: (0.0, 0.0),
            outside_card_start: None,
            outside_mix: 1.0,
            outside_gap: 150.0,
            outside_alignment: 1,
            line_spacing: DEFAULT_MOTION_TEXT_LINE_SPACING,
            letter_spacing: DEFAULT_MOTION_TEXT_LETTER_SPACING,
            rotation: 0.0,
            outline_width: 0.0,
            shadow: true,
            word_styles: Vec::new(),
        }
    }
}

/// Byte spans of the whitespace-separated words in a title, punctuation
/// kept with its word. The sidebar chips and renderer attributes share these
/// spans so a chip always styles the word it shows.
pub fn motion_text_word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    for (index, character) in text.char_indices() {
        if character.is_whitespace() {
            if let Some(start) = start.take() {
                spans.push((start, index));
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(start) = start {
        spans.push((start, text.len()));
    }
    spans
}

impl MotionTextFormat {
    /// A background headline: left-aligned in a paragraph box, no card shadow.
    pub fn canvas() -> Self {
        Self {
            alignment: MotionTextAlignment::Left,
            wrap_width: DEFAULT_MOTION_TEXT_CANVAS_WIDTH,
            shadow: false,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MotionTextSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub animation: MotionTextAnimation,
    pub scope: MotionTextScope,
    pub typewriter_time: f64,
    pub is_disabled: bool,
    pub annotation_coordinate_space: MotionTextCoordinateSpace,
    pub pos_x: f64,
    pub pos_y: f64,
    pub size: f64,
    pub format: MotionTextFormat,
    /// Entrance length for the slide and fade animations. It runs for its
    /// whole requested length, capped only by the clip that holds it.
    pub transition_duration: f64,
}

impl MotionTextSegment {
    pub fn duration(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }

    /// Seconds the entrance of this title needs, whichever animation it uses.
    pub fn entrance_seconds(&self) -> f64 {
        match self.animation {
            MotionTextAnimation::None => 0.0,
            MotionTextAnimation::Typewriter => self
                .typewriter_time
                .clamp(
                    MIN_MOTION_TEXT_TRANSITION_SECONDS,
                    MAX_MOTION_TEXT_TRANSITION_SECONDS,
                )
                .min(self.duration()),
            _ => self
                .transition_duration
                .clamp(
                    MIN_MOTION_TEXT_TRANSITION_SECONDS,
                    MAX_MOTION_TEXT_TRANSITION_SECONDS,
                )
                .min(self.duration()),
        }
    }

    pub fn same_group(&self, other: &Self) -> bool {
        self.start == other.start && self.end == other.end
    }

    pub fn phase_effect(&self, phase: u8) -> MotionTextAnimation {
        match phase {
            1 => self.format.emphasis_animation,
            2 if !self.format.mirror_enter_exit => self.format.exit_animation,
            _ => self.animation,
        }
    }

    pub fn phase_duration(&self, phase: u8) -> f64 {
        match phase {
            1 if self
                .format
                .emphasis_animation
                .emphasis_loop_period()
                .is_some() =>
            {
                // A short title can show just part of a cycle without changing its speed.
                return self.format.emphasis_duration.clamp(0.5, 4.0);
            }
            1 if self.scales_over_clip() => self.duration(),
            1 => self.format.emphasis_duration,
            2 if !self.format.mirror_enter_exit => self.format.exit_duration,
            _ if self.animation == MotionTextAnimation::Typewriter => self.typewriter_time,
            _ => self.transition_duration,
        }
        .min(self.duration())
    }

    pub fn scales_over_clip(&self) -> bool {
        matches!(
            self.format.emphasis_animation,
            MotionTextAnimation::Grow | MotionTextAnimation::Shrink
        )
    }

    /// A stage's movement as its controls say it: which way the title
    /// travels, and whether it grows or shrinks. A mirrored exit goes back
    /// the way it came.
    pub fn shown_movement(&self, phase: u8) -> TextMovement {
        if phase == 2 && self.format.mirror_enter_exit {
            self.format.movement[0].reversed()
        } else {
            self.format.movement[phase as usize]
        }
    }

    /// The movement the painter reads, which measures every stage from the
    /// title's resting place as an entrance does.
    pub(crate) fn painted_movement(&self, phase: u8) -> TextMovement {
        let movement = self.shown_movement(phase);
        if phase == 2 {
            movement.reversed()
        } else {
            movement
        }
    }

    /// Only active transitions consume hold time. A movement can be set even
    /// when the phase has no named preset.
    pub(crate) fn active_transition(&self, phase: u8) -> f64 {
        let index = if phase == 2 && self.format.mirror_enter_exit {
            0
        } else {
            phase as usize
        };
        let movement = self.format.movement[index];
        if self.phase_effect(phase) == MotionTextAnimation::None
            && movement.direction == TextDirection::None
            && movement.scale == TextScale::None
        {
            return 0.0;
        }
        self.phase_duration(phase)
    }

    /// The time a phase's transition takes on screen. An entrance and an exit
    /// that together outlast the clip share it in proportion, so both still
    /// play, and a looping emphasis keeps a third of the clip to itself.
    pub(crate) fn transition_seconds(&self, phase: u8) -> f64 {
        let own = self.active_transition(phase);
        let both = self.active_transition(0) + self.active_transition(2);
        let loops = self
            .format
            .emphasis_animation
            .emphasis_loop_period()
            .is_some();
        let room = self.duration() * if loops { 2.0 / 3.0 } else { 1.0 };
        if both > room {
            own * room / both
        } else {
            own
        }
    }

    /// Drops every effect, leaving the title as a still shows it.
    pub(crate) fn settle_animation(&mut self) {
        self.animation = MotionTextAnimation::None;
        self.format.emphasis_animation = MotionTextAnimation::None;
        self.format.exit_animation = MotionTextAnimation::None;
        self.format.mirror_enter_exit = false;
        self.format.movement = Default::default();
    }

    pub fn emphasis_window(&self) -> (f64, f64) {
        if self.scales_over_clip() {
            return (self.start, self.end);
        }
        let start = self.start + self.transition_seconds(0);
        let end = self.end - self.transition_seconds(2);
        (start, end.max(start))
    }

    /// Elapsed time within one cycle, its period, and the strength remaining
    /// as a partial final cycle settles into the exit.
    pub fn emphasis_sample(&self, time: f64) -> Option<(f64, f64, f64)> {
        let (start, end) = self.emphasis_window();
        let duration = self.phase_duration(1);
        if duration <= 0.0 || !(start..end).contains(&time) {
            return None;
        }
        if self
            .format
            .emphasis_animation
            .emphasis_loop_period()
            .is_some()
        {
            let elapsed = (time - start).rem_euclid(duration);
            let settle = (duration * 0.15).min(0.15);
            let strength = ((end - time) / settle).min(1.0);
            Some((elapsed, duration, strength))
        } else {
            Some((time - start, end - start, 1.0))
        }
    }

    pub fn phase_scope(&self, phase: u8) -> MotionTextScope {
        match phase {
            1 => self.format.emphasis_scope.unwrap_or(self.scope),
            2 if !self.format.mirror_enter_exit => {
                self.format.exit_scope.unwrap_or(self.scope)
            }
            _ => self.scope,
        }
    }

    pub fn set_phase_scope(&mut self, phase: u8, scope: MotionTextScope) {
        match phase {
            1 => self.format.emphasis_scope = Some(scope),
            2 => self.format.exit_scope = Some(scope),
            _ => self.scope = scope,
        }
    }

    pub fn sample(&self, time: f64) -> Option<MotionTextStyle> {
        if self.is_disabled || time < self.start || time > self.end {
            return None;
        }
        let span = self.duration();
        if span <= f64::EPSILON {
            return Some(MotionTextStyle {
                alpha: 1.0,
                offset_x: 0.0,
                offset_y: 0.0,
                reveal: 1.0,
            });
        }
        let local = time - self.start;
        let transition = self.entrance_seconds();
        let progress = if transition <= f64::EPSILON {
            1.0
        } else {
            (local / transition).clamp(0.0, 1.0)
        };
        let entrance = 1.0 - (1.0 - progress).powi(3);
        let distance = 36.0 * (1.0 - entrance);
        let (alpha, offset_x, offset_y, reveal) = match self.animation {
            MotionTextAnimation::None => (1.0, 0.0, 0.0, 1.0),
            MotionTextAnimation::Typewriter => (
                1.0,
                0.0,
                0.0,
                if transition <= f64::EPSILON
                    || time + 1.0 / f64::from(MOTION_EXPORT_FPS) >= self.end - 1e-9
                {
                    1.0
                } else {
                    (local / transition).clamp(0.0, 1.0)
                },
            ),
            MotionTextAnimation::SlideFromLeft => (entrance, -distance, 0.0, 1.0),
            MotionTextAnimation::SlideFromRight => (entrance, distance, 0.0, 1.0),
            MotionTextAnimation::SlideTop => (entrance, 0.0, -distance, 1.0),
            MotionTextAnimation::SlideBottom => (entrance, 0.0, distance, 1.0),
            MotionTextAnimation::Fade => (entrance, 0.0, 0.0, 1.0),
            // These effects operate on shaped glyph groups in the compositor.
            _ => (1.0, 0.0, 0.0, 1.0),
        };
        let mut result = MotionTextStyle {
            alpha,
            offset_x,
            offset_y,
            reveal,
        };
        let exit = if self.format.mirror_enter_exit {
            self.animation
        } else {
            self.format.exit_animation
        };
        let exit_duration = if self.format.mirror_enter_exit {
            self.entrance_seconds()
        } else {
            self.format.exit_duration
        }
        .min(span * 0.5)
        .max(0.001);
        let remaining = ((self.end - time) / exit_duration).clamp(0.0, 1.0);
        if exit != MotionTextAnimation::None && remaining < 1.0 {
            let eased = remaining * remaining * (3.0 - 2.0 * remaining);
            match exit {
                MotionTextAnimation::Typewriter => result.reveal *= remaining,
                MotionTextAnimation::SlideFromLeft => {
                    result.offset_x -= 36.0 * (1.0 - eased);
                    result.alpha *= eased;
                }
                MotionTextAnimation::SlideFromRight => {
                    result.offset_x += 36.0 * (1.0 - eased);
                    result.alpha *= eased;
                }
                MotionTextAnimation::SlideTop => {
                    result.offset_y -= 36.0 * (1.0 - eased);
                    result.alpha *= eased;
                }
                MotionTextAnimation::SlideBottom => {
                    result.offset_y += 36.0 * (1.0 - eased);
                    result.alpha *= eased;
                }
                _ => result.alpha *= eased,
            }
        }
        if let Some((elapsed, duration, strength)) = self.emphasis_sample(time) {
            let pulse = (elapsed / duration * std::f64::consts::PI).sin() * strength;
            match self.format.emphasis_animation {
                MotionTextAnimation::None
                | MotionTextAnimation::Grow
                | MotionTextAnimation::Shrink => {}
                MotionTextAnimation::SlideFromLeft => result.offset_x -= 12.0 * pulse,
                MotionTextAnimation::SlideFromRight => result.offset_x += 12.0 * pulse,
                MotionTextAnimation::SlideTop => result.offset_y -= 12.0 * pulse,
                MotionTextAnimation::SlideBottom => result.offset_y += 12.0 * pulse,
                _ => result.alpha *= 1.0 - 0.45 * pulse,
            }
        }
        Some(result)
    }
}
