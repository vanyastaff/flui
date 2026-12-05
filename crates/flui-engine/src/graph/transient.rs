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
    physical: Vec<PooledTexture>,
    virtual_to_physical: Vec<Option<usize>>,
}

impl TransientBindings {
    /// Materialize single-sample transient textures for `schedule` from `pool`.
    #[allow(
        dead_code,
        reason = "invoked by multi-pass filter and 3D graph executors in P1 and P2"
    )]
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

        // Record the descriptor of each unique physical slot.
        let mut slot_descs = vec![None; slot_count];
        for interval in &schedule.transients {
            let GraphTextureKind::Transient(desc) = textures[interval.texture.0 as usize].kind
            else {
                continue;
            };
            if desc.sample_count == 1 {
                slot_descs[interval.physical_slot] = Some(desc);
                self.virtual_to_physical[interval.texture.0 as usize] =
                    Some(interval.physical_slot);
            }
        }

        for desc in slot_descs.into_iter().flatten() {
            self.physical
                .push(pool.acquire(desc.width, desc.height, desc.format));
        }
    }

    /// Number of physical `PooledTexture`s acquired for the current schedule.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn physical_count(&self) -> usize {
        self.physical.len()
    }

    /// Resolve a transient [`GraphTextureId`] to its physical [`PooledTexture`].
    #[allow(
        dead_code,
        reason = "consumed by multi-pass graph executors in P1 and P2"
    )]
    pub(crate) fn get(&self, id: GraphTextureId) -> Option<&PooledTexture> {
        let slot = (*self.virtual_to_physical.get(id.0 as usize)?)?;
        self.physical.get(slot)
    }

    /// Return all acquired physical textures back to `TexturePool`.
    pub(crate) fn release(&mut self) {
        self.physical.clear();
        self.virtual_to_physical.clear();
    }
}
