//! Packs a scene's camera, lights and environment radiance into its uniforms
//! (ADR-0435).

use bytemuck::Zeroable;
use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{
    DirectionalLight3d, EnvironmentLight3d, MAX_PUNCTUAL_LIGHTS, PunctualLight3d, Scene3d,
};

use super::uniforms::{GpuPunctualLight, Scene3dUniforms};

/// The directional lights the shader reads; one after them lights nothing.
const MAX_DIRECTIONAL_LIGHTS: usize = 4;

/// The light the scene's shadow map is drawn from and its index: the first the
/// shader reads that casts a shadow.
pub(super) fn shadow_light(scene: &Scene3d) -> Option<(usize, &DirectionalLight3d)> {
    scene
        .lights()
        .iter()
        .take(MAX_DIRECTIONAL_LIGHTS)
        .enumerate()
        .find(|(_, light)| light.casts_shadows && light.intensity > 0.0)
}

/// The uniforms of `scene` on an image of `aspect` in `format`, whose shadow
/// map `shadow_light` draws. `headroom` is the window's over SDR white.
pub(super) fn scene_uniforms(
    scene: &Scene3d,
    shadow_light: Option<(usize, &DirectionalLight3d)>,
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
        let shadowed = shadow_light.is_some_and(|(casting, _)| casting == index);
        light_dirs[index] = [
            -x / length,
            -y / length,
            -z / length,
            if shadowed { 1.0 } else { 0.0 },
        ];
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
    let light_view_proj = shadow_light.map_or_else(Matrix4::identity, |(_, light)| {
        shadow_view_projection(scene, light)
    });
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
        light_view_proj: light_view_proj.to_cols_array_f32(),
        camera_pos: with_w(eye, output_mode),
        counts: [
            u32::from(shadow_light.is_some()),
            light_count,
            punctual_count,
            environment
                .reflection
                .as_ref()
                .map_or(0, |map| map.level_count() - 1),
        ],
        radiance_sh: radiance_uniforms(environment),
        light_dirs,
        light_colors,
        punctual,
        headroom: [headroom, environment.intensity, 0.0, 0.0],
    }
}

/// The orthographic view of `light` over the bounds of the scene's instances.
fn shadow_view_projection(scene: &Scene3d, light: &DirectionalLight3d) -> Matrix4 {
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for inst in scene.instances() {
        let (lmin, lmax) = inst.mesh.bounds();
        for &lx in &[lmin[0], lmax[0]] {
            for &ly in &[lmin[1], lmax[1]] {
                for &lz in &[lmin[2], lmax[2]] {
                    let w = inst.transform.transform_point3([
                        f64::from(lx),
                        f64::from(ly),
                        f64::from(lz),
                    ]);
                    for k in 0..3 {
                        bmin[k] = bmin[k].min(w[k]);
                        bmax[k] = bmax[k].max(w[k]);
                    }
                }
            }
        }
    }
    if !bmin[0].is_finite() {
        return Matrix4::identity();
    }
    let center = [
        f64::midpoint(bmin[0], bmax[0]),
        f64::midpoint(bmin[1], bmax[1]),
        f64::midpoint(bmin[2], bmax[2]),
    ];
    let dx = bmax[0] - bmin[0];
    let dy = bmax[1] - bmin[1];
    let dz = bmax[2] - bmin[2];
    let radius = (0.5 * (dx * dx + dy * dy + dz * dz).sqrt()).max(1.0);

    let [ldx, ldy, ldz] = [
        f64::from(light.direction[0]),
        f64::from(light.direction[1]),
        f64::from(light.direction[2]),
    ];
    let llen = (ldx * ldx + ldy * ldy + ldz * ldz).sqrt().max(1e-6);
    let dir = [ldx / llen, ldy / llen, ldz / llen];
    let eye = [
        center[0] - dir[0] * radius * 2.5,
        center[1] - dir[1] * radius * 2.5,
        center[2] - dir[2] * radius * 2.5,
    ];
    let up = if dir[1].abs() < 0.98 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let view = Matrix4::look_at_rh(eye, center, up);
    let proj =
        Matrix4::orthographic_rh(-radius, radius, -radius, radius, radius * 0.1, radius * 5.0);
    proj * view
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
