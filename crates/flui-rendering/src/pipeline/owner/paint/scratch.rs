//! The collections a paint pass fills and empties, and how much room the owner keeps in them
//! between passes.

use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SlotSet};
use flui_layer::{BoundaryContent, Chunk, EffectLayer, EntryIndex, SceneNodeId, TransformTrack};
use flui_painting::{CommandValues, DisplayList};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::context::FragmentRecorder;

use super::{
    ChildPaintOrder,
    caught::CaughtPaints,
    child_order::PaintedChild,
    composer::BoundaryBuild,
    effect_layers::EffectSlots,
    in_place::{ChangedPart, DrawnPart},
    kept_chunks::ChunkIndex,
    layer_updates::ContentPatch,
    reach::ReachCache,
    records::{BoundaryRecord, Orphan, RefreshOutcome, SlotPlacement},
    retire::Retiring,
    spilled::SpilledPool,
    stretches::PaintSerial,
};

/// The collections a paint pass fills and empties, kept by the owner across
/// frames so a pass allocates only when it outgrows them.
///
/// A pass takes them out of the owner and puts them back once it committed;
/// one that fails or unwinds leaves empty ones behind, which serve the next
/// pass the same. Each is cleared when it is taken, so what a failed pass
/// left in one is never read; the kept reaches are the one that lasts from
/// pass to pass, and a failed pass drops them with the rest.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct PaintScratch {
    /// The queued nodes, as a set.
    pub(super) dirty_ids: FxHashSet<RenderId>,
    /// What is replaced in the contents of the queued boundaries that are not painted whole.
    pub(super) patches: FxHashMap<RenderId, ContentPatch>,
    pub(super) composer: ComposerScratch,
}

impl PaintScratch {
    /// Empties every collection for the next pass, dropping one this pass
    /// grew past [`KEPT_CAPACITY`]: clearing a hash table costs its capacity,
    /// so a large frame must not make every later small one pay for it.
    pub(super) fn recycle(&mut self) {
        recycle_set(&mut self.dirty_ids);
        recycle_map(&mut self.patches);
        let composer = &mut self.composer;
        recycle_vec(&mut composer.builds);
        recycle_vec(&mut composer.publishes);
        recycle_vec(&mut composer.places);
        recycle_set(&mut composer.served);
        recycle_set(&mut composer.slotted);
        recycle_vec(&mut composer.child_paint_orders);
        recycle_vec(&mut composer.consumed_updates);
        recycle_set(&mut composer.visited);
        recycle_map(&mut composer.ordinals);
        recycle_map(&mut composer.effect_owner);
        recycle_vec(&mut composer.regrown);
        recycle_vec(&mut composer.layer_patches);
        recycle_vec(&mut composer.patched);
        recycle_vec(&mut composer.chunk_patches);
        recycle_vec(&mut composer.changed_parts);
        recycle_map(&mut composer.drawn_parts);
        recycle_set(&mut composer.painted_whole);
        recycle_set(&mut composer.unpatched);
        recycle_set(&mut composer.republished);
        recycle_vec(&mut composer.retiring.nodes);
        recycle_set(&mut composer.retiring.found);
        recycle_vec(&mut composer.retiring.boundaries);
        recycle_map(&mut composer.records);
        recycle_map(&mut composer.slot_placements);
        recycle_vec(&mut composer.stale);
        recycle_vec(&mut composer.orphans);
        recycle_vec(&mut composer.own_effects);
        recycle_vec(&mut composer.scrolls);
        recycle_vec(&mut composer.painted_slots);
        recycle_vec(&mut composer.served_order);
        recycle_set(&mut composer.unsettled);
        recycle_set(&mut composer.left_out);
        recycle_set(&mut composer.retaken);
        recycle_vec(&mut composer.reach_moved);
        composer.caught.clear();
        composer.chunk_index.recycle(KEPT_CAPACITY);
        composer.command_values.shrink_to(KEPT_VALUE_BYTES);
        let peak = std::mem::take(&mut composer.fragment_peak);
        let kept = composer.fragment_room.after_pass(peak, KEPT_CAPACITY);
        let ops = composer.recorder.0.ops_mut();
        ops.clear();
        keep_room(ops, kept);
        let peak = std::mem::take(&mut composer.run_peak);
        composer.run_room = composer.long_runs.after_pass(peak, KEPT_RUN_COMMANDS);
    }

    /// Lets go of what is kept between passes for each parent in `removed`, which left the tree.
    pub(in crate::pipeline::owner) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        self.composer.reach.blocks.evict(removed);
        self.composer.reach.stretches.evict(removed);
    }

    /// Hands back the maps a staged patch held, for the next pass to stage
    /// into.
    pub(super) fn recycle_staged(
        &mut self,
        mut records: FxHashMap<RenderId, Option<RefreshOutcome>>,
        mut slot_placements: FxHashMap<RenderId, SlotPlacement>,
        mut stale: Vec<RenderId>,
        mut orphans: Vec<Orphan>,
    ) {
        recycle_map(&mut records);
        recycle_map(&mut slot_placements);
        recycle_vec(&mut stale);
        recycle_vec(&mut orphans);
        let composer = &mut self.composer;
        composer.records = records;
        composer.slot_placements = slot_placements;
        composer.stale = stale;
        composer.orphans = orphans;
    }
}

/// Emptied effect-slot lists kept for the next boundaries to fill: at most
/// [`KEPT_EFFECT_SLOT_LISTS`] of them, none with room past [`KEPT_CAPACITY`].
#[derive(Debug, Default)]
pub(super) struct EffectSlotPool(Vec<Vec<(RenderId, EffectSlots)>>);

impl EffectSlotPool {
    /// An empty list for a boundary's effect slots, one kept if any is.
    pub(super) fn take(&mut self) -> Vec<(RenderId, EffectSlots)> {
        self.0.pop().unwrap_or_default()
    }

    /// Keeps `slots`, emptied, for a later boundary, unless it has no room,
    /// has room past [`KEPT_CAPACITY`] or the pool is full.
    pub(super) fn give_back(&mut self, mut slots: Vec<(RenderId, EffectSlots)>) {
        if slots.capacity() > 0
            && slots.capacity() <= KEPT_CAPACITY
            && self.0.len() < KEPT_EFFECT_SLOT_LISTS
        {
            slots.clear();
            self.0.push(slots);
        }
    }
}

/// The most entries a collection [`PaintScratch`] keeps between passes may
/// have room for.
pub(super) const KEPT_CAPACITY: usize = 1024;

/// The bytes of command values a pass keeps room for between passes: a
/// paragraph of a few thousand glyphs is compared without allocating.
const KEPT_VALUE_BYTES: usize = 64 * 1024;

/// The most emptied effect-slot lists [`EffectSlotPool`] keeps.
const KEPT_EFFECT_SLOT_LISTS: usize = 256;

/// The least room for fragment operations the pass's shared buffer keeps
/// between passes, whatever the last passes needed: enough for the path down
/// a deep tree. Past it the buffer keeps what [`RecurringRoom`] answers.
const KEPT_FRAGMENT_OPS: usize = 64;

/// The most commands a run is given room for because the last passes recorded as many.
const KEPT_RUN_COMMANDS: usize = 16 * 1024;

/// The passes [`RecurringRoom`] remembers.
const REMEMBERED_PASSES: usize = 8;

/// Trims the empty buffer `ops` to keep room for `kept` operations: none past
/// [`KEPT_FRAGMENT_OPS`] when `kept` is within it, and otherwise what it has
/// unless half of that would sit idle.
///
/// The slack lets a pass that needs a little more than the last find room and
/// one that needs a little less give none back, so a buffer grown by doubling
/// to the room it keeps is not cut and regrown each pass. A buffer therefore
/// holds at most twice [`KEPT_CAPACITY`] between passes, and a pass that
/// needs more than that regrows it.
fn keep_room<T>(ops: &mut Vec<T>, kept: usize) {
    debug_assert!(ops.is_empty(), "BUG: the room is kept for an empty buffer");
    if kept <= KEPT_FRAGMENT_OPS {
        if ops.capacity() > KEPT_FRAGMENT_OPS {
            *ops = Vec::new();
        }
    } else if ops.capacity() > kept.saturating_mul(2) {
        ops.shrink_to(kept);
    }
}

/// How much room a buffer every pass fills keeps between them: the most that two of the last
/// [`REMEMBERED_PASSES`] passes each needed.
///
/// A size that recurs is kept, so a list scrolled frame after frame (up to
/// twice the cap) grows nothing even when a small repaint (a caret, a
/// scrollbar's fade) falls between its frames, while a size one pass needed
/// once, a mount, leaves no room behind.
#[derive(Debug, Default)]
struct RecurringRoom {
    /// The peaks of the last passes, the oldest overwritten first.
    peaks: [usize; REMEMBERED_PASSES],
    /// Where the next pass's peak goes.
    next: usize,
}

impl RecurringRoom {
    /// Records the peak of the pass that just ended and answers the room to
    /// keep for the next, `at_most` whatever they needed.
    fn after_pass(&mut self, peak: usize, at_most: usize) -> usize {
        self.peaks[self.next] = peak;
        self.next = (self.next + 1) % REMEMBERED_PASSES;
        let (mut largest, mut second) = (0, 0);
        for &peak in &self.peaks {
            if peak > largest {
                second = largest;
                largest = peak;
            } else if peak > second {
                second = peak;
            }
        }
        second.min(at_most)
    }
}

fn recycle_map<K, V>(map: &mut FxHashMap<K, V>) {
    if map.capacity() > KEPT_CAPACITY {
        *map = FxHashMap::default();
    } else {
        map.clear();
    }
}

fn recycle_set<K>(set: &mut FxHashSet<K>) {
    if set.capacity() > KEPT_CAPACITY {
        *set = FxHashSet::default();
    } else {
        set.clear();
    }
}

fn recycle_vec<T>(vec: &mut Vec<T>) {
    if vec.capacity() > KEPT_CAPACITY {
        *vec = Vec::new();
    } else {
        vec.clear();
    }
}

/// What [`FragmentComposer`](super::composer::FragmentComposer) works in, between passes.
#[derive(Debug, Default)]
pub(super) struct ComposerScratch {
    pub(super) builds: Vec<BoundaryBuild>,
    /// The room of the open runs of the contents that ended, for the next one's. Always empty.
    pub(super) open: DisplayList,
    pub(super) publishes: Vec<(SceneNodeId, Arc<BoundaryContent>)>,
    pub(super) places: Vec<(SceneNodeId, Offset)>,
    pub(super) served: FxHashSet<RenderId>,
    pub(super) slotted: FxHashSet<SceneNodeId>,
    pub(super) child_paint_orders: Vec<(RenderId, Option<ChildPaintOrder>)>,
    pub(super) consumed_updates: Vec<RenderId>,
    pub(super) visited: FxHashSet<RenderId>,
    pub(super) ordinals: FxHashMap<(PaintSerial, RenderId), (u32, u32)>,
    pub(super) effect_owner: FxHashMap<(PaintSerial, RenderId), usize>,
    /// The records of the open contents' effect slots that took one more
    /// index after they were made, in the order they took them, each content's
    /// after its outer one's: what a subtree left out gives back of a render
    /// object painted before it. Empty between passes.
    pub(super) regrown: Vec<usize>,
    /// The layers of the pass's [`ContentPatch::Layers`], each taken when its boundary is served.
    pub(super) layer_patches: Vec<Option<(EntryIndex, EffectLayer)>>,
    /// The render objects the pass's [`ContentPatch::Layers`] serve.
    pub(super) patched: Vec<RenderId>,
    /// The chunks of the pass's [`ContentPatch::Chunks`], each boundary's side by side.
    pub(super) chunk_patches: Vec<(EntryIndex, Arc<Chunk>)>,
    /// The parts of the queued boundaries that changed. Empty between passes.
    pub(super) changed_parts: Vec<ChangedPart>,
    /// The parts painted for a patch and in no content yet, by child. Empty between passes.
    pub(super) drawn_parts: FxHashMap<RenderId, DrawnPart>,
    /// The queued boundaries of which something changed that no part holds. Empty between passes.
    pub(super) painted_whole: FxHashSet<RenderId>,
    /// The nodes that asked for the layer update being settled and that no effect of its content
    /// is of, as far as that is known.
    pub(super) unpatched: FxHashSet<RenderId>,
    pub(super) republished: FxHashSet<SceneNodeId>,
    pub(super) retiring: Retiring,
    /// A staged patch's maps, handed back by `scene_applied`.
    pub(super) records: FxHashMap<RenderId, Option<RefreshOutcome>>,
    pub(super) slot_placements: FxHashMap<RenderId, SlotPlacement>,
    pub(super) stale: Vec<RenderId>,
    /// The orphan list the owner held before the last applied patch
    /// replaced it, emptied, for the next pass to collect into.
    pub(super) orphans: Vec<Orphan>,
    /// The recorder every node of the pass records into, in turn: its
    /// buffer holds the fragments of the nodes on the path being painted,
    /// each after its parent's, and its canvas keeps the last shader-free
    /// paints it interned, from node to node and pass to pass. A node whose
    /// paint panics leaves it a fresh canvas.
    pub(super) recorder: PassRecorder,
    /// The most operations the recorder's buffer held at once this pass,
    /// which the pass's end hands to `fragment_room`.
    pub(super) fragment_peak: usize,
    /// The room the recorder's buffer keeps between passes.
    fragment_room: RecurringRoom,
    /// The most commands a chunk of this pass was sealed with, which the pass's end hands to
    /// `long_runs`.
    pub(super) run_peak: usize,
    long_runs: RecurringRoom,
    /// How many commands the last passes recorded in a run more than once
    /// ([`Self::trim_run_buffer`]).
    run_room: usize,
    /// The layers of the node being painted for its own effects, collected
    /// inside its paint's containment and pushed before its children paint:
    /// empty between nodes.
    pub(super) own_effects: Vec<EffectLayer>,
    /// The tracks of the scrolled spaces the pass opened, which a paint site names by their place.
    pub(super) scrolls: Vec<Arc<TransformTrack>>,
    pub(super) effect_slot_vecs: EffectSlotPool,
    /// The rooms of replaced lists of the boundaries a content slots.
    pub(super) child_lists: SpilledPool<(RenderId, SceneNodeId), 4>,
    /// The rooms of replaced child paint orders.
    pub(super) order_lists: SpilledPool<PaintedChild, 4>,
    /// The words of [`PaintedSlots`](super::kept_chunks::PaintedSlots) of the nodes on the path being painted
    /// that needed them, each after its ancestors': empty between passes.
    pub(super) painted_slots: Vec<u64>,
    /// The previous chunks of the open contents that were looked up out of
    /// order.
    pub(super) chunk_index: ChunkIndex,
    /// The room a run that is not clean reads its commands into, to compare
    /// the previous chunk's with.
    pub(super) command_values: CommandValues,
    /// How far each child of a clipped parent with several was last learned to reach, by a
    /// paint or a measure, kept from pass to pass: each walk of the child writes over what the
    /// one before it learned. A pass that fails or unwinds leaves none at all: its walk cleared
    /// paint flags and recorded layer requests no commit applied, and the retry reaches them
    /// only by walking every child again.
    pub(super) reach: ReachCache,
    /// The boundaries the pass served, in the order it served them: what a boundary left out
    /// for a clip takes back of the pass, its own serve and those of the boundaries its
    /// fresh content slotted. Empty between passes.
    pub(super) served_order: Vec<RenderId>,
    /// The boundaries a queued boundary's record names as its parent, its parent's parent and
    /// so on: their reaches may grow with the content this pass gives the queued one. Empty
    /// between passes.
    pub(super) unsettled: FxHashSet<RenderId>,
    /// The boundaries the pass left out for a clip (ADR-0490 §6): they keep no record and no
    /// retained layer. Empty between passes.
    pub(super) left_out: FxHashSet<RenderId>,
    /// The boundaries a take-back unserved after their serve painted or patched them: that
    /// serve spent their paint flags and layer requests, so a later placement in the pass
    /// paints them again. Empty between passes.
    pub(super) retaken: FxHashSet<RenderId>,
    /// The boundaries the pass served alone whose reach is not the one their record kept:
    /// the content that slots them placed them by the old one. Empty between passes.
    pub(super) reach_moved: Vec<RenderId>,
    /// The paints the pass caught panicking and the poisoned nodes it painted without one
    /// (ADR-0478 §3). Empty between passes.
    pub(super) caught: CaughtPaints,
}

/// The recorder a pass reuses from node to node, in place: moving it per node
/// would copy its canvas each time.
#[derive(Debug)]
pub(super) struct PassRecorder(pub(super) FragmentRecorder);

impl Default for PassRecorder {
    fn default() -> Self {
        Self(FragmentRecorder::new(
            Offset::ZERO,
            flui_foundation::geometry::DevicePixelRatio::ONE,
        ))
    }
}

impl ComposerScratch {
    /// Takes the lists of `record`, which another replaced or nothing shows any longer, for the
    /// next records.
    pub(super) fn reuse_lists(&mut self, record: &mut BoundaryRecord) {
        if let Some(slots) = record.effect_slots.take() {
            self.effect_slot_vecs.give_back(slots);
        }
        self.child_lists
            .give_back(std::mem::take(&mut record.children));
    }

    /// Gives back what room past twice the length of the runs that recur `emptied` holds, before
    /// it goes from one run to the next: the canvas and the open runs hand their buffers round, so
    /// one very long run would leave its room with them for good.
    pub(super) fn trim_run_buffer(&self, emptied: &mut DisplayList) {
        emptied.shrink_to(2 * self.run_room.max(KEPT_FRAGMENT_OPS));
    }

    /// Empties every collection; each was emptied when the last pass that
    /// used it ended, so this costs nothing unless that pass failed.
    pub(super) fn clear(&mut self) {
        self.builds.clear();
        self.publishes.clear();
        self.places.clear();
        self.served.clear();
        self.slotted.clear();
        self.child_paint_orders.clear();
        self.consumed_updates.clear();
        self.visited.clear();
        self.ordinals.clear();
        self.effect_owner.clear();
        self.regrown.clear();
        self.layer_patches.clear();
        self.patched.clear();
        self.chunk_patches.clear();
        self.changed_parts.clear();
        self.drawn_parts.clear();
        self.painted_whole.clear();
        self.unpatched.clear();
        self.republished.clear();
        self.retiring.clear();
        self.records.clear();
        self.slot_placements.clear();
        self.stale.clear();
        self.recorder.0.reset();
        self.own_effects.clear();
        self.scrolls.clear();
        self.painted_slots.clear();
        self.served_order.clear();
        self.unsettled.clear();
        self.left_out.clear();
        self.retaken.clear();
        self.reach_moved.clear();
        self.caught.clear();
        self.chunk_index.recycle(KEPT_CAPACITY);
        self.command_values.shrink_to(KEPT_VALUE_BYTES);
    }
}

#[cfg(test)]
mod tests {
    use crate::context::FragmentOp;

    use super::{KEPT_CAPACITY, KEPT_FRAGMENT_OPS, REMEMBERED_PASSES, RecurringRoom, keep_room};

    fn room_after(peaks: &[usize]) -> usize {
        let mut room = RecurringRoom::default();
        peaks
            .iter()
            .map(|&peak| room.after_pass(peak, KEPT_CAPACITY))
            .last()
            .unwrap_or(0)
    }

    /// Passes over one fragment buffer, each pushing as many operations as
    /// its peak one at a time, as a paint pass records them: the times each
    /// pass grew the buffer, and the room each left behind.
    fn passes(peaks: &[usize]) -> Vec<(usize, usize)> {
        let mut room = RecurringRoom::default();
        let mut ops: Vec<FragmentOp> = Vec::new();
        peaks
            .iter()
            .map(|&peak| {
                let mut grown = 0;
                for _ in 0..peak {
                    let before = ops.capacity();
                    ops.push(FragmentOp::Pop);
                    grown += usize::from(ops.capacity() != before);
                }
                ops.clear();
                keep_room(&mut ops, room.after_pass(peak, KEPT_CAPACITY));
                (grown, ops.capacity())
            })
            .collect()
    }

    #[test]
    fn fragment_room_keeps_a_size_that_recurs() {
        // A list scrolled frame after frame.
        assert_eq!(room_after(&[300, 300]), 300);
        // A small repaint between its frames keeps the scroll's room.
        assert_eq!(room_after(&[300, 40, 300, 40]), 300);
        // Two sizes that alternate keep the larger.
        assert_eq!(room_after(&[1000, 400, 1000, 400]), 1000);
    }

    #[test]
    fn fragment_room_leaves_nothing_for_a_size_needed_once() {
        // A mount, then small passes.
        assert_eq!(room_after(&[5000, 10]), 10);
        assert_eq!(room_after(&[5000, 10, 10]), 10);
        // A size forgotten after the window passes it by.
        let mut peaks = vec![300, 300];
        peaks.extend(std::iter::repeat_n(10, REMEMBERED_PASSES - 1));
        assert_eq!(room_after(&peaks), 10);
    }

    #[test]
    fn fragment_room_never_passes_the_cap() {
        assert_eq!(room_after(&[1500, 1500]), KEPT_CAPACITY);
    }

    #[test]
    fn a_repeating_pass_grows_its_buffer_only_while_it_warms() {
        // Each row's peaks, and the pass from which none grows the buffer.
        for (peaks, warm) in [
            (vec![300; 6], 3),
            ([300, 40].repeat(4), 3),
            // A pass a little larger than the one it repeats finds room in
            // the doubled buffer.
            (vec![300, 300, 320, 300, 300, 320, 300], 3),
            (vec![1500; 6], 3),
            ([2000, 1000].repeat(4), 3),
        ] {
            let grown: Vec<usize> = passes(&peaks).iter().map(|&(grown, _)| grown).collect();
            assert!(
                grown[warm..].iter().all(|&grown| grown == 0),
                "passes {peaks:?} keep growing their buffer: {grown:?}"
            );
        }
    }

    #[test]
    fn a_pass_needed_once_leaves_no_room_and_none_past_twice_the_cap() {
        let left = passes(&[5000, 10]);
        assert!(
            left[1].1 <= KEPT_FRAGMENT_OPS,
            "a mount's room stays: {left:?}"
        );
        // Grown by doubling past twice the cap, the buffer keeps no more,
        // whether it grew from nothing or from a room a trim left between
        // powers of two (700, regrown to 2800).
        for peaks in [
            vec![2 * KEPT_CAPACITY + 1; 2],
            vec![700, 2500, 2 * KEPT_CAPACITY + 52],
        ] {
            let left = passes(&peaks);
            assert!(
                left.iter().all(|&(_, room)| room <= 2 * KEPT_CAPACITY),
                "room past twice the cap: {left:?}"
            );
        }
    }

    #[test]
    fn paint_scratch_recycle_clears_and_caps_all_collections() {
        let mut scratch = super::PaintScratch::default();
        for i in 1..=(KEPT_CAPACITY + 64) {
            let id = super::RenderId::new(i);
            scratch.composer.served_order.push(id);
            scratch.composer.unsettled.insert(id);
            scratch.composer.left_out.insert(id);
            scratch.composer.retaken.insert(id);
            scratch.composer.reach_moved.push(id);
        }

        scratch.recycle();

        assert_eq!(scratch.composer.served_order.len(), 0);
        assert!(scratch.composer.served_order.capacity() <= KEPT_CAPACITY);
        assert!(scratch.composer.unsettled.is_empty());
        assert!(scratch.composer.unsettled.capacity() <= KEPT_CAPACITY);
        assert!(scratch.composer.left_out.is_empty());
        assert!(scratch.composer.left_out.capacity() <= KEPT_CAPACITY);
        assert!(scratch.composer.retaken.is_empty());
        assert!(scratch.composer.retaken.capacity() <= KEPT_CAPACITY);
        assert_eq!(scratch.composer.reach_moved.len(), 0);
        assert!(scratch.composer.reach_moved.capacity() <= KEPT_CAPACITY);
    }
}
