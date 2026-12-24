//! The slots' scene image caches and the ledger that counts them (ADR-0473 §2).
//!
//! Each slot keeps the images of its still 3D scenes in its [`SlotRecord`]. A draw or a
//! memory pass of the painter lends it every slot's cache, so the ledger's one order
//! measures, ages and evicts them with the painter's own holders, and takes them back
//! after, on every exit. With no painter, after a frame that faulted or unwound, the
//! ledger that painter left reads the caches in place, so the count and a pressure
//! notice reach them either way.
//!
//! [`SlotRecord`]: super::SlotRecord

use flui_foundation::EngineMemory;
use flui_foundation::memory::MemoryPressureLevel;
use flui_foundation::panic::FirstPanic;
use smallvec::SmallVec;

use super::{GpuContext, SlotTable};
use crate::{
    executor::SlotId,
    painter::FramePainter,
    replay::scene3d::{SceneImageCache, UnlentCaches},
    resources::memory::{
        MemoryClass, MemoryHolder, MemoryLedger, evict_class, evict_under_pressure,
    },
};

/// Lends every slot's cache to `painter`; the cache of `drawing` is the one its frame
/// looks up.
pub(super) fn lend(slots: &mut SlotTable, painter: &mut FramePainter, drawing: Option<SlotId>) {
    let holder = painter.scene_images_mut();
    for (id, record) in slots.iter_mut() {
        holder.lend(
            id,
            std::mem::take(&mut record.scene_images),
            drawing == Some(id),
        );
    }
}

/// Takes back what [`lend`] lent. A cache whose slot detached meanwhile retires
/// through the painter's ledger.
pub(super) fn take_back(slots: &mut SlotTable, painter: &mut FramePainter) {
    let lent: SmallVec<[(SlotId, SceneImageCache); 4]> =
        painter.scene_images_mut().take_back().collect();
    for (id, cache) in lent {
        match slots.get_mut(id) {
            Some(record) => record.scene_images = cache,
            None => painter.scene_images_mut().drop_detached(cache),
        }
    }
}

impl GpuContext {
    /// Runs `pass` on the painter with every slot's cache lent to it; `None` without
    /// a painter. A panic in `pass` resumes once the caches are back with their slots.
    pub(super) fn with_scene_images<R>(
        &mut self,
        pass: impl FnOnce(&mut FramePainter) -> R,
    ) -> Option<R> {
        let Self { painter, slots, .. } = self;
        let painter = painter.as_deref_mut()?;
        lend(slots, painter, None);
        let mut caught = FirstPanic::new();
        let done = caught.contain(|| pass(painter));
        take_back(slots, painter);
        caught.resume();
        done
    }

    /// The engine's memory read from the ledger a torn painter left, with every
    /// slot's cache read in place; `None` while a painter exists or before a
    /// device's first painter, when no slot keeps an image.
    pub(super) fn unlent_memory(&mut self) -> Option<EngineMemory> {
        self.with_unlent_scene_images(|ledger, caches| ledger.measure(&mut [caches]))
    }

    /// Gives back what `level` takes of the slots' caches while no painter holds them,
    /// as [`FramePainter::reclaim`] takes it of a lent cache: under
    /// [`Critical`](MemoryPressureLevel::Critical) every kept image, under
    /// [`Moderate`](MemoryPressureLevel::Moderate) the oldest down to half the
    /// budget.
    pub(super) fn reclaim_unlent_scene_images(&mut self, level: MemoryPressureLevel) {
        let _released = self.with_unlent_scene_images(|ledger, caches| {
            let holders: &mut [&mut dyn MemoryHolder] = &mut [caches];
            if level == MemoryPressureLevel::Moderate {
                let half = ledger.budget() / 2;
                let _ = evict_under_pressure(ledger, holders, half);
            } else {
                let _ = evict_class(ledger, holders, MemoryClass::Cache);
            }
            // What went retires on the ledger until the work that may read it ends.
            let _ = ledger.measure(holders);
        });
    }

    /// The cache of a slot that detached while no painter holds the caches: what it
    /// held retires on the ledger a torn painter left.
    pub(super) fn retire_unlent_cache(&mut self, cache: SceneImageCache) {
        match self.kept_memory.as_mut() {
            Some(ledger) => cache.retire_on(ledger),
            None => drop(cache),
        }
    }

    fn with_unlent_scene_images<R>(
        &mut self,
        pass: impl FnOnce(&mut MemoryLedger, &mut UnlentCaches<'_>) -> R,
    ) -> Option<R> {
        if self.painter.is_some() {
            return None;
        }
        let Self {
            kept_memory, slots, ..
        } = self;
        let ledger = kept_memory.as_mut()?;
        let mut caches: UnlentCaches<'_> = slots
            .iter_mut()
            .map(|(_, record)| &mut record.scene_images)
            .collect();
        Some(pass(ledger, &mut caches))
    }

    /// The scene images `slot` keeps.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn kept_scene_images(&self, slot: SlotId) -> usize {
        self.slots
            .get(slot)
            .map_or(0, |record| record.scene_images.len())
    }

    /// The 3D passes the painter prepared so far; none before a painter exists.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn scene3d_passes_prepared(&mut self) -> u64 {
        self.painter.as_mut().map_or(0, |painter| {
            painter.replay_resources().scene3d().passes_prepared()
        })
    }
}
