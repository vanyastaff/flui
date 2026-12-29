//! Punctual lights of a [`Scene3d`](super::Scene3d): point and spot lights
//! with the inverse-square falloff and the cone of glTF's
//! `KHR_lights_punctual` (ADR-0435).

/// Point and spot lights a scene shades with; lights past it, in the order
/// they were added, are not drawn (ADR-0435 §1).
pub const MAX_PUNCTUAL_LIGHTS: usize = 8;

/// A light at a point that shines equally in every direction.
///
/// A surface at distance `d` receives `color * intensity / d²`, windowed to
/// zero at `range` (ADR-0435 §2), so `intensity` is in the units of
/// [`DirectionalLight3d::intensity`](super::DirectionalLight3d::intensity)
/// times the square of a world unit.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PointLight3d {
    /// World-space position.
    pub position: [f32; 3],
    /// Linear RGB colour (`0.0..=1.0`).
    pub color: [f32; 3],
    /// Intensity at one world unit (`>= 0.0`).
    pub intensity: f32,
    /// Distance at which the light reaches zero (`> 0.0`); infinite by default.
    pub range: f32,
    /// Whether what stands in the light casts a shadow (`false` by default).
    pub casts_shadows: bool,
}

impl PointLight3d {
    /// A point light at `position` with `color` and `intensity` and no range.
    #[must_use]
    pub const fn new(position: [f32; 3], color: [f32; 3], intensity: f32) -> Self {
        Self {
            position,
            color,
            intensity,
            range: f32::INFINITY,
            casts_shadows: false,
        }
    }

    /// Sets the distance at which the light reaches zero.
    #[must_use]
    pub const fn range(mut self, range: f32) -> Self {
        self.range = range;
        self
    }

    /// Sets whether the light casts shadows.
    #[must_use]
    pub const fn shadows(mut self, casts_shadows: bool) -> Self {
        self.casts_shadows = casts_shadows;
        self
    }

    /// Whether every value is finite (`range` may be infinite), `intensity`
    /// is not negative and `range` is positive.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.position.iter().all(|v| v.is_finite())
            && self.color.iter().all(|v| v.is_finite())
            && self.intensity.is_finite()
            && self.intensity >= 0.0
            && self.range > 0.0
    }
}

/// A point light limited to a cone: full inside `inner_cone_angle` from its
/// axis, zero past `outer_cone_angle`, and between them the square of a
/// linear ramp in the cosine of the angle (ADR-0435 §2).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SpotLight3d {
    /// World-space position.
    pub position: [f32; 3],
    /// World-space axis of the cone, from the light toward the scene.
    pub direction: [f32; 3],
    /// Linear RGB colour (`0.0..=1.0`).
    pub color: [f32; 3],
    /// Intensity at one world unit on the axis (`>= 0.0`).
    pub intensity: f32,
    /// Distance at which the light reaches zero (`> 0.0`); infinite by default.
    pub range: f32,
    /// Half-angle in radians inside which the light is full (`0` by default).
    pub inner_cone_angle: f32,
    /// Half-angle in radians past which the light is zero (`π/4` by default,
    /// at most `π/2`).
    pub outer_cone_angle: f32,
    /// Whether what stands in the light casts a shadow (`false` by default).
    pub casts_shadows: bool,
}

impl SpotLight3d {
    /// A spot light at `position` along `direction`, with glTF's default
    /// cone (`0` to `π/4`) and no range.
    #[must_use]
    pub const fn new(
        position: [f32; 3],
        direction: [f32; 3],
        color: [f32; 3],
        intensity: f32,
    ) -> Self {
        Self {
            position,
            direction,
            color,
            intensity,
            range: f32::INFINITY,
            inner_cone_angle: 0.0,
            outer_cone_angle: std::f32::consts::FRAC_PI_4,
            casts_shadows: false,
        }
    }

    /// Sets the cone's inner and outer half-angles, in radians.
    #[must_use]
    pub const fn cone(mut self, inner_cone_angle: f32, outer_cone_angle: f32) -> Self {
        self.inner_cone_angle = inner_cone_angle;
        self.outer_cone_angle = outer_cone_angle;
        self
    }

    /// Sets the distance at which the light reaches zero.
    #[must_use]
    pub const fn range(mut self, range: f32) -> Self {
        self.range = range;
        self
    }

    /// Sets whether the light casts shadows.
    #[must_use]
    pub const fn shadows(mut self, casts_shadows: bool) -> Self {
        self.casts_shadows = casts_shadows;
        self
    }

    /// Whether every value is finite (`range` may be infinite), `direction`
    /// is not zero, and `0 <= inner < outer <= π/2`.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        let [dx, dy, dz] = self.direction.map(f64::from);
        self.position.iter().all(|v| v.is_finite())
            && self.direction.iter().all(|v| v.is_finite())
            && (dx * dx + dy * dy + dz * dz) > 1e-12
            && self.color.iter().all(|v| v.is_finite())
            && self.intensity.is_finite()
            && self.intensity >= 0.0
            && self.range > 0.0
            && self.inner_cone_angle >= 0.0
            && self.inner_cone_angle < self.outer_cone_angle
            && self.outer_cone_angle <= std::f32::consts::FRAC_PI_2
    }
}

/// A point or spot light of a [`Scene3d`](super::Scene3d).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PunctualLight3d {
    /// A light shining in every direction.
    Point(PointLight3d),
    /// A light limited to a cone.
    Spot(SpotLight3d),
}

impl PunctualLight3d {
    /// Whether the light's values are valid ([`PointLight3d::is_finite`],
    /// [`SpotLight3d::is_finite`]).
    #[must_use]
    pub fn is_finite(&self) -> bool {
        match self {
            Self::Point(light) => light.is_finite(),
            Self::Spot(light) => light.is_finite(),
        }
    }
}

impl From<PointLight3d> for PunctualLight3d {
    fn from(light: PointLight3d) -> Self {
        Self::Point(light)
    }
}

impl From<SpotLight3d> for PunctualLight3d {
    fn from(light: SpotLight3d) -> Self {
        Self::Spot(light)
    }
}
