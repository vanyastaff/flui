//! Per-slot external texture upload, staging-flush panic containment, and
//! [`FramePainter`] registry lending for [`GpuContext`].

use flui_foundation::panic::FirstPanic;
use flui_layer::TextureUpdates;

use crate::{
    error::Result,
    executor::SlotId,
    gpu_context::{GpuContext, not_attached},
    painter::FramePainter,
    resources::external_textures::ExternalTextureRegistry,
};

impl GpuContext {
    /// Has `slot` import its surfaces through `importer` in place of the
    /// platform's import, for a test on a device no producer shares memory
    /// with.
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn import_surfaces_through(
        &mut self,
        slot: SlotId,
        importer: crate::resources::external_textures::import::SurfaceImporter,
    ) {
        self.slots
            .get_mut(slot)
            .expect("BUG: the test imports through a slot it attached")
            .textures =
            Some(crate::resources::external_textures::KeptTextures::importing_through(importer));
    }

    /// Apply `updates` to `slot`'s external textures.
    ///
    /// # Errors
    /// [`Error::InvalidRenderTarget`](crate::error::Error::InvalidRenderTarget)
    /// for a slot that is not attached; the first frame no texture of the
    /// device can hold, the others still applied.
    pub(crate) fn apply_slot_textures(
        &mut self,
        slot: SlotId,
        updates: TextureUpdates,
    ) -> Result<()> {
        let _engine = self.domain.enter();
        let Some(record) = self.slots.get_mut(slot) else {
            return Err(not_attached());
        };
        // A slot that never drew a texture keeps nothing for a retirement.
        if updates.frames.is_empty() && updates.surfaces.is_empty() && record.textures.is_none() {
            return Ok(());
        }
        // A list that panicked as it drew one is recorded again, on whichever slot draws these.
        for (id, drawing) in self.slots.iter_mut() {
            if id == slot || drawing.textures_of == Some(slot) {
                drawing.poisoned.textures_changed();
            }
        }
        let Some(record) = self.slots.get_mut(slot) else {
            return Err(not_attached());
        };
        record
            .textures
            .get_or_insert_default()
            .apply(&self.domain, updates)
    }

    /// Put `slot`'s external textures on the current device before its frame
    /// takes the painter, flushing any partial staging writes if an upload
    /// panics, and hand any bounds newly registered textures owed this slot to
    /// its damage tracker (ADR-0463 §3).
    pub(super) fn prepare_textures(&mut self, slot: SlotId, size: (u32, u32)) -> bool {
        let Some(kept) = self.slots.textures_mut(slot) else {
            return false;
        };
        #[cfg(test)]
        if let Some(fault) = self.faults.take_upload_fault() {
            kept.refuse_next_upload(fault);
        }
        #[cfg(test)]
        let upload_panics = self.faults.take_upload_panic();
        let domain = &self.domain;
        let mut caught = FirstPanic::new();
        let wrote = caught.contain(|| {
            let wrote = kept.prepare(domain);
            #[cfg(test)]
            assert!(!upload_panics, "injected panic after a slot's uploads");
            wrote
        });
        if wrote.is_none() {
            let _flushed = caught.contain(|| self.flush_texture_writes());
            caught.resume();
        }
        let wrote = wrote.unwrap_or(true);
        let owed = self
            .slots
            .textures_mut(slot)
            .map_or_else(Vec::new, |kept| kept.drain_owed_damage(slot));
        if !owed.is_empty()
            && let Some(record) = self.slots.get_mut(slot)
        {
            record.target.mark_owed_pixel_rects(&owed, size);
        }
        #[cfg(test)]
        {
            self.faults.texture_writes += usize::from(wrote);
        }
        wrote
    }

    /// Run frame setup following [`Self::prepare_textures`], flushing pending
    /// texture writes before resuming if setup panics.
    pub(super) fn after_uploads<T>(
        &mut self,
        wrote: bool,
        setup: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let mut caught = FirstPanic::new();
        let made = caught.contain(|| setup(&mut *self));
        if let Some(made) = made {
            return made;
        }
        if wrote {
            let _flushed = caught.contain(|| self.flush_texture_writes());
        }
        caught.resume();
        unreachable!("BUG: a contained call that did not return holds its panic")
    }

    /// Submit texture writes a frame made and did not submit so `write_texture`
    /// staging memory is retired promptly.
    pub(super) fn flush_texture_writes(&self) {
        let flushed = self
            .domain
            .prepare(Vec::new(), Vec::new())
            .and_then(|prepared| self.domain.submit(prepared));
        #[cfg(test)]
        self.faults
            .texture_flushes
            .set(self.faults.texture_flushes.get() + 1);
        drop(flushed);
    }

    /// Lend `slot`'s external textures to `painter` for the slot's frame,
    /// handing back the painter's own registry for [`Self::take_back_textures`].
    pub(super) fn lend_textures(
        &mut self,
        slot: SlotId,
        painter: &mut FramePainter,
    ) -> Option<ExternalTextureRegistry> {
        let mut lent = self.slots.textures_mut(slot)?.lend(&self.domain);
        painter.swap_external_textures(&mut lent);
        Some(lent)
    }

    /// Take `slot`'s external textures back from `painter`, restoring the
    /// painter's own registry from [`Self::lend_textures`]. If `slot` had no
    /// registry of its own yet and left out an unregistered texture, moves
    /// those owed bounds onto `slot` so registering that id later damages its
    /// tracker (ADR-0463 §3).
    pub(super) fn take_back_textures(
        &mut self,
        slot: SlotId,
        painter: &mut FramePainter,
        own: Option<ExternalTextureRegistry>,
    ) {
        painter.set_active_slot(None);
        if let Some(mut registry) = own {
            painter.swap_external_textures(&mut registry);
            if let Some(kept) = self.slots.textures_mut(slot) {
                kept.take_back(registry);
            }
            return;
        }
        let owed = painter.take_slot_owed_textures(Some(slot));
        if !owed.is_empty()
            && let owner = self.slots.texture_owner(slot)
            && let Some(record) = self.slots.get_mut(owner)
        {
            record
                .textures
                .get_or_insert_default()
                .set_owed_bounds(slot, owed);
        }
    }
}
