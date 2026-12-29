//! Tightly-packed `bytemuck::Pod` GPU vertex, instance and uniform layouts for
//! 3D PBR, directional shadow maps, and projective 2D-in-3D cards.

use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct GpuVertex3d {
    pub(super) position: [f32; 3],
    pub(super) normal: [f32; 3],
    pub(super) tangent: [f32; 4],
    pub(super) uv: [f32; 2],
}

const _: () = assert!(std::mem::size_of::<GpuVertex3d>() == 48);
const _: () = assert!(
    std::mem::size_of::<GpuVertex3d>() == std::mem::size_of::<flui_painting::scene3d::Vertex3d>()
);

/// A scene's camera, shadow projection, lights and environment (ADR-0435).
/// The shadow pass binds its first 128 bytes (`view_proj`,
/// `light_view_proj`). Every member is a `vec4` or an array of them, so the
/// layout is the same under WGSL's uniform rules and GLSL's std140 on WebGL2.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Scene3dUniforms {
    pub(super) view_proj: [f32; 16],
    pub(super) light_view_proj: [f32; 16],
    /// `xyz` the camera's world position, `w` the output encoding.
    pub(super) camera_pos: [f32; 4],
    /// `x` whether a shadow map is bound, `y` the directional lights drawn,
    /// `z` the punctual lights drawn, `w` the last level of the environment map
    /// (`0` where the light has none).
    pub(super) counts: [u32; 4],
    /// The environment's radiance coefficients times its intensity, `xyz`
    /// per coefficient in `RadianceSh9`'s order.
    pub(super) radiance_sh: [[f32; 4]; 9],
    pub(super) light_dirs: [[f32; 4]; 4],
    pub(super) light_colors: [[f32; 4]; 4],
    pub(super) punctual: [GpuPunctualLight; flui_painting::scene3d::MAX_PUNCTUAL_LIGHTS],
    /// `x` the window's headroom over SDR white (`1.0` with no presentation blit),
    /// read by `image_sample` (ADR-0477 §2), `y` the environment's intensity.
    pub(super) headroom: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<Scene3dUniforms>() == 960);

/// One point or spot light: a point light is a spot whose cone passes
/// everything (`cone = [0, 1]`), so the shader has one path for both.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct GpuPunctualLight {
    /// `xyz` world position, `w` `1 / range²` (`0` for no range).
    pub(super) position: [f32; 4],
    /// `xyz` linear colour times intensity.
    pub(super) color: [f32; 4],
    /// `xyz` the unit axis from the light toward the scene.
    pub(super) direction: [f32; 4],
    /// `x` scale and `y` offset of the cone's ramp in `cos(angle)`.
    pub(super) cone: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<GpuPunctualLight>() == 64);

/// The bytes a scene's uniforms take at the start of its region of the frame
/// buffer: [`Scene3dUniforms`] rounded up to the 256-byte uniform offset
/// alignment every backend accepts, so the instances after it start on a
/// boundary too.
pub(super) const SCENE_UNIFORMS_STRIDE: u64 = 1024;

const _: () = assert!(std::mem::size_of::<Scene3dUniforms>() as u64 <= SCENE_UNIFORMS_STRIDE);
const _: () = assert!(SCENE_UNIFORMS_STRIDE.is_multiple_of(256));

/// The bytes of the scene uniforms the shadow pass reads.
pub(super) const SHADOW_UNIFORMS_SIZE: u64 = 128;

/// One mesh instance's per-instance vertex data, read with
/// `VertexStepMode::Instance` at locations 4 to 13 (ADR-0434). The shadow
/// pass reads `model` alone, at locations 4 to 7.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct MeshInstance {
    pub(super) model: [f32; 16],
    pub(super) normal_col0: [f32; 4],
    pub(super) normal_col1: [f32; 4],
    pub(super) normal_col2: [f32; 4],
    pub(super) base_color: [f32; 4],
    pub(super) pbr_params: [f32; 4],
    pub(super) emissive: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<MeshInstance>() == 160);

/// The stride of one [`MeshInstance`] in the instance buffer.
pub(super) const MESH_INSTANCE_SIZE: u64 = std::mem::size_of::<MeshInstance>() as u64;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ProjectiveCardUniforms {
    pub(super) mvp: [f32; 16],
    pub(super) card_params: [f32; 4],
    /// `x` the window's headroom over SDR white (`1.0` with no presentation blit),
    /// read by `image_sample` (ADR-0477 §2).
    pub(super) headroom: [f32; 4],
    /// The scale, then the offset, from the card's `uv` to its texture's (ADR-0543 §4).
    pub(super) texture_uv: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ProjectiveCardUniforms>() == 112);
