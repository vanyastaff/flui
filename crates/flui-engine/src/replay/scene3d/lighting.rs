//! Packs a scene's camera, lights and environment radiance into its uniforms
//! (ADR-0435).

use bytemuck::Zeroable;
use flui_painting::scene3d::{EnvironmentLight3d, MAX_PUNCTUAL_LIGHTS, PunctualLight3d, Scene3d};

use super::uniforms::{GpuLightShadow, GpuPunctualLight, MAX_SHADOW_LIGHTS, Scene3dUniforms};

/// The directional lights the shader reads; one after them lights nothing.
pub(super) const MAX_DIRECTIONAL_LIGHTS: usize = 4;

/// The uniforms of `scene` on an image of `aspect` in `format`, whose lights cast
/// `shadows`. `headroom` is the window's over SDR white.
pub(super) fn scene_uniforms(
    scene: &Scene3d,
    shadows: &[GpuLightShadow; MAX_SHADOW_LIGHTS],
    aspect: f64,
    format: wgpu::TextureFormat,
    headroom: f32,
) -> Scene3dUniforms {
    let mut light_dirs = [[0.0_f32; 4]; MAX_DIRECTIONAL_LIGHTS];
    let mut light_colors = [[0.0_f32; 4]; MAX_DIRECTIONAL_LIGHTS];
    let mut light_count = 0_u32;
    for (index, light) in scene
        .lights()
        .iter()
        .take(MAX_DIRECTIONAL_LIGHTS)
        .enumerate()
    {
        let [x, y, z] = light.direction;
        let length = (x * x + y * y + z * z).sqrt().max(1e-6);
        light_dirs[index] = [-x / length, -y / length, -z / length, 0.0];
        light_colors[index] = with_w(light.color.map(|c| c * light.intensity), 0.0);
        light_count += 1;
    }
    let output_mode = if format == wgpu::TextureFormat::Rgba16Float {
        2.0
    } else if format.has_srgb_suffix() {
        1.0
    } else {
        0.0
    };
    let environment = scene.environment();
    let (punctual, punctual_count) = punctual_uniforms(scene.punctual_lights());
    #[expect(
        clippy::cast_possible_truncation,
        reason = "camera eye uploaded as f32"
    )]
    let eye = scene.camera().eye.map(|axis| axis as f32);
    Scene3dUniforms {
        view_proj: scene
            .camera()
            .view_projection_matrix(aspect)
            .to_cols_array_f32(),
        camera_pos: with_w(eye, output_mode),
        counts: [
            light_count,
            punctual_count,
            environment
                .reflection
                .as_ref()
                .map_or(0, |map| map.level_count() - 1),
            0,
        ],
        radiance_sh: radiance_uniforms(environment),
        light_dirs,
        light_colors,
        punctual,
        shadows: *shadows,
        headroom: [headroom, environment.intensity, 0.0, 0.0],
    }
}

/// The first [`MAX_PUNCTUAL_LIGHTS`] of `lights` and how many there are.
fn punctual_uniforms(lights: &[PunctualLight3d]) -> ([GpuPunctualLight; MAX_PUNCTUAL_LIGHTS], u32) {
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
fn radiance_uniforms(environment: &EnvironmentLight3d) -> [[f32; 4]; 9] {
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
