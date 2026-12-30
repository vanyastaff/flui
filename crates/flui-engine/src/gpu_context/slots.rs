//! Slot table and device-rebuild refusal tracking for [`crate::GpuContext`].
//!
//! Each slot renders into either a readback [`OffscreenSlot`] or a windowed
//! [`WindowSlot`], and its [`SlotRecord`] keeps that target with the rest of
//! the slot's state, indexed by the [`SlotId`] minted by its owner.

use flui_foundation::RasterSteps;
use std::sync::Arc;

use crate::device::error_scopes::ScopeAnswers;
use crate::device::timestamps::GpuTimestamps;
use crate::error::Error;
use crate::executor::SlotId;
use crate::frame::left_out_panic::LeftOutPanic;
use crate::frame::outcome::RedrawOwed;
use crate::frame::protocol::RasterCounters;
use crate::gpu_context::offscreen::OffscreenSlot;
use crate::gpu_context::standing::StandingSlot;
use crate::painter::poisoned::PoisonedEntries;
use crate::replay::scene3d::SceneImageCache;
use crate::resources::external_textures::KeptTextures;
use crate::resources::memory::MemoryLedger;
use crate::surface::slot::{SlotFormats, WindowSlot};

/// What one slot renders into.
pub(crate) enum ContextSlot {
    Offscreen(Box<OffscreenSlot>),
    Standing(Box<StandingSlot>),
    Window(Box<WindowSlot>),
}

impl ContextSlot {
    pub(crate) fn is_shown(&self) -> bool {
        match self {
            Self::Offscreen(slot) => slot.shown,
            Self::Standing(slot) => slot.shown,
            Self::Window(slot) => slot.is_shown(),
        }
    }

    pub(crate) fn set_shown(&mut self, shown: bool) {
        match self {
            Self::Offscreen(slot) => slot.shown = shown,
            Self::Standing(slot) => slot.shown = shown,
            Self::Window(slot) => slot.set_shown(shown),
        }
    }

    /// What the passes of the slot's last frame that committed any did,
    /// summed; `None` when none committed.
    pub(crate) fn counters(&self) -> Option<RasterCounters> {
        match self {
            Self::Offscreen(slot) => slot.counters(),
            Self::Standing(slot) => slot.counters(),
            Self::Window(slot) => slot.counters(),
        }
    }

    /// What the image the slot drew last lacks that its next frame may draw.
    pub(crate) fn owes_redraw(&self) -> Option<RedrawOwed> {
        match self {
            Self::Offscreen(slot) => slot.owes_redraw(),
            Self::Standing(slot) => slot.owes_redraw(),
            Self::Window(slot) => slot.owes_redraw(),
        }
    }

    /// Marks bounds owed by newly registered external textures on this slot's
    /// damage tracker (ADR-0463 §3).
    pub(crate) fn mark_owed_pixel_rects(
        &mut self,
        rects: &[flui_foundation::geometry::Rect<i32>],
        surface: (u32, u32),
    ) {
        match self {
            Self::Offscreen(slot) => slot.mark_owed_pixel_rects(rects, surface),
            Self::Standing(slot) => slot.mark_owed_pixel_rects(rects, surface),
            Self::Window(slot) => slot.mark_owed_pixel_rects(rects, surface),
        }
    }

    /// The size and bytes per pixel the slot asks of the memory budget;
    /// `None` for a slot that is hidden, has nothing to draw into, or is
    /// offscreen.
    pub(crate) fn budget_share(&self) -> Option<(u32, u32, u32)> {
        match self {
            Self::Offscreen(_) => None,
            Self::Standing(slot) => slot.budget_share(),
            Self::Window(slot) => slot.budget_share(),
        }
    }

    /// Hands the charges of the retained images that went to `ledger`.
    pub(crate) fn settle_memory(&mut self, ledger: &mut MemoryLedger) {
        match self {
            Self::Offscreen(_) => {}
            Self::Standing(slot) => slot.settle_memory(ledger),
            Self::Window(slot) => slot.settle_memory(ledger),
        }
    }

    /// Drops the retained image and hands its charge to `ledger`: a slot being detached.
    pub(crate) fn release_images(&mut self, ledger: &mut MemoryLedger) {
        match self {
            Self::Offscreen(_) => {}
            Self::Standing(slot) => slot.release_images(ledger),
            Self::Window(slot) => slot.release_images(ledger),
        }
    }

    /// The window the slot shows, if it is one.
    #[cfg(feature = "testing")]
    pub(crate) fn window_mut(&mut self) -> Option<&mut WindowSlot> {
        match self {
            Self::Offscreen(_) | Self::Standing(_) => None,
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
    /// The slot whose textures this one draws in place of its own ([`SlotTable::texture_owner`]).
    pub(crate) textures_of: Option<SlotId>,
    /// The slot's timestamp ring (ADR-0459 §1), made by its first timed
    /// frame; `None` while the device offers no timestamp queries.
    pub(crate) timestamps: Option<Box<GpuTimestamps>>,
    /// What the slot's last frame did, until the executor takes it.
    pub(crate) unread_counters: Option<RasterCounters>,
    /// The time line of the slot's frames (ADR-0459 §5); `None` while its owner does not ask for one.
    pub(crate) time_line: Option<TimeLine>,
    /// The still 3D scenes' images the slot keeps between frames, lent to
    /// the painter the windows share for each draw and memory pass
    /// (ADR-0473).
    pub(crate) scene_images: SceneImageCache,
    /// The display lists and effect layers the slot's frames leave out for a panic, lent to
    /// the painter for each of them (ADR-0540 §2).
    pub(crate) poisoned: PoisonedEntries,
    /// The first panic a draw of the slot left an entry out for and answered all the same,
    /// until the executor takes it.
    pub(crate) left_out_panic: LeftOutPanic,
    /// Bounded pending browser WebGPU error-scope answers for the current
    /// device generation (ADR-0460 §1).
    pub(crate) scope_answers: Arc<ScopeAnswers>,
    /// The formats the warm-up was last asked for on behalf of the slot;
    /// `None` until its surface names them.
    pub(crate) formats: Option<SlotFormats>,
}

/// What a slot keeps for an owner that asked for the time line of its frames.
#[derive(Default)]
pub(crate) struct TimeLine {
    /// When each step of the slot's last frame ran, until the executor takes it.
    pub(crate) unread_steps: Option<RasterSteps>,
}

impl SlotRecord {
    fn new(target: ContextSlot) -> Self {
        Self {
            target,
            textures: None,
            textures_of: None,
            timestamps: None,
            unread_counters: None,
            time_line: None,
            scene_images: SceneImageCache::default(),
            poisoned: PoisonedEntries::default(),
            left_out_panic: LeftOutPanic::default(),
            scope_answers: ScopeAnswers::new(),
            formats: None,
        }
    }

    /// Let go of what the slot holds on a device being replaced: its timer,
    /// unread counters, pending error-scope answers, scene images, poisoned
    /// entries and its textures' allocations. The images and the slot's frame
    /// waker stay for the next device, and the target is made again by the
    /// rebuild.
    pub(crate) fn leave_device(&mut self) {
        self.timestamps = None;
        self.unread_counters = None;
        if let Some(line) = &mut self.time_line {
            line.unread_steps = None;
        }
        self.scene_images = SceneImageCache::default();
        self.poisoned.leave_device();
        let waker = self.scope_answers.waker();
        self.scope_answers.close();
        self.scope_answers = ScopeAnswers::with_waker(waker);
        match &mut self.target {
            ContextSlot::Offscreen(_) => {}
            ContextSlot::Standing(slot) => slot.leave_device(),
            ContextSlot::Window(window) => window.forget_memory(),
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

    /// The slot that keeps the textures `id` draws: the one it was attached to draw for, or `id`
    /// itself, as where that one is gone.
    pub(crate) fn texture_owner(&self, id: SlotId) -> SlotId {
        self.get(id)
            .and_then(|record| record.textures_of)
            .filter(|owner| self.get(*owner).is_some())
            .unwrap_or(id)
    }

    /// The textures a draw of `id` reads, once their slot was given any.
    pub(crate) fn textures_mut(&mut self, id: SlotId) -> Option<&mut KeptTextures> {
        let owner = self.texture_owner(id);
        self.get_mut(owner)?.textures.as_mut()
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
