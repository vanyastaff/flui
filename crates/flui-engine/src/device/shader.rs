//! The shaders of one device, each compiled the first time a pipeline is created from it
//! (ADR-0456 §5).

use std::{
    borrow::Cow,
    hash::{Hash, Hasher},
    sync::Arc,
};

#[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
use crate::device::bytecode::hlsl::{NotWritten, ParsedShader};
use crate::{
    device::built_once::{BuiltOnce, InternTable, ObjectOrigin},
    shaders::ShaderText,
};

/// A shader of one device: its WGSL, and the module wgpu compiled it to, once a pipeline needed
/// one.
///
/// A clone names the same shader, and a shader is equal to itself alone, so a pipeline is found
/// by its shader without a comparison of texts.
#[derive(Clone, Debug)]
pub(crate) struct Shader(Arc<CompiledShader>);

/// Where the WGSL of a shader is.
#[derive(Debug)]
enum Text {
    /// Linked into every application, its pieces apart.
    Engine(ShaderText),
    /// An application's program between the host's prefix and suffix.
    Program(Box<str>),
}

#[derive(Debug)]
struct CompiledShader {
    label: Box<str>,
    text: Text,
    module: BuiltOnce<wgpu::ShaderModule>,
    /// What naga read of the text, where a stage of it was asked for as bytecode.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    parsed_shader: BuiltOnce<Result<Arc<ParsedShader>, NotWritten>>,
}

impl PartialEq for Shader {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Shader {}

impl Hash for Shader {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl Shader {
    /// An application's program of `wgsl`, which goes with whoever holds it. The engine's own
    /// shaders come from [`Shaders::shader`].
    pub(crate) fn of_program(label: &str, wgsl: String) -> Self {
        Self::new(label, Text::Program(wgsl.into()))
    }

    /// The shader of `text`, which is not compiled yet.
    fn new(label: &str, text: Text) -> Self {
        Self(Arc::new(CompiledShader {
            label: label.into(),
            text,
            module: BuiltOnce::default(),
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            parsed_shader: BuiltOnce::default(),
        }))
    }

    /// What wgpu's messages call it.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(super) fn label(&self) -> &str {
        &self.0.label
    }

    /// The text. One of the engine's own is joined anew each time, so it is asked for where it is
    /// read: by wgpu, or by naga for bytecode.
    pub(crate) fn wgsl(&self) -> Cow<'_, str> {
        match &self.0.text {
            Text::Engine(text) => text.wgsl(),
            Text::Program(wgsl) => Cow::Borrowed(wgsl),
        }
    }

    /// What naga reads of the text, once for every stage and pipeline.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(super) fn parsed_shader(&self) -> Result<Arc<ParsedShader>, NotWritten> {
        let (parsed_shader, _) = self
            .0
            .parsed_shader
            .get_or_build(|| ParsedShader::read(&self.wgsl()).map(Arc::new));
        parsed_shader
    }

    /// Lets go of what naga read, some 0.3 MiB: a stage asked for after that reads it again.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn forget_parsed(&self) {
        self.0.parsed_shader.forget();
    }

    /// Whether what naga read is there.
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn is_parsed(&self) -> bool {
        self.0.parsed_shader.get().is_some()
    }

    /// The module of the shader on `device`, the one it is a shader of, and how it was found:
    /// compiled the first time any thread asks. One the device refused is compiled again by the
    /// next that asks.
    pub(crate) fn module(&self, device: &wgpu::Device) -> (wgpu::ShaderModule, ObjectOrigin) {
        self.0.module.get_or_build(|| {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0456 §5: the one site that compiles a shader"
            )]
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(&self.0.label),
                source: wgpu::ShaderSource::Wgsl(self.wgsl()),
            })
        })
    }
}

/// The engine's own shaders on one device, each found by its text, so that every painter,
/// format and thread compiles it once. A clone names the same table.
#[derive(Clone, Debug, Default)]
pub(crate) struct Shaders {
    by_text: InternTable<ShaderText, Shader>,
}

impl Shaders {
    /// The shader of `text`, called `label` by whoever asks for it first.
    pub(crate) fn shader(&self, label: &str, text: ShaderText) -> Shader {
        let (shader, _) = self
            .by_text
            .get_or_build(text, || Shader::new(label, Text::Engine(text)));
        shader
    }

    /// The shaders asked for so far.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn asked_for(&self) -> impl Iterator<Item = Shader> {
        self.by_text.built().into_iter().map(|(_, shader)| shader)
    }

    /// Lets every shader go. One a pipeline description still names stays with it.
    pub(super) fn forget(&self) {
        self.by_text.forget();
    }
}
