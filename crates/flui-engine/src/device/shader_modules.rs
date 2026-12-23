//! The shader modules of one device, each compiled once (ADR-0456 §5).

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use flui_foundation::sync::CrossThreadMutex;
use rustc_hash::FxHashMap;

/// The shader modules compiled on one device, found by their WGSL.
///
/// Parsing and validating a source costs about as much as creating four pipelines, the driver's
/// part apart, and one source serves many: every blend mode, sample count, depth mode and target
/// format of a primitive. A clone names the same modules, so the context's worker, its
/// frames and the sets of every format find what any of them compiled.
///
/// A module stays until [`Self::forget`]. That keeps no more than the pipelines do: wgpu holds
/// a pipeline's modules, each with its parsed source, for as long as the pipeline lives. The
/// engine's own sources go here; an application's program, which can be unregistered, keeps
/// its module with its pipelines.
#[derive(Clone, Debug, Default)]
pub(crate) struct ShaderModules {
    compiled: Arc<CrossThreadMutex<Compiled>>,
}

#[derive(Debug, Default)]
struct Compiled {
    modules: FxHashMap<Cow<'static, str>, Arc<OnceLock<wgpu::ShaderModule>>>,
    /// How many modules were created.
    #[cfg(all(test, feature = "testing"))]
    created: usize,
}

impl ShaderModules {
    /// The module of `wgsl`, compiled on `device` under `label` the first time it is asked
    /// for. `device` must be the one every other module here was compiled on.
    ///
    /// A thread waits for a source another thread is compiling and for no other: the lock is
    /// held for the lookup alone. Where that compilation panics, the thread that waited
    /// compiles the source itself.
    pub(crate) fn module(
        &self,
        device: &wgpu::Device,
        label: &str,
        wgsl: Cow<'static, str>,
    ) -> wgpu::ShaderModule {
        let module = Arc::clone(
            self.compiled
                .lock()
                .modules
                .entry(wgsl.clone())
                .or_default(),
        );
        module
            .get_or_init(|| {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0456 §5: the one site that compiles the engine's own shaders"
                )]
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(wgsl),
                });
                #[cfg(all(test, feature = "testing"))]
                {
                    self.compiled.lock().created += 1;
                }
                module
            })
            .clone()
    }

    /// Lets every module go; the next pipeline of a source compiles it again, and a pipeline
    /// already created keeps its own. A frame out of memory calls it: a module the device had
    /// no memory for is invalid, and kept here it would fail every later pipeline of its
    /// source.
    pub(crate) fn forget(&self) {
        let modules = std::mem::take(&mut self.compiled.lock().modules);
        drop(modules);
    }

    /// How many modules were created on the device.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn created(&self) -> usize {
        self.compiled.lock().created
    }

    /// The sources that have a module.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn texts(&self) -> rustc_hash::FxHashSet<Cow<'static, str>> {
        self.compiled.lock().modules.keys().cloned().collect()
    }

    /// How many sources have a module.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn sources(&self) -> usize {
        self.compiled.lock().modules.len()
    }

    /// Whether `wgsl` has a module.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn holds(&self, wgsl: &str) -> bool {
        self.compiled.lock().modules.contains_key(wgsl)
    }
}
