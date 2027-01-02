//! Deferred destruction and buffer harvesting for replaced scene contents
//! and versions (ADR-0304 §7).

use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use smallvec::SmallVec;

use super::super::content::{BoundaryContent, Chunk};
use super::super::id::SceneVersionId;
use super::super::pending::Contents;
use super::super::version::{SceneVersion, VersionSpares};

/// The most versions an owner keeps after replacing them, waiting for every
/// other holder to let go so their nodes can be reclaimed.
pub(super) const RETIRING: usize = 2;

/// The most emptied contents an owner keeps for the next repaint's boundaries
/// and composited-layer updates: a repaint of a few hundred boundaries writes
/// into none it allocates. Each holds at most `KEPT_STREAM_ROOM` stream and
/// `KEPT_LAYER_ROOM` layer elements and `KEPT_BLOCK_ROOM` blocks of room
/// (`content.rs`), so the pool's room is bounded by this times their sum.
pub(super) const SPARE_CONTENTS: usize = 512;

/// How many of the newest spare contents that kept only layer room a
/// composited-layer update reads for the tightest that fits: the cost of
/// finding one stays flat however many the owner holds.
pub(super) const LAYER_SPARES_READ: usize = 16;

/// The most emptied chunks an owner keeps for the next repaint's runs: a
/// repaint of a few thousand leaves writes into none it allocates.
pub(super) const SPARE_CHUNKS: usize = 4096;

/// The most commands a kept chunk holds room for: a chunk that recorded more
/// lets its buffer go, so one heavy frame does not pin its memory.
pub(super) const KEPT_CHUNK_ROOM: usize = 256;

/// What the owner stopped holding: the contents acknowledged versions
/// replaced, or a renewed lineage's version and log.
///
/// Its drop runs the destructors of what the contents hold, an annotation's
/// value among them, which is user code: a caller that holds the owner
/// borrowed hands it to an `Outbox` (ADR-0287) so those destructors run after
/// the borrow ends.
///
/// Once that borrow ends, [`Self::reclaim`] runs those destructors and keeps
/// what the owner held alone, emptied, for [`super::SceneOwner::restock`] to
/// take back (ADR-0304 §7); a plain drop lets everything go.
#[must_use = "dropping it here runs the released contents' destructors while the owner is borrowed"]
#[derive(Debug, Default)]
pub struct ReleasedContents {
    pub(super) contents: Contents,
    /// Room for every retiring version and the one an apply pushes out.
    pub(super) versions: SmallVec<[SceneVersion; RETIRING + 1]>,
    /// The owner's empty content, whose stream an emptied content takes.
    pub(super) empty: Option<Arc<BoundaryContent>>,
    /// The owner's emptied buffer, which reclaiming fills with emptied chunks.
    pub(super) chunks: Vec<Arc<Chunk>>,
    /// The owner's emptied buffer, which reclaiming fills with emptied
    /// contents.
    pub(super) spares: Vec<Arc<BoundaryContent>>,
}

impl ReleasedContents {
    /// Runs the destructors of what was released, as a drop does, and keeps
    /// the versions and contents nobody else holds, emptied, for
    /// [`super::SceneOwner::restock`]: the next applies, repainted boundaries'
    /// builders and composited-layer updates write into them instead of
    /// allocating. Call it with no borrow held.
    #[must_use = "the emptied buffers go back to the owner through `restock`"]
    pub fn reclaim(self) -> SpareStorage {
        let Self {
            contents,
            versions,
            empty,
            chunks,
            spares,
        } = self;
        let mut spare_storage = SpareStorage {
            chunks,
            contents: spares,
            ..SpareStorage::default()
        };
        // A content's destructors are a caller's, and one that panics keeps no other
        // content from being let go: the first failure goes on once all are.
        let mut failed = FirstPanic::default();
        // Versions first: a content a released version still names is held
        // alone only once that version is taken apart.
        for version in versions {
            version.harvest(&mut spare_storage.versions, &mut failed);
        }
        for mut content in contents {
            failed.contain(|| {
                let (Some(empty), Some(held)) = (empty.as_deref(), Arc::get_mut(&mut content))
                else {
                    return;
                };
                held.harvest_chunks(&mut spare_storage.chunks, SPARE_CHUNKS, KEPT_CHUNK_ROOM);
                held.scrub(empty);
                // One that kept no room saves a builder or a composited-layer
                // update nothing but its `Arc`, and would hold a slot a roomier one
                // needs.
                if held.holds_room() && spare_storage.contents.len() < SPARE_CONTENTS {
                    spare_storage.contents.push(content);
                }
            });
        }
        failed.resume();
        spare_storage
    }
}

/// What [`ReleasedContents::reclaim`] kept: emptied version records, table
/// nodes, contents and chunks that hold no value of the scene, so dropping
/// them runs no other code.
#[derive(Debug, Default)]
pub struct SpareStorage {
    pub(super) versions: VersionSpares,
    pub(super) contents: Vec<Arc<BoundaryContent>>,
    pub(super) chunks: Vec<Arc<Chunk>>,
}

/// An applied patch: the new version's id and what the owner let go of.
#[derive(Debug)]
#[non_exhaustive]
pub struct AppliedPatch {
    /// The version the patch made current.
    pub id: SceneVersionId,
    /// The version it replaced and the contents a fold of the pending log
    /// released, to drop once the owner is free.
    pub released: ReleasedContents,
}
