//! Paints of a few render objects of a boundary, whose chunks take the place of the ones they
//! drew before (ADR-0642).
//!
//! A mark for paint names a render object, and the queue names the boundary it is drawn in. A
//! walk of the boundary comes to each child on the way to the marked one and copies what it left,
//! so one dot that changed its colour costs what stands beside it. Here only the innermost
//! [`Stretch`] that holds the changed render object is walked, at the
//! spot it was last painted at, into a content of its own. Where that holds entry for entry what
//! the stretch held, but for its chunks, the boundary's content is published again with those
//! chunks replaced and everything else shared. Where only how far it reaches is another, the stretch
//! around it is tried next.
//!
//! What makes the rest of the boundary stand is what makes a stretch stand in a walk
//! ([`stretches`](super::stretches)): a render object records by its own state, its layout, its
//! spot and its anchor, and each change of those marks it. Every render object above the walked
//! stretch was marked for what is below it alone.
//!
//! As layer updates are, each boundary is settled before the pass serves any: a boundary that
//! cannot be painted so is painted whole, and those it slots wait for it.

use std::ops::Range;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_layer::BoundaryContent;
use smallvec::SmallVec;

use super::super::PipelineOwner;
use super::composer::FragmentComposer;
use super::effect_layers::EffectSlots;
use super::reach::WalkReport;
use super::stretches::{Around, PaintSerial, Place, Spot, Stretch, Stretches};
use super::{ContentPatch, PaintInputs, PaintSite};

/// A part of a boundary's content to paint again for a change in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct ChangedPart {
    /// The boundary that holds it.
    boundary: RenderId,
    /// The child whose stretch it is.
    child: RenderId,
    /// The highest render object of the boundary that changed itself, in the part: the one to mark
    /// again where the boundary is painted whole after all.
    changed: RenderId,
    /// The render object whose mark led to it.
    marked: RenderId,
}

impl ChangedPart {
    /// Whether one paint serves both.
    fn is_same_part(&self, other: &Self) -> bool {
        self.child == other.child
    }
}

/// What a paint of a part came to.
enum PartPaint {
    /// What changed is the chunks it added to the pass's `chunk_patches`.
    Stands,
    /// The same, but for how far it reaches or what the walks above it read of it.
    ReachesElsewhere,
    /// What it holds besides its chunks changed, or may have.
    Differs,
}

/// What a paint of a part learned of it.
#[derive(Debug)]
pub(super) struct PaintedPart {
    pub(super) child: RenderId,
    /// Where it was painted.
    pub(super) spot: Spot,
    pub(super) report: WalkReport,
    /// The paint.
    pub(super) serial: PaintSerial,
}

/// A part painted in this pass, kept until its boundary is settled: a walk of the whole boundary
/// takes it over, so that no render object is painted twice for one frame.
#[derive(Debug)]
pub(super) struct DrawnPart {
    pub(super) content: Arc<BoundaryContent>,
    pub(super) effect_slots: Vec<(RenderId, EffectSlots)>,
    pub(super) spot: Spot,
    pub(super) report: WalkReport,
    pub(super) serial: PaintSerial,
    /// What was marked again after it, to be cleared where it is taken over.
    marked_again: SmallVec<[MarkedAgain; 1]>,
    /// Whether its paint came to each change in it: not to one under a layer that shows nothing, or
    /// under a render object that panicked.
    reached_every_change: bool,
}

impl DrawnPart {
    pub(super) fn new(
        painted: PaintedPart,
        content: Arc<BoundaryContent>,
        effect_slots: Vec<(RenderId, EffectSlots)>,
    ) -> Self {
        let PaintedPart {
            child: _,
            spot,
            report,
            serial,
        } = painted;
        Self {
            content,
            effect_slots,
            spot,
            report,
            serial,
            marked_again: SmallVec::new(),
            reached_every_change: true,
        }
    }
}

/// The marks set again after a paint of a part spent them: on `lowest` and the render objects over
/// it up to the child of the part.
#[derive(Clone, Copy, Debug)]
struct MarkedAgain {
    lowest: RenderId,
    /// Whether `lowest` is marked as changed itself, by this.
    changed: bool,
}

/// What a boundary, or the frame of a root that is none, was last published with.
#[derive(Clone, Copy)]
pub(super) struct Published<'a> {
    pub(super) content: &'a Arc<BoundaryContent>,
    /// Where what the root render object of it painted begins: past the layer of the frame's own.
    starts: Place,
    /// The paint that left it.
    painted_in: PaintSerial,
    /// The effect layers of its nodes that an update can rebuild; `None` for the frame, which is
    /// painted for one.
    pub(super) effect_slots: Option<&'a [(RenderId, EffectSlots)]>,
}

impl Published<'_> {
    /// Where the part of `child` lies in the content, and the site to paint it at
    /// again. `None` where a paint of it alone cannot stand for a walk of the boundary, or spares
    /// little of one.
    fn standing_part(
        self,
        stretches: &Stretches,
        child: RenderId,
    ) -> Option<(Stretch, Spot, PaintSite)> {
        let (mut before, stretch, spot) = stretches.standing(child, self.painted_in)?;
        before.at = self.starts.past(before.at);
        // A slotted boundary may be owed more than its slot, and a follower is placed by the record.
        if stretch.len.children > 0 || stretch.len.followers > 0 {
            return None;
        }
        let len = stretch.len.entries as usize;
        if len > SMALL_PART && len > self.content.entries().len() / 2 {
            return None;
        }
        let site = spot.site(Around {
            of: Some(child),
            before: Some(before),
            now: Place::default(),
        })?;
        Some((stretch, spot, site))
    }
}

/// As many parts of a boundary are painted in place whatever its size.
const FEW_PARTS: usize = 16;

/// One part in as many entries of a larger content is painted in place. Each costs the way up from
/// its render object and a content of its own, where a walk of the boundary costs a look at each
/// child.
const PARTS_SHARE: usize = 8;

/// How many marks a part has room for in a frame that is worth a look at each: several may lie in
/// one part, and the limit of the parts is asked once it is known which.
const MARKS_A_PART: usize = 4;

/// How many parts, each around the one before it, are tried for one change.
const MOST_WIDENED: usize = 8;

/// A part of as many entries is painted in place however little of the content is beside it. One of
/// more entries than that and than half of the content is left to the walk of the boundary: it spares
/// less than half of it, and costs a copy of the part where it does not take the place of the one
/// before.
const SMALL_PART: usize = 64;

/// How many parts of `content` are painted in place at most.
fn most_parts(content: &BoundaryContent) -> usize {
    FEW_PARTS.max(content.entries().len() / PARTS_SHARE)
}

impl PipelineOwner {
    /// Paints what changed in each boundary queued for a repaint in place, where that can be done,
    /// and fills `patches` with what it made, the chunks in the composer's scratch. A queued
    /// boundary that is not among them after it is painted whole.
    pub(super) fn paint_in_place(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        inputs: &PaintInputs<'_>,
        patches: &mut Vec<(RenderId, ContentPatch)>,
    ) {
        // A pass that unwound spent flags, so that what changed is no longer told by them.
        if !composer.after_commit() {
            return;
        }
        let Some(marked) = self.scheduler.marked_for_paint() else {
            return;
        };
        // A mark costs the way up from it: a frame that changed much is painted whole without one.
        let few = (self.scheduler.queued_for_paint())
            .filter_map(|id| self.published(id))
            .map(|published| most_parts(published.content))
            .sum::<usize>();
        if marked.len() > few.saturating_mul(MARKS_A_PART) {
            return;
        }
        let mut parts = std::mem::take(&mut composer.work.changed_parts);
        parts.clear();
        // One boundary after another: a mark that leads to no part keeps its boundary whole.
        let mut whole = std::mem::take(&mut composer.work.painted_whole);
        whole.clear();
        for &marked in marked {
            if let Some((boundary, part)) = self.changed_part(composer, marked) {
                match part {
                    Some(part) => parts.push(part),
                    None => {
                        whole.insert(boundary);
                    }
                }
            }
        }
        parts.sort_unstable_by_key(|part| (part.boundary, part.child));
        let mut end = 0;
        while let Some(boundary) = parts.get(end).map(|part| part.boundary) {
            let start = end;
            end += parts[start..].partition_point(|part| part.boundary == boundary);
            let parts = &mut parts[start..end];
            if whole.contains(&boundary) || !self.scheduler.is_queued_for_repaint(boundary) {
                continue;
            }
            let Some(published) = self.published(boundary) else {
                continue;
            };
            self.take_parts_in_others(parts);
            let distinct = parts.chunk_by(|one, two| one.child == two.child).count();
            if distinct > most_parts(published.content) {
                continue;
            }
            if let Some(chunks) = self.paint_parts(composer, published, parts, inputs) {
                patches.push((boundary, ContentPatch::Chunks(chunks)));
            }
        }
        composer.work.changed_parts = parts;
        composer.work.painted_whole = whole;
    }

    /// Counts each of `parts`, all of one boundary, that lies in another of them with that one, whose
    /// walk serves it, and sorts them by part.
    fn take_parts_in_others(&self, parts: &mut [ChangedPart]) {
        if let [first, .., last] = parts
            && first.child != last.child
        {
            let children: SmallVec<[RenderId; 8]> = parts.iter().map(|part| part.child).collect();
            for part in parts.iter_mut() {
                let mut at = self.render_tree.parent(part.child);
                while let Some(id) = at.filter(|&id| id != part.boundary) {
                    if children.binary_search(&id).is_ok() {
                        part.child = id;
                    }
                    at = self.render_tree.parent(id);
                }
            }
            parts.sort_unstable_by_key(|part| part.child);
        }
    }

    /// Paints `parts`, all those of one boundary. Answers where the chunks that changed lie in the
    /// pass's `chunk_patches`, or `None` where the boundary is to be painted whole: that walk takes
    /// over each part painted here.
    fn paint_parts(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        published: Published<'_>,
        parts: &mut [ChangedPart],
        inputs: &PaintInputs<'_>,
    ) -> Option<Range<usize>> {
        // Asked of each before one is painted: what is not worth a try costs none.
        if !parts.chunk_by(ChangedPart::is_same_part).all(|same| {
            (published.standing_part(&composer.work.reach.stretches, same[0].child)).is_some()
        }) {
            return None;
        }
        let chunks = composer.work.chunk_patches.len();
        let mut start = 0;
        // One walk of a part serves each change in it.
        while let Some(part) = parts.get(start) {
            let end = start + parts[start..].partition_point(|other| other.child == part.child);
            if !self.paint_part_in_reach(composer, published, parts, start..end, inputs) {
                composer.work.chunk_patches.truncate(chunks);
                // Those after it stand as they were marked.
                self.mark_parts_again(composer, &parts[..end]);
                return None;
            }
            start = end;
        }
        for part in &*parts {
            if let Some(drawn) = composer.work.drawn_parts.remove(&part.child) {
                composer.discard_part(drawn);
            }
            self.clear_marks_over(part);
        }
        #[cfg(any(test, feature = "testing"))]
        for _ in parts.chunk_by(ChangedPart::is_same_part) {
            self.probes.part_painted_in_place();
        }
        Some(chunks..composer.work.chunk_patches.len())
    }

    /// Paints the part `same` of `parts` names, or, where that reaches elsewhere than it did, the
    /// one around it, which may reach as far all the same: a text that grew in a row with a
    /// background. Each takes over the one before it, so that only what lies between is painted
    /// too. Says whether one stands for a walk of the boundary.
    fn paint_part_in_reach(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        published: Published<'_>,
        parts: &mut [ChangedPart],
        same: Range<usize>,
        inputs: &PaintInputs<'_>,
    ) -> bool {
        for _ in 0..MOST_WIDENED {
            let chunks = composer.work.chunk_patches.len();
            let part = parts[same.start];
            match self.paint_part(composer, published, &part, inputs) {
                PartPaint::Stands => return true,
                PartPaint::Differs => return false,
                PartPaint::ReachesElsewhere => {}
            }
            let Some(wider) = self.part_around(composer, published, &part) else {
                return false;
            };
            let holds_another = (parts.iter().enumerate())
                .any(|(at, other)| !same.contains(&at) && self.is_in(other.child, wider));
            if holds_another {
                return false;
            }
            composer.work.chunk_patches.truncate(chunks);
            self.mark_parts_again(composer, &parts[same.clone()]);
            for part in &mut parts[same.clone()] {
                part.child = wider;
            }
        }
        false
    }

    /// The child whose stretch is the next one around that of `part`, if it is worth a paint.
    fn part_around(
        &self,
        composer: &FragmentComposer<'_, '_, '_>,
        published: Published<'_>,
        part: &ChangedPart,
    ) -> Option<RenderId> {
        let stretches = &composer.work.reach.stretches;
        let mut at = self.render_tree.parent(part.child)?;
        while at != part.boundary {
            if stretches.standing(at, published.painted_in).is_some() {
                return published.standing_part(stretches, at).map(|_| at);
            }
            at = self.render_tree.parent(at)?;
        }
        None
    }

    /// Whether `id` is `root` or below it.
    fn is_in(&self, id: RenderId, root: RenderId) -> bool {
        let mut at = Some(id);
        while let Some(id) = at {
            if id == root {
                return true;
            }
            at = self.render_tree.parent(id);
        }
        false
    }

    /// [`Self::mark_part_again`] of each of `parts`, all painted, once it is noted which changes their
    /// paints came to.
    fn mark_parts_again(&self, composer: &mut FragmentComposer<'_, '_, '_>, parts: &[ChangedPart]) {
        for part in parts {
            let is_reached = (self.render_tree.get(part.marked))
                .is_none_or(|node| !node.owes_change_of_its_own());
            if let Some(drawn) = composer.work.drawn_parts.get_mut(&part.child) {
                drawn.reached_every_change &= is_reached;
            }
        }
        for part in parts {
            self.mark_part_again(composer, part);
        }
    }

    /// Takes the part of `child` that this pass painted for a patch that did not come to be into
    /// the content being built, where the walk of the whole boundary comes to it at `site`, and
    /// answers what its paint learned. `None` where there is none for this site: its marks stand, and
    /// the walk paints it.
    pub(super) fn adopt_part(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child: RenderId,
        site: PaintSite,
    ) -> Option<WalkReport> {
        if composer.work.drawn_parts.is_empty() {
            return None;
        }
        let part = composer.work.drawn_parts.remove(&child)?;
        let spot = Spot::from(site);
        if !part.spot.records_alike(&spot, part.report.reach, false) {
            composer.discard_part(part);
            return None;
        }
        for &again in &part.marked_again {
            self.clear_mark_again(child, again);
        }
        #[cfg(any(test, feature = "testing"))]
        (self.probes).part_taken_over(!part.reached_every_change);
        let report = part.report;
        composer.splice_part(child, spot, site.around, part);
        Some(report)
    }

    /// What the boundary `id` was last published with, or the frame's content for a root that is no
    /// boundary. `None` where the next paint of it may take nothing over.
    fn published(&self, id: RenderId) -> Option<Published<'_>> {
        if let Some(record) = self.boundary_records.get(&id) {
            if record.stale || record.reach_stale {
                return None;
            }
            return Some(Published {
                content: &record.content,
                starts: Place::default(),
                painted_in: record.painted_in?,
                effect_slots: Some(record.effect_slots()),
            });
        }
        let frame = self.scene_frame.as_ref()?;
        let is_boundary = self.render_tree.get(id)?.is_repaint_boundary();
        // A frame published anew also retires the nodes of a scene before it.
        let stands = frame.root == id
            && !frame.root_is_boundary
            && !is_boundary
            && self.abandoned_nodes.is_empty();
        stands.then_some(Published {
            content: &frame.content,
            starts: Place::IN_FRAME,
            painted_in: frame.painted_in?,
            effect_slots: None,
        })
    }

    /// Publishes the frame of `root` with the chunks a paint in place drew again.
    pub(super) fn publish_redrawn_frame(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        root: RenderId,
        redrawn: std::ops::Range<usize>,
    ) {
        composer.work.visited.insert(root);
        // What changed may draw as before.
        if let Some(frame) = &self.scene_frame
            && !redrawn.is_empty()
        {
            let replaced = redrawn.len();
            let content = composer.with_redrawn(&frame.content, redrawn);
            composer.republish(frame.node, &content, &frame.children, replaced);
            composer.stage_frame_content(content);
        }
    }

    /// The boundary `marked` is drawn in, and the part of its content to paint again for it: `None`
    /// for the part where the boundary has to be painted whole. `None` where no boundary with
    /// retained output is over it.
    fn changed_part(
        &self,
        composer: &FragmentComposer<'_, '_, '_>,
        marked: RenderId,
    ) -> Option<(RenderId, Option<ChangedPart>)> {
        // The highest that changed itself: a layout of a render object may have moved each below it.
        let mut changed = marked;
        let mut at = marked;
        let boundary = loop {
            let node = self.render_tree.get(at)?;
            if node.owes_change_of_its_own() {
                changed = at;
            }
            if node.is_repaint_boundary_flag() && node.was_repaint_boundary() {
                break at;
            }
            let Some(parent) = self.render_tree.parent(at) else {
                // The root, whose content is the frame's where it is no boundary.
                break at;
            };
            at = parent;
        };
        let part = || {
            let painted_in = self.published(boundary)?.painted_in;
            let mut child = changed;
            while child != boundary {
                if composer
                    .work
                    .reach
                    .stretches
                    .standing(child, painted_in)
                    .is_some()
                {
                    return Some(ChangedPart {
                        boundary,
                        child,
                        changed,
                        marked,
                    });
                }
                child = self.render_tree.parent(child)?;
            }
            None
        };
        Some((boundary, part()))
    }

    /// Paints `part` of the content `published` holds, and adds to the pass's `chunk_patches` each chunk
    /// that is not the one before it.
    fn paint_part(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        published: Published<'_>,
        part: &ChangedPart,
        inputs: &PaintInputs<'_>,
    ) -> PartPaint {
        let Some((stretch, spot, site)) =
            published.standing_part(&composer.work.reach.stretches, part.child)
        else {
            return PartPaint::Differs;
        };
        let Some(before) = site.around.before else {
            return PartPaint::Differs;
        };
        let from = before.at;
        let served = composer.serve_mark();
        let serial = self.paint_serials.next();
        let id = published.effect_slots.is_some().then_some(part.boundary);
        composer.begin_boundary(id, Some(published.content), serial);
        composer.look_from(from);
        let report = self.paint_subtree(composer, part.child, site, inputs);
        let drawn = PaintedPart {
            child: part.child,
            spot,
            report,
            serial,
        };
        let same = composer.end_part(self, published, from, stretch.len, served, drawn);
        if !same {
            return PartPaint::Differs;
        }
        if report != stretch.report {
            return PartPaint::ReachesElsewhere;
        }
        composer
            .work
            .reach
            .stretches
            .walked_again(part.child, serial);
        PartPaint::Stands
    }

    /// Lets the walk of the whole boundary find what a paint of `part` found: its flags are spent, and
    /// what it left is in no content. A render object it did not reach has its marks.
    fn mark_part_again(&self, composer: &mut FragmentComposer<'_, '_, '_>, part: &ChangedPart) {
        composer.work.reach.stretches.forget(part.child);
        let mut lowest = None;
        let mut at = Some(part.changed);
        while let Some(id) = at
            && let Some(node) = self.render_tree.get(id)
        {
            if !node.needs_paint() {
                lowest.get_or_insert(id);
                node.mark_paint_flag();
            }
            at = (id != part.child)
                .then(|| self.render_tree.parent(id))
                .flatten();
        }
        let changed = lowest == Some(part.changed)
            && (self.render_tree.get(part.changed)).is_some_and(|node| !node.mark_paint_changed());
        if let Some(lowest) = lowest
            && let Some(drawn) = composer.work.drawn_parts.get_mut(&part.child)
        {
            (drawn.marked_again).push(MarkedAgain { lowest, changed });
        }
    }

    /// Takes back what [`Self::mark_part_again`] marked in the part of `child`.
    fn clear_mark_again(&self, child: RenderId, again: MarkedAgain) {
        if again.changed
            && let Some(node) = self.render_tree.get(again.lowest)
        {
            node.take_paint_changed();
        }
        let mut at = Some(again.lowest);
        while let Some(id) = at
            && let Some(node) = self.render_tree.get(id)
        {
            node.clear_needs_paint();
            at = (id != child).then(|| self.render_tree.parent(id)).flatten();
        }
    }

    /// Clears the marks of the render objects over `part`, which `part` was all that they had
    /// changed below them.
    fn clear_marks_over(&self, part: &ChangedPart) {
        let mut at = self.render_tree.parent(part.child);
        while let Some(id) = at
            && let Some(node) = self.render_tree.get(id)
        {
            node.clear_needs_paint();
            at = (id != part.boundary)
                .then(|| self.render_tree.parent(id))
                .flatten();
        }
    }
}
