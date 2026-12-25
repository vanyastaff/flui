//! The vertex of tessellated geometry: a device-pixel position, a colour and a
//! texture coordinate, uploaded as bytes through `bytemuck`.
//!
//! `record/tessellator.rs` fills it and the shape pipelines read it. A
//! rectangle, a rounded shape and an image are instances instead
//! (`record/instancing.rs`).

use bytemuck::{Pod, Zeroable};

/// Generic vertex for rendering
///
/// Used for general-purpose rendering with position, color, and texture
/// coordinates.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable)]
pub(crate) struct Vertex {
    /// Position in device pixels
    pub position: [f32; 2],

    /// RGBA color (0.0 - 1.0)
    pub color: [f32; 4],

    /// Texture coordinates (UV)
    pub tex_coord: [f32; 2],
}

impl Vertex {
    /// Create a new vertex
    #[must_use]
    pub(crate) fn new(position: [f32; 2], color: [f32; 4], tex_coord: [f32; 2]) -> Self {
        Self {
            position,
            color,
            tex_coord,
        }
    }

    /// Whether the position is a finite point: an infinite or `NaN` coordinate is
    /// rasterized as garbage, so such a vertex never reaches a vertex buffer.
    #[must_use]
    pub(crate) fn has_finite_position(&self) -> bool {
        self.position.iter().all(|c| c.is_finite())
    }

    /// Get the vertex buffer layout descriptor
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                // Position
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                // Color
                wgpu::VertexAttribute {
                    offset: std::mem::size_of::<[f32; 2]>() as wgpu::BufferAddress,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // Texture coordinates
                wgpu::VertexAttribute {
                    offset: (std::mem::size_of::<[f32; 2]>() + std::mem::size_of::<[f32; 4]>())
                        as wgpu::BufferAddress,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
            ],
        }
    }
}
