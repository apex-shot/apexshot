use serde::{Deserialize, Serialize};

use crate::recording::editor::model::{
    MotionTransform, DEFAULT_MOTION_END_PERSPECTIVE, MAX_MOTION_POS, MAX_MOTION_ZOOM,
    MIN_MOTION_POS, MIN_MOTION_ZOOM,
};

/// A still image's frozen Motion camera pose, stored with its annotation sidecar.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StaticImageTransform {
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    pub perspective: f64,
    pub pos_x: f64,
    pub pos_y: f64,
    pub zoom: f64,
}

impl Default for StaticImageTransform {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            perspective: DEFAULT_MOTION_END_PERSPECTIVE,
            pos_x: 0.0,
            pos_y: 0.0,
            zoom: 1.0,
        }
    }
}

impl StaticImageTransform {
    // Stop short of the edge-on projection. In-plane rotation has no such limit.
    pub(crate) const MAX_TILT: f64 = 75.0;
    pub(crate) const MAX_ROLL: f64 = 180.0;

    pub(crate) fn tilt_to(&mut self, x: f64, y: f64) {
        let yaw = x * Self::MAX_TILT;
        // Bank by up to 15° either side of centre. Applying the change rather
        // than an absolute angle preserves the user's manual rotation.
        let roll = self.roll + (yaw - self.yaw) * 0.2;
        self.roll = if roll.abs() > Self::MAX_ROLL {
            (roll + 180.0).rem_euclid(360.0) - 180.0
        } else {
            roll
        };
        self.yaw = yaw;
        self.pitch = y * Self::MAX_TILT;
    }

    pub(crate) fn is_identity(self) -> bool {
        self.yaw.abs() < 1e-7
            && self.pitch.abs() < 1e-7
            && self.roll.abs() < 1e-7
            && self.pos_x.abs() < 1e-7
            && self.pos_y.abs() < 1e-7
            && (self.zoom - 1.0).abs() < 1e-7
    }

    pub(crate) fn sanitized(self) -> Self {
        let finite = |value: f64, fallback: f64| {
            if value.is_finite() {
                value
            } else {
                fallback
            }
        };
        Self {
            yaw: finite(self.yaw, 0.0).clamp(-Self::MAX_TILT, Self::MAX_TILT),
            pitch: finite(self.pitch, 0.0).clamp(-Self::MAX_TILT, Self::MAX_TILT),
            roll: finite(self.roll, 0.0).clamp(-Self::MAX_ROLL, Self::MAX_ROLL),
            perspective: finite(self.perspective, DEFAULT_MOTION_END_PERSPECTIVE).clamp(0.0, 1.0),
            pos_x: finite(self.pos_x, 0.0).clamp(MIN_MOTION_POS, MAX_MOTION_POS),
            pos_y: finite(self.pos_y, 0.0).clamp(MIN_MOTION_POS, MAX_MOTION_POS),
            zoom: finite(self.zoom, 1.0).clamp(MIN_MOTION_ZOOM, MAX_MOTION_ZOOM),
        }
    }

    pub(crate) fn motion_transform(self) -> MotionTransform {
        let transform = self.sanitized();
        MotionTransform {
            scale: transform.zoom,
            rotation_x: transform.pitch,
            rotation_y: transform.yaw,
            rotation_z: transform.roll,
            perspective: transform.perspective,
            pos_x: transform.pos_x,
            pos_y: transform.pos_y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StaticImageTransform;
    use crate::recording::editor::model::DEFAULT_MOTION_END_PERSPECTIVE;

    #[test]
    fn frozen_default_pose_is_identity_with_motion_perspective() {
        let transform = StaticImageTransform::default();
        assert!(transform.is_identity());
        assert_eq!(transform.perspective, DEFAULT_MOTION_END_PERSPECTIVE);
        let motion = transform.motion_transform();
        assert_eq!(motion.rotation_x, 0.0);
        assert_eq!(motion.rotation_y, 0.0);
        assert_eq!(motion.rotation_z, 0.0);
        assert_eq!(motion.perspective, DEFAULT_MOTION_END_PERSPECTIVE);
    }

    #[test]
    fn tilt_keeps_manual_rotation_and_wraps_across_the_half_turn() {
        let mut pose = StaticImageTransform {
            roll: 175.0,
            ..Default::default()
        };
        pose.tilt_to(1.0, 0.0);
        assert_eq!(pose.motion_transform().rotation_z, -170.0);
        pose.tilt_to(0.0, 1.0);
        assert_eq!(pose.roll, 175.0);
        assert_eq!(pose.pitch, 75.0);
        for angle in [-180.0, 180.0] {
            pose.roll = angle;
            assert_eq!(pose.motion_transform().rotation_z, angle);
        }
    }

    #[test]
    fn static_pose_limits_tilt_separately_from_rotation() {
        let transform = StaticImageTransform {
            yaw: 90.0,
            pitch: -90.0,
            roll: f64::INFINITY,
            perspective: 2.0,
            pos_x: -3.0,
            pos_y: f64::NAN,
            zoom: 99.0,
        }
        .sanitized();
        assert_eq!(transform.yaw, 75.0);
        assert_eq!(transform.pitch, -75.0);
        assert_eq!(transform.roll, 0.0);
        assert_eq!(transform.perspective, 1.0);
        assert_eq!(transform.pos_x, -1.0);
        assert_eq!(transform.pos_y, 0.0);
        assert_eq!(
            transform.zoom,
            crate::recording::editor::model::MAX_MOTION_ZOOM
        );
    }

    #[test]
    fn static_zoom_is_a_saved_non_identity_camera_scale() {
        let transform = StaticImageTransform {
            zoom: 2.0,
            ..StaticImageTransform::default()
        };
        assert!(!transform.is_identity());
        assert_eq!(transform.motion_transform().scale, 2.0);
        let loaded: StaticImageTransform =
            serde_json::from_str(&serde_json::to_string(&transform).unwrap()).unwrap();
        assert_eq!(loaded, transform);
    }

    #[test]
    fn missing_frozen_pose_fields_load_the_motion_defaults() {
        let transform: StaticImageTransform = serde_json::from_str("{}").unwrap();
        assert_eq!(transform, StaticImageTransform::default());
    }
}
