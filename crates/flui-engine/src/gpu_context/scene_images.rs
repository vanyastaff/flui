//! The slots' scene images, lent to the painter the windows share (ADR-0473 §2).
//!
//! Each slot keeps the images of its still 3D scenes in its [`SlotRecord`]. A draw or a
//! memory pass of the painter lends it every slot's cache, so the ledger's one order
//! measures, ages and evicts them with the painter's own holders, and takes them back
//! after, on every exit.
//!
//! [`SlotRecord`]: super::SlotRecord

use flui_foundation::panic::FirstPanic;
use smallvec::SmallVec;

use super::{GpuContext, SlotTable};
use crate::{executor::SlotId, painter::FramePainter, scene3d::SceneImages};

/// Lends every slot's scene images to `painter`; the cache of `drawing` is the one
/// its frame looks up.
pub(super) fn lend_scene_images(
    slots: &mut SlotTable,
    painter: &mut FramePainter,
    drawing: Option<SlotId>,
) {
    let caches = painter.scene_images_mut();
    for (id, record) in slots.iter_mut() {
        caches.lend(
            id,
            std::mem::take(&mut record.scene_images),
            drawing == Some(id),
        );
    }
}

/// Takes back what [`lend_scene_images`] lent. A cache whose slot detached
/// meanwhile retires through the painter's ledger.
pub(super) fn take_back_scene_images(slots: &mut SlotTable, painter: &mut FramePainter) {
    let lent: SmallVec<[(SlotId, SceneImages); 4]> =
        painter.scene_images_mut().take_back().collect();
    for (id, images) in lent {
        match slots.get_mut(id) {
            Some(record) => record.scene_images = images,
            None => painter.scene_images_mut().drop_detached(images),
        }
    }
}

impl GpuContext {
    /// Runs `pass` on the painter with every slot's scene images lent to it;
    /// `None` without a painter. A panic in `pass` resumes once the images
    /// are back with their slots.
    pub(super) fn with_scene_images<R>(
        &mut self,
        pass: impl FnOnce(&mut FramePainter) -> R,
    ) -> Option<R> {
        let Self { painter, slots, .. } = self;
        let painter = painter.as_deref_mut()?;
        lend_scene_images(slots, painter, None);
        let mut caught = FirstPanic::new();
        let done = caught.contain(|| pass(painter));
        take_back_scene_images(slots, painter);
        caught.resume();
        done
    }

    /// The scene images `slot` keeps.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn kept_scene_images(&self, slot: SlotId) -> usize {
        self.slots
            .get(slot)
            .map_or(0, |record| record.scene_images.len())
    }
}
