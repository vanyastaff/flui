//! A stage of a pipeline as the HLSL wgpu would compile it from.
//!
//! The register of every binding is wgpu's choice: `wgpu_hal::dx12` assigns them as it makes a
//! pipeline's root signature, and bytecode that reads another register draws with another
//! resource. [`options`] assigns them by the same rules, for the bindings the engine declares.
//! A test on Direct3D compares the text made here with the text wgpu makes for each pipeline of
//! the engine (`gpu_context::bytecode_tests`), so an update of wgpu that changes a rule fails there.

use flui_foundation::ShortSort as _;
use std::sync::Arc;

use wgpu::naga::{
    Module, ResourceBinding, ShaderStage,
    back::{PipelineConstants, hlsl, pipeline_constants::process_overrides},
    front::wgsl,
    valid::{Capabilities, ModuleInfo, ValidationFlags, Validator},
};

use crate::device::pipeline_descriptor::Stage;

/// The shader model FXC compiles to, the newest it knows and the one wgpu asks it for.
const SHADER_MODEL: hlsl::ShaderModel = hlsl::ShaderModel::V5_1;

/// Why a stage has no HLSL: what naga said of it.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct NotWritten(Arc<str>);

impl NotWritten {
    fn because(reason: &impl ToString) -> Self {
        Self(reason.to_string().into())
    }
}

/// A shader read and checked by naga, from which the HLSL of each of its stages is written.
#[derive(Debug)]
pub(crate) struct ParsedShader {
    module: Module,
    info: ModuleInfo,
}

impl ParsedShader {
    /// Reads `wgsl`. What the device can do is not asked here: a shader it refuses fails as a
    /// pipeline, and wgpu is then given the text and says why.
    pub(crate) fn read(wgsl: &str) -> Result<Self, NotWritten> {
        let mut options = wgsl::Options::new();
        options.capabilities = Capabilities::all();
        let module = wgsl::Frontend::new_with_options(options)
            .parse(wgsl)
            .map_err(|error| NotWritten::because(&error.emit_to_string(wgsl)))?;
        let info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .map_err(|error| NotWritten::because(&error.as_inner()))?;
        Ok(Self { module, info })
    }
}

/// What one group of a pipeline's layout binds; `None` for a group it leaves out.
pub(crate) type Group<'a> = Option<&'a [wgpu::BindGroupLayoutEntry]>;

/// One stage as the compiler takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hlsl {
    pub(crate) source: String,
    pub(crate) entry_point: String,
    /// The compiler's profile, as `ps_5_1`.
    pub(crate) profile: String,
}

/// A stage of a pipeline and what naga read of its shader.
#[derive(Clone, Copy)]
pub(crate) struct ParsedStage<'a> {
    pub(crate) parsed_shader: &'a ParsedShader,
    pub(crate) stage: Stage<'a>,
}

/// The HLSL of the vertex stage of a pipeline that binds `groups`. It leaves out what `fragment`, the
/// stage it is linked with, does not read.
pub(crate) fn vertex(
    groups: &[Group<'_>],
    vertex: ParsedStage<'_>,
    fragment: Option<ParsedStage<'_>>,
    multisampled: bool,
) -> Result<Hlsl, NotWritten> {
    let reader = fragment
        .map(|fragment| {
            hlsl::FragmentEntryPoint::new(
                &fragment.parsed_shader.module,
                fragment.stage.entry_point,
            )
            .ok_or_else(|| NotWritten::because(&"the shader has no such fragment stage"))
        })
        .transpose()?;
    write(
        groups,
        vertex,
        ShaderStage::Vertex,
        reader.as_ref(),
        multisampled,
    )
}

/// The HLSL of the fragment stage of a pipeline that binds `groups`.
pub(crate) fn fragment(
    groups: &[Group<'_>],
    fragment: ParsedStage<'_>,
    multisampled: bool,
) -> Result<Hlsl, NotWritten> {
    write(groups, fragment, ShaderStage::Fragment, None, multisampled)
}

fn write(
    groups: &[Group<'_>],
    ParsedStage {
        parsed_shader,
        stage,
    }: ParsedStage<'_>,
    kind: ShaderStage,
    reader: Option<&hlsl::FragmentEntryPoint<'_>>,
    multisampled: bool,
) -> Result<Hlsl, NotWritten> {
    let constants = stage
        .constants
        .iter()
        .map(|(name, value)| ((*name).to_owned(), *value))
        .collect();
    let (module, info) = process_overrides(
        &parsed_shader.module,
        &parsed_shader.info,
        Some((kind, stage.entry_point)),
        &constants,
    )
    .map_err(|error| NotWritten::because(&error))?;
    // wgpu applies the overrides twice: wgpu-core gives them their values as it checks the stage,
    // and hands wgpu-hal a module that still lists them, which is then compacted without the
    // expressions the first turn folded. The names of the text are numbered after that.
    let (module, info) = process_overrides(
        &module,
        &info,
        Some((kind, stage.entry_point)),
        &PipelineConstants::default(),
    )
    .map_err(|error| NotWritten::because(&error))?;
    let mut source = String::new();
    let mut written = hlsl::Writer::new(
        &mut source,
        &options(groups)?,
        &hlsl::PipelineOptions {
            entry_point: Some((kind, stage.entry_point.to_owned())),
            multisampled,
        },
    )
    .write(&module, &info, reader)
    .map_err(|error| NotWritten::because(&error))?;
    let entry_point = written
        .entry_point_names
        .pop()
        .ok_or_else(|| NotWritten::because(&"naga wrote no entry point"))?
        .map_err(|error| NotWritten::because(&error))?;
    Ok(Hlsl {
        source,
        entry_point,
        profile: format!(
            "{}_{}",
            hlsl::shader_stage_to_hlsl_str(kind),
            SHADER_MODEL.to_str()
        ),
    })
}

/// The register comparison samplers start at, after as many of the others as Direct3D has places
/// for in a heap of samplers.
const COMPARISON_SAMPLERS: u32 = 2048;

/// How the HLSL of a pipeline that binds `groups` is written: the register of each binding, and
/// the checks wgpu has naga write into a shader whose text it was given.
fn options(groups: &[Group<'_>]) -> Result<hlsl::Options, NotWritten> {
    let mut options = hlsl::Options {
        shader_model: SHADER_MODEL,
        // A binding the layout lacks is an error and no register of naga's own choice.
        fake_missing_bindings: false,
        // One heap of samplers, seen from two runs of registers.
        sampler_heap_target: hlsl::SamplerHeapBindTargets {
            standard_samplers: hlsl::BindTarget::default(),
            comparison_samplers: hlsl::BindTarget {
                register: COMPARISON_SAMPLERS,
                ..hlsl::BindTarget::default()
            },
        },
        ..hlsl::Options::default()
    };
    // Registers are counted by kind, across every group.
    let mut constant_buffers = hlsl::BindTarget::default();
    let mut textures = hlsl::BindTarget::default();
    for (group, layout) in (0_u32..).zip(groups) {
        let mut entries = layout
            .iter()
            .flat_map(|entries| entries.iter())
            .map(|entry| Ok((entry.binding, Register::of(entry)?)))
            .collect::<Result<Vec<_>, NotWritten>>()?;
        entries.sort_short_by_key(|(binding, _)| *binding);
        let mut bind = |binding, target| {
            options
                .binding_map
                .insert(ResourceBinding { group, binding }, target);
        };
        let of = |register| {
            entries
                .iter()
                .filter(move |(_, kind)| *kind == register)
                .map(|(binding, _)| *binding)
        };
        for binding in of(Register::ConstantBuffer) {
            bind(binding, constant_buffers);
            constant_buffers.register += 1;
        }
        for binding in of(Register::Texture) {
            bind(binding, textures);
            textures.register += 1;
        }
        // A sampler is an index in a buffer the group has one of, which follows its textures.
        let samplers = (0..).zip(of(Register::Sampler)).map(|(index, binding)| {
            bind(
                binding,
                hlsl::BindTarget {
                    space: u8::MAX,
                    register: index,
                    ..hlsl::BindTarget::default()
                },
            );
        });
        if samplers.count() > 0 {
            options
                .sampler_buffer_binding_map
                .insert(hlsl::SamplerIndexBufferKey { group }, textures);
            textures.register += 1;
        }
        for binding in of(Register::RootConstantBuffer) {
            bind(
                binding,
                hlsl::BindTarget {
                    restrict_indexing: true,
                    ..constant_buffers
                },
            );
            constant_buffers.register += 1;
        }
    }
    // The buffer wgpu passes the first vertex and the first instance of a draw in, which every
    // pipeline has.
    options.special_constants_binding = Some(constant_buffers);
    Ok(options)
}

/// What a binding takes a register as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Register {
    ConstantBuffer,
    /// A uniform buffer bound at an offset of the draw's: a parameter of the root signature,
    /// numbered after the group's other buffers.
    RootConstantBuffer,
    Texture,
    Sampler,
}

impl Register {
    /// No pipeline of the engine binds anything else. One that did would shift the registers
    /// after it, so its shaders are left to wgpu.
    fn of(entry: &wgpu::BindGroupLayoutEntry) -> Result<Self, NotWritten> {
        match (entry.ty, entry.count) {
            (
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset,
                    ..
                },
                None,
            ) => Ok(if has_dynamic_offset {
                Self::RootConstantBuffer
            } else {
                Self::ConstantBuffer
            }),
            (wgpu::BindingType::Texture { .. }, None) => Ok(Self::Texture),
            (wgpu::BindingType::Sampler(_), None) => Ok(Self::Sampler),
            (ty, count) => Err(NotWritten::because(&format_args!(
                "binding {} is {ty:?} times {count:?}, whose register is not known",
                entry.binding
            ))),
        }
    }
}
