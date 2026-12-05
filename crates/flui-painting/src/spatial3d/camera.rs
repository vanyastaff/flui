//! 3D camera, WebGPU `[0, 1]` perspective / orthographic projections, and
//! viewport-to-world ray unprojection.

use flui_foundation::geometry::{Matrix4, Point, Rect};

use super::bvh::Ray3d;

/// Projection lens configuration for a [`Camera3d`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Projection3d {
    /// Right-handed perspective lens with vertical field-of-view in radians.
    Perspective {
        /// Vertical field-of-view angle in radians (`(0.0, PI)`).
        fov_y_radians: f64,
        /// Near clip plane distance (`> 0.0`).
        z_near: f64,
        /// Far clip plane distance (`> z_near`).
        z_far: f64,
    },
    /// Right-handed orthographic lens parameterized by vertical half-extent.
    Orthographic {
        /// Half of the visible vertical world height (`> 0.0`).
        half_height: f64,
        /// Near clip plane distance.
        z_near: f64,
        /// Far clip plane distance (`> z_near`).
        z_far: f64,
    },
}

impl Default for Projection3d {
    fn default() -> Self {
        Self::Perspective {
            fov_y_radians: std::f64::consts::FRAC_PI_4,
            z_near: 0.05,
            z_far: 200.0,
        }
    }
}

impl Projection3d {
    /// Whether every scalar of this projection is finite and forms a non-degenerate frustum.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        match *self {
            Self::Perspective {
                fov_y_radians,
                z_near,
                z_far,
            } => {
                fov_y_radians.is_finite()
                    && fov_y_radians > 1e-4
                    && fov_y_radians < (std::f64::consts::PI - 1e-4)
                    && z_near.is_finite()
                    && z_far.is_finite()
                    && z_near > 1e-5
                    && z_far > z_near
            }
            Self::Orthographic {
                half_height,
                z_near,
                z_far,
            } => {
                half_height.is_finite()
                    && half_height > 1e-5
                    && z_near.is_finite()
                    && z_far.is_finite()
                    && z_far > z_near
            }
        }
    }

    /// Near and far clip planes `(z_near, z_far)`.
    #[must_use]
    pub const fn clip_range(&self) -> (f64, f64) {
        match *self {
            Self::Perspective { z_near, z_far, .. } | Self::Orthographic { z_near, z_far, .. } => {
                (z_near, z_far)
            }
        }
    }

    /// Builds the `4x4` `[0, 1]` clip-space projection [`Matrix4`] for `aspect_ratio`.
    #[must_use]
    pub fn matrix(&self, aspect_ratio: f64) -> Matrix4 {
        let safe_aspect = if aspect_ratio.is_finite() && aspect_ratio > 1e-4 {
            aspect_ratio
        } else {
            1.0
        };
        match *self {
            Self::Perspective {
                fov_y_radians,
                z_near,
                z_far,
            } => Matrix4::perspective_rh(fov_y_radians, safe_aspect, z_near, z_far),
            Self::Orthographic {
                half_height,
                z_near,
                z_far,
            } => {
                let half_w = half_height * safe_aspect;
                Matrix4::orthographic_rh(-half_w, half_w, -half_height, half_height, z_near, z_far)
            }
        }
    }
}

/// Right-handed 3D camera (`+X` right, `+Y` up, `-Z` forward into screen).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera3d {
    /// Camera eye position in world space.
    pub eye: [f64; 3],
    /// Look-at target point in world space.
    pub target: [f64; 3],
    /// Up vector in world space.
    pub up: [f64; 3],
    /// Lens projection parameters.
    pub projection: Projection3d,
}

impl Default for Camera3d {
    fn default() -> Self {
        Self {
            eye: [0.0, 0.0, 4.0],
            target: [0.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            projection: Projection3d::default(),
        }
    }
}

impl Camera3d {
    /// Creates a perspective camera looking from `eye` toward `target`.
    #[must_use]
    pub const fn perspective(eye: [f64; 3], target: [f64; 3], fov_y_radians: f64) -> Self {
        Self {
            eye,
            target,
            up: [0.0, 1.0, 0.0],
            projection: Projection3d::Perspective {
                fov_y_radians,
                z_near: 0.05,
                z_far: 200.0,
            },
        }
    }

    /// Creates a UI-centric perspective camera positioned at `(cx, cy, distance)`
    /// whose `z = 0` plane aligns 1:1 with logical `(width, height)` pixels!
    ///
    /// Note that UI screen coordinates have `+Y` pointing downward while 3D world
    /// has `+Y` pointing upward; `ui_perspective` flips `up` or maps `(0..w, 0..h)`
    /// centered at `(0, 0, 0)` when cards live in centered UI space, or matches
    /// pixel units at `z = 0` (`fov_y = 2 * atan((height * 0.5) / distance)`).
    #[must_use]
    pub fn ui_perspective(viewport_height: f64, distance: f64) -> Self {
        let dist = distance.abs().max(1.0);
        let h = viewport_height.abs().max(1.0);
        let fov_y = 2.0 * (0.5 * h / dist).atan();
        Self {
            eye: [0.0, 0.0, dist],
            target: [0.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            projection: Projection3d::Perspective {
                fov_y_radians: fov_y,
                z_near: (dist * 0.05).max(0.1),
                z_far: dist * 8.0 + h * 4.0,
            },
        }
    }

    /// Overrides the `up` vector of this camera.
    #[must_use]
    pub const fn with_up(mut self, up: [f64; 3]) -> Self {
        self.up = up;
        self
    }

    /// Overrides the near and far clip planes while keeping the lens kind.
    #[must_use]
    pub const fn with_clip_planes(mut self, z_near: f64, z_far: f64) -> Self {
        self.projection = match self.projection {
            Projection3d::Perspective { fov_y_radians, .. } => Projection3d::Perspective {
                fov_y_radians,
                z_near,
                z_far,
            },
            Projection3d::Orthographic { half_height, .. } => Projection3d::Orthographic {
                half_height,
                z_near,
                z_far,
            },
        };
        self
    }

    /// Whether eye, target, up, and projection are finite and non-collinear.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.eye.iter().all(|v| v.is_finite())
            && self.target.iter().all(|v| v.is_finite())
            && self.up.iter().all(|v| v.is_finite())
            && self.projection.is_valid()
            && {
                let dx = self.target[0] - self.eye[0];
                let dy = self.target[1] - self.eye[1];
                let dz = self.target[2] - self.eye[2];
                (dx * dx + dy * dy + dz * dz) > 1e-12
            }
    }

    /// World-to-view [`Matrix4`].
    #[must_use]
    pub fn view_matrix(&self) -> Matrix4 {
        Matrix4::look_at_rh(self.eye, self.target, self.up)
    }

    /// View-to-clip [`Matrix4`] for `aspect_ratio` (`width / height`).
    #[must_use]
    pub fn projection_matrix(&self, aspect_ratio: f64) -> Matrix4 {
        self.projection.matrix(aspect_ratio)
    }

    /// Combined `projection * view` [`Matrix4`].
    #[must_use]
    pub fn view_projection_matrix(&self, aspect_ratio: f64) -> Matrix4 {
        self.projection_matrix(aspect_ratio) * self.view_matrix()
    }

    /// Unprojects a 2D logical point `viewport_pt` inside `viewport` into a
    /// normalized 3D world-space [`Ray3d`] for hit-testing 3D meshes and
    /// 3D-projected 2D UI cards.
    #[must_use]
    pub fn screen_to_ray(&self, viewport_pt: Point<f64>, viewport: Rect<f64>) -> Option<Ray3d> {
        let vw = viewport.width();
        let vh = viewport.height();
        if !self.is_finite()
            || !viewport_pt.x.is_finite()
            || !viewport_pt.y.is_finite()
            || vw <= 0.0
            || vh <= 0.0
        {
            return None;
        }
        let u = (viewport_pt.x - viewport.left()) / vw;
        let v = (viewport_pt.y - viewport.top()) / vh;
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        // NDC: X in [-1, 1] left-to-right, Y in [-1, 1] bottom-to-top, Z in [0, 1].
        let ndc_x = u * 2.0 - 1.0;
        let ndc_y = 1.0 - v * 2.0;

        let vp = self.view_projection_matrix(vw / vh);
        let inv_vp = vp.try_inverse()?;
        let near_world = inv_vp.transform_point3([ndc_x, ndc_y, 0.0]);
        let far_world = inv_vp.transform_point3([ndc_x, ndc_y, 1.0]);
        Ray3d::from_segment(near_world, far_world)
    }
}
