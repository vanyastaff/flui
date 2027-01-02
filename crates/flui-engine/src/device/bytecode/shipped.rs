//! The bytecode of the engine's own shaders that is built into it, so that an application's first
//! launch compiles none of them (ADR-0646).
//!
//! `shipped.bin` holds it, each stage under the key a context asks for it by. A key names the whole
//! text of a stage, so a table that is out of date answers for fewer stages and never for a wrong
//! one; the compiler does the rest. `every_shader_of_the_engine_is_shipped_as_bytecode` tells that
//! it is out of date, and `tools/shipped-bytecode.sh` writes it again.
//!
//! The file is blocks one after another. A block is its number of stages, the length of its
//! compressed bytes, then each stage's key and length, all numbers `u32` little-endian, and then
//! one zlib stream of the stages' code. A block is inflated as the first of its stages is asked
//! for, and the stages a first frame is likely to draw with have blocks of their own.

use std::{borrow::Cow, sync::Arc};

use flui_foundation::sync::CrossThreadMutex;
use rustc_hash::FxHashMap;

use super::{Code, Key};

/// The table of this version of the engine.
#[cfg(any(windows, all(test, feature = "testing")))]
static OF_THE_ENGINE: &[u8] = include_bytes!("shipped.bin");

/// Bytecode built into the engine, by the key of its stage.
#[derive(Debug, Default)]
pub(crate) struct ShippedBytecode {
    blocks: Vec<Block>,
    /// The block of a stage and its place there.
    places: FxHashMap<Key, (usize, usize)>,
}

#[derive(Debug)]
struct Block {
    compressed: Cow<'static, [u8]>,
    /// The length of each stage's code, in the order of the stream.
    lengths: Vec<usize>,
    /// The code of each stage, from the first ask until [`ShippedBytecode::forget_inflated`].
    inflated: CrossThreadMutex<Option<Box<[Arc<Code>]>>>,
}

impl ShippedBytecode {
    #[cfg(any(windows, all(test, feature = "testing")))]
    pub(crate) fn of_the_engine() -> Self {
        Self::from_bytes(OF_THE_ENGINE).unwrap_or_else(|| {
            tracing::warn!("BUG: the bytecode built into the engine is malformed");
            Self::default()
        })
    }

    /// The table in `bytes`; `None` where they do not divide into blocks.
    fn from_bytes(bytes: &'static [u8]) -> Option<Self> {
        let mut table = Self::default();
        let mut rest = bytes;
        while !rest.is_empty() {
            let stages = take_length(&mut rest)?;
            let compressed = take_length(&mut rest)?;
            let mut lengths = Vec::new();
            for place in 0..stages {
                let (key, after) = rest.split_first_chunk::<{ Key::BYTES }>()?;
                rest = after;
                lengths.push(take_length(&mut rest)?);
                table.places.insert(Key(*key), (table.blocks.len(), place));
            }
            let (compressed, after) = rest.split_at_checked(compressed)?;
            rest = after;
            table.blocks.push(Block {
                compressed: Cow::Borrowed(compressed),
                lengths,
                inflated: CrossThreadMutex::new(None),
            });
        }
        Some(table)
    }

    /// The bytecode of the stage of `key`, where the engine ships it.
    pub(super) fn code(&self, key: Key) -> Option<Arc<Code>> {
        let &(block, place) = self.places.get(&key)?;
        let block = self.blocks.get(block)?;
        // Who asks for a stage of a block that is being inflated waits for it: a fraction of a
        // millisecond.
        let mut inflated = block.inflated.lock();
        if inflated.is_none() {
            *inflated = block.inflate();
        }
        inflated.as_ref()?.get(place).map(Arc::clone)
    }

    /// Lets go of what was inflated, which the next ask inflates again. A block stays with a stage the
    /// device refused, or one that a pipeline is being created from and may still be refused.
    pub(super) fn forget_inflated(&self) {
        for block in &self.blocks {
            let mut inflated = block.inflated.lock();
            let is_in_use = |codes: &[Arc<Code>]| {
                codes
                    .iter()
                    .any(|code| code.is_refused() || Arc::strong_count(code) > 1)
            };
            if inflated.as_deref().is_some_and(|codes| !is_in_use(codes)) {
                *inflated = None;
            }
        }
    }
}

impl Block {
    /// The code of each stage; `None` where the stream is not as long as they are.
    fn inflate(&self) -> Option<Box<[Arc<Code>]>> {
        let (bytes, _) = yazi::decompress(&self.compressed, yazi::Format::Zlib).ok()?;
        let mut rest = &*bytes;
        let mut codes = Vec::with_capacity(self.lengths.len());
        for length in &self.lengths {
            let (code, after) = rest.split_at_checked(*length)?;
            codes.push(Code::new(code.into()));
            rest = after;
        }
        rest.is_empty().then(|| codes.into())
    }
}

fn take_length(rest: &mut &[u8]) -> Option<usize> {
    let (length, after) = rest.split_first_chunk::<4>()?;
    *rest = after;
    usize::try_from(u32::from_le_bytes(*length)).ok()
}

/// Writing the table, and what its tests ask of it.
#[cfg(test)]
pub(crate) mod testing {
    use super::{Key, ShippedBytecode};
    use crate::device::bytecode::hlsl::Hlsl;

    /// A stage and its bytecode.
    type CompiledStage = (Hlsl, Box<[u8]>);

    /// The code a block holds at most, unless one stage has more. A larger one compresses little
    /// better (128 KiB: 304 KB for the whole table, one block: 286 KB) and takes longer to inflate.
    const BLOCK_BYTES: usize = 128 * 1024;

    impl ShippedBytecode {
        /// The table of `stages` and their code, those of each group in blocks of their own.
        pub(crate) fn write(groups: &[Vec<CompiledStage>]) -> Vec<u8> {
            let mut table = Vec::new();
            for group in groups {
                let mut rest = &group[..];
                while !rest.is_empty() {
                    let mut bytes = 0;
                    let fits = rest.iter().take_while(|(_, code)| {
                        bytes += code.len();
                        bytes <= BLOCK_BYTES
                    });
                    let (block, after) = rest.split_at(fits.count().max(1));
                    write_block(&mut table, block);
                    rest = after;
                }
            }
            table
        }

        /// As the engine reads its own.
        pub(crate) fn read(table: Vec<u8>) -> Self {
            Self::from_bytes(table.leak()).expect("a whole table")
        }

        #[cfg(feature = "testing")]
        pub(crate) fn len(&self) -> usize {
            self.places.len()
        }

        /// The code of `hlsl`, where it is shipped.
        #[cfg(feature = "testing")]
        pub(crate) fn code_of(&self, hlsl: &Hlsl) -> Option<Vec<u8>> {
            Some(self.code(Key::of(hlsl))?.bytes.to_vec())
        }

        /// How many blocks are inflated now.
        pub(crate) fn inflated(&self) -> usize {
            let is_inflated = |block: &&super::Block| block.inflated.lock().is_some();
            self.blocks.iter().filter(is_inflated).count()
        }
    }

    fn write_block(table: &mut Vec<u8>, stages: &[CompiledStage]) {
        let code: Vec<u8> = stages
            .iter()
            .flat_map(|(_, code)| code.iter().copied())
            .collect();
        let compressed = yazi::compress(
            &code,
            yazi::Format::Zlib,
            yazi::CompressionLevel::Specific(10),
        )
        .expect("memory takes what is written");
        let length = |bytes: usize| u32::try_from(bytes).expect("a short block").to_le_bytes();
        table.extend(length(stages.len()));
        table.extend(length(compressed.len()));
        for (hlsl, code) in stages {
            table.extend(Key::of(hlsl).0);
            table.extend(length(code.len()));
        }
        table.extend(compressed);
    }
}
