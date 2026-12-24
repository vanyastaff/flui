//! The shader modules of one device, each compiled once (ADR-0456 §5).

use std::borrow::Cow;

use crate::device::built_once::Interned;

/// The shader modules compiled on one device, found by their WGSL.
///
/// Parsing and validating a source costs about as much as creating four pipelines, the driver's
/// part apart, and one source serves many: every blend mode, sample count, depth mode and target
/// format of a primitive. A clone names the same modules, so the warm-up's threads, the frames
/// and the sets of every format find what any of them compiled.
///
/// A module stays as long as the table it is in, which keeps no more than the pipelines do: wgpu
/// holds a pipeline's modules, each with its parsed source, for as long as the pipeline lives.
/// The engine's own sources go here; an application's program, which can be unregistered, keeps
/// its module with its pipelines.
#[derive(Clone, Debug, Default)]
pub(crate) struct ShaderModules {
    compiled: Interned<Cow<'static, str>, wgpu::ShaderModule>,
    /// How many modules were created.
    #[cfg(all(test, feature = "testing"))]
    created: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl ShaderModules {
    /// The module of `wgsl`, compiled on `device` under `label` the first time it is asked
    /// for. `device` must be the one every other module here was compiled on.
    ///
    /// A thread waits for a source another thread is compiling and for no other.
    pub(crate) fn module(
        &self,
        device: &wgpu::Device,
        label: &str,
        wgsl: Cow<'static, str>,
    ) -> wgpu::ShaderModule {
        let (module, _) = self.compiled.get_or_build(wgsl.clone(), || {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0456 §5: the one site that compiles the engine's own shaders"
            )]
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(wgsl),
            });
            #[cfg(all(test, feature = "testing"))]
            self.created
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            module
        });
        module
    }

    /// Lets every module go; the next pipeline of a source compiles it again, and a pipeline
    /// already created keeps its own.
    pub(super) fn forget(&self) {
        self.compiled.forget();
    }

    /// How many modules were created on the device.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn created(&self) -> usize {
        self.created.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The sources that have a module.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn texts(&self) -> rustc_hash::FxHashSet<Cow<'static, str>> {
        self.compiled.keys().into_iter().collect()
    }

    /// How many sources have a module.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn sources(&self) -> usize {
        self.compiled.keys().len()
    }

    /// Whether `wgsl` has a module.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn holds(&self, wgsl: &str) -> bool {
        self.compiled.keys().iter().any(|held| held == wgsl)
    }
}
