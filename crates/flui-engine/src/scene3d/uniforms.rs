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

/// A scene's camera, shadow projection, environment and lights. The shadow
/// pass binds its first 128 bytes (`view_proj`, `light_view_proj`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Scene3dUniforms {
    pub(super) view_proj: [f32; 16],
    pub(super) light_view_proj: [f32; 16],
    pub(super) camera_pos: [f32; 4],
    pub(super) env_sky: [f32; 4],
    pub(super) env_ground: [f32; 4],
    pub(super) light_dirs: [[f32; 4]; 4],
    pub(super) light_colors: [[f32; 4]; 4],
}

const _: () = assert!(std::mem::size_of::<Scene3dUniforms>() == 304);

/// The bytes a scene's uniforms take at the start of its region of the frame
/// buffer: [`Scene3dUniforms`] rounded up to the 256-byte uniform offset
/// alignment every backend accepts, so the instances after it start on a
/// boundary too.
pub(super) const SCENE_UNIFORMS_STRIDE: u64 = 512;

const _: () = assert!(std::mem::size_of::<Scene3dUniforms>() as u64 <= SCENE_UNIFORMS_STRIDE);
const _: () = assert!(SCENE_UNIFORMS_STRIDE.is_multiple_of(256));

/// The bytes of the scene uniforms the shadow pass reads.
pub(super) const SHADOW_UNIFORMS_SIZE: u64 = 128;

/// One mesh instance's per-instance vertex data, read with
/// `VertexStepMode::Instance` at locations 4 to 13 (ADR-0433). The shadow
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
}

const _: () = assert!(std::mem::size_of::<ProjectiveCardUniforms>() == 80);
