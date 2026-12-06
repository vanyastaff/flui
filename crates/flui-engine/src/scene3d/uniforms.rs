//! Tightly-packed `bytemuck::Pod` GPU vertex and uniform layouts for 3D PBR,
//! directional shadow maps, and projective 2D-in-3D cards.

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
    std::mem::size_of::<GpuVertex3d>() == std::mem::size_of::<flui_painting::spatial3d::Vertex3d>()
);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ShadowUniforms {
    pub(super) light_view_proj: [f32; 16],
    pub(super) model: [f32; 16],
}

const _: () = assert!(std::mem::size_of::<ShadowUniforms>() == 128);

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

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Instance3dUniforms {
    pub(super) model: [f32; 16],
    pub(super) normal_col0: [f32; 4],
    pub(super) normal_col1: [f32; 4],
    pub(super) normal_col2: [f32; 4],
    pub(super) base_color: [f32; 4],
    pub(super) pbr_params: [f32; 4],
    pub(super) emissive: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<Instance3dUniforms>() == 160);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ProjectiveCardUniforms {
    pub(super) mvp: [f32; 16],
    pub(super) card_params: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ProjectiveCardUniforms>() == 80);
