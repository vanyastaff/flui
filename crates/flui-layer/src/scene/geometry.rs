//! Where a version's content lands: the chain of spaces from the surface
//! down to an entry, the footprint of an entry's scope and of a subtree, and
//! the transform a follower resolves to (ADR-0304 §3, §4).
//!
//! Scene space is the surface's device pixels. Footprints only over-report:
//! a filter spreads by its reach under the transform relative to the
//! boundary that holds it, or in a bound that is stored by a linear bound of
//! it in its own space. What no box in a local space can hold rides beside the
//! bounds of a scope and a subtree (`Scope`): the device pixels of a filter and
//! of a turned pixel, added once the bounds are mapped to the surface.

mod by_part;
mod camera;
mod chain;
mod followers;
mod links;
mod over_page;
mod reach;
mod scope;
mod to_surface;

use std::cell::Cell;

use flui_foundation::geometry::Matrix4;
use smallvec::SmallVec;

use self::chain::landed;
pub(crate) use self::chain::map_out_spread;
pub(crate) use self::chain::{Chain, ContentLanding, Steps};
pub use self::links::{ClipEdges, GridStep};
pub(crate) use self::links::{Link, Links};
pub(crate) use self::reach::Reach;
pub(crate) use self::scope::Scope;
pub(crate) use self::to_surface::ToSurface;

pub(crate) use self::followers::PaintOrder;
use self::followers::{Unattached, Unresolved, product};
use self::links::{Map, Moment, layer_links, standing};
use super::bounds::SlotRuns;
use super::content::{Entry, EntryIndex};
use super::holders::Feature;
use super::id::NodeKey;
use super::table::Reader;
use super::version::{Address, NodeRecord, VersionInner};
use crate::damage::sweep::Sweep;
use crate::layer::Layer;
use crate::track::TrackTime;

/// The foreground image filters of a content and what is inside each, as a fold finds them. A few
/// are held in line: a frame that changes a filter reads them in the version before it and in its own.
type FilterInputs = SmallVec<[(EntryIndex, Scope); 4]>;

/// An effect a fold ([`Geometry::fold`]) is inside of.
struct OpenEffect<'v> {
    entry: EntryIndex,
    layer: &'v Layer,
    /// What it holds so far, in the space under its own map.
    inside: Scope,
    /// The map from that space to the surface.
    under: ToSurface,
    /// The map a follower resolved to, `None` for any other layer.
    resolution: Option<Result<Matrix4, Unresolved>>,
}

/// The space under an effect, as the surface sees it.
#[derive(Debug, Clone)]
pub(crate) struct EffectSpace {
    /// The map to the surface, with the tracks above the effect at the reader's time, or at
    /// the place their sweeps are told from for one that reads them at any.
    pub(crate) ctm: Matrix4,
    /// How those tracks move it from there, on the surface: none for a reader at a time.
    pub(crate) sweeps: Sweeps,
}

/// The motions of the tracks above a space, on the surface, outermost first; `None` for one
/// that has no bound there.
pub(crate) type Sweeps = SmallVec<[Option<Sweep>; 1]>;

/// Reads one version's geometry.
#[derive(Clone, Copy)]
pub(crate) struct Geometry<'v> {
    pub(super) version: &'v VersionInner,
    /// Counts the follower resolutions it makes, nested ones included, when a patch is being read.
    resolutions: Option<&'v Cell<u64>>,
    /// Whether a follower under [`LeaderClip::Hide`](crate::LeaderClip::Hide) whose leader's anchor a
    /// clip on the leader's chain leaves out resolves to nothing, as the
    /// renderer draws it. A footprint reader leaves it shown and over-reports.
    clip_hides: bool,
    /// When its tracks are read. Bounds a version stores hold at any time whatever this says.
    moment: Moment,
}

/// Reads [`Geometry::slot_scope`] of children slotted near each other: keys minted together
/// stand in one leaf of the version's table, which is found once for a run of them.
pub(crate) struct SlotScopes<'v>(Reader<'v, NodeRecord>);

impl SlotScopes<'_> {
    /// What the child boundary `child` draws in its parent's space.
    pub(crate) fn of(&mut self, child: NodeKey) -> Scope {
        let record = (self.0.get(child.table_key()))
            .filter(|record| record.is(child))
            .expect("BUG: a slot's node is in its version");
        Scope::slotted(record)
    }
}

impl<'v> Geometry<'v> {
    pub(crate) fn new(version: &'v VersionInner) -> Self {
        Self {
            version,
            resolutions: None,
            clip_hides: false,
            moment: Moment::Any,
        }
    }

    /// A reader that resolves followers exactly as the renderer draws them,
    /// a leader clip that hides one included.
    pub(crate) fn shown(version: &'v VersionInner) -> Self {
        Self {
            version,
            resolutions: None,
            clip_hides: true,
            moment: Moment::Any,
        }
    }

    /// The same reader, whose follower resolutions add to `resolutions`.
    pub(crate) fn counted(self, resolutions: &'v Cell<u64>) -> Self {
        Self {
            resolutions: Some(resolutions),
            ..self
        }
    }

    /// The same reader of the scene as it is drawn at `at`, each track where it is then.
    pub(crate) fn at(self, at: TrackTime) -> Self {
        Self {
            moment: Moment::At(at),
            ..self
        }
    }

    pub(crate) fn record(self, key: NodeKey) -> &'v NodeRecord {
        self.version
            .record(key)
            .expect("BUG: geometry reads nodes of its own version")
    }

    /// Whether the root reaches `key`.
    pub(crate) fn is_attached(self, key: NodeKey) -> bool {
        let mut at = key;
        loop {
            match self.version.record(at).and_then(NodeRecord::parent) {
                Some(parent) => at = parent,
                None => return at == self.version.root && self.version.record(at).is_some(),
            }
        }
    }

    /// `key` and every node above it.
    pub(crate) fn path_up(self, key: NodeKey) -> impl Iterator<Item = NodeKey> + 'v {
        let version = self.version;
        std::iter::successors(Some(key), move |&at| {
            version.record(at).and_then(NodeRecord::parent)
        })
    }

    /// The links from the surface into `key`'s content space: the root's
    /// placement, then each slot's effects and placement down to `key`.
    pub(crate) fn node_links(
        self,
        key: NodeKey,
        out: &mut Links<'v>,
        nesting: usize,
    ) -> Result<(), Unattached> {
        // Each node on the way up with its record, read once.
        let mut path: SmallVec<[(NodeKey, &'v NodeRecord); 16]> = SmallVec::new();
        let mut at = key;
        let mut record = self.version.record(at).ok_or(Unattached)?;
        loop {
            path.push((at, record));
            let Some(parent) = record.parent() else {
                break;
            };
            at = parent;
            record = self.version.record(at).ok_or(Unattached)?;
        }
        if at != self.version.root {
            return Err(Unattached);
        }
        // The root's placement offsets the whole scene, as `flatten` draws it.
        out.push(Link::Translate(record.placement().offset()));
        for pair in path.windows(2).rev() {
            let ((child, child_record), (parent, parent_record)) = (pair[0], pair[1]);
            let slot = parent_record
                .content()
                .slot_entry(child)
                .expect("BUG: a node's parent names it in a slot");
            self.record_content_links(parent, parent_record, slot, out, nesting);
            out.push(Link::Translate(child_record.placement().offset()));
        }
        Ok(())
    }

    /// The links of the effects above `entry` in `key`'s content, outermost
    /// first.
    pub(crate) fn content_links(
        self,
        key: NodeKey,
        entry: EntryIndex,
        out: &mut Links<'v>,
        nesting: usize,
    ) {
        self.record_content_links(key, self.record(key), entry, out, nesting);
    }

    /// [`Self::content_links`] of `key`, whose record the caller holds.
    fn record_content_links(
        self,
        key: NodeKey,
        record: &'v NodeRecord,
        entry: EntryIndex,
        out: &mut Links<'v>,
        nesting: usize,
    ) {
        let content = record.content();
        let mut above: SmallVec<[EntryIndex; 8]> = SmallVec::new();
        let mut at = content.entries()[entry.get()].parent();
        while let Some(effect) = at {
            above.push(effect);
            at = content.entries()[effect.get()].parent();
        }
        for &effect in above.iter().rev() {
            if let Some(layer) = content.effect_layer(effect) {
                self.effect_links(
                    layer,
                    Address {
                        node: key,
                        entry: effect,
                    },
                    out,
                    nesting,
                );
            }
        }
    }

    /// The links `layer`, at `at`, puts between its parent's space and its
    /// children's: its map first, then what it does inside it.
    pub(crate) fn effect_links(
        self,
        layer: &'v Layer,
        at: Address,
        out: &mut Links<'v>,
        nesting: usize,
    ) {
        self.effect_links_resolved(layer, at, out, nesting, None);
    }

    /// [`Self::effect_links`], with a follower's map already resolved when
    /// `resolution` holds it.
    fn effect_links_resolved(
        self,
        layer: &'v Layer,
        at: Address,
        out: &mut Links<'v>,
        nesting: usize,
        resolution: Option<Result<Matrix4, Unresolved>>,
    ) {
        let follows = matches!(layer, Layer::Follower(_))
            .then(|| resolution.unwrap_or_else(|| self.resolve(at, nesting)));
        layer_links(layer, Some(at), follows, self.moment, out);
    }

    /// What the scope of `start` (an entry and, for an effect, every entry
    /// under it; `None` for the whole content) of `key` draws in the space
    /// that holds it (`key`'s own space for a top-level entry), and how many
    /// device pixels the filters among them add to it once mapped to the
    /// surface (`Scope::kernel`), slotted subtrees included.
    ///
    /// Only the scope's effects and slots are folded: each effect's inside
    /// starts from the union of its direct chunks, and the whole content's
    /// from that of its top-level chunks, which the content holds. One pass in
    /// paint order keeps the effects open around the entry it reads
    /// ([`Self::fold`]), so a chain of effects of any depth costs no call
    /// stack. `outer` is the map to the surface from the space that holds the
    /// scope, or [`ToSurface::STORED`] for a bound a version stores, which holds
    /// whatever stands above.
    fn scope(
        self,
        key: NodeKey,
        start: Option<EntryIndex>,
        filters: Option<&mut FilterInputs>,
        outer: ToSurface,
    ) -> Scope {
        let content = self.record(key).content();
        if start.is_none()
            && filters.is_none()
            && self.reads_as_kept(outer)
            && let Some(whole) = content.drawn_inside(None)
        {
            return whole;
        }
        let entries = content.entries();
        let all = content.structural();
        let (structural, first_effect, whole, floor) = match start {
            None => (all, 0, content.top_chunks(), 0),
            Some(entry) => match &entries[entry.get()] {
                Entry::Chunk { chunk, .. } => return chunk.scope(),
                Entry::Slot { node, .. } => return self.slot_scope(node.key()),
                Entry::Effect { .. } => {
                    let position = content
                        .effect_position(entry)
                        .expect("BUG: an effect entry is among its content's effects");
                    let end = content.effect_scope(position).end();
                    let from = all.partition_point(|index| *index < entry);
                    let to = all.partition_point(|index| index.get() < end);
                    (&all[from..to], position, Scope::EMPTY, entry.get())
                }
            },
        };
        self.fold(
            key,
            structural,
            first_effect,
            whole,
            floor,
            filters,
            outer,
            None,
        )
    }

    /// What the effect `entry` of `key` holds, in the space under its own
    /// map: its direct chunks and every entry under it. The scope of the
    /// effect is this taken through the effect's own links, so two versions
    /// whose effect differs and whose inside does not fold it once.
    pub(crate) fn effect_inside(self, key: NodeKey, entry: EntryIndex) -> Scope {
        let content = self.record(key).content();
        let position = content
            .effect_position(entry)
            .expect("BUG: an effect entry is among its content's effects");
        if self.reads_as_kept(ToSurface::STORED)
            && let Some(inside) = content.drawn_inside(Some(position))
        {
            return inside;
        }
        let scope = content.effect_scope(position);
        let all = content.structural();
        let from = all.partition_point(|index| *index <= entry);
        let to = all.partition_point(|index| index.get() < scope.end());
        self.fold(
            key,
            &all[from..to],
            position + 1,
            scope.level.chunks,
            entry.get() + 1,
            None,
            // One inside serves both versions, whose chains differ, so it is
            // folded as a bound is stored, for a chain not known.
            ToSurface::STORED,
            None,
        )
    }

    /// Whether what a content keeps of what its effects draw
    /// ([`BoundaryContent::drawn_inside`], [`BoundaryContent::effect_draws`]) holds in
    /// a space whose map to the surface is `outer`: it covers every time and whatever
    /// stands above. A fold there reads the same but for a clip under a track that turns,
    /// which it keeps whole ([`Scope::crossing`]).
    ///
    /// [`BoundaryContent::drawn_inside`]: super::content::BoundaryContent::drawn_inside
    /// [`BoundaryContent::effect_draws`]: super::content::BoundaryContent::effect_draws
    fn reads_as_kept(self, outer: ToSurface) -> bool {
        matches!(self.moment, Moment::Any) && outer == ToSurface::STORED
    }

    /// Folds `structural`, the effects and slots of one scope, into `whole`:
    /// an entry whose parent is at or after `floor` joins its parent's
    /// inside, any other joins `whole`. `first_effect` is the position of the
    /// first effect among them. `outer` is the map to the surface from the
    /// space holding `whole` (see [`Self::scope`]).
    ///
    /// Entries stand in paint order, so an effect's scope is the run after
    /// it: one pass keeps the effects open around the entry it reads, and a
    /// scope of any length costs the room of its nesting. An effect whose content
    /// alone says what it draws is taken whole, where that holds.
    /// So is a run of slots, where `runs` holds those of `structural`, a whole content.
    #[expect(
        clippy::too_many_arguments,
        reason = "the fold's slice, its floor, its outer map and its runs come from callers that \
                  each fix them differently"
    )]
    fn fold(
        self,
        key: NodeKey,
        structural: &[EntryIndex],
        first_effect: usize,
        mut whole: Scope,
        floor: usize,
        mut filters: Option<&mut FilterInputs>,
        outer: ToSurface,
        runs: Option<&SlotRuns>,
    ) -> Scope {
        let content = self.record(key).content();
        let entries = content.entries();
        let unfiltered = filters.is_none();
        let mut open: SmallVec<[OpenEffect<'v>; 4]> = SmallVec::new();
        // Leaves the innermost open effect: its inside, through its own
        // links, joins what holds it.
        let mut leave = |open: &mut SmallVec<[OpenEffect<'v>; 4]>, whole: &mut Scope| {
            let Some(left) = open.pop() else {
                return;
            };
            if let Layer::ImageFilter(_) = left.layer
                && let Some(filters) = filters.as_deref_mut()
            {
                filters.push((left.entry, left.inside));
            }
            let mut links = Links::new();
            let at = Address {
                node: key,
                entry: left.entry,
            };
            self.effect_links_resolved(left.layer, at, &mut links, 0, left.resolution);
            let (into, to) = match open.last_mut() {
                Some(parent) => (&mut parent.inside, parent.under),
                None => (whole, outer),
            };
            *into = into.join(left.inside.through(&links, to));
        };
        let mut slots = self.slot_scopes();
        let kept = unfiltered && self.reads_as_kept(outer);
        let mut next_effect = first_effect;
        let mut at = 0;
        while let Some(&index) = structural.get(at) {
            at += 1;
            let entry = &entries[index.get()];
            let parent = entry.parent().filter(|parent| parent.get() >= floor);
            while open.last().is_some_and(|open| Some(open.entry) != parent) {
                leave(&mut open, &mut whole);
            }
            match entry {
                Entry::Effect { .. } => {
                    if kept && let Some(drawn) = content.effect_draws(next_effect) {
                        let into = open.last_mut().map_or(&mut whole, |open| &mut open.inside);
                        *into = into.join(drawn);
                        let end = content.effect_scope(next_effect).end();
                        if structural.get(at).is_some_and(|next| next.get() < end) {
                            at += structural[at..].partition_point(|next| next.get() < end);
                            next_effect = content.effect_after(next_effect);
                        } else {
                            next_effect += 1;
                        }
                        continue;
                    }
                    let layer = content.layer_at(next_effect);
                    // A follower resolves once here, for its map and its
                    // links.
                    let resolution = matches!(layer, Layer::Follower(_)).then(|| {
                        self.resolve(
                            Address {
                                node: key,
                                entry: index,
                            },
                            0,
                        )
                    });
                    let around = open.last().map_or(outer, |parent| parent.under);
                    let under = match (layer, &resolution) {
                        (Layer::Transform(transform), _) => {
                            let (sweep, there) = standing(transform, self.moment);
                            let map = there.map_or_else(
                                || Map::of(transform),
                                |matrix| Map::Matrix(matrix.flattened()),
                            );
                            sweep
                                .map_or(around, |sweep| around.swept(sweep))
                                .inside(Some(map))
                        }
                        (_, Some(Ok(resolved))) => around.inside(Some(Map::Matrix(*resolved))),
                        _ => around,
                    };
                    open.push(OpenEffect {
                        entry: index,
                        layer,
                        inside: content.effect_scope(next_effect).level.chunks,
                        under,
                        resolution,
                    });
                    next_effect += 1;
                }
                Entry::Slot { node, .. } => {
                    let run = runs.and_then(|runs| runs.at(at - 1));
                    if let Some((covered, drawn)) = run {
                        let into = open.last_mut().map_or(&mut whole, |open| &mut open.inside);
                        *into = into.join(drawn);
                        at += covered - 1;
                        continue;
                    }
                    let into = open.last_mut().map_or(&mut whole, |open| &mut open.inside);
                    *into = into.join(slots.of(node.key()));
                }
                // The structural entries hold no chunk.
                Entry::Chunk { .. } => {}
            }
        }
        while !open.is_empty() {
            leave(&mut open, &mut whole);
        }
        whole
    }

    /// What the child boundary `child` slotted here draws, in its parent's
    /// space, from its stored bounds.
    pub(crate) fn slot_scope(self, child: NodeKey) -> Scope {
        Scope::slotted(self.record(child))
    }

    /// [`Self::slot_scope`] of children slotted near each other, asked one after another.
    pub(crate) fn slot_scopes(self) -> SlotScopes<'v> {
        SlotScopes(self.version.nodes.reader())
    }

    /// Whether the child boundary `child` draws the same in its parent's
    /// space under both versions: its placement and what its version stores of its
    /// subtree, from which its slot's scope is read.
    pub(crate) fn same_slot(self, other: Geometry<'_>, child: NodeKey) -> bool {
        match (self.version.record(child), other.version.record(child)) {
            (Some(one), Some(two)) => {
                one.placement() == two.placement() && one.scope() == two.scope()
            }
            _ => false,
        }
    }

    /// What `key`'s content and subtree change, in its own space, from its
    /// children's stored bounds, and its filters' device kernel.
    pub(crate) fn subtree_scope(self, key: NodeKey) -> Scope {
        self.scope(key, None, None, ToSurface::STORED)
    }

    /// [`Self::subtree_scope`] of `key`, whose slots are read as `runs`, those of this version,
    /// where one of them starts.
    pub(crate) fn subtree_scope_over(self, key: NodeKey, runs: &SlotRuns) -> Scope {
        let content = self.record(key).content();
        self.fold(
            key,
            content.structural(),
            0,
            content.top_chunks(),
            0,
            None,
            ToSurface::STORED,
            Some(runs),
        )
    }

    /// How many effects and slots [`Self::subtree_scope`] of `key` reads at most:
    /// one, the block over them all, where the content alone says what it draws.
    pub(crate) fn subtree_reads(self, key: NodeKey) -> usize {
        let content = self.record(key).content();
        let all = content.structural().len();
        content.drawn_inside(None).map_or(all, |_| all.min(1))
    }

    /// Where `entry` of `key` and its scope land on the surface; nothing when
    /// the node is not attached.
    pub(crate) fn entry_reach(self, key: NodeKey, entry: EntryIndex) -> Reach {
        let mut links = Links::new();
        if self.node_links(key, &mut links, 0).is_err() {
            return Reach::Nothing;
        }
        self.content_links(key, entry, &mut links, 0);
        let scope = self.scope(key, Some(entry), None, ToSurface::through(&links));
        // What a camera of its own shows has a bound through the whole chain, and none before it.
        if scope.local == Reach::Unbounded
            && let Some(Layer::Transform(_) | Layer::Follower(_)) =
                self.record(key).content().effect_layer(entry)
        {
            return self.effect_reach(&links, key, entry, self.effect_inside(key, entry));
        }
        self.closer(map_out_spread(&links, scope), scope, key, Some(entry))
    }

    /// The links from the surface into the space that holds `entry` of
    /// `key`: the node's chain, then the effects above the entry; `None`
    /// when the node is not attached.
    pub(crate) fn entry_chain(self, key: NodeKey, entry: EntryIndex) -> Option<Links<'v>> {
        let mut links = Links::new();
        self.node_links(key, &mut links, 0).ok()?;
        self.content_links(key, entry, &mut links, 0);
        Some(links)
    }

    /// Where the effect `entry` of `key` and its scope land on the surface,
    /// given what it holds under its own map ([`Self::effect_inside`]) and
    /// the chain into the space that holds it ([`Self::entry_chain`]).
    pub(crate) fn effect_reach(
        self,
        chain: &Links<'v>,
        key: NodeKey,
        entry: EntryIndex,
        inside: Scope,
    ) -> Reach {
        let mut own = Links::new();
        if let Some(layer) = self.record(key).content().effect_layer(entry) {
            let at = Address { node: key, entry };
            self.effect_links(layer, at, &mut own, 0);
            // How far a pixel drawn flat shows through a camera follows from the map around it, which
            // no scope holds: the layer lands as a step of the chain, not as a part of its space.
            if own.has_camera() {
                let mut into = chain.clone();
                self.effect_links(layer, at, &mut into, 0);
                return self.closer(map_out_spread(&into, inside), inside, key, Some(entry));
            }
        }
        let scope = inside.through(&own, ToSurface::through(chain));
        self.closer(map_out_spread(chain, scope), scope, key, Some(entry))
    }

    /// The node whose content slots `key`.
    pub(crate) fn parent(self, key: NodeKey) -> Option<NodeKey> {
        self.version.record(key).and_then(NodeRecord::parent)
    }

    /// Whether `key`'s content holds a follower, whose transform each
    /// version resolves on its own.
    pub(crate) fn holds_followers(self, key: NodeKey) -> bool {
        self.version.holders.contains(Feature::Follower, key)
    }

    /// Where `key`'s subtree lands on the surface, from its stored bounds;
    /// nothing when it is not attached.
    pub(crate) fn subtree_reach(self, key: NodeKey) -> Reach {
        let mut links = Links::new();
        if self.node_links(key, &mut links, 0).is_err() {
            return Reach::Nothing;
        }
        let scope = self.record(key).scope();
        self.closer(map_out_spread(&links, scope), scope, key, None)
    }

    /// The map from the space under the effect at `at` (its own map applied)
    /// to the surface, and how the tracks above it move it there; `None` when nothing there is
    /// drawn.
    pub(crate) fn effect_space(self, at: Address) -> Option<EffectSpace> {
        let mut links = Links::new();
        self.node_links(at.node, &mut links, 0).ok()?;
        self.content_links(at.node, at.entry, &mut links, 0);
        if let Some(layer) = self.record(at.node).content().effect_layer(at.entry) {
            self.effect_links(layer, at, &mut links, 0);
        }
        let mut outside = Matrix4::IDENTITY;
        let mut sweeps = Sweeps::new();
        for link in links.steps() {
            if let Link::Swept(motion) = link {
                sweeps.push(motion.under(&outside));
            } else if let Some(map) = links.map(link) {
                map.after(&mut outside);
            }
        }
        Some(EffectSpace {
            ctm: product(&links).ok()?,
            sweeps,
        })
    }

    /// What each foreground image filter of `key` takes in, on the surface
    /// and unclipped, with the space under it, from one fold of the content;
    /// `reads` counts the entries the fold covers. A filter whose space
    /// nothing draws in is left out.
    pub(crate) fn filter_inputs(
        self,
        key: NodeKey,
        reads: &mut u64,
    ) -> SmallVec<[(Address, EffectSpace, Reach); 4]> {
        let entries = self.record(key).content().entries().len();
        let mut filters = FilterInputs::new();
        self.scope(key, None, Some(&mut filters), ToSurface::STORED);
        *reads = reads.saturating_add(u64::try_from(entries).unwrap_or(u64::MAX));
        filters
            .into_iter()
            .filter_map(|(entry, inside)| {
                let at = Address { node: key, entry };
                let space = self.effect_space(at)?;
                let input = landed(&space.ctm, inside, 0.0);
                Some((at, space, input))
            })
            .collect()
    }
}
