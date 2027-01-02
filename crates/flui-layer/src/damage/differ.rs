//! [`LayerDiffer`]: one walk per frame that records each stamped boundary's
//! content token, placement and own region, and a comparison against the
//! previous frame's records.

use std::ops::Range;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_foundation::{LayerId, RenderId, SlotIndex, SlotKey};
use flui_painting::DamageExtent;
use flui_painting::paint::ImageFilter;

use super::DamageMode;
use super::closure::{Closure, Closures, FilterReads, close_over, filter_closure, is_projective};
use crate::scene::ToSurface;
use crate::{
    ContentToken, DamageRect, DamageRegion, FullReason, Layer, Region, ResyncReason, StampedTree,
    resolve_follower_transform,
};

/// Produces a frame's [`DamageRegion`] by comparing its repaint-boundary
/// stamps with the previous frame's.
///
/// Holds one frame of records: for every stamped layer, its boundary's
/// [`ContentToken`], its placement (the accumulated transform and the effect
/// layers above it) and its own region in surface pixels. A boundary
/// contributes damage when it was added (its new region), removed (its old
/// region), or kept with a different token or placement (both), or kept but
/// painted in a different order relative to the other kept boundaries (both:
/// every kept boundary outside the longest run still in its old order).
/// Content that cannot be vouched for by a token, such as a picture's
/// external-texture draws or anything under a follower, is damaged on every
/// frame at its old and new positions. The damage then closes over the
/// [`read_closure`](super::closure::read_closure) of every effect of the
/// current frame, and the backdrop groups of both, with [`close_over`]: a
/// filter whose reads or writes meet it takes both, to a fixed point, a group
/// takes the rect over its members, and a filter without a bound makes the
/// frame `Full(Unbounded)`.
///
/// The answer is [`DamageRegion::Full`] when the frames cannot be paired,
/// with its [`FullReason`]: the first frame, a surface size change, a root
/// that no boundary stamped or whose boundary or placement changed, or a
/// boundary stamped twice (`Resync(Rebuilt)`), a non-finite damaged area, or
/// one above the mode's `full_above` fraction. It is
/// [`DamageRegion::Unchanged`] when nothing differs, and otherwise a
/// [`Region`] of the one rectangle covering every change.
///
/// Damage is relative to the previous scene passed to [`Self::diff`]. A caller
/// that renders a scene some other way (a plugin frame, a recovery path) calls
/// [`Self::forget`] so the next diff does not assume the screen shows the
/// scene this differ last saw.
#[derive(Debug)]
pub struct LayerDiffer {
    mode: DamageMode,
    has_previous: bool,
    previous: Frame,
    current: Frame,
    scratch: DifferScratch,
}

#[derive(Debug, Clone, Copy)]
struct KeptBoundary {
    old_order: usize,
    old_region: Option<Rect<f64>>,
    new_region: Option<Rect<f64>>,
}

#[derive(Debug, Default)]
struct DifferScratch {
    filters: Vec<ForegroundFilter>,
    chain: Vec<(Option<usize>, usize)>,
    stack: Vec<(LayerId, Ctx)>,
    closures: Closures,
    kept: Vec<KeptBoundary>,
    tails: Vec<usize>,
    links: Vec<Option<usize>>,
    in_place: Vec<bool>,
}

impl Default for LayerDiffer {
    fn default() -> Self {
        Self::new(DamageMode::default())
    }
}

impl LayerDiffer {
    /// A differ with no previous frame, so its first diff is `Full`.
    #[must_use]
    pub fn new(mode: DamageMode) -> Self {
        Self {
            mode,
            has_previous: false,
            previous: Frame::empty(),
            current: Frame::empty(),
            scratch: DifferScratch::default(),
        }
    }

    /// Switches mode. Any switch forgets the previous frame, so the next diff
    /// is `Full`; switching [`DamageMode::Off`] also releases its records.
    pub fn set_mode(&mut self, mode: DamageMode) {
        self.mode = mode;
        self.has_previous = false;
        if matches!(mode, DamageMode::Off) {
            self.previous = Frame::empty();
            self.current = Frame::empty();
            self.scratch = DifferScratch::default();
        }
    }

    /// Drops the previous frame's records, so the next diff is `Full`.
    pub fn forget(&mut self) {
        self.has_previous = false;
        self.previous.clear();
    }

    /// How many boundary records the differ holds from the previous frame,
    /// zero with the mode off.
    #[must_use]
    pub fn retained_boundaries(&self) -> usize {
        if self.has_previous {
            self.previous.records.len()
        } else {
            0
        }
    }

    #[cfg(test)]
    pub(super) fn max_index_capacity(&self) -> usize {
        self.previous
            .index
            .capacity()
            .max(self.current.index.capacity())
    }

    #[cfg(test)]
    pub(super) fn max_records_capacity(&self) -> usize {
        self.previous
            .records
            .capacity()
            .max(self.current.records.capacity())
    }

    /// What the effects of the frames read and wrote as the last [`Self::diff`] that found damage
    /// closed it over them.
    #[must_use]
    pub fn closures(&self) -> &Closures {
        &self.scratch.closures
    }

    /// The damage of `tree` against the stamped tree this differ saw last, on
    /// a surface of `surface` physical pixels `(width, height)`.
    pub fn diff(&mut self, tree: &StampedTree, surface: (u32, u32)) -> DamageRegion {
        let DamageMode::On { full_above } = self.mode else {
            self.has_previous = false;
            self.previous = Frame::empty();
            self.current = Frame::empty();
            self.scratch = DifferScratch::default();
            return DamageRegion::Full(FullReason::DamageOff);
        };
        if surface.0 == 0 || surface.1 == 0 {
            self.forget();
            return DamageRegion::Full(FullReason::SurfaceChanged);
        }
        let captured = self.current.capture(tree, surface, &mut self.scratch);
        match (self.has_previous, captured) {
            (true, true) => {
                let region = compare(&self.previous, &self.current, full_above, &mut self.scratch);
                std::mem::swap(&mut self.previous, &mut self.current);
                self.current.reclaim_retired(
                    self.previous.records.len(),
                    self.previous.max_slot,
                    self.previous.indexed,
                );
                region
            }
            (false, true) => {
                std::mem::swap(&mut self.previous, &mut self.current);
                self.has_previous = true;
                DamageRegion::Full(FullReason::FirstFrame)
            }
            (false, false) => {
                self.current.clear();
                DamageRegion::Full(FullReason::FirstFrame)
            }
            (true, false) => {
                self.has_previous = false;
                self.previous.clear();
                self.current.clear();
                DamageRegion::Full(FullReason::Resync(ResyncReason::Rebuilt))
            }
        }
    }
}

/// Below or at this count, [`Frame`] scans [`Frame::records`] linearly without allocating a dense
/// [`SlotIndex`]; above it, lookups promote to O(1) slot indexing.
const LINEAR_BOUNDARIES: usize = 32;

/// Post-burst capacity threshold above which an idle or sparse [`Frame`] gives its spare slot and
/// record buffers back to the heap.
const IDLE_BOUNDARY_CAP: usize = 1024;

/// One frame's records.
#[derive(Debug)]
struct Frame {
    surface: (u32, u32),
    /// The root layer's boundary.
    root: RenderId,
    /// Every effect layer on some stamped layer's ancestor chain, cloned once
    /// per frame; [`Frame::boundary_effects`] indexes into it.
    effects: Vec<Layer>,
    /// Contiguous root-first effect indices sliced by [`Record::effects`].
    boundary_effects: Vec<usize>,
    /// Stamped boundaries in pre-order (paint order, back to front); a record's index in this
    /// slice is its paint order.
    records: Vec<Record>,
    /// Dense `RenderId` slot-to-order side table once `records` exceeds [`LINEAR_BOUNDARIES`].
    index: SlotIndex<RenderId>,
    /// Overflow list for distinct `RenderId`s that share a slot index in indexed mode.
    collisions: Vec<(RenderId, usize)>,
    /// Whether this frame promoted to [`Frame::index`] (`records.len() > LINEAR_BOUNDARIES`).
    indexed: bool,
    /// Largest `RenderId::slot()` recorded during this frame.
    max_slot: usize,
    /// Content no token vouches for, in surface pixels.
    volatile: Option<Rect<f64>>,
    /// What each filter of the frame reads and writes ([`read_closure`](super::closure::read_closure)).
    closures: Closures,
}

/// A foreground image filter the walk is inside of, accumulating its input.
#[derive(Debug)]
struct ForegroundFilter {
    /// The filter this one is nested in.
    parent: Option<usize>,
    /// The union of its children's extents, unclipped, in surface pixels.
    input: Option<Rect<f64>>,
    /// The filter, which spreads or moves its input.
    filter: ImageFilter,
    /// Surface transform of the filter layer.
    transform: Matrix4,
    /// What the clips above it allow, on the surface: where a filter draws that paints transparent
    /// pixels, or that smears or tiles an input across them.
    allowed: Rect<f64>,
}

impl ForegroundFilter {
    /// What it reads and writes, and where it draws.
    fn closure(&self, full: Rect<f64>) -> (Closure, Option<Rect<f64>>) {
        let closure = match self.input {
            Some(_) if FilterReads::of(&self.filter) == FilterReads::Any => Closure::Bounded {
                reads: self.allowed,
                writes: self.allowed,
            },
            Some(input) => filter_closure(&self.filter, &self.transform, input),
            None => Closure::None,
        };
        let draws = match closure {
            _ if self.filter.modifies_transparent_black() => Some(self.allowed),
            Closure::Bounded { writes, .. } => Some(writes),
            Closure::None => self.input,
            Closure::Unbounded => Some(full),
        };
        (closure, draws)
    }
}

/// One stamped layer.
#[derive(Debug)]
struct Record {
    render_id: RenderId,
    content: ContentToken,
    /// Surface transform of the stamped layer's children.
    transform: Matrix4,
    /// Slice into [`Frame::boundary_effects`] for the effect layers above and
    /// at the stamped layer, root first.
    effects: Range<usize>,
    /// The pixels the boundary's own content can reach: its subtree minus
    /// every nested boundary's.
    region: Option<Rect<f64>>,
}

/// How far a subtree's content can reach.
#[derive(Debug, Clone, Copy)]
enum Reach {
    /// Its drawing extents, mapped by the transform and clipped.
    Exact,
    /// Anywhere inside this rect (the whole surface for `None`): under an
    /// image filter, whose output spreads past its input, or a perspective
    /// transform this walk does not bound, or a mesh surface.
    Within(Option<Rect<f64>>),
}

/// What the walk carries from a layer to its children.
#[derive(Debug, Clone, Copy)]
struct Ctx {
    transform: Matrix4,
    clip: Option<Rect<f64>>,
    reach: Reach,
    /// Head of this layer's effect chain in the walk's chain vector.
    effects: Option<usize>,
    /// Index into [`Frame::records`] of the innermost enclosing stamped boundary.
    owner: Option<usize>,
    volatile: bool,
    /// The innermost foreground image filter above this layer, as an index
    /// into the walk's filter list.
    filter: Option<usize>,
}

impl Frame {
    fn empty() -> Self {
        Self {
            surface: (0, 0),
            root: RenderId::new(1),
            effects: Vec::new(),
            boundary_effects: Vec::new(),
            records: Vec::new(),
            index: SlotIndex::default(),
            collisions: Vec::new(),
            indexed: false,
            max_slot: 0,
            volatile: None,
            closures: Closures::default(),
        }
    }

    fn clear(&mut self) {
        if self.index.capacity() > 0 {
            if !self.indexed
                || (self.index.capacity() > IDLE_BOUNDARY_CAP
                    && self.max_slot.saturating_add(1) <= self.index.capacity() / 4)
            {
                self.index = SlotIndex::default();
            } else {
                self.index
                    .remove_all(self.records.iter().map(|record| record.render_id));
            }
        }
        self.collisions.clear();
        if self.collisions.capacity() > LINEAR_BOUNDARIES {
            self.collisions.shrink_to(LINEAR_BOUNDARIES);
        }
        self.indexed = false;
        self.max_slot = 0;
        self.records.clear();
        if self.records.capacity() > IDLE_BOUNDARY_CAP {
            self.records.shrink_to(IDLE_BOUNDARY_CAP);
        }
        self.effects.clear();
        self.boundary_effects.clear();
        self.volatile = None;
        self.closures.clear();
    }

    /// Releases burst capacity held by a retired `previous` buffer right after `swap` when the
    /// active scene dropped back to linear mode or a much smaller slot span.
    fn reclaim_retired(
        &mut self,
        active_records: usize,
        active_max_slot: usize,
        active_indexed: bool,
    ) {
        if !active_indexed
            || (self.index.capacity() > IDLE_BOUNDARY_CAP
                && active_max_slot.saturating_add(1) <= self.index.capacity() / 4)
        {
            self.index = SlotIndex::default();
        }
        if self.records.capacity() > IDLE_BOUNDARY_CAP && active_records <= IDLE_BOUNDARY_CAP / 2 {
            self.records.clear();
            self.records.shrink_to(IDLE_BOUNDARY_CAP);
        }
    }

    #[inline]
    fn find(&self, id: RenderId) -> Option<(usize, &Record)> {
        if !self.indexed {
            return self
                .records
                .iter()
                .enumerate()
                .find(|(_, record)| record.render_id == id);
        }
        if let Some(order) = self
            .index
            .find(&self.records, id, |record| record.render_id)
        {
            return Some((order, &self.records[order]));
        }
        let &(_, order) = self.collisions.iter().find(|&&(cid, _)| cid == id)?;
        Some((order, &self.records[order]))
    }

    #[inline]
    fn get(&self, id: RenderId) -> Option<&Record> {
        self.find(id).map(|(_, record)| record)
    }

    fn promote_index(&mut self) {
        if self.index.capacity() > IDLE_BOUNDARY_CAP
            && self.max_slot.saturating_add(1) <= self.index.capacity() / 4
        {
            self.index = SlotIndex::default();
        }
        self.collisions.clear();
        for order in 0..self.records.len() {
            let entry_id = self.records[order].render_id;
            if self
                .index
                .occupant(&self.records, entry_id, |entry| entry.render_id)
                .is_none()
            {
                self.index.insert(entry_id, order);
            } else {
                self.collisions.push((entry_id, order));
            }
        }
        self.indexed = true;
    }

    fn insert_record(&mut self, record: Record) -> Option<usize> {
        let id = record.render_id;
        if !self.indexed {
            if self.records.iter().any(|existing| existing.render_id == id) {
                return None;
            }
            self.max_slot = self.max_slot.max(id.slot());
            let order = self.records.len();
            self.records.push(record);
            if self.records.len() > LINEAR_BOUNDARIES {
                self.promote_index();
            }
            return Some(order);
        }
        match self
            .index
            .occupant(&self.records, id, |entry| entry.render_id)
        {
            None => {
                self.max_slot = self.max_slot.max(id.slot());
                let order = self.records.len();
                self.index.insert(id, order);
                self.records.push(record);
                Some(order)
            }
            Some(order) if self.records[order].render_id == id => None,
            Some(_) => {
                if self.collisions.iter().any(|&(cid, _)| cid == id) {
                    return None;
                }
                self.max_slot = self.max_slot.max(id.slot());
                let order = self.records.len();
                self.collisions.push((id, order));
                self.records.push(record);
                Some(order)
            }
        }
    }

    /// Walks `tree` once into `self`; `false` when its boundaries cannot be
    /// paired with another frame's (an unstamped root, or one boundary stamped
    /// twice).
    fn capture(
        &mut self,
        tree: &StampedTree,
        surface: (u32, u32),
        scratch: &mut DifferScratch,
    ) -> bool {
        self.clear();
        let Some(root) = tree.get(tree.root()).and_then(crate::LayerNode::render_id) else {
            return false;
        };
        let full = Rect::from_ltrb(0.0, 0.0, f64::from(surface.0), f64::from(surface.1));
        self.surface = surface;
        self.root = root;

        let filters = &mut scratch.filters;
        let chain = &mut scratch.chain;
        let stack = &mut scratch.stack;
        filters.clear();
        chain.clear();
        stack.clear();
        stack.push((
            tree.root(),
            Ctx {
                transform: Matrix4::IDENTITY,
                clip: None,
                reach: Reach::Exact,
                effects: None,
                owner: None,
                volatile: false,
                filter: None,
            },
        ));

        while let Some((id, parent)) = stack.pop() {
            let Some(node) = tree.get(id) else {
                continue;
            };
            let layer = node.layer();
            let mut ctx = parent;

            match layer {
                Layer::Transform(transform) => ctx.transform *= transform.transform().flattened(),
                // On a surface of its own, and nothing of this one (ADR-0536 §5).
                Layer::Popup(_) => continue,
                Layer::Follower(_) => {
                    // Placed at composite time against its leader, which may
                    // sit in another boundary: nothing here vouches for where
                    // it lands next frame.
                    let Some(transform) = resolve_follower_transform(tree, id) else {
                        continue;
                    };
                    ctx.transform *= transform;
                    ctx.volatile = true;
                }
                _ => {
                    let offset = layer.local_translation();
                    if offset.dx != 0.0 || offset.dy != 0.0 {
                        ctx.transform *= Matrix4::translation(offset.dx, offset.dy, 0.0);
                    }
                }
            }
            let projective = is_projective(&ctx.transform);
            if matches!(ctx.reach, Reach::Exact)
                && (projective || matches!(layer, Layer::ImageFilter(_)))
            {
                ctx.reach = Reach::Within(ctx.clip);
            }

            if let Layer::ImageFilter(filter) = layer {
                filters.push(ForegroundFilter {
                    parent: ctx.filter,
                    input: None,
                    filter: filter.filter().clone(),
                    transform: ctx.transform,
                    allowed: allowed(ctx.clip, full),
                });
                ctx.filter = Some(filters.len() - 1);
            }
            if is_effect(layer) {
                self.effects.push(layer.clone());
                chain.push((ctx.effects, self.effects.len() - 1));
                ctx.effects = Some(chain.len() - 1);
            }
            if let Some(bounds) = clip_bounds(layer)
                && !projective
            {
                let clip = ctx.transform.transform_rect(&bounds);
                ctx.clip = Some(match ctx.clip {
                    // An empty intersection keeps a zero-sized clip, which
                    // every extent below then intersects to nothing.
                    Some(outer) => outer.intersect(&clip).unwrap_or(Rect::from_ltrb(
                        clip.left(),
                        clip.top(),
                        clip.left(),
                        clip.top(),
                    )),
                    None => clip,
                });
            }

            // A mesh surface's subtree shows anywhere on its mesh: the scene's viewport, which
            // `clip_bounds` just cut the clip to (ADR-0438).
            if matches!(layer, Layer::MeshSurface(_)) {
                ctx.reach = Reach::Within(ctx.clip);
            }

            if let Some(stamp) = tree.stamp(id) {
                let render_id = stamp.render_id();
                let effects = materialize_into(chain, ctx.effects, &mut self.boundary_effects);
                let Some(order) = self.insert_record(Record {
                    render_id,
                    content: stamp.content().clone(),
                    transform: ctx.transform,
                    effects,
                    region: None,
                }) else {
                    return false;
                };
                ctx.owner = Some(order);
            }

            // Whether this extent is cut by the clips above it. The renderer
            // composites the result of a shader mask and of a backdrop filter
            // inside the ancestor clips, but the unclipped answer is kept for
            // them: it is a superset of what the composite writes, and can only
            // repaint more.
            let mut clipped = true;
            let mut past = 0.0;
            let extent = match layer {
                Layer::Picture(picture) => {
                    // A texture draw's pixels come from a texture its
                    // producer replaces behind the same id: the picture's
                    // identity does not vouch for them.
                    past = picture.picture().physical_reach();
                    if let Some(rect) = picture
                        .picture()
                        .volatile_extent()
                        .and_then(|extent| place(extent, past, &ctx, full, true))
                    {
                        self.volatile = Some(join(self.volatile, rect));
                    }
                    picture.picture().damage_extent()
                }
                // The masked result composites over the mask's whole bounds
                // with the mask's blend mode: under a destination-replacing
                // mode (Src, Clear, DstIn...) the pixels it changes reach the
                // whole rect, not just the children's ink.
                Layer::ShaderMask(mask) => {
                    clipped = false;
                    Some(DamageExtent::Bounded(mask.bounds()))
                }
                // Such a group composites over all its clips allow, and every pixel of it can
                // change.
                Layer::Opacity(opacity) if opacity.composite().reaches_past_its_content() => {
                    Some(DamageExtent::Unbounded)
                }
                // It changes every pixel its clips allow, those its children
                // never inked among them: it paints transparent pixels.
                Layer::ColorFilter(filter)
                    if filter.color_filter().modifies_transparent_black() =>
                {
                    Some(DamageExtent::Unbounded)
                }
                Layer::ImageFilter(filter) if filter.filter().modifies_transparent_black() => {
                    Some(DamageExtent::Unbounded)
                }
                Layer::BackdropFilter(backdrop) => {
                    clipped = false;
                    self.closures.push_effect(layer, &ctx.transform, Rect::ZERO);
                    Some(DamageExtent::Bounded(backdrop.bounds()))
                }
                _ => None,
            };
            // A foreground filter draws from its own input: where that lands
            // joins the input of the one above it once both are whole.
            if let (Some(extent), Some(filter)) = (extent, ctx.filter)
                && !matches!(layer, Layer::ImageFilter(_))
            {
                let input = match extent {
                    DamageExtent::Unbounded => allowed(ctx.clip, full),
                    DamageExtent::Bounded(_) => landed(extent, past, &ctx.transform)
                        .filter(Rect::is_finite)
                        .unwrap_or(full),
                };
                filters[filter].input = Some(join(filters[filter].input, input));
            }
            if let Some(rect) = extent.and_then(|extent| place(extent, past, &ctx, full, clipped)) {
                if let Some(owner) = ctx.owner {
                    let record = &mut self.records[owner];
                    record.region = Some(join(record.region, rect));
                }
                if ctx.volatile {
                    self.volatile = Some(join(self.volatile, rect));
                }
            }

            for &child in node.children().iter().rev() {
                stack.push((child, ctx));
            }
        }
        // A nested filter comes after its parent in the list, so walking it
        // backwards folds each footprint into its parent's input first.
        for index in (0..filters.len()).rev() {
            let (closure, draws) = filters[index].closure(full);
            self.closures.push(closure);
            if let (Some(parent), Some(draws)) = (filters[index].parent, draws) {
                filters[parent].input = Some(join(filters[parent].input, draws));
            }
        }
        if !self.indexed && self.index.capacity() > 0 {
            self.index = SlotIndex::default();
        }
        true
    }
}

/// The damage of `current` against `previous`.
fn compare(
    previous: &Frame,
    current: &Frame,
    full_above: f64,
    scratch: &mut DifferScratch,
) -> DamageRegion {
    let rebuilt = DamageRegion::Full(FullReason::Resync(ResyncReason::Rebuilt));
    if previous.surface != current.surface {
        return DamageRegion::Full(FullReason::SurfaceChanged);
    }
    if previous.root != current.root {
        return rebuilt;
    }
    let (Some(old_root), Some(new_root)) = (previous.get(previous.root), current.get(current.root))
    else {
        return rebuilt;
    };
    if !same_placement(previous, old_root, current, new_root) {
        return rebuilt;
    }

    let mut damage: Option<Rect<f64>> = None;
    let mut add = |rect: Option<Rect<f64>>| {
        if let Some(rect) = rect {
            damage = Some(join(damage, rect));
        }
    };
    for new in &current.records {
        match previous.get(new.render_id) {
            None => add(new.region),
            Some(old) => {
                if old.content != new.content || !same_placement(previous, old, current, new) {
                    add(old.region);
                    add(new.region);
                }
            }
        }
    }
    for old in &previous.records {
        if current.get(old.render_id).is_none() {
            add(old.region);
        }
    }
    add_moved_in_paint_order(previous, current, scratch, &mut add);
    add(previous.volatile);
    add(current.volatile);

    let Some(damage) = damage else {
        return DamageRegion::Unchanged;
    };
    let rect = match DamageRect::try_covering(damage, current.surface) {
        Ok(Some(rect)) => rect,
        Ok(None) => return DamageRegion::Unchanged,
        Err(_) => return DamageRegion::Full(FullReason::NonFinite),
    };
    // A filter reads around what it changes: damage that meets one takes all
    // it reads and writes (ADR-0304 §6), and damage that meets a backdrop
    // group as either frame holds it takes the group. The differ answers one
    // rect.
    scratch.closures.copy_from(&current.closures);
    scratch.closures.extend_groups(&previous.closures);
    let rect = match close_over(
        DamageRegion::Region(Region::new(rect)),
        &scratch.closures,
        current.surface,
    ) {
        DamageRegion::Region(region) => region.bounds(),
        other => return other,
    };
    let surface_area = f64::from(current.surface.0) * f64::from(current.surface.1);
    if rect.area() as f64 <= full_above * surface_area {
        DamageRegion::Region(Region::new(rect))
    } else {
        DamageRegion::Full(FullReason::AboveThreshold)
    }
}

/// Adds both regions of every kept boundary whose paint order changed relative
/// to the others.
///
/// A boundary keeps its token and placement when a parent only reorders its
/// children, and the parent's own region excludes theirs, so without this two
/// overlapping siblings that swap places would compare unchanged and leave
/// the old topmost content on screen. The kept boundaries in current paint
/// order, keyed by their previous order, keep a longest increasing
/// subsequence in place; every boundary outside it moved. Any pair whose
/// order flipped has at least one member outside it, and damaging that
/// member's regions repaints every pixel the two share. Boundaries added or
/// removed shift no one: only relative order among kept ones counts.
///
/// [`Frame::records`] already holds `current`'s boundaries in exact paint
/// order (`0..N`), so collecting kept boundaries needs no sort.
fn add_moved_in_paint_order(
    previous: &Frame,
    current: &Frame,
    scratch: &mut DifferScratch,
    add: &mut impl FnMut(Option<Rect<f64>>),
) {
    let kept = &mut scratch.kept;
    kept.clear();
    for new in &current.records {
        if let Some((old_order, old)) = previous.find(new.render_id) {
            kept.push(KeptBoundary {
                old_order,
                old_region: old.region,
                new_region: new.region,
            });
        }
    }

    // Patience sort: `tails[k]` is the index into `kept` ending the best
    // increasing run of length `k + 1`; `links` walks each run back.
    let tails = &mut scratch.tails;
    let links = &mut scratch.links;
    tails.clear();
    links.clear();
    links.resize(kept.len(), None);
    for (index, entry) in kept.iter().enumerate() {
        let length = tails.partition_point(|&tail| kept[tail].old_order < entry.old_order);
        links[index] = length.checked_sub(1).map(|shorter| tails[shorter]);
        if length == tails.len() {
            tails.push(index);
        } else {
            tails[length] = index;
        }
    }
    let in_place = &mut scratch.in_place;
    in_place.clear();
    in_place.resize(kept.len(), false);
    let mut cursor = tails.last().copied();
    while let Some(index) = cursor {
        in_place[index] = true;
        cursor = links[index];
    }
    for (entry, &stays) in kept.iter().zip(in_place.iter()) {
        if !stays {
            add(entry.old_region);
            add(entry.new_region);
        }
    }
}

/// Whether a boundary sits under the same transform and the same effects in
/// both frames.
fn same_placement(previous: &Frame, old: &Record, current: &Frame, new: &Record) -> bool {
    let old_effects = &previous.boundary_effects[old.effects.clone()];
    let new_effects = &current.boundary_effects[new.effects.clone()];
    old.transform.m == new.transform.m
        && old_effects.len() == new_effects.len()
        && old_effects
            .iter()
            .zip(new_effects)
            .all(|(&a, &b)| previous.effects[a].same_effect(&current.effects[b]))
}

/// Appends the effect chain ending at `head`, root first, into `out` and
/// returns its range.
fn materialize_into(
    chain: &[(Option<usize>, usize)],
    head: Option<usize>,
    out: &mut Vec<usize>,
) -> Range<usize> {
    let start = out.len();
    let mut cursor = head;
    while let Some(link) = cursor {
        out.push(chain[link].1);
        cursor = chain[link].0;
    }
    out[start..].reverse();
    start..out.len()
}

/// What the clips above a layer, met as `clip`, leave of the surface.
fn allowed(clip: Option<Rect<f64>>, full: Rect<f64>) -> Rect<f64> {
    clip.map_or(full, |clip| clip.intersect(&full).unwrap_or(Rect::ZERO))
}

/// The rect of the surface `extent` reaches under `transform` and `past` physical pixels
/// ([`DisplayList::physical_reach`](flui_painting::DisplayList::physical_reach)) more, the pixels that
/// show the cut it may be at an edge of included ([`ToSurface::turned`]). `None` where it bounds none.
fn landed(extent: DamageExtent, past: f64, transform: &Matrix4) -> Option<Rect<f64>> {
    let rect = extent.transformed(transform).covering_rect()?;
    Some(rect.expand(ToSurface::of(transform).turned(0.0) + past))
}

/// `extent` and `past` pixels more in surface pixels under `ctx`, clipped to the surface and, when
/// `clipped`, to the clips above it; `None` when nothing of it is on the
/// surface.
fn place(
    extent: DamageExtent,
    past: f64,
    ctx: &Ctx,
    full: Rect<f64>,
    clipped: bool,
) -> Option<Rect<f64>> {
    let clip = if clipped { ctx.clip } else { None };
    let rect = match (ctx.reach, extent) {
        (Reach::Within(bound), _) if clipped => bound.unwrap_or(full),
        (Reach::Within(_), _) => full,
        (Reach::Exact, DamageExtent::Unbounded) => clip.unwrap_or(full),
        (Reach::Exact, DamageExtent::Bounded(_)) => {
            // The walk marked a projective transform `Within` above, so the
            // mapped extent is bounded here.
            let mapped = landed(extent, past, &ctx.transform).unwrap_or(full);
            // A non-finite transform maps to nothing measurable; the whole
            // surface is the only answer that cannot fall short.
            if mapped.is_finite() {
                match clip {
                    Some(clip) => clip.intersect(&mapped)?,
                    None => mapped,
                }
            } else {
                full
            }
        }
    };
    let rect = rect.intersect(&full)?;
    (rect.width() > 0.0 && rect.height() > 0.0).then_some(rect)
}

fn join(acc: Option<Rect<f64>>, rect: Rect<f64>) -> Rect<f64> {
    acc.map_or(rect, |acc| acc.union(&rect))
}

/// The layers whose parameters change the pixels of the subtree under them:
/// clips and effects. Pure translations (`Offset`, `Transform`, `Leader`,
/// `Follower`) are carried by the transform instead, and `AnnotatedRegion`
/// changes no pixel.
fn is_effect(layer: &Layer) -> bool {
    matches!(
        layer,
        Layer::ClipRect(_)
            | Layer::ClipRRect(_)
            | Layer::ClipPath(_)
            | Layer::ClipSuperellipse(_)
            | Layer::Opacity(_)
            | Layer::ColorFilter(_)
            | Layer::Crossing(_)
            | Layer::MeshMotion(_)
            | Layer::PictureMotion(_)
            | Layer::ImageFilter(_)
            | Layer::ShaderMask(_)
            | Layer::BackdropFilter(_)
            | Layer::MeshSurface(_)
    )
}

/// The local rect a clip layer confines its subtree to, if it clips, or the viewport a mesh
/// surface's subtree shows in.
fn clip_bounds(layer: &Layer) -> Option<Rect<f64>> {
    match layer {
        Layer::ClipRect(clip) if clip.is_clipping() => Some(clip.bounds()),
        Layer::ClipRRect(clip) if clip.is_clipping() => Some(clip.bounds()),
        Layer::ClipPath(clip) if clip.is_clipping() => Some(clip.bounds()),
        Layer::ClipSuperellipse(clip) if clip.is_clipping() => Some(clip.bounds()),
        Layer::MeshSurface(surface) => Some(surface.viewport()),
        _ => None,
    }
}
