//! Slot table and device-rebuild refusal tracking for [`crate::GpuContext`].
//!
//! Each slot renders into either a readback [`OffscreenSlot`] or a windowed
//! [`WindowSlot`], indexed by the [`SlotId`] minted by its owner.

use crate::error::{EngineError, EngineResult};
use crate::raster_executor::SlotId;
use crate::surface::slot::WindowSlot;

/// An offscreen slot: a texture the executor reads back.
pub(crate) struct OffscreenSlot {
    /// `None` after a device rebuild that could not make it at the slot's
    /// size: the slot renders nothing until a resize makes one.
    pub(crate) texture: Option<wgpu::Texture>,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) size: (u32, u32),
}

impl OffscreenSlot {
    /// The slot's target.
    ///
    /// # Errors
    /// [`EngineError::InvalidTargetSize`] while the device has no target of
    /// the slot's size (a rebuilt device with a smaller limit).
    pub(crate) fn target(&self) -> EngineResult<&wgpu::Texture> {
        self.texture.as_ref().ok_or(EngineError::InvalidTargetSize {
            width: self.size.0,
            height: self.size.1,
        })
    }
}

/// What one slot renders into.
pub(crate) enum SurfaceSlot {
    Offscreen(OffscreenSlot),
    Window(Box<WindowSlot>),
}

/// The slots of one context, by the index of the id the owner minted.
#[derive(Default)]
pub(crate) struct SlotTable {
    entries: Vec<Option<(SlotId, SurfaceSlot)>>,
}

impl SlotTable {
    /// Hold `slot` under `id`; `false` when `id`'s index is taken.
    pub(crate) fn insert(&mut self, id: SlotId, slot: SurfaceSlot) -> bool {
        let index = id.index() as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        if self.entries[index].is_some() {
            return false;
        }
        self.entries[index] = Some((id, slot));
        true
    }

    pub(crate) fn get_mut(&mut self, id: SlotId) -> Option<&mut SurfaceSlot> {
        match self.entries.get_mut(id.index() as usize)? {
            Some((held, slot)) if *held == id => Some(slot),
            _ => None,
        }
    }

    pub(crate) fn get(&self, id: SlotId) -> Option<&SurfaceSlot> {
        match self.entries.get(id.index() as usize)? {
            Some((held, slot)) if *held == id => Some(slot),
            _ => None,
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (SlotId, &SurfaceSlot)> {
        self.entries.iter().flatten().map(|(id, slot)| (*id, slot))
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (SlotId, &mut SurfaceSlot)> {
        self.entries
            .iter_mut()
            .flatten()
            .map(|(id, slot)| (*id, slot))
    }

    /// Takes the slot out; `None` for a stale id or one already detached.
    pub(crate) fn remove(&mut self, id: SlotId) -> Option<SurfaceSlot> {
        let entry = self.entries.get_mut(id.index() as usize)?;
        if entry.as_ref().is_some_and(|(held, _)| *held == id) {
            return entry.take().map(|(_, slot)| slot);
        }
        None
    }
}

/// The slots a device rebuild found the new device cannot serve, kept across
/// attempts: a window whose surface an attempt dropped answers `Ok` to the
/// next (it is released), so a rebuild that unwinds or fails after the drop
/// must not forget that the owner owes it a surface (ADR-0305 §8).
#[derive(Default)]
pub(crate) struct RebuildRefusals {
    held: Vec<(SlotId, EngineError)>,
}

impl RebuildRefusals {
    /// The new device cannot serve `slot`, for `error`.
    pub(crate) fn refuse(&mut self, slot: SlotId, error: EngineError) {
        self.held.retain(|(held, _)| *held != slot);
        self.held.push((slot, error));
    }

    /// The new device serves `slot`; one left without its target (a window
    /// an earlier attempt released) keeps its refusal.
    pub(crate) fn served(&mut self, slot: SlotId, holds_target: bool) {
        if holds_target {
            self.held.retain(|(held, _)| *held != slot);
        }
    }

    /// The refusals of the rebuild that finished, for the slots the context
    /// holds.
    pub(crate) fn take(&mut self, holds: impl Fn(SlotId) -> bool) -> Vec<(SlotId, EngineError)> {
        let mut refused = std::mem::take(&mut self.held);
        refused.retain(|(slot, _)| holds(*slot));
        refused
    }
}
