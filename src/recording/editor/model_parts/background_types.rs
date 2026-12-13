// Background fill types for the video editor.
//
// `VideoBackground` is the single source of truth for what sits behind the
// video: nothing, a solid color, a user-drawn gradient, or an image (bundled
// wallpaper or a file the user picked). The gradient is a real multi-stop spec
// rather than a preset index so preview and export can share one description
// of it — ffmpeg's `gradients` filter distributes stops evenly and animates by
// default, so the export renders a generated still instead. Gradients come in
// Figma's four shapes (linear, radial, angular, diamond) and stops carry their
// own alpha.

/// Hard ceiling on gradient stops. The editor clamps to this rather than
/// silently dropping stops the user added.
pub const MAX_GRADIENT_STOPS: usize = 8;
/// A gradient needs at least two stops to have a direction.
pub const MIN_GRADIENT_STOPS: usize = 2;
/// A points gradient blends at most this many colour points.
pub const MAX_GRADIENT_POINTS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GradientStop {
    /// Where the stop sits along the gradient line, 0 = start, 1 = end.
    /// Stops need not be evenly spaced; export honors these exactly.
    pub position: f64,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// Straight alpha, 255 = opaque. Semi-transparent stops composite over the
    /// canvas's black backdrop, so a gradient can fade out at an edge.
    pub a: u8,
    /// For a points gradient, the point's height in the box, 0 = top,
    /// 1 = bottom; its `position` is then the point's x. Unused by the
    /// other kinds.
    #[serde(default)]
    pub y: f64,
}

impl GradientStop {
    pub fn new(position: f64, r: u8, g: u8, b: u8) -> Self {
        Self::rgba(position, r, g, b, u8::MAX)
    }

    pub fn rgba(position: f64, r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            position,
            r,
            g,
            b,
            a,
            y: 0.0,
        }
    }

    /// A colour point of a points gradient, at `x`, `y` in the unit box.
    pub fn point(x: f64, y: f64, r: u8, g: u8, b: u8) -> Self {
        Self {
            y,
            ..Self::new(x, r, g, b)
        }
    }
}

/// How a gradient's colors travel away from its stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum GradientKind {
    /// Colors blend along a line set by `angle_degrees`.
    #[default]
    Linear,
    /// Colors ripple outward from the centre; the angle is unused.
    Radial,
    /// Colors sweep around the centre starting from the angle.
    Angular,
    /// Colors spread out in axis-aligned squares (Figma's diamond metric:
    /// distance is `max(|dx|, |dy|)`, not the radial circle). The angle is
    /// unused.
    Diamond,
    /// Colours spread from up to three points placed anywhere in the box and
    /// blend smoothly between them. Each stop is a point (`position` is its
    /// x, `y` its y); the angle and the reversal are unused.
    Points,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VideoGradient {
    pub kind: GradientKind,
    pub stops: Vec<GradientStop>,
    /// 0° runs left-to-right, increasing clockwise. Linear gradients run along
    /// this; angular gradients start their sweep here. The preview and the
    /// exported still both derive their sampling from it.
    pub angle_degrees: f64,
    pub reversed: bool,
}

impl Default for VideoGradient {
    fn default() -> Self {
        Self {
            kind: GradientKind::Linear,
            stops: vec![
                GradientStop::new(0.0, 0x00, 0x90, 0xFF),
                GradientStop::new(1.0, 0xFF, 0xFF, 0xFF),
            ],
            angle_degrees: 0.0,
            reversed: false,
        }
    }
}

impl VideoGradient {
    /// Sort by position, clamp positions into 0..=1, and enforce the stop
    /// bounds. Call after any edit so downstream code can assume the shape.
    /// Two stops is always the floor: removing one past the floor is a no-op
    /// rather than an error, matching how the rest of the model normalizes.
    pub fn normalized(&self) -> Self {
        if self.kind == GradientKind::Points {
            return self.normalized_points();
        }
        let mut stops = self.stops.clone();
        for stop in &mut stops {
            stop.position = if stop.position.is_finite() {
                stop.position.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        stops.sort_by(|a, b| {
            a.position
                .partial_cmp(&b.position)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if stops.len() > MAX_GRADIENT_STOPS {
            stops.truncate(MAX_GRADIENT_STOPS);
        }
        while stops.len() < MIN_GRADIENT_STOPS {
            // Pad by extending the nearer end so a 1-stop gradient still has
            // a direction rather than collapsing to a flat fill.
            let (position, color) = match stops.last() {
                Some(last) => (1.0, (last.r, last.g, last.b, last.a)),
                None => (1.0, (0xFF, 0xFF, 0xFF, 0xFF)),
            };
            stops.push(GradientStop::rgba(
                position, color.0, color.1, color.2, color.3,
            ));
        }
        Self {
            kind: self.kind,
            stops,
            angle_degrees: if self.angle_degrees.is_finite() {
                self.angle_degrees.rem_euclid(360.0)
            } else {
                0.0
            },
            reversed: self.reversed,
        }
    }

    /// The stops in drawing order, always sorted by ascending position.
    ///
    /// Reversal mirrors the gradient rather than just reversing the list: each
    /// stop's position is reflected around the midpoint as well, so the ramp
    /// still runs left-to-right. Callers interpolate assuming ascending order,
    /// so handing back a merely-reversed list would collapse the gradient to
    /// its first color.
    /// A points gradient keeps its points in the order they were added, so a
    /// point the user is dragging keeps its index; only the bounds apply.
    fn normalized_points(&self) -> Self {
        let unit = |value: f64, fallback: f64| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                fallback
            }
        };
        let mut stops: Vec<GradientStop> = self
            .stops
            .iter()
            .map(|stop| GradientStop {
                position: unit(stop.position, 0.5),
                y: unit(stop.y, 0.5),
                ..*stop
            })
            .take(MAX_GRADIENT_POINTS)
            .collect();
        while stops.len() < MIN_GRADIENT_STOPS {
            let color = stops
                .last()
                .map(|last| (last.r, last.g, last.b))
                .unwrap_or((0xFF, 0xFF, 0xFF));
            let (x, y) = if stops.is_empty() {
                (0.28, 0.3)
            } else {
                (0.72, 0.68)
            };
            stops.push(GradientStop::point(x, y, color.0, color.1, color.2));
        }
        Self {
            kind: GradientKind::Points,
            stops,
            angle_degrees: 0.0,
            reversed: false,
        }
    }

    pub fn draw_stops(&self) -> Vec<GradientStop> {
        let normalized = self.normalized();
        if !normalized.reversed {
            return normalized.stops;
        }
        let count = normalized.stops.len();
        // Walk from the end so the reflected positions come out ascending.
        (0..count)
            .map(|index| {
                let source = normalized.stops[count - 1 - index];
                GradientStop {
                    y: source.y,
                    position: 1.0 - source.position,
                    r: source.r,
                    g: source.g,
                    b: source.b,
                    a: source.a,
                }
            })
            .collect()
    }

    /// Start and end points of the gradient line across a `width` x `height`
    /// box. The line is centred on the box and long enough that the extreme
    /// corners still land on the first/last stop, so a rotated gradient still
    /// fills every pixel.
    pub fn endpoints(&self, width: f64, height: f64) -> ((f64, f64), (f64, f64)) {
        let radians = self.angle_degrees.to_radians();
        let (sin, cos) = radians.sin_cos();
        let (cx, cy) = (width / 2.0, height / 2.0);
        // Half-length of the line that reaches every corner.
        let half = (cx * cos.abs()).hypot(cy * sin.abs());
        (
            (cx - cos * half, cy - sin * half),
            (cx + cos * half, cy + sin * half),
        )
    }
}
