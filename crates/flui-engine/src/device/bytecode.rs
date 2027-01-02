//! The engine's shaders as Direct3D bytecode, compiled once and kept between runs (ADR-0519).
//!
//! wgpu compiles a shader for Direct3D 12 with FXC, which takes from tens of milliseconds to a
//! second each, and keeps nothing of it: every launch compiles every shader again. Here a stage
//! is written as the HLSL wgpu would have given the compiler ([`hlsl`]), its bytecode is found
//! by that text, and the pipeline is created from the bytecode. The engine's own shaders are
//! compiled ahead and built into it ([`shipped`]); what is neither there nor kept is compiled by
//! the same compiler ([`fxc`]).
//!
//! The text is the whole of what bytecode is made from, so a key never answers for another
//! shader: a new version of the engine, of naga or of wgpu writes another text, or the same one.
//! No adapter and no driver has a part in it.

#[cfg(windows)]
pub(crate) mod fxc;
pub(crate) mod hlsl;
pub(crate) mod shipped;

use flui_foundation::ShortSort as _;
use std::{
    borrow::Cow,
    hash::Hasher as _,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use flui_foundation::sync::CrossThreadMutex;
use rustc_hash::FxHashMap;
use siphasher::sip128::{Hasher128 as _, SipHasher24};

use self::{
    hlsl::{Group, Hlsl, NotWritten, ParsedStage},
    shipped::ShippedBytecode,
};
use crate::device::{
    built_once::{InternTable, ObjectOrigin},
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_device::Modules,
};

/// The longest payload written, in bytes, over twenty times the engine's own shaders. What does
/// not fit beside the rest is compiled at every launch.
const MAX_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

/// How many times bytecode is saved again by a run that did not use it. A page an application
/// rarely shows keeps its shaders; those of an earlier build go.
const MAX_IDLE_RUNS: u8 = 16;

/// The bytes of an entry of a payload beside its code: its key, its idle runs and its length.
const ENTRY_HEADER_BYTES: usize = Key::BYTES + 1 + 4;

/// A compiler of stages. A clone names the same.
#[derive(Clone)]
pub(crate) struct Compiler {
    name: Arc<str>,
    compile: Arc<Compile>,
}

/// Answers with a stage's bytecode, or with why it has none.
type Compile = dyn Fn(&Hlsl) -> Result<Box<[u8]>, String> + Send + Sync;

impl Compiler {
    /// `compile`, whose bytecode is saved under `name`. The name tells it from every compiler that
    /// answers a stage with other bytecode, one of another version or flags included.
    pub(crate) fn new(
        name: &str,
        compile: impl Fn(&Hlsl) -> Result<Box<[u8]>, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            compile: Arc::new(compile),
        }
    }

    /// The compiler of the system; `None` on one that has none.
    #[cfg(windows)]
    pub(crate) fn of_system() -> Option<Self> {
        fxc::of_system()
    }

    /// Direct3D's compiler is Windows' own. Elsewhere a test sees what it would be given.
    #[cfg(not(windows))]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "it stands where the system's compiler does, which may be missing"
    )]
    pub(crate) fn of_system() -> Option<Self> {
        Some(Self::new("the text itself", |hlsl| {
            Ok(hlsl.source.as_bytes().into())
        }))
    }

    /// The bytecode of `hlsl`, for the table the engine ships.
    #[cfg(all(test, feature = "testing", windows))]
    pub(crate) fn compile(&self, hlsl: &Hlsl) -> Result<Box<[u8]>, String> {
        (self.compile)(hlsl)
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

impl std::fmt::Debug for Compiler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Compiler").field(&self.name).finish()
    }
}

/// Why a pipeline of a device that takes bytecode was left to wgpu to compile.
#[derive(Clone, Debug, thiserror::Error)]
pub(crate) enum LeftToWgpu {
    #[error("a shader has no HLSL of the engine's: {0}")]
    NotWritten(#[from] NotWritten),
    #[error("a shader was not compiled: {0}")]
    NotCompiled(Arc<str>),
    /// The device took the text of a pipeline whose bytecode it had refused.
    #[error("the device refused the bytecode of a shader: {0}")]
    Refused(Arc<str>),
}

/// A hash of everything the compiler is given: 128 bits, so that no two stages of any number an
/// application has share one. It does not hold against texts made to collide, and need not: who
/// writes the texts writes what they draw, and who writes the storage writes the bytecode itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Key([u8; Self::BYTES]);

impl Key {
    const BYTES: usize = 16;

    fn of(hlsl: &Hlsl) -> Self {
        let Hlsl {
            source,
            entry_point,
            profile,
        } = hlsl;
        let mut hasher = SipHasher24::new();
        // The last text needs no length: nothing follows it.
        for text in [profile, entry_point] {
            hasher.write(&(text.len() as u64).to_le_bytes());
            hasher.write(text.as_bytes());
        }
        hasher.write(source.as_bytes());
        Self(hasher.finish128().as_bytes())
    }
}

/// The bytecode of a stage.
#[derive(Debug)]
struct Code {
    bytes: Box<[u8]>,
    /// Why no pipeline is created from it any more.
    refused: OnceLock<Arc<str>>,
}

impl Code {
    fn new(bytes: Box<[u8]>) -> Arc<Self> {
        Arc::new(Self {
            bytes,
            refused: OnceLock::new(),
        })
    }

    fn is_refused(&self) -> bool {
        self.refused.get().is_some()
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
        clippy::disallowed_methods,
        reason = "ADR-0519 §3: the one site that hands wgpu bytecode, which is an unsafe call"
    )]
    pub(super) fn modules(
        &self,
        device: &wgpu::Device,
        descriptor: &PipelineDescriptor<'_>,
    ) -> Modules {
        let module = |stage: Stage<'_>, code: &Code| {
            // SAFETY: the bytes are bytecode of this stage's text: what `Compiler` answered in this
            // run or, under the contract of `PipelineStore::load`, in the one that saved them, or
            // what the same test that checks `shipped.bin` had Direct3D's compiler answer, found
            // by the key of the text (ADR-0646). They read the registers wgpu's root signature
            // gives the pipeline's layout (`hlsl::options`), and Direct3D refuses a container that
            // does not match its own checksum.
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

/// The bytecode there is of a device's stages. A clone names the same.
#[derive(Clone, Debug)]
pub(crate) struct Bytecode {
    /// What is built into the engine, and is never saved.
    shipped: Arc<ShippedBytecode>,
    run: Arc<StageBytecodeCache>,
}

/// What is kept between runs, of stages the engine ships no bytecode of.
///
/// A stage is in one of the two tables, and stays there: `stored_bytecodes` where an earlier run
/// compiled it, `compiled` where this one did.
#[derive(Debug)]
struct StageBytecodeCache {
    compiler: Compiler,
    stored_bytecodes: CrossThreadMutex<FxHashMap<Key, StoredBytecode>>,
    /// Each compiled by one thread while the others wait; one the compiler refused is not tried
    /// again.
    compiled: InternTable<Key, Result<Arc<Code>, Arc<str>>>,
    /// Whether the stored payload is out of date.
    unsaved: AtomicBool,
}

/// Bytecode of an earlier run.
#[derive(Debug)]
struct StoredBytecode {
    code: Arc<Code>,
    /// How many runs up to the one that saved it passed it by.
    idle_runs: u8,
    now: InThisRun,
}

/// What this run has done with bytecode of an earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InThisRun {
    Nothing,
    /// It saved the bytecode as passed by once more.
    SavedAsIdle,
    Used,
}

/// A payload that does not divide into entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MalformedPayload;

impl Bytecode {
    /// Nothing kept yet, and `compiler` for what is asked.
    pub(crate) fn empty(compiler: Compiler) -> Self {
        Self::with(compiler, FxHashMap::default())
    }

    /// What [`Self::unsaved_payload`] wrote in an earlier run with `compiler`.
    pub(crate) fn from_payload(
        compiler: Compiler,
        payload: &[u8],
    ) -> Result<Self, MalformedPayload> {
        let mut stored_bytecodes = FxHashMap::default();
        let mut rest = payload;
        while !rest.is_empty() {
            let (key, after) = rest
                .split_first_chunk::<{ Key::BYTES }>()
                .ok_or(MalformedPayload)?;
            let ([idle_runs], after) = after.split_first_chunk::<1>().ok_or(MalformedPayload)?;
            let (len, after) = after.split_first_chunk::<4>().ok_or(MalformedPayload)?;
            let len = usize::try_from(u32::from_le_bytes(*len)).map_err(|_| MalformedPayload)?;
            let (bytes, after) = after.split_at_checked(len).ok_or(MalformedPayload)?;
            if bytes.is_empty() {
                return Err(MalformedPayload);
            }
            stored_bytecodes.insert(
                Key(*key),
                StoredBytecode {
                    code: Code::new(bytes.into()),
                    idle_runs: *idle_runs,
                    now: InThisRun::Nothing,
                },
            );
            rest = after;
        }
        Ok(Self::with(compiler, stored_bytecodes))
    }

    fn with(compiler: Compiler, stored_bytecodes: FxHashMap<Key, StoredBytecode>) -> Self {
        let run = StageBytecodeCache {
            compiler,
            stored_bytecodes: CrossThreadMutex::new(stored_bytecodes),
            compiled: InternTable::default(),
            unsaved: AtomicBool::new(false),
        };
        Self {
            shipped: Arc::default(),
            run: Arc::new(run),
        }
    }

    /// The same with `shipped` asked before what is kept between runs.
    #[cfg(any(windows, test))]
    pub(crate) fn shipping(self, shipped: ShippedBytecode) -> Self {
        Self {
            shipped: Arc::new(shipped),
            ..self
        }
    }

    /// Lets go of what only the creation of a pipeline reads, and is had again at once.
    pub(super) fn forget_inflated(&self) {
        self.shipped.forget_inflated();
    }

    /// What the bytecode is saved under ([`Compiler::name`]).
    pub(crate) fn compiler_name(&self) -> &str {
        self.run.compiler.name()
    }

    /// The bytecode of the stages of a pipeline of `descriptor` that binds `groups`.
    pub(super) fn stages(
        &self,
        groups: &[Group<'_>],
        descriptor: &PipelineDescriptor<'_>,
    ) -> Result<Stages, LeftToWgpu> {
        let multisampled = descriptor.multisample.count > 1;
        let vertex_shader = descriptor.vertex.shader.parsed_shader()?;
        let vertex = ParsedStage {
            parsed_shader: &vertex_shader,
            stage: descriptor.vertex,
        };
        let fragment_shader = descriptor
            .fragment
            .map(|(stage, _)| Ok::<_, NotWritten>((stage.shader.parsed_shader()?, stage)))
            .transpose()?;
        let fragment = fragment_shader.as_ref().map(|(parsed, stage)| ParsedStage {
            parsed_shader: parsed,
            stage: *stage,
        });
        let vertex = hlsl::vertex(groups, vertex, fragment, multisampled)?;
        let fragment = fragment
            .map(|fragment| hlsl::fragment(groups, fragment, multisampled))
            .transpose()?;
        let vertex = self.code(&vertex);
        let fragment = fragment.map(|hlsl| self.code(&hlsl)).transpose();
        Ok(Stages {
            vertex: vertex?,
            fragment: fragment?,
        })
    }

    /// The bytecode of `hlsl`: what the engine ships, what an earlier run or this one kept, or
    /// compiled now.
    fn code(&self, hlsl: &Hlsl) -> Result<Arc<Code>, LeftToWgpu> {
        let key = Key::of(hlsl);
        let code = match self.shipped.code(key).or_else(|| self.left(key)) {
            Some(code) => code,
            None => self.compiled(key, hlsl).map_err(LeftToWgpu::NotCompiled)?,
        };
        match code.refused.get() {
            Some(reason) => Err(LeftToWgpu::Refused(Arc::clone(reason))),
            None => Ok(code),
        }
    }

    /// The bytecode an earlier run left of the stage of `key`, which this run uses from now on.
    fn left(&self, key: Key) -> Option<Arc<Code>> {
        let mut table = self.run.stored_bytecodes.lock();
        let stored_bytecode = table.get_mut(&key)?;
        let before = std::mem::replace(&mut stored_bytecode.now, InThisRun::Used);
        let code = Arc::clone(&stored_bytecode.code);
        drop(table);
        if before == InThisRun::SavedAsIdle {
            self.save_again();
        }
        Some(code)
    }

    /// The bytecode of `hlsl`, whose key is `key`, compiled the first time this run asks.
    fn compiled(&self, key: Key, hlsl: &Hlsl) -> Result<Arc<Code>, Arc<str>> {
        let kept = &*self.run;
        let (code, object_origin) = kept.compiled.get_or_build(key, || {
            (kept.compiler.compile)(hlsl)
                .map(Code::new)
                .map_err(Arc::from)
        });
        if object_origin == ObjectOrigin::Built && code.is_ok() {
            // Once the table has it: a save on another thread that sees this finds the code there.
            self.save_again();
        }
        code
    }

    /// What is shipped and what an earlier run left, and `compiler` for the rest.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compiled_by(&self, compiler: Compiler) -> Self {
        Self {
            shipped: Arc::clone(&self.shipped),
            ..Self::with(
                compiler,
                std::mem::take(&mut *self.run.stored_bytecodes.lock()),
            )
        }
    }

    /// Whether the bytecode of `hlsl`, which there is, has to be compiled to be had.
    #[cfg(all(test, feature = "testing", not(windows)))]
    pub(crate) fn compiles(&self, hlsl: &Hlsl) -> bool {
        let before = self.run.compiled.built().len();
        assert!(self.code(hlsl).is_ok());
        self.run.compiled.built().len() > before
    }

    /// Has no pipeline created from `stages` again in this run, for `reason`, nor in a later one where
    /// they are kept between runs. What the engine ships is offered to the device at each launch.
    pub(super) fn refuse(&self, stages: &Stages, reason: &Arc<str>) {
        for code in [Some(&stages.vertex), stages.fragment.as_ref()]
            .into_iter()
            .flatten()
        {
            // The first reason stays.
            let _ = code.refused.set(Arc::clone(reason));
        }
        self.save_again();
    }

    /// Has the next [`Self::unsaved_payload`] answer, whatever was saved before.
    pub(crate) fn save_again(&self) {
        self.run.unsaved.store(true, Ordering::Release);
    }

    /// What to save for the next run, where what is saved no longer is that: since the last call
    /// this run compiled something, used what it had saved as passed by, or had bytecode refused.
    /// What the run used comes first, then what earlier runs left, the latest used first, as far
    /// as [`MAX_PAYLOAD_BYTES`] goes.
    pub(crate) fn unsaved_payload(&self) -> Option<Vec<u8>> {
        let kept = &*self.run;
        if !kept.unsaved.swap(false, Ordering::Acquire) {
            return None;
        }
        let mut entries: Vec<_> = kept
            .compiled
            .built()
            .into_iter()
            .filter_map(|(key, code)| Some((0, key, code.ok()?)))
            .collect();
        let mut table = kept.stored_bytecodes.lock();
        entries.extend(table.iter_mut().map(|(key, stored_bytecode)| {
            let idle_runs = if stored_bytecode.now == InThisRun::Used {
                0
            } else {
                stored_bytecode.now = InThisRun::SavedAsIdle;
                stored_bytecode.idle_runs.saturating_add(1)
            };
            (idle_runs, *key, Arc::clone(&stored_bytecode.code))
        }));
        drop(table);
        entries.retain(|(idle_runs, _, code)| *idle_runs <= MAX_IDLE_RUNS && !code.is_refused());
        entries.sort_short_by_key(|(idle_runs, key, _)| (*idle_runs, *key));
        let mut payload = Payload::default();
        for (idle_runs, key, code) in &entries {
            payload.push(*key, *idle_runs, &code.bytes);
        }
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
