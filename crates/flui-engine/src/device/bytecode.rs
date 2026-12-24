//! The engine's shaders as Direct3D bytecode, compiled once and kept between runs (ADR-0519).
//!
//! wgpu compiles a shader for Direct3D 12 with FXC, which takes from tens of milliseconds to a
//! second each, and keeps nothing of it: every launch compiles every shader again. Here a stage
//! is written as the HLSL wgpu would have given the compiler ([`hlsl`]), its bytecode is found
//! by that text, and the pipeline is created from the bytecode. A stage nothing is kept of is
//! compiled by the same compiler ([`fxc`]).
//!
//! The text is the whole of what bytecode is made from, so a key never answers for another
//! shader: a new version of the engine, of naga or of wgpu writes another text, or the same one.
//! No adapter and no driver has a part in it.

#[cfg(windows)]
pub(crate) mod fxc;
pub(crate) mod hlsl;

use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use flui_foundation::sync::CrossThreadMutex;
use rustc_hash::FxHashMap;
use sha2::{Digest as _, Sha256};

use self::hlsl::{Group, Hlsl, NotWritten, ParsedStage};
use crate::device::{
    built_once::Interned,
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_device::Modules,
};

/// The longest payload written, in bytes. The engine's own shaders are a few megabytes; what an
/// application's programs add beyond this is compiled at every launch.
const MAX_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

/// How many times bytecode is saved again after a run that did not use it. A page an
/// application rarely shows keeps its shaders; those of an earlier build go.
const MAX_IDLE_RUNS: u8 = 16;

/// The bytes of an entry of a payload beside its code: its key, its idle runs and its length.
const ENTRY_HEADER_BYTES: usize = 32 + 1 + 4;

/// Compiles a stage, or says why it does not.
pub(crate) type Compiler = fn(&Hlsl) -> Result<Box<[u8]>, String>;

/// The compiler and how it is called, which what is saved is named by: bytecode of another one
/// is not read. A change of the format of a payload is told here too.
pub(crate) const COMPILED_BY: &str = "d3dcompiler_47 strict 1";

/// Compiles with the system's compiler.
#[cfg(windows)]
pub(crate) use fxc::compile;

/// Direct3D's compiler is Windows' own. Elsewhere a test sees what it would be given.
#[cfg(not(windows))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands where the system's compiler does, which refuses some"
)]
pub(crate) fn compile(hlsl: &Hlsl) -> Result<Box<[u8]>, String> {
    Ok(hlsl.source.as_bytes().into())
}

/// The SHA-256 of everything the compiler is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Key([u8; 32]);

impl Key {
    fn of(hlsl: &Hlsl) -> Self {
        let Hlsl {
            source,
            entry_point,
            profile,
        } = hlsl;
        let mut hasher = Sha256::new();
        // The last text needs no length: nothing follows it.
        for text in [profile, entry_point] {
            hasher.update((text.len() as u64).to_le_bytes());
            hasher.update(text);
        }
        hasher.update(source);
        Self(hasher.finalize().into())
    }
}

/// The bytecode of a stage.
#[derive(Debug)]
struct Code {
    bytes: Box<[u8]>,
    /// Whether a pipeline could not be created from it.
    refused: AtomicBool,
}

impl Code {
    fn new(bytes: Box<[u8]>) -> Arc<Self> {
        Arc::new(Self {
            bytes,
            refused: AtomicBool::new(false),
        })
    }

    fn is_refused(&self) -> bool {
        self.refused.load(Ordering::Relaxed)
    }
}

/// The bytecode of a pipeline's stages.
pub(super) struct Stages {
    vertex: Arc<Code>,
    fragment: Option<Arc<Code>>,
}

impl Stages {
    /// The modules a pipeline of `descriptor`'s entry points is created from. An error of
    /// `device` is its scope's or its handler's.
    #[expect(
        unsafe_code,
        reason = "wgpu takes bytecode only through an unsafe call: it hands the driver what it is given"
    )]
    pub(super) fn modules(
        &self,
        device: &wgpu::Device,
        descriptor: &PipelineDescriptor<'_>,
    ) -> Modules {
        let module = |stage: Stage<'_>, code: &Code| {
            // SAFETY: the bytes are what `Compiler` answered for this stage, in this run or, under
            // the contract of `PipelineStore::load`, in the one that saved them. They read the
            // registers wgpu's root signature gives the pipeline's layout (`hlsl::options`), and
            // Direct3D refuses a container that does not match its own checksum.
            unsafe {
                device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
                    label: Some(stage.shader.label()),
                    entry_points: Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                        name: Cow::Borrowed(stage.entry_point),
                        workgroup_size: (0, 0, 0),
                    }]),
                    dxil: Some(Cow::Borrowed(&code.bytes)),
                    ..Default::default()
                })
            }
        };
        Modules {
            vertex: module(descriptor.vertex, &self.vertex),
            fragment: descriptor
                .fragment
                .zip(self.fragment.as_deref())
                .map(|((stage, _), code)| module(stage, code)),
        }
    }
}

/// The bytecode kept of the engine's shaders. A clone names the same.
#[derive(Clone, Debug)]
pub(crate) struct Bytecode(Arc<Kept>);

#[derive(Debug)]
struct Kept {
    compiler: Compiler,
    /// What this run asked for, each compiled by one thread while the others wait. A stage the
    /// compiler refused is `None`, and is not tried again.
    used: Interned<Key, Option<Arc<Code>>>,
    /// What an earlier run left and this one has not asked for.
    left: CrossThreadMutex<FxHashMap<Key, Left>>,
    /// Whether what `unsaved_payload` last wrote, or an earlier run left, is out of date.
    unsaved: AtomicBool,
}

/// Bytecode of an earlier run, and how many runs before this one saved it without a use.
#[derive(Debug)]
struct Left {
    bytes: Box<[u8]>,
    idle_runs: u8,
}

/// A payload that does not divide into entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Malformed;

impl Bytecode {
    /// Nothing kept yet, and `compiler` for what is asked.
    pub(crate) fn empty(compiler: Compiler) -> Self {
        Self::with(compiler, FxHashMap::default())
    }

    /// What [`Self::unsaved_payload`] wrote in an earlier run.
    pub(crate) fn from_payload(compiler: Compiler, payload: &[u8]) -> Result<Self, Malformed> {
        let mut left = FxHashMap::default();
        let mut rest = payload;
        while !rest.is_empty() {
            let (key, after) = rest.split_first_chunk::<32>().ok_or(Malformed)?;
            let ([idle_runs], after) = after.split_first_chunk::<1>().ok_or(Malformed)?;
            let (len, after) = after.split_first_chunk::<4>().ok_or(Malformed)?;
            let len = usize::try_from(u32::from_le_bytes(*len)).map_err(|_| Malformed)?;
            let (bytes, after) = after.split_at_checked(len).ok_or(Malformed)?;
            left.insert(
                Key(*key),
                Left {
                    bytes: bytes.into(),
                    idle_runs: *idle_runs,
                },
            );
            rest = after;
        }
        Ok(Self::with(compiler, left))
    }

    fn with(compiler: Compiler, left: FxHashMap<Key, Left>) -> Self {
        Self(Arc::new(Kept {
            compiler,
            used: Interned::default(),
            left: CrossThreadMutex::new(left),
            unsaved: AtomicBool::new(false),
        }))
    }

    /// The bytecode of the stages of a pipeline of `descriptor` that binds `groups`; `None` where
    /// the compiler refuses one of them, or a pipeline could not be created from it before.
    pub(super) fn stages(
        &self,
        groups: &[Group],
        descriptor: &PipelineDescriptor<'_>,
    ) -> Result<Option<Stages>, NotWritten> {
        let multisampled = descriptor.multisample.count > 1;
        let vertex_shader = descriptor.vertex.shader.parsed()?;
        let vertex = ParsedStage {
            parsed: &vertex_shader,
            stage: descriptor.vertex,
        };
        let fragment_shader = descriptor
            .fragment
            .map(|(stage, _)| Ok((stage.shader.parsed()?, stage)))
            .transpose()?;
        let fragment = fragment_shader.as_ref().map(|(parsed, stage)| ParsedStage {
            parsed,
            stage: *stage,
        });
        let vertex = hlsl::vertex(groups, vertex, fragment, multisampled)?;
        let fragment = fragment
            .map(|fragment| hlsl::fragment(groups, fragment, multisampled))
            .transpose()?;
        let vertex = self.code(&vertex);
        let fragment = fragment.map(|hlsl| self.code(&hlsl));
        Ok(match (vertex, fragment) {
            (Some(vertex), None) => Some(Stages {
                vertex,
                fragment: None,
            }),
            (Some(vertex), Some(Some(fragment))) => Some(Stages {
                vertex,
                fragment: Some(fragment),
            }),
            (None, _) | (_, Some(None)) => None,
        })
    }

    /// The bytecode of `hlsl`: what an earlier run or this one kept, or compiled now. `None`
    /// where the compiler refuses it or a pipeline could not be created from it.
    fn code(&self, hlsl: &Hlsl) -> Option<Arc<Code>> {
        let kept = &*self.0;
        let key = Key::of(hlsl);
        let mut compiled = false;
        let (code, _) = kept.used.get_or_build(key, || {
            let left = kept.left.lock().remove(&key);
            if let Some(left) = left {
                return Some(Code::new(left.bytes));
            }
            match (kept.compiler)(hlsl) {
                Ok(bytes) => {
                    compiled = true;
                    Some(Code::new(bytes))
                }
                Err(reason) => {
                    tracing::warn!(
                        %reason,
                        profile = %hlsl.profile,
                        entry_point = %hlsl.entry_point,
                        "a shader was not compiled ahead of wgpu"
                    );
                    None
                }
            }
        });
        if compiled {
            // Once `used` has it: a save on another thread that sees this finds the code there.
            kept.unsaved.store(true, Ordering::Release);
        }
        code.filter(|code| !code.is_refused())
    }

    /// What an earlier run left, and `compiler` for the rest.
    #[cfg(all(test, feature = "testing", windows))]
    pub(crate) fn compiled_by(&self, compiler: Compiler) -> Self {
        Self::with(compiler, std::mem::take(&mut *self.0.left.lock()))
    }

    /// Whether the bytecode of `hlsl`, which there is, has to be compiled to be had.
    #[cfg(all(test, feature = "testing", not(windows)))]
    pub(crate) fn compiles(&self, hlsl: &Hlsl) -> bool {
        let before = self.0.unsaved.swap(false, Ordering::Relaxed);
        assert!(self.code(hlsl).is_some());
        // What was set before is set again, and what this call set is the answer.
        self.0.unsaved.fetch_or(before, Ordering::Relaxed)
    }

    /// Has no pipeline created from `stages` again, in this run or a later one.
    pub(super) fn refuse(&self, stages: &Stages) {
        for code in [Some(&stages.vertex), stages.fragment.as_ref()]
            .into_iter()
            .flatten()
        {
            code.refused.store(true, Ordering::Relaxed);
        }
        self.0.unsaved.store(true, Ordering::Release);
    }

    /// What to save for the next run, where what is saved no longer is that: this run compiled
    /// something since the last call, or bytecode was refused. What the run used comes first,
    /// then what earlier runs left, the latest used first, as far as [`MAX_PAYLOAD_BYTES`] goes.
    pub(crate) fn unsaved_payload(&self) -> Option<Vec<u8>> {
        let kept = &*self.0;
        if !kept.unsaved.swap(false, Ordering::Acquire) {
            return None;
        }
        let mut used: Vec<_> = kept
            .used
            .built()
            .into_iter()
            .filter_map(|(key, code)| Some((key, code.filter(|code| !code.is_refused())?)))
            .collect();
        used.sort_unstable_by_key(|(key, _)| *key);
        let mut payload = Payload::default();
        for (key, code) in &used {
            payload.push(*key, 0, &code.bytes);
        }
        let left = kept.left.lock();
        let mut idle: Vec<_> = left
            .iter()
            .map(|(key, left)| (left.idle_runs.saturating_add(1), *key, &*left.bytes))
            .filter(|(idle_runs, ..)| *idle_runs <= MAX_IDLE_RUNS)
            .collect();
        idle.sort_unstable_by_key(|(idle_runs, key, _)| (*idle_runs, *key));
        for (idle_runs, key, bytes) in idle {
            payload.push(key, idle_runs, bytes);
        }
        drop(left);
        Some(payload.0)
    }
}

/// Entries one after another, each its key, its idle runs, its length as `u32` little-endian
/// and its code.
#[derive(Default)]
struct Payload(Vec<u8>);

impl Payload {
    /// Adds an entry, where it fits.
    fn push(&mut self, key: Key, idle_runs: u8, bytes: &[u8]) {
        let Ok(len) = u32::try_from(bytes.len()) else {
            return;
        };
        if self.0.len() + ENTRY_HEADER_BYTES + bytes.len() > MAX_PAYLOAD_BYTES {
            return;
        }
        self.0.extend_from_slice(&key.0);
        self.0.push(idle_runs);
        self.0.extend_from_slice(&len.to_le_bytes());
        self.0.extend_from_slice(bytes);
    }
}

#[cfg(test)]
mod tests;
