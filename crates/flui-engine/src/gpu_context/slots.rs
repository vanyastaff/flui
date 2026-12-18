//! Slot table and device-rebuild refusal tracking for [`crate::GpuContext`].
//!
//! Each slot renders into either a readback [`OffscreenSlot`] or a windowed
//! [`WindowSlot`], and its [`SlotRecord`] keeps that target with the rest of
//! the slot's state, indexed by the [`SlotId`] minted by its owner.

use crate::device::timer::FrameGpuTimer;
use crate::error::{Error, Result};
use crate::executor::SlotId;
use crate::frame::protocol::RasterCounters;
use crate::resources::external_textures::KeptTextures;
use crate::surface::slot::WindowSlot;

/// An offscreen slot: a texture the executor reads back.
pub(crate) struct OffscreenSlot {
    /// `None` after a device rebuild that could not make it at the slot's
    /// size: the slot renders nothing until a resize makes one.
    pub(crate) texture: Option<wgpu::Texture>,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) size: (u32, u32),
    pub(crate) shown: bool,
}

impl OffscreenSlot {
    /// The slot's target.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] while the device has no target of
    /// the slot's size (a rebuilt device with a smaller limit).
    pub(crate) fn target(&self) -> Result<&wgpu::Texture> {
        self.texture.as_ref().ok_or(Error::InvalidTargetSize {
            width: self.size.0,
            height: self.size.1,
        })
    }
}

/// What one slot renders into.
pub(crate) enum ContextSlot {
    Offscreen(OffscreenSlot),
    Window(Box<WindowSlot>),
}

impl ContextSlot {
    pub(crate) fn is_shown(&self) -> bool {
        match self {
            Self::Offscreen(slot) => slot.shown,
            Self::Window(slot) => slot.is_shown(),
        }
    }

    pub(crate) fn set_shown(&mut self, shown: bool) {
        match self {
            Self::Offscreen(slot) => slot.shown = shown,
            Self::Window(slot) => slot.set_shown(shown),
        }
    }

    /// The window the slot shows, if it is one.
    pub(crate) fn window_mut(&mut self) -> Option<&mut WindowSlot> {
        match self {
            Self::Offscreen(_) => None,
            Self::Window(slot) => Some(slot),
        }
    }
}

/// Everything a context keeps for one attached slot, so a detach takes it
/// out in one step and a stale id reaches none of it.
pub(crate) struct SlotRecord {
    /// What the slot renders into; a window's holds its surface lease.
    pub(crate) target: ContextSlot,
    /// `None` until the slot's first texture update: an empty
    /// [`KeptTextures`] owes its device a registry, which each frame would
    /// then make and lend.
    pub(crate) textures: Option<KeptTextures>,
    /// Made by the slot's first timed frame; `None` while the device offers
    /// no timestamp queries.
    pub(crate) gpu_timer: Option<FrameGpuTimer>,
    /// What the slot's last frame did, until the executor takes it.
    pub(crate) unread_counters: Option<RasterCounters>,
}

impl SlotRecord {
    fn new(target: ContextSlot) -> Self {
        Self {
            target,
            textures: None,
            gpu_timer: None,
            unread_counters: None,
        }
    }

    /// Let go of what the slot holds on a device being replaced: its timer
    /// and unread counters, and its textures' allocations. The images stay
    /// for the next device, and the target is made again by the rebuild.
    pub(crate) fn leave_device(&mut self) {
        self.gpu_timer = None;
        self.unread_counters = None;
        if let Some(window) = self.target.window_mut() {
            window.forget_memory();
        }
        if let Some(kept) = self.textures.as_mut() {
            kept.leave_device();
        }
    }
}

/// The slots of one context, by the index of the id the owner minted.
#[derive(Default)]
pub(crate) struct SlotTable {
    entries: Vec<Option<(SlotId, SlotRecord)>>,
}

impl SlotTable {
    /// Hold a record of `target` under `id`; `false` when `id`'s index is
    /// taken.
    pub(crate) fn insert(&mut self, id: SlotId, target: ContextSlot) -> bool {
        let index = id.index() as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        if self.entries[index].is_some() {
            return false;
        }
        self.entries[index] = Some((id, SlotRecord::new(target)));
        true
    }

    pub(crate) fn get_mut(&mut self, id: SlotId) -> Option<&mut SlotRecord> {
        match self.entries.get_mut(id.index() as usize)? {
            Some((held, record)) if *held == id => Some(record),
            _ => None,
        }
    }

    pub(crate) fn get(&self, id: SlotId) -> Option<&SlotRecord> {
        match self.entries.get(id.index() as usize)? {
            Some((held, record)) if *held == id => Some(record),
            _ => None,
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (SlotId, &SlotRecord)> {
        self.entries
            .iter()
            .flatten()
            .map(|(id, record)| (*id, record))
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (SlotId, &mut SlotRecord)> {
        self.entries
            .iter_mut()
            .flatten()
            .map(|(id, record)| (*id, record))
    }

    /// Takes the slot's record out; `None` for a stale id or one already
    /// detached.
    pub(crate) fn remove(&mut self, id: SlotId) -> Option<SlotRecord> {
        let entry = self.entries.get_mut(id.index() as usize)?;
        if entry.as_ref().is_some_and(|(held, _)| *held == id) {
            return entry.take().map(|(_, record)| record);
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
    held: Vec<(SlotId, Error)>,
}

impl RebuildRefusals {
    /// The new device cannot serve `slot`, for `error`.
    pub(crate) fn refuse(&mut self, slot: SlotId, error: Error) {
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
    pub(crate) fn take(&mut self, holds: impl Fn(SlotId) -> bool) -> Vec<(SlotId, Error)> {
        let mut refused = std::mem::take(&mut self.held);
        refused.retain(|(slot, _)| holds(*slot));
        refused
    }
}
