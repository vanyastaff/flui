//! Physical transient texture binding over `TexturePool` using compiled liveness slots.

use crate::resources::texture_pool::{PooledTexture, TexturePool};

use super::{
    compile::Schedule,
    node::{TextureBacking, TextureHandle, TextureNode, TransientTextureDesc},
};

/// Acquires the minimal aliased set of physical `PooledTexture`s for a compiled
/// [`Schedule`] and maps each virtual [`TextureHandle`] to its physical slot.
#[derive(Default, Debug)]
pub(crate) struct TransientBindings {
    physical: Vec<Option<PooledTexture>>,
    virtual_to_physical: Vec<Option<usize>>,
    slot_descs: Vec<Option<TransientTextureDesc>>,
}

impl TransientBindings {
    /// Materialize single-sample color transient textures for `schedule` from `pool`.
    pub(crate) fn materialize(
        &mut self,
        textures: &[TextureNode],
        schedule: &Schedule,
        pool: &mut TexturePool,
    ) {
        self.release(pool);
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

        // Retain `slot_descs` across frames so warm materialization allocates zero heap bytes.
        // `compile_graph` rejects reads of unwritten transients (`CompileError::UnwrittenTransient`),
        // so every transient materialized here is written and cleared at `interval.first_step`
        // before any later pass samples its pooled slot.
        self.slot_descs.clear();
        self.slot_descs.resize(slot_count, None);
        for interval in &schedule.transients {
            let TextureBacking::Transient(desc) = textures[interval.texture.0 as usize].kind else {
                unreachable!("BUG: only transient textures enter schedule.transients");
            };
            debug_assert!(
                schedule
                    .passes
                    .get(interval.first_step)
                    .is_some_and(|first_pass| {
                        first_pass.color_attachments.iter().any(|att| {
                            att.target == interval.texture
                                || att.resolve_target == Some(interval.texture)
                        }) || first_pass
                            .depth_attachment
                            .is_some_and(|att| att.target == interval.texture)
                    }),
                "BUG: a materialized transient's first scheduled touch writes it"
            );
            let is_poolable_color =
                desc.sample_count == 1 && !desc.format.is_depth_stencil_format();
            if is_poolable_color {
                self.slot_descs[interval.physical_slot] = Some(desc);
                self.virtual_to_physical[interval.texture.0 as usize] =
                    Some(interval.physical_slot);
            }
        }

        self.physical.reserve(slot_count);
        for &maybe_desc in &self.slot_descs {
            self.physical
                .push(maybe_desc.map(|desc| pool.acquire(desc.width, desc.height, desc.format)));
        }
    }

    /// Number of physical `PooledTexture`s acquired for the current schedule.
    #[cfg(feature = "testing")]
    pub(crate) fn physical_count(&self) -> usize {
        self.physical.iter().filter(|slot| slot.is_some()).count()
    }

    /// Holds `texture` as a physical texture of the current schedule, as a
    /// filter pass that unwound before its release leaves it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn hold(&mut self, texture: PooledTexture) {
        self.physical.push(Some(texture));
    }

    /// Resolve a transient [`TextureHandle`] to its physical [`PooledTexture`].
    pub(crate) fn get(&self, id: TextureHandle) -> Option<&PooledTexture> {
        let slot = (*self.virtual_to_physical.get(id.0 as usize)?)?;
        self.physical.get(slot)?.as_ref()
    }

    /// Return all acquired physical textures back to `pool`.
    pub(crate) fn release(&mut self, pool: &mut TexturePool) {
        for tex in self.physical.drain(..).flatten() {
            pool.release(tex);
        }
        self.virtual_to_physical.clear();
        self.slot_descs.clear();
    }
}
