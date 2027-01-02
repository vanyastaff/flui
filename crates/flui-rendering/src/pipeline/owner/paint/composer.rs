//! The composer that replays paint fragments into the contents of the boundaries a pass paints,
//! and the outcome it hands to `run_paint`.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_foundation::panic::drop_contained;
use flui_layer::{
    BoundaryContent, ContentBuilder, ContentMark, EffectLayer, Entry, EntryIndex, Lineage,
    Placement, SceneNodeId, SceneOp, SceneWriter, TransformTrack,
};
use flui_painting::DisplayList;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use super::super::{PipelineOwner, counters::PaintCounts};
use super::{
    SplicedAt,
    effect_layers::{EffectSlots, scope_layer},
    in_place::{DrawnPart, PaintedPart, Published},
    kept_chunks::PreviousChunks,
    own_reach::OwnReach,
    reach::{Reach, WalkReport},
    records::{
        BoundaryRecord, FrameRecord, RecordedFollowers, RefreshOutcome, SlotPlacement, StagedScene,
    },
    scratch::{ComposerScratch, EffectSlotPool},
    stretches::{Around, PaintSerial, Place, Spot, Stretch},
};
use crate::context::{AbandonedRecording, FragmentOp, FragmentScope};

/// One boundary's content while its paint is replayed into it.
#[derive(Debug)]
pub(super) struct BoundaryBuild {
    /// The boundary, `None` for the frame node.
    boundary: Option<RenderId>,
    /// Which content of the pass this is: the key its render objects'
    /// ordinals and effect slots are filed under in the composer.
    serial: PaintSerial,
    builder: ContentBuilder,
    open: DisplayList,
    /// The paint whose runs `open` holds, `None` while it is empty: a chunk
    /// holds the output of one paint of one render object (ADR-0304 §2), so
    /// a run of another seals it first.
    open_run: Option<PaintVisit>,
    effect_slots: Vec<(RenderId, EffectSlots)>,
    followers: SmallVec<[(RenderId, EntryIndex, Offset); 1]>,
    children: SmallVec<[(RenderId, SceneNodeId); 4]>,
    /// What the boundary published before, when its chunks may be kept.
    previous: Option<PreviousChunks>,
    /// Where this content's part of the pass's `regrown` begins: the ones before it are the
    /// outer contents'.
    regrown: usize,
    /// The entries copied out of the content published before, whose ordinals are filed only once a
    /// render object may be painted a second time ([`FragmentComposer::file_taken_over`]).
    taken_over: SmallVec<[Range<usize>; 2]>,
    /// The slots of boundaries painted at more than one place of this content that are not the
    /// one place each keeps ([`FragmentComposer::slot`]).
    given_up: SmallVec<[EntryIndex; 2]>,
}

impl BoundaryBuild {
    fn new(
        boundary: Option<RenderId>,
        serial: PaintSerial,
        open: DisplayList,
        previous: Option<PreviousChunks>,
        builder: ContentBuilder,
        mut effect_slots: Vec<(RenderId, EffectSlots)>,
        regrown: usize,
    ) -> Self {
        effect_slots.clear();
        Self {
            boundary,
            serial,
            builder,
            open,
            open_run: None,
            effect_slots,
            followers: SmallVec::new(),
            children: SmallVec::new(),
            previous,
            regrown,
            taken_over: SmallVec::new(),
            given_up: SmallVec::new(),
        }
    }

    /// Takes the slots given up out of the content, and moves what names an entry after them.
    fn remove_given_up(&mut self) {
        if self.given_up.is_empty() {
            return;
        }
        self.given_up.sort_unstable();
        let gone = &self.given_up[..];
        self.builder.remove_slots(gone);
        for at in (self.effect_slots.iter_mut()).flat_map(|(_, slots)| &mut slots.indices) {
            *at = at.moved_up_past(gone);
        }
        for (_, at, _) in &mut self.followers {
            *at = at.moved_up_past(gone);
        }
        let mut met = FxHashSet::default();
        self.children.retain(|(id, _)| met.insert(*id));
    }

    /// The paint a later one may look up what this one left in: `None` where a slot was taken
    /// out, after which no stretch kept of the content says where it lies.
    fn painted_in(&self) -> Option<PaintSerial> {
        self.given_up.is_empty().then_some(self.serial)
    }

    /// Notes that the entries `range`, the last of the content, were recorded by no walk into it.
    #[inline]
    fn note_taken_over(&mut self, range: Range<usize>) {
        // Children that stand side by side make one run.
        match self.taken_over.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => self.taken_over.push(range),
        }
    }

    /// Adds `effect_slots` of another content, each entry of it at the place `moved` gives in this one.
    #[inline]
    fn take_effect_slots(
        &mut self,
        effect_owner: &mut FxHashMap<(PaintSerial, RenderId), usize>,
        effect_slots: &[(RenderId, EffectSlots)],
        moved: impl Fn(EntryIndex) -> EntryIndex,
    ) {
        for (id, slots) in effect_slots {
            effect_owner.insert((self.serial, *id), self.effect_slots.len());
            let indices = slots.indices.iter().map(|&at| moved(at)).collect();
            self.effect_slots
                .push((*id, EffectSlots { indices, ..*slots }));
        }
    }

    /// The record of the content built, published at `node`.
    pub(super) fn into_record(
        self,
        node: SceneNodeId,
        slot_placement: SlotPlacement,
        reach: Reach,
        effect_pool: &mut EffectSlotPool,
    ) -> BoundaryRecord {
        let painted_in = self.painted_in();
        let effect_slots = if self.effect_slots.is_empty() {
            effect_pool.give_back(self.effect_slots);
            None
        } else {
            Some(self.effect_slots)
        };
        BoundaryRecord {
            painted_in,
            node,
            content: self.builder.finish_shared(),
            slot_placement,
            effect_slots,
            followers: RecordedFollowers {
                entries: self.followers,
                placed: false,
            },
            children: self.children,
            reach,
            reach_stale: false,
            stale: false,
        }
    }
}

/// What became of the slot of a boundary ([`FragmentComposer::slot`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotOutcome {
    /// It is the first of the content.
    Once,
    /// It replaces the slot of an earlier paint: the pass placed the boundary there, so it is
    /// placed again wherever the last frame left it.
    Again,
    /// The boundary stays at the slot of an earlier paint.
    StandsElsewhere,
}

/// One paint of a render object in a content.
#[derive(Clone, Copy, Debug)]
pub(super) struct PaintVisit {
    /// Which paint of the pass it is.
    id: u64,
    pub(super) owner: RenderId,
    /// Whether its chunks keep their recordings unread (ADR-0304 §2): the
    /// render object owes no paint work, is painted where it was, and read
    /// no paint anchor. A chunk of any other paint is kept when its run
    /// draws as the previous one does.
    clean: bool,
}

/// Where the innermost content stood before a subtree was replayed into it, spent by
/// `Composer::leave_out`.
#[derive(Debug)]
pub(super) struct ComposerMark {
    content: ContentMark,
    effect_slots: usize,
    regrown: usize,
    followers: usize,
    children: usize,
}

/// Where the pass stood before a repaint boundary was served and placed, spent by
/// `Composer::take_back` when a clip hides the boundary whole.
#[derive(Clone, Copy, Debug)]
pub(super) struct ServeMark {
    publishes: usize,
    places: usize,
    served: usize,
}

/// What a paint pass leaves for `run_paint` to commit.
pub(super) struct PaintOutcome {
    pub(super) staged: StagedScene,
    pub(super) counts: PaintCounts,
}

/// Replays paint fragments into the contents of the boundaries a pass
/// paints, and buffers the patch that publishes them (ADR-0304 §3, §8).
///
/// Sealing discipline mirrors the recorder's: the open run is sealed into a
/// [`Chunk`](flui_layer::Chunk) whenever an effect or a slot needs ordering, whenever the
/// render object painting the next run changes, and when the boundary's
/// content ends. A chunk therefore holds one render object's output
/// (ADR-0304 §2), and a render object that repaints changes only its own
/// chunks.
///
/// Operations are buffered here and handed to the writer when the pass ends,
/// in the order the owner applies them: every content child first, then
/// placements, then retirements.
pub(super) struct FragmentComposer<'w, 'o, 's> {
    pub(super) writer: &'w mut SceneWriter<'o>,
    /// The pass's working collections, which the owner keeps between passes.
    pub(super) work: &'s mut ComposerScratch,
    staged: StagedScene,
    /// Set when the owner's sequence ran out for a chunk: the patch is then
    /// refused by `apply` too, which renews the lineage (ADR-0304 §10).
    exhausted: bool,
    /// Nodes painted and layers created or kept this pass, folded into the
    /// owner's `PipelineCounters` by `run_paint` on the commit path only.
    pub(super) counts: PaintCounts,
    /// Whether the previous content may lend a chunk to this pass, by flags or
    /// by comparison: false on a pass after one that did not commit.
    keep_chunks: bool,
    /// The id the next paint of a render object takes.
    next_visit: u64,
    /// Work-track handle upgraded once per paint pass so `record_node` avoids
    /// `Weak::upgrade` on every painted render object.
    pub(super) work_track: Option<std::rc::Rc<flui_foundation::work_track::WorkTrack>>,
}

impl<'w, 'o, 's> FragmentComposer<'w, 'o, 's> {
    pub(super) fn new(
        writer: &'w mut SceneWriter<'o>,
        work: &'s mut ComposerScratch,
        keep_chunks: bool,
        work_track: Option<std::rc::Rc<flui_foundation::work_track::WorkTrack>>,
    ) -> Self {
        work.clear();
        work.reach.begin_pass();
        let staged = StagedScene {
            records: std::mem::take(&mut work.records),
            slot_placements: std::mem::take(&mut work.slot_placements),
            stale: std::mem::take(&mut work.stale),
            orphans: std::mem::take(&mut work.orphans),
            ..StagedScene::default()
        };
        Self {
            writer,
            work,
            staged,
            exhausted: false,
            counts: PaintCounts::default(),
            keep_chunks,
            next_visit: 1,
            work_track,
        }
    }

    pub(super) fn note_painted(&mut self) {
        self.counts.nodes_painted += 1;
    }

    pub(super) fn note_measured(&mut self) {
        self.counts.nodes_measured += 1;
    }

    /// The children the operation at `at` splices, and where; `None` for any other operation. They
    /// are read in place: an operation is as large as a run, and most are this.
    pub(super) fn children_at(&mut self, at: usize) -> Option<(Range<usize>, SplicedAt)> {
        match self.work.recorder.0.ops_mut().get(at)? {
            FragmentOp::Children(slots) => Some((slots.clone(), SplicedAt::LaidOut)),
            &FragmentOp::ChildAt { index, offset } => {
                Some((index..index + 1, SplicedAt::Offset(offset)))
            }
            &FragmentOp::ChildInOwnSpace(index, within) => {
                Some((index..index + 1, SplicedAt::OwnSpace(within)))
            }
            _ => None,
        }
    }

    /// The one child a transform scope opened at `at` holds, by itself or in groups of an opacity,
    /// and the offset it is painted at in place of its own; `None` where the scope holds anything else.
    pub(super) fn child_under_transform(&mut self, at: usize) -> Option<(usize, Option<Offset>)> {
        let ops = self.work.recorder.0.ops_mut().get(at..)?;
        let [FragmentOp::PushTransform(_), inside @ ..] = ops else {
            return None;
        };
        let is_group = |op: &&FragmentOp| matches!(op, FragmentOp::Push(FragmentScope::Opacity(_)));
        let groups = inside.iter().take_while(is_group).count();
        let (slots, offset) = match inside.get(groups)? {
            FragmentOp::Children(slots) => (slots.clone(), None),
            &FragmentOp::ChildAt { index, offset } => (index..index + 1, Some(offset)),
            &FragmentOp::ChildInOwnSpace(index, _) => (index..index + 1, None),
            _ => return None,
        };
        let mut after = inside[groups + 1..].iter().take(groups + 1);
        let closes = after.len() == groups + 1 && after.all(|op| matches!(op, FragmentOp::Pop));
        (slots.len() == 1 && closes).then_some((slots.start, offset))
    }

    /// Takes the operation at `at` of the fragment being replayed out of the pass's
    /// buffer. One at a time: a child recorded meanwhile appends after the fragment and
    /// leaves the buffer as long as it found it.
    pub(super) fn take_op(&mut self, at: usize) -> Option<FragmentOp> {
        let op = self.work.recorder.0.ops_mut().get_mut(at);
        debug_assert!(op.is_some(), "BUG: a child shortened its parent's fragment");
        op.map(|op| std::mem::replace(op, FragmentOp::Pop))
    }

    /// Ends the replay of the fragment that begins at `start`. Every child returned the
    /// buffer to where the fragment ends, so what is left past `start` is replayed. A
    /// pass that unwinds before this leaves the rest for the next pass's `clear`.
    pub(super) fn end_fragment(&mut self, start: usize) {
        let ops = self.work.recorder.0.ops_mut();
        self.work.fragment_peak = self.work.fragment_peak.max(ops.len());
        ops.truncate(start);
    }

    /// Ends the measure of the fragment of `owner` that begins at `start` where it stopped short
    /// of the end, and lets go of what is left of it.
    pub(super) fn abandon_fragment(&mut self, owner: RenderId, start: usize) {
        let recorded = self.work.recorder.0.ops_mut().len();
        self.work.fragment_peak = self.work.fragment_peak.max(recorded);
        while self.work.recorder.0.ops_mut().len() > start
            && let Some(op) = self.work.recorder.0.ops_mut().pop()
        {
            self.let_go(owner, op);
        }
    }

    /// Lets go of what `owner` recorded before its paint panicked.
    pub(super) fn let_go_of_all(&mut self, owner: RenderId, recording: AbandonedRecording) {
        let AbandonedRecording { ops, run, .. } = recording;
        for op in ops.into_iter().chain(run.map(FragmentOp::Run)) {
            self.let_go(owner, op);
        }
    }

    /// Lets go of `op`, which `owner` recorded and nothing keeps.
    ///
    /// An annotation's value and a recording that holds a caller's value are what a fragment
    /// carries whose drop runs a caller's code: they go to the scene's owner, which drops them
    /// with no borrow of the pipeline held, as it does one a paint left in a content.
    pub(super) fn let_go(&mut self, owner: RenderId, op: FragmentOp) {
        match op {
            FragmentOp::Push(scope @ FragmentScope::AnnotatedRegion { .. }) => {
                let mut content = BoundaryContent::builder();
                content.push_effect(scope_layer(scope, Offset::ZERO), owner, 0);
                content.pop_effect();
                self.writer.discard(content.finish_shared());
            }
            FragmentOp::Run(mut held) => {
                discard_run(self.writer, &mut self.exhausted, owner, &mut held);
            }
            FragmentOp::Push(_)
            | FragmentOp::PushTransform(_)
            | FragmentOp::PushMove(..)
            | FragmentOp::Pop
            | FragmentOp::Children(_)
            | FragmentOp::ChildAt { .. }
            | FragmentOp::ChildInOwnSpace(..)
            | FragmentOp::Measured(_)
            | FragmentOp::Unplaced
            | FragmentOp::Unmeasured => {}
        }
    }

    /// Whether the pass before this one committed. A pass that unwound spent
    /// the flags of the nodes it reached, so a flag no longer tells whether a
    /// node was invalidated since the last commit.
    pub(super) fn after_commit(&self) -> bool {
        self.keep_chunks
    }

    /// Starts `owner`'s paint into the innermost content, `clean` when its
    /// chunks keep their recordings by its flags alone; any other paint keeps a
    /// chunk only when its run draws as the previous one.
    pub(super) fn begin_visit(&mut self, owner: RenderId, clean: bool) -> PaintVisit {
        let id = self.next_visit;
        self.next_visit = id
            .checked_add(1)
            .expect("BUG: a pass paints fewer than 2^64 render objects");
        PaintVisit { id, owner, clean }
    }

    fn build(&mut self) -> &mut BoundaryBuild {
        self.work
            .builds
            .last_mut()
            .expect("BUG: paint replays only inside a boundary's content")
    }

    /// The boundary whose content is being built, `None` for the frame node.
    pub(super) fn current_boundary(&self) -> Option<RenderId> {
        self.work.builds.last().and_then(|build| build.boundary)
    }

    /// Begins the content of `boundary`, `None` for the frame node, over
    /// the content it published before, whose unchanged chunks it keeps
    /// unless this pass keeps none.
    pub(super) fn begin_boundary(
        &mut self,
        boundary: Option<RenderId>,
        previous: Option<&Arc<BoundaryContent>>,
        serial: PaintSerial,
    ) {
        let previous = previous
            .filter(|_| self.keep_chunks)
            .map(|content| PreviousChunks::new(serial, content));
        let effect_slots = self.work.effect_slot_vecs.take();
        let open = std::mem::take(&mut self.work.open);
        self.work.builds.push(BoundaryBuild::new(
            boundary,
            serial,
            open,
            previous,
            self.writer.content_builder(),
            effect_slots,
            self.work.regrown.len(),
        ));
    }

    pub(super) fn effect_slot_pool(&mut self) -> &mut EffectSlotPool {
        &mut self.work.effect_slot_vecs
    }

    /// Ends the innermost content, its open run sealed.
    pub(super) fn end_boundary(&mut self) -> BoundaryBuild {
        self.seal_picture();
        let mut build = self
            .work
            .builds
            .pop()
            .expect("BUG: a boundary's content ends after it began");
        self.work.regrown.truncate(build.regrown);
        // Its last run was sealed, which emptied it.
        self.work.open.take_room(&mut build.open);
        build.remove_given_up();
        build
    }

    /// Looks for the chunks of the innermost content from `at` on of the content published before.
    pub(super) fn look_from(&mut self, at: Place) {
        if let Some(previous) = &mut self.build().previous {
            previous.pass(at.entries as usize);
        }
    }

    /// Ends the innermost content, which holds the part of `published`'s from `from` on, `len` long,
    /// painted again, and answers whether it holds the same but for its chunks. Each chunk that is
    /// another goes to the pass's `chunk_patches`, and what was painted to its `drawn_parts`. Where the
    /// part is another, the boundaries the pass served since `served` for it are served no longer.
    pub(super) fn end_part(
        &mut self,
        owner: &PipelineOwner,
        published: Published<'_>,
        from: Place,
        len: Place,
        served: ServeMark,
        part: PaintedPart,
    ) -> bool {
        let build = self.end_boundary();
        let painted = Place::after(
            build.builder.entries().len(),
            build.effect_slots.len(),
            build.followers.len(),
            build.children.len(),
        );
        let stands = |(fresh, kept): (&(RenderId, EffectSlots), &(RenderId, EffectSlots))| {
            let moved = |at: &EntryIndex| at.get() + from.entries as usize;
            fresh.0 == kept.0
                && (fresh.1.origin, fresh.1.reach) == (kept.1.origin, kept.1.reach)
                && (fresh.1.indices.iter().map(moved)).eq(kept.1.indices.iter().map(|at| at.get()))
        };
        let effects_stand = |build: &BoundaryBuild| {
            // The frame keeps none: an update of its effects paints it.
            let Some(kept) = published.effect_slots else {
                return true;
            };
            (kept.get(from.run(from.past(len), |at| at.effect_slots)))
                .is_some_and(|kept| build.effect_slots.iter().zip(kept).all(stands))
        };
        let same = painted == len
            && build.painted_in().is_some()
            && effects_stand(&build)
            && build.builder.redraws_run(
                published.content,
                from.entries as usize,
                &mut self.work.chunk_patches,
            );
        let stands_alone =
            painted.children == 0 && painted.followers == 0 && build.painted_in().is_some();
        let child = part.child;
        let part = DrawnPart::new(part, build.builder.finish_shared(), build.effect_slots);
        if stands_alone {
            self.work.drawn_parts.insert(child, part);
        } else {
            self.discard_part(part);
        }
        if !same {
            self.take_back(owner, served);
        }
        same
    }

    /// Lets go of a part that no content takes over.
    pub(super) fn discard_part(&mut self, part: DrawnPart) {
        self.work.effect_slot_vecs.give_back(part.effect_slots);
        // Its layers may hold a caller's values.
        self.writer.discard(part.content);
    }

    /// Lets go of every part painted in the pass that no content took over.
    fn discard_drawn_parts(&mut self) {
        let mut parts = std::mem::take(&mut self.work.drawn_parts);
        for (_, part) in parts.drain() {
            self.discard_part(part);
        }
        self.work.drawn_parts = parts;
    }

    pub(super) fn served(&self, id: RenderId) -> bool {
        self.work.served.contains(&id)
    }

    pub(super) fn mark_served(&mut self, id: RenderId) {
        if self.work.served.insert(id) {
            self.work.served_order.push(id);
        }
    }

    /// How far `id`'s content reaches in its own space, as this pass leaves it: the content a
    /// repaint staged, else the committed record's, which a patch keeps. A boundary with
    /// neither is held to be painted whatever the clips are.
    pub(super) fn boundary_reach(&self, owner: &PipelineOwner, id: RenderId) -> Reach {
        match self.staged.records.get(&id) {
            Some(Some(RefreshOutcome::Repainted(record))) => record.reach,
            Some(None) => Reach::Pinned,
            Some(Some(RefreshOutcome::Patched { .. })) | None => owner
                .boundary_records
                .get(&id)
                .map_or(Reach::Pinned, |record| record.reach),
        }
    }

    /// Seals the open run and answers where the pass stands, for [`Self::take_back`] to
    /// return to.
    ///
    /// The slot of a boundary cuts the run its parent has open. A boundary a clip hides has
    /// no slot, and nothing marks its parent when that changes, so the run is cut before
    /// either: the parent's chunks do not depend on which it is, as [`Self::mark`] has it for
    /// a child painted into the parent's content.
    pub(super) fn serve_mark(&mut self) -> ServeMark {
        self.seal_picture();
        ServeMark {
            publishes: self.work.publishes.len(),
            places: self.work.places.len(),
            served: self.work.served_order.len(),
        }
    }

    /// Takes back what the pass did for the boundaries it served since `mark`: a boundary
    /// that a clip of the content placing it hides whole, and every boundary its fresh
    /// content slotted (ADR-0490 §6).
    ///
    /// Their publishes, placements and staged records go, and each is served no longer: a
    /// later placement in the pass, one that shows it, serves it again, and paints it again
    /// when this serve spent its paint flags or layer requests. One that no placement shows
    /// keeps no record and no retained layer when the pass finishes: a committed record the
    /// content that slotted it no longer names is retired with its node, like any boundary a
    /// repaint stops slotting, and a later mark for paint inside one walks on to the boundary
    /// that can serve it.
    pub(super) fn take_back(&mut self, owner: &PipelineOwner, mark: ServeMark) {
        // Before the records that share them go, so none drops here: a content holds a
        // caller's values, and the walk has the pipeline borrowed.
        for (_, content) in self.work.publishes.drain(mark.publishes..) {
            self.writer.discard(content);
        }
        self.work.places.truncate(mark.places);
        for at in mark.served..self.work.served_order.len() {
            let id = self.work.served_order[at];
            self.work.served.remove(&id);
            let spent = matches!(self.staged.records.get(&id), Some(Some(_)));
            if spent {
                self.work.retaken.insert(id);
            }
            match self.staged.records.remove(&id) {
                Some(Some(RefreshOutcome::Repainted(mut record))) => {
                    for (_, node) in &record.children {
                        self.work.slotted.remove(node);
                    }
                    self.work.reuse_lists(&mut record);
                }
                // A patched content slots what its committed record does.
                Some(Some(RefreshOutcome::Patched { .. })) => {
                    if let Some(record) = owner.boundary_records.get(&id) {
                        for (_, node) in &record.children {
                            self.work.slotted.remove(node);
                        }
                    }
                }
                Some(None) | None => {}
            }
            self.staged.slot_placements.remove(&id);
            self.work.left_out.insert(id);
        }
        self.work.served_order.truncate(mark.served);
    }

    /// Whether a take-back left `id` out earlier in the pass.
    pub(super) fn was_left_out(&self, id: RenderId) -> bool {
        self.work.left_out.contains(&id)
    }

    /// Whether a take-back unserved `id` after its serve spent its paint flags or layer
    /// requests: serving it again paints it again.
    pub(super) fn retaken(&self, id: RenderId) -> bool {
        self.work.retaken.contains(&id)
    }

    /// The node of a boundary served this pass.
    pub(super) fn node_of(&self, owner: &PipelineOwner, id: RenderId) -> Option<SceneNodeId> {
        match self.staged.records.get(&id) {
            Some(Some(RefreshOutcome::Repainted(record))) => Some(record.node),
            Some(None) => None,
            Some(Some(RefreshOutcome::Patched { .. })) | None => {
                owner.boundary_records.get(&id).map(|record| record.node)
            }
        }
    }

    /// Stages what the pass made of `id`; the placement it carries, the
    /// committed one for a patched content, replaces any staged before.
    pub(super) fn stage_record(&mut self, id: RenderId, refresh_outcome: RefreshOutcome) {
        self.staged.slot_placements.remove(&id);
        self.staged.records.insert(id, Some(refresh_outcome));
    }

    /// Leaves the committed frame as it is but for `content`, once the patch is applied.
    pub(super) fn stage_frame_content(&mut self, content: Arc<BoundaryContent>) {
        self.staged.frame_content = Some(content);
    }

    /// The placement a repaint staged for `id` this pass, if any.
    pub(super) fn staged_placed(&self, id: RenderId) -> Option<SlotPlacement> {
        match self.staged.records.get(&id) {
            Some(Some(RefreshOutcome::Repainted(record))) => Some(record.slot_placement),
            Some(Some(RefreshOutcome::Patched { slot_placement, .. })) => Some(*slot_placement),
            _ => self.staged.slot_placements.get(&id).copied(),
        }
    }

    /// Whether the boundary `id` was painted again in this pass, and not taken back.
    pub(super) fn repainted(&self, id: RenderId) -> bool {
        matches!(
            self.staged.records.get(&id),
            Some(Some(RefreshOutcome::Repainted(_)))
        )
    }

    /// Whether a content this pass made slots `node`.
    pub(super) fn slots(&self, node: SceneNodeId) -> bool {
        self.work.slotted.contains(&node)
    }

    pub(super) fn stage_placed(&mut self, id: RenderId, slot_placement: SlotPlacement) {
        match self.staged.records.get_mut(&id) {
            Some(Some(refresh_outcome)) => *refresh_outcome.placed_mut() = slot_placement,
            _ => {
                self.staged.slot_placements.insert(id, slot_placement);
            }
        }
    }

    pub(super) fn mint_node(&mut self) -> SceneNodeId {
        self.writer.mint_node()
    }

    /// Publishes `content` in place of the one `node` holds: the same entries but for `replaced` of
    /// them, and so a slot for each of `children`.
    pub(super) fn republish(
        &mut self,
        node: SceneNodeId,
        content: &Arc<BoundaryContent>,
        children: &[(RenderId, SceneNodeId)],
        replaced: usize,
    ) {
        self.counts.layers_reused +=
            (content.entries().len() as u64).saturating_sub(replaced as u64);
        self.work
            .slotted
            .extend(children.iter().map(|&(_, node)| node));
        self.publish(node, Arc::clone(content));
    }

    /// `content` with the chunks `redrawn` of the pass's `chunk_patches` in place of its own.
    pub(super) fn with_redrawn(
        &mut self,
        content: &BoundaryContent,
        redrawn: Range<usize>,
    ) -> Arc<BoundaryContent> {
        let chunks = self.work.chunk_patches[redrawn].iter().cloned();
        (self.writer.with_chunks(content, chunks))
            .expect("BUG: a patch names entries of the content it patches")
    }

    pub(super) fn publish(&mut self, node: SceneNodeId, content: Arc<BoundaryContent>) {
        self.work.publishes.push((node, content));
    }

    pub(super) fn place(&mut self, node: SceneNodeId, placement: Offset) {
        self.work.places.push((node, placement));
    }

    /// Slots the child boundary `id`, published at `node`, where the
    /// innermost content stands, and answers whether that is where it is placed.
    ///
    /// A scene node has one place (ADR-0304 §3), so a boundary painted twice in one content
    /// keeps the last, or the last that shows where a group shows nothing of a later one: the place
    /// the presented nodes and the input regions count it at, but where a clip hides a later one whole. The slot of the
    /// other goes when the content ends, so that until then no index into it moves.
    pub(super) fn slot(&mut self, id: RenderId, node: SceneNodeId) -> SlotOutcome {
        self.seal_picture();
        let ComposerScratch {
            builds,
            child_lists,
            slotted,
            ..
        } = &mut *self.work;
        let build = builds
            .last_mut()
            .expect("BUG: paint replays only inside a boundary's content");
        let at = build.builder.slot(node);
        child_lists.push(&mut build.children, (id, node));
        if slotted.insert(node) {
            return SlotOutcome::Once;
        }
        let entries = build.builder.entries();
        let earlier = (0..at.get()).rev().find_map(|earlier| {
            let slot = EntryIndex::try_from(earlier).ok()?;
            let is_slot = matches!(&entries[earlier], Entry::Slot { node: of, .. } if *of == node);
            (is_slot && !build.given_up.contains(&slot)).then_some(slot)
        });
        // One that a patched content keeps, from which the boundary moved here, is no slot of this
        // content.
        let Some(earlier) = earlier else {
            return SlotOutcome::Once;
        };
        if build.builder.is_faded_out(at) && !build.builder.is_faded_out(earlier) {
            build.given_up.push(at);
            SlotOutcome::StandsElsewhere
        } else {
            build.given_up.push(earlier);
            SlotOutcome::Again
        }
    }

    /// Seals the open run and answers where the innermost content stands, for
    /// [`Self::leave_out`] to return to.
    pub(super) fn mark(&mut self) -> ComposerMark {
        self.seal_picture();
        let regrown = self.work.regrown.len();
        let build = self.build();
        ComposerMark {
            content: build.builder.mark(),
            effect_slots: build.effect_slots.len(),
            regrown,
            followers: build.followers.len(),
            children: build.children.len(),
        }
    }

    /// Where the innermost content stands once its open run is sealed: where what is painted
    /// next begins, if it adds anything.
    pub(super) fn place_now(&mut self) -> Place {
        let build = self.build();
        Place::after(
            build.builder.entries().len() + usize::from(!build.open.is_empty()),
            build.effect_slots.len(),
            build.followers.len(),
            build.children.len(),
        )
    }

    /// The paint whose run is open in the innermost content.
    pub(super) fn open_visit(&mut self) -> Option<u64> {
        self.build().open_run.map(|visit| visit.id)
    }

    /// Names `track`, which moves a space opened now, for the sites in it.
    pub(super) fn scrolls(&mut self, track: &Arc<TransformTrack>) -> NonZeroUsize {
        self.work.scrolls.push(Arc::clone(track));
        NonZeroUsize::new(self.work.scrolls.len()).unwrap_or(NonZeroUsize::MIN)
    }

    /// Keeps what a paint of `child` at `spot` added to the innermost content since it stood at
    /// `start` with the run of `open` open, in the stretch that begins at `around`.
    pub(super) fn keep_stretch(
        &mut self,
        child: RenderId,
        spot: Spot,
        (start, open): (Place, Option<u64>),
        around: Around,
        report: WalkReport,
    ) {
        // The last run of the subtree is one of another paint than any run after it, which would
        // seal it: sealed here, it is counted with the subtree.
        if self.open_visit() != open {
            self.seal_picture();
        }
        let len = self.place_now().since(start);
        let serial = self.build().serial;
        let stretch = Stretch {
            within: around.of,
            start: start.since(around.now),
            len,
            report,
            left_by: serial,
            walked_in: serial,
        };
        self.work.reach.stretches.keep(child, stretch, spot);
    }

    /// Copies `left`, the stretch of `child`, out of the content published before, where it
    /// begins at `from`, into the innermost content, in the stretch that begins there at
    /// `around`. Whether it did: nothing is added where the stretch holds the slot of a boundary
    /// that is owed more than its slot.
    pub(super) fn take_over(
        &mut self,
        owner: &PipelineOwner,
        child: RenderId,
        left: &Stretch,
        from: Place,
        around: Place,
    ) -> bool {
        self.try_take_over(owner, child, left, from, around)
            .is_some()
    }

    fn try_take_over(
        &mut self,
        owner: &PipelineOwner,
        child: RenderId,
        left: &Stretch,
        from: Place,
        around: Place,
    ) -> Option<()> {
        let end = from.past(left.len);
        let boundary = self.current_boundary();
        let (effect_slots, followers, children) = if let Some(id) = boundary {
            let record = owner.boundary_records.get(&id)?;
            let slots = (record.effect_slots()).get(from.run(end, |at| at.effect_slots))?;
            (slots, &record.followers.entries, &record.children)
        } else {
            // Its effects are never patched, so it files none.
            let frame = owner.scene_frame.as_ref()?;
            (&[][..], &frame.followers.entries, &frame.children)
        };
        let followers = followers.get(from.run(end, |at| at.followers))?;
        let children = children.get(from.run(end, |at| at.children))?;
        let slots_stand = children.iter().all(|(id, node)| {
            !self.work.served.contains(id)
                && !self.work.unsettled.contains(id)
                && owner.boundary_records.get(id).is_some_and(|record| {
                    record.node == *node && !record.stale && !record.reach_stale
                })
        });
        // What is owed below a child unsettles its stretch, so each stands. A slot of another node
        // would lose the whole frame, so a release build walks the child instead.
        debug_assert!(
            slots_stand,
            "BUG: a settled stretch holds a boundary that is owed more"
        );
        if !slots_stand {
            return None;
        }
        let range = from.run(end, |at| at.entries);
        if range.end > self.build().previous.as_ref()?.content().entries().len() {
            debug_assert!(false, "BUG: a stretch lies in the content it was left in");
            return None;
        }
        let start = self.place_now().since(around);
        if !range.is_empty() {
            self.seal_picture();
        }
        let ComposerScratch {
            builds,
            child_lists,
            slotted,
            effect_owner,
            reach,
            ..
        } = &mut *self.work;
        let build = builds.last_mut()?;
        reach.stretches.copied(child, start, build.serial);
        let previous = build.previous.as_mut()?;
        let base = build.builder.entries().len();
        build.builder.splice(previous.content(), range.clone());
        previous.pass(range.end);
        build.note_taken_over(base..base + range.len());
        let moved = |at: EntryIndex| {
            EntryIndex::try_from(at.get() - range.start + base)
                .expect("BUG: the entry was pushed under this index")
        };
        build.take_effect_slots(effect_owner, effect_slots, moved);
        let followers = followers
            .iter()
            .map(|&(id, at, origin)| (id, moved(at), origin));
        build.followers.extend(followers);
        for &(id, node) in children {
            child_lists.push(&mut build.children, (id, node));
            slotted.insert(node);
        }
        self.counts.layers_reused += (range.len() - children.len()) as u64;
        Some(())
    }

    /// Adds `part`, which this pass painted for the child `child` at `spot`, to the innermost content, in
    /// the stretch that `around` names.
    pub(super) fn splice_part(
        &mut self,
        child: RenderId,
        spot: Spot,
        around: Around,
        part: DrawnPart,
    ) {
        let begins = (self.place_now(), self.open_visit());
        let entries = part.content.entries().len();
        if entries > 0 {
            self.seal_picture();
        }
        let ComposerScratch {
            builds,
            effect_owner,
            ..
        } = &mut *self.work;
        let build = builds.last_mut().expect("BUG: a part lies in a content");
        let base = build.builder.entries().len();
        build.builder.splice(&part.content, 0..entries);
        build.note_taken_over(base..base + entries);
        build.take_effect_slots(effect_owner, &part.effect_slots, |at| {
            EntryIndex::try_from(at.get() + base)
                .expect("BUG: the entry was pushed under this index")
        });
        self.keep_stretch(child, spot, begins, around, part.report);
        // The stretches inside it were left by its own paint.
        (self.work.reach.stretches).walked_again(child, part.serial);
        self.discard_part(part);
    }

    /// Files the ordinals of what the innermost content took over, before a render object of it
    /// may be painted there a second time: the paint goes on from them.
    pub(super) fn file_taken_over(&mut self) {
        let ComposerScratch {
            builds, ordinals, ..
        } = &mut *self.work;
        let Some(build) = builds.last_mut() else {
            return;
        };
        for range in build.taken_over.drain(..) {
            for entry in &build.builder.entries()[range] {
                let (owner, ordinal, chunk) = match entry {
                    Entry::Effect { owner, ordinal, .. } => (*owner, *ordinal, false),
                    Entry::Chunk { chunk, .. } => (chunk.owner(), chunk.ordinal(), true),
                    Entry::Slot { .. } => continue,
                };
                let (effects, chunks) = ordinals.entry((build.serial, owner)).or_default();
                let next = if chunk { chunks } else { effects };
                *next = (*next).max(ordinal + 1);
            }
        }
    }

    /// Drops what was replayed into the innermost content since `mark`: the
    /// paint of a subtree no part of which shows through the clips around it
    /// (ADR-0490 §3). A boundary it slotted or a follower it pushed would show.
    pub(super) fn leave_out(&mut self, mark: ComposerMark) {
        let build = self
            .work
            .builds
            .last_mut()
            .expect("BUG: paint replays only inside a boundary's content");
        debug_assert!(
            build.followers.len() == mark.followers && build.children.len() == mark.children,
            "BUG: a subtree left out pinned nothing in its content"
        );
        // Its open run draws nothing that stays: the run is emptied unsealed
        // and its buffer serves the next one.
        if let Some(open) = build.open_run.take() {
            discard_run(
                self.writer,
                &mut self.exhausted,
                open.owner,
                &mut build.open,
            );
        }
        // Its owners are where they stood, so one painted again later in the
        // content is recorded under the ordinals it has where the subtree is
        // left out unpainted.
        for entry in build.builder.entries_since(&mark.content) {
            let (owner, ordinal, chunk) = match entry {
                Entry::Effect { owner, ordinal, .. } => (*owner, *ordinal, false),
                Entry::Chunk { chunk, .. } => (chunk.owner(), chunk.ordinal(), true),
                Entry::Slot { .. } => continue,
            };
            if let Some((effects, chunks)) = self.work.ordinals.get_mut(&(build.serial, owner)) {
                let next = if chunk { chunks } else { effects };
                *next = (*next).min(ordinal);
            }
        }
        let stays =
            build.builder.entries().len() - build.builder.entries_since(&mark.content).len();
        build.taken_over.retain(|taken| {
            taken.end = taken.end.min(stays);
            taken.start < taken.end
        });
        self.writer.truncate(&mut build.builder, mark.content);
        // An index a record made before the mark took since names an entry
        // the truncation dropped; a record made since goes whole below.
        for at in self.work.regrown.drain(mark.regrown..) {
            if at < mark.effect_slots {
                build.effect_slots[at].1.indices.pop();
            }
        }
        for (owner, _) in build.effect_slots.drain(mark.effect_slots..) {
            self.work.effect_owner.remove(&(build.serial, owner));
        }
    }

    /// Merges a sealed run of `visit`'s paint while keeping its canvas clips
    /// local to that run; a run of another paint seals the open chunk first,
    /// so a chunk's ordinal names its place in one paint of its owner. The
    /// recorder records the next run into the emptied buffer.
    pub(super) fn append_run(&mut self, visit: &PaintVisit, run: &mut DisplayList) {
        // An empty run draws nothing, so it seals nothing; it is still
        // appended for the refusal counts it carries.
        if !run.is_empty() && self.build().open_run.is_none_or(|open| open.id != visit.id) {
            self.seal_picture();
            self.build().open_run = Some(*visit);
        }
        self.build().open.append_isolated(run);
        self.work.recorder.0.record_into(std::mem::take(run));
    }

    /// Seals the open run into a chunk: the one the boundary published
    /// before at the same owner and ordinal, when its paint may keep it
    /// (ADR-0304 §2), else a new recording.
    fn seal_picture(&mut self) {
        let Some(build) = self.work.builds.last_mut() else {
            return;
        };
        let open = build.open_run.take();
        if build.open.is_empty() {
            return;
        }
        let mut list = std::mem::take(&mut build.open);
        self.work.run_peak = self.work.run_peak.max(list.len());
        let Some(open) = open else {
            debug_assert!(
                false,
                "BUG: a non-empty run has the render object that painted it"
            );
            return;
        };
        let ordinal = &mut self
            .work
            .ordinals
            .entry((build.serial, open.owner))
            .or_default()
            .1;
        let lineage = self.writer.current().id().lineage();
        // A clean paint records its previous commands by the flags that say
        // so; any other keeps its chunk when it is seen to have recorded them
        // again, as an ancestor a descendant's mark walked through does.
        let kept = match &mut build.previous {
            Some(previous) => {
                let values = &mut self.work.command_values;
                self.work
                    .chunk_index
                    .kept(previous, open.owner, *ordinal, lineage)
                    .filter(|chunk| open.clean || chunk.commands().draws_as(&list, values))
            }
            None => None,
        };
        let chunk = if let Some(chunk) = kept {
            // The run just recorded is the kept chunk's commands again. A paragraph shaped anew for it
            // is one the chunk does not hold.
            if list.shares_callers_values(chunk.commands()) {
                list.clear();
            } else {
                discard_run(self.writer, &mut self.exhausted, open.owner, &mut list);
            }
            self.counts.layers_reused += 1;
            chunk
        } else {
            let Ok(version) = self.writer.next_content_version() else {
                // The patch cannot be applied either; its refusal renews the
                // lineage and the next frame repaints in full.
                self.exhausted = true;
                return;
            };
            self.counts.layers_produced += 1;
            // Written into a chunk the scene owner reclaimed when it holds one.
            self.writer.chunk(open.owner, *ordinal, version, &mut list)
        };
        *ordinal += 1;
        build.builder.chunk(chunk);
        self.work.trim_run_buffer(&mut list);
        self.build().open = list;
    }

    /// Pushes `layer`, an effect `owner` painted, and opens it.
    pub(super) fn push_layer(&mut self, owner: RenderId, layer: EffectLayer) -> EntryIndex {
        self.seal_picture();
        let build = self
            .work
            .builds
            .last_mut()
            .expect("BUG: paint replays only inside a boundary's content");
        let ordinal = &mut self
            .work
            .ordinals
            .entry((build.serial, owner))
            .or_default()
            .0;
        let index = build.builder.push_effect(layer, owner, *ordinal);
        *ordinal += 1;
        self.counts.layers_produced += 1;
        index
    }

    pub(super) fn pop_layer(&mut self) {
        self.seal_picture();
        let closed = self.build().builder.pop_effect();
        debug_assert!(
            closed.is_some(),
            "composer pop without matching push — fragment scope ops are \
             balanced by the recorder, so an underflow means the replay \
             loop pushed/popped asymmetrically",
        );
    }

    /// Files the effect at `index` as one of `render_id`'s own, built at `origin` and read by the
    /// walk as `reach`, for a later composited-layer update.
    pub(super) fn record_effect_layer(
        &mut self,
        render_id: RenderId,
        index: EntryIndex,
        origin: Offset,
        reach: OwnReach,
    ) {
        let build = self
            .work
            .builds
            .last_mut()
            .expect("BUG: paint replays only inside a boundary's content");
        if let Some(&at) = self.work.effect_owner.get(&(build.serial, render_id)) {
            build.effect_slots[at].1.indices.push(index);
            self.work.regrown.push(at);
        } else {
            self.work
                .effect_owner
                .insert((build.serial, render_id), build.effect_slots.len());
            let mut indices = SmallVec::new();
            indices.push(index);
            build.effect_slots.push((
                render_id,
                EffectSlots {
                    indices,
                    origin,
                    reach,
                },
            ));
        }
    }

    /// Notes the follower effect at `index`, pushed by `render_id` painting at
    /// `origin`, to place for hit-testing once the patch is applied.
    pub(super) fn record_follower_correlation(
        &mut self,
        render_id: RenderId,
        index: EntryIndex,
        origin: Offset,
    ) {
        self.build().followers.push((render_id, index, origin));
    }

    /// Ends the frame node's content and publishes it.
    pub(super) fn finish_frame(
        &mut self,
        owner: &PipelineOwner,
        root: RenderId,
        root_is_boundary: bool,
    ) {
        let build = self.end_boundary();
        let lineage = self.writer.current().id().lineage();
        let node = match &owner.scene_frame {
            Some(frame) if frame.node.lineage() == lineage => frame.node,
            _ => self.mint_node(),
        };
        let painted_in = build.painted_in();
        let content = build.builder.finish_shared();
        self.publish(node, Arc::clone(&content));
        self.staged.frame = Some(FrameRecord {
            painted_in,
            node,
            root,
            root_is_boundary,
            followers: RecordedFollowers {
                entries: build.followers,
                placed: false,
            },
            children: build.children,
            content,
        });
    }

    /// Retires what no content names any longer, hands the buffered patch to
    /// the writer, and returns what the owner commits; the pass's consumed
    /// updates, reached nodes and child paint orders stay in its working
    /// collections.
    pub(super) fn finish(mut self, owner: &PipelineOwner, lineage: Lineage) -> PaintOutcome {
        debug_assert!(
            self.work.builds.is_empty(),
            "BUG: a boundary's content was left open"
        );
        self.discard_drawn_parts();
        let mut republished = std::mem::take(&mut self.work.republished);
        // The boundaries a republished content no longer slots, with every
        // boundary recorded under them: unplaced by their parent's latest
        // layout, left out for a clip, or moved to a parent that did not slot
        // them this pass.
        let mut retiring = std::mem::take(&mut self.work.retiring);
        republished.clear();
        retiring.clear();
        republished.extend(self.work.publishes.iter().map(|(node, _)| *node));
        let old_children = |id: &Option<RenderId>| -> &[(RenderId, SceneNodeId)] {
            match id {
                Some(id) => owner
                    .boundary_records
                    .get(id)
                    .map_or(&[][..], |record| &record.children[..]),
                None => owner
                    .scene_frame
                    .as_ref()
                    .map_or(&[][..], |frame| &frame.children[..]),
            }
        };
        let mut republished_boundaries: SmallVec<[Option<RenderId>; 8]> = self
            .staged
            .records
            .iter()
            .filter_map(|(id, record)| record.as_ref().map(|_| Some(*id)))
            .collect();
        if self.staged.frame.is_some() {
            republished_boundaries.push(None);
        }
        for boundary in &republished_boundaries {
            retiring.boundaries(old_children(boundary).iter().copied(), &self.work.slotted);
        }
        // Nodes of a scene whose records the owner dropped: retired while the
        // version this patch applies to still holds them. The frame this pass
        // published replaces the one the host slotted; a pass without one
        // leaves them for the pass that has.
        let current = self.writer.current();
        let abandoned = if self.staged.frame.is_some() {
            &owner.abandoned_nodes[..]
        } else {
            &[]
        };
        for &node in abandoned {
            if node.lineage() == lineage && current.node(node).is_some() {
                retiring.node(node, &self.work.slotted);
            }
        }
        // Removed boundaries: retired once no unchanged parent names them,
        // with the boundaries that moved out of them to a parent that did not
        // slot them this pass.
        let parent_of = |node| current.node(node).and_then(flui_layer::SceneNode::parent);
        self.staged.orphans_read = owner.orphans.len();
        let mut orphans = std::mem::take(&mut self.staged.orphans);
        orphans.clear();
        orphans.extend(
            owner
                .orphans
                .iter()
                .filter(|orphan| {
                    orphan.node.lineage() == lineage && current.node(orphan.node).is_some()
                })
                .cloned(),
        );
        loop {
            retiring.drop_records(owner, &mut self.staged.records, &mut self.work.slotted);
            let before = orphans.len();
            orphans.retain(|orphan| {
                let node = orphan.node;
                let free = parent_of(node).is_none_or(|parent| {
                    republished.contains(&parent) || retiring.contains(parent)
                });
                let retired =
                    retiring.contains(node) || free && retiring.node(node, &self.work.slotted);
                if retired {
                    // The list of a boundary removed after a pass that is applied since names
                    // what it slotted before that pass.
                    let slotted_there = orphan
                        .children
                        .iter()
                        .copied()
                        .filter(|&(_, child)| parent_of(child) == Some(node));
                    retiring.boundaries(slotted_there, &self.work.slotted);
                }
                !retired
            });
            if orphans.len() == before {
                break;
            }
        }
        self.staged.orphans = orphans;
        // A boundary left out for a clip keeps no record, whether or not a
        // content named it before, unless a later placement served it again.
        for id in self.work.left_out.drain() {
            if self.work.served.contains(&id) {
                continue;
            }
            self.staged.records.entry(id).or_insert(None);
        }
        self.work.retaken.clear();
        self.work.served_order.clear();
        self.work.unsettled.clear();

        let mut ops = 0u64;
        for (node, content) in self.work.publishes.drain(..) {
            self.writer.push(SceneOp::Publish { node, content });
            ops += 1;
        }
        for (node, offset) in self.work.places.drain(..) {
            let placement = Placement::try_new(offset)
                .expect("BUG: a boundary is placed only at a finite offset");
            self.writer.push(SceneOp::Place { node, placement });
            ops += 1;
        }
        for node in retiring.nodes.drain(..) {
            self.writer.push(SceneOp::Retire { node });
            ops += 1;
        }
        if self.exhausted {
            tracing::warn!("paint: scene content versions exhausted; the patch will be refused");
        }
        self.work.republished = republished;
        self.work.retiring = retiring;
        self.staged.ops = ops;
        let staged = std::mem::take(&mut self.staged);
        let mut counts = self.counts;
        counts.canvases_measured = self.work.recorder.0.take_canvases_measured();
        PaintOutcome { staged, counts }
    }
}

/// Empties `run`, a recording of `owner` that nothing keeps, into room for the next one.
///
/// A recording that holds a caller's value goes to the scene's owner instead: dropping it runs
/// a caller's code, which may reach the pipeline, and the walk has it borrowed (ADR-0490 §4).
fn discard_run(
    writer: &mut SceneWriter<'_>,
    exhausted: &mut bool,
    owner: RenderId,
    run: &mut DisplayList,
) {
    if !run.holds_callers_value() {
        run.clear();
        return;
    }
    let Ok(version) = writer.next_content_version() else {
        // The pass is refused, as one whose chunks found the sequence spent.
        *exhausted = true;
        drop_contained(std::mem::take(run));
        return;
    };
    let mut content = BoundaryContent::builder();
    content.chunk(writer.chunk(owner, 0, version, run));
    writer.discard(content.finish_shared());
}
