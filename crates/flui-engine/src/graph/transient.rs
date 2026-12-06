//! Physical transient texture binding over `TexturePool` using compiled liveness slots.

use crate::resources::texture_pool::{PooledTexture, TexturePool};

use super::{
    compile::CompiledSchedule,
    node::{GraphTextureId, GraphTextureKind, GraphTextureNode},
};

/// Acquires the minimal aliased set of physical `PooledTexture`s for a compiled
/// [`CompiledSchedule`] and maps each virtual [`GraphTextureId`] to its physical slot.
#[derive(Default, Debug)]
pub(crate) struct TransientBindings {
    physical: Vec<Option<PooledTexture>>,
    virtual_to_physical: Vec<Option<usize>>,
}

impl TransientBindings {
    /// Materialize single-sample color transient textures for `schedule` from `pool`.
    pub(crate) fn materialize(
        &mut self,
        textures: &[GraphTextureNode],
        schedule: &CompiledSchedule,
        pool: &mut TexturePool,
    ) {
        self.release();
        self.virtual_to_physical.resize(textures.len(), None);

        let slot_count = schedule
            .transients
            .iter()
            .map(|interval| interval.physical_slot + 1)
            .max()
            .unwrap_or(0);
        if slot_count == 0 {
            return;
        }

        // Record the descriptor of each physical slot without compacting indices so
        // `physical[slot]` aligns 1:1 with `interval.physical_slot` even when MSAA
        // or depth transients are backed outside `TexturePool`.
        let mut slot_descs = vec![None; slot_count];
        for interval in &schedule.transients {
            let GraphTextureKind::Transient(desc) = textures[interval.texture.0 as usize].kind
            else {
                continue;
            };
            let is_poolable_color =
                desc.sample_count == 1 && !desc.format.is_depth_stencil_format();
            if is_poolable_color {
                slot_descs[interval.physical_slot] = Some(desc);
                self.virtual_to_physical[interval.texture.0 as usize] =
                    Some(interval.physical_slot);
            }
        }

        self.physical.reserve(slot_count);
        for maybe_desc in slot_descs {
            self.physical
                .push(maybe_desc.map(|desc| pool.acquire(desc.width, desc.height, desc.format)));
        }
    }

    /// Number of physical `PooledTexture`s acquired for the current schedule.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn physical_count(&self) -> usize {
        self.physical.iter().filter(|slot| slot.is_some()).count()
    }

    /// Resolve a transient [`GraphTextureId`] to its physical [`PooledTexture`].
    pub(crate) fn get(&self, id: GraphTextureId) -> Option<&PooledTexture> {
        let slot = (*self.virtual_to_physical.get(id.0 as usize)?)?;
        self.physical.get(slot)?.as_ref()
    }

    /// Return all acquired physical textures back to `TexturePool`.
    pub(crate) fn release(&mut self) {
        self.physical.clear();
        self.virtual_to_physical.clear();
    }
}
