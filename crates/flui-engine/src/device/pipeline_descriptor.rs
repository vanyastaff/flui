//! What a render pipeline of the engine is described with ([`PipelineDevice::render_pipeline`]).
//!
//! [`PipelineDevice::render_pipeline`]: crate::device::pipeline_device::PipelineDevice::render_pipeline

use crate::device::shader::Shader;

/// A render pipeline, its layout apart, which [`PipelineLayout`] is.
///
/// It names its shaders and not modules of wgpu's, so that whoever creates the pipeline chooses
/// what of them is compiled, and when. What no pipeline of the engine sets (several views, the
/// mesh stages) has no field here.
///
/// [`PipelineLayout`]: crate::device::pipeline_table::PipelineLayout
#[derive(Clone, Debug)]
pub(crate) struct PipelineDescriptor<'a> {
    pub(crate) label: &'a str,
    pub(crate) vertex: Stage<'a>,
    /// The vertex buffers `vertex` reads, by slot.
    pub(crate) buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    /// The fragment stage and the targets it writes; `None` for a pass of depth alone.
    pub(crate) fragment: Option<(Stage<'a>, &'a [Option<wgpu::ColorTargetState>])>,
    pub(crate) primitive: wgpu::PrimitiveState,
    pub(crate) depth_stencil: Option<wgpu::DepthStencilState>,
    pub(crate) multisample: wgpu::MultisampleState,
}

/// An entry point of a shader, and the overrides it is compiled with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stage<'a> {
    pub(crate) shader: &'a Shader,
    pub(crate) entry_point: &'a str,
    pub(crate) constants: &'a [(&'a str, f64)],
}

impl<'a> Stage<'a> {
    /// `entry_point` of `shader`, whose overrides keep their defaults.
    pub(crate) const fn new(shader: &'a Shader, entry_point: &'a str) -> Self {
        Self {
            shader,
            entry_point,
            constants: &[],
        }
    }

    /// The stage with `constants` for its overrides.
    pub(crate) const fn with_constants(self, constants: &'a [(&'a str, f64)]) -> Self {
        Self { constants, ..self }
    }

    /// The options wgpu compiles the stage with.
    pub(crate) fn options(self) -> wgpu::PipelineCompilationOptions<'a> {
        wgpu::PipelineCompilationOptions {
            constants: self.constants,
            ..Default::default()
        }
    }
}
