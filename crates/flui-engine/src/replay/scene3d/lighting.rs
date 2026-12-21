//! Packs a scene's punctual lights and environment radiance into its
//! uniforms (ADR-0435).

use bytemuck::Zeroable;
use flui_painting::scene3d::{EnvironmentLight3d, MAX_PUNCTUAL_LIGHTS, PunctualLight3d};

use super::uniforms::GpuPunctualLight;

/// The first [`MAX_PUNCTUAL_LIGHTS`] of `lights` and how many there are.
pub(super) fn punctual_uniforms(
    lights: &[PunctualLight3d],
) -> ([GpuPunctualLight; MAX_PUNCTUAL_LIGHTS], u32) {
    let mut packed = [GpuPunctualLight::zeroed(); MAX_PUNCTUAL_LIGHTS];
    let mut count = 0_u32;
    for (slot, light) in packed.iter_mut().zip(lights) {
        *slot = match light {
            PunctualLight3d::Point(point) => GpuPunctualLight {
                position: with_w(point.position, inverse_range_squared(point.range)),
                color: with_w(point.color.map(|c| c * point.intensity), 0.0),
                direction: [0.0, 0.0, -1.0, 0.0],
                // `clamp(cos * 0 + 1, 0, 1)`: every direction is inside.
                cone: [0.0, 1.0, 0.0, 0.0],
            },
            PunctualLight3d::Spot(spot) => {
                let [x, y, z] = spot.direction;
                let length = (x * x + y * y + z * z).sqrt().max(1e-6);
                let cos_outer = spot.outer_cone_angle.cos();
                let cos_inner = spot.inner_cone_angle.cos();
                let scale = 1.0 / (cos_inner - cos_outer).max(1e-4);
                GpuPunctualLight {
                    position: with_w(spot.position, inverse_range_squared(spot.range)),
                    color: with_w(spot.color.map(|c| c * spot.intensity), 0.0),
                    direction: [x / length, y / length, z / length, 0.0],
                    cone: [scale, -cos_outer * scale, 0.0, 0.0],
                }
            }
            // A kind `PunctualLight3d` gains before this engine draws it
            // keeps its slot and adds no light.
            _ => GpuPunctualLight::zeroed(),
        };
        count += 1;
    }
    (packed, count)
}

/// The environment's radiance coefficients times its intensity.
pub(super) fn radiance_uniforms(environment: &EnvironmentLight3d) -> [[f32; 4]; 9] {
    environment
        .radiance
        .coefficients()
        .map(|rgb| with_w(rgb.map(|c| c * environment.intensity), 0.0))
}

/// `1 / range²`, or `0` for a light without range, which the shader's
/// window then leaves at one.
fn inverse_range_squared(range: f32) -> f32 {
    if range.is_finite() {
        1.0 / (range * range).max(1e-12)
    } else {
        0.0
    }
}

fn with_w([x, y, z]: [f32; 3], w: f32) -> [f32; 4] {
    [x, y, z, w]
}
