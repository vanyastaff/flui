//! The damage of one applied patch: the footprint of its operations under
//! the version before and after it, closed over what filters read
//! (ADR-0304 §4, §6).

use std::cell::Cell;

use flui_foundation::geometry::{RRect, Rect};
use flui_foundation::{RenderId, SlotSet};
use smallvec::SmallVec;

use super::bounds::BoundsRefit;
use super::changes::{Changes, ReplacedEffects, replaced_beside_links};
use super::content::{BoundaryContent, ContentEntries, EffectScope, Entry, EntryIndex};
use super::geometry::{ContentLanding, Geometry, Reach, Scope, ToSurface, map_out_spread};
use super::holders::Feature;
use super::id::{NodeKey, SceneVersionId};
use super::table::Spares;
use super::unmoved::{UnmovedCheck, UnmovedScratch};
use super::version::{Address, NodeRecord, VersionInner};
use crate::damage::closure::{Closure, Closures, FilterReads, close_over};
use crate::damage::{DamageRect, DamageRegion, FullReason, Region};
use crate::layer::Layer;
use crate::track::{ClipTrack, TrackTime, difference};

/// What the damage pass reads of the patch.
pub(crate) struct PatchFacts<'p> {
    /// Every node the patch published or retired, in first-touch order.
    pub(crate) touched: &'p SlotSet<NodeKey>,
    /// Every node the patch placed, each once.
    pub(crate) placed: &'p SlotSet<NodeKey>,
    /// A node whose operations leave no footprint: the planted defect the
    /// property test must catch.
    pub(crate) skip: Option<NodeKey>,
    /// Whether the pass skips the followers the patch cannot have moved, and reads once what many
    /// footprints share: an effect update's inside and the chain both versions share, and the
    /// chain into a republished content for each of its chunks. `false` resolves every follower
    /// and reads each version's and each entry's own, the path a test holds this one equal to.
    pub(crate) share: bool,
}

/// What the pass costs, for the owner's counters.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FootprintCost {
    pub(crate) followers_resolved: u64,
    /// Follower link entries read to pair a republished boundary's followers.
    pub(crate) pairing_reads: u64,
    /// Entries folded to read the inputs of foreground image filters.
    pub(crate) filter_input_reads: u64,
    /// Effects and slots read to bring the stored bounds up to date.
    pub(crate) bounds_reads: u64,
    /// Chains to the surface read for the placed boundaries, that of one read by its parts beside
    /// the one that placed it.
    pub(crate) placed_chains: u64,
}

impl FootprintCost {
    /// Adds `other`'s counts to these.
    pub(crate) fn add(&mut self, other: Self) {
        self.followers_resolved = self
            .followers_resolved
            .saturating_add(other.followers_resolved);
        self.pairing_reads = self.pairing_reads.saturating_add(other.pairing_reads);
        self.filter_input_reads = self
            .filter_input_reads
            .saturating_add(other.filter_input_reads);
        self.bounds_reads = self.bounds_reads.saturating_add(other.bounds_reads);
        self.placed_chains = self.placed_chains.saturating_add(other.placed_chains);
    }
}

/// The working vectors of the damage pass, kept by the scene owner so a
/// patch allocates only when it outgrows them. Each step clears what it uses
/// before it reads it, so vectors a refused or unwound patch left filled
/// serve the next one as well as empty ones.
#[derive(Debug, Default)]
pub(crate) struct DamageScratch {
    /// The footprints found so far, in surface pixels.
    rects: Vec<Rect<f64>>,
    /// The followers the patch moved, showed or hid ([`moved_followers`]).
    moved: Vec<(Address, Address)>,
    bounds: BoundsRefit,
    pairs: FollowerPairs,
    unmoved: UnmovedScratch,
    replaced: ReplacedEffects,
    content: ContentScratch,
    closures: Closures,
}

impl DamageScratch {
    /// The last patch is applied as the version `id`.
    pub(super) fn applied(&mut self, id: SceneVersionId) {
        self.bounds.applied(id);
    }

    /// The followers the last patch moved, showed or hid, before and after it.
    pub(super) fn moved_followers(&self) -> &[(Address, Address)] {
        &self.moved
    }
}

/// The vectors the general pairing of one republished content uses.
#[derive(Debug, Default)]
struct ContentScratch {
    pair: Vec<Option<usize>>,
    order: Vec<(usize, usize)>,
    order_moved: Vec<(usize, usize)>,
    stable: Vec<bool>,
    kept: Vec<bool>,
    old_keys: Vec<(PairingKey, usize)>,
    new_keys: Vec<(PairingKey, usize)>,
    tails: Vec<usize>,
    links: Vec<Option<usize>>,
    in_place: Vec<bool>,
    /// The topmost changed effects of a layer update, each with whether one under it changed too,
    tops: Vec<(EffectScope, bool)>,
    /// and where each lands under the new version and under the old one.
    reaches: Vec<(Reach, Reach)>,
}

/// The footprints a patch damages, in surface pixels.
struct Footprints<'s> {
    rects: &'s mut Vec<Rect<f64>>,
    full: Option<FullReason>,
}

impl<'s> Footprints<'s> {
    fn new(rects: &'s mut Vec<Rect<f64>>) -> Self {
        rects.clear();
        Self { rects, full: None }
    }

    fn add(&mut self, reach: Reach) {
        match reach {
            Reach::Nothing => {}
            Reach::Rect(rect) => self.rects.push(rect),
            Reach::Unbounded => {
                self.full.get_or_insert(FullReason::Unbounded);
            }
            Reach::NonFinite => {
                self.full.get_or_insert(FullReason::NonFinite);
            }
        }
    }

    fn region(&self, surface: (u32, u32)) -> DamageRegion {
        if let Some(reason) = self.full {
            return DamageRegion::Full(reason);
        }
        let mut region: Option<Region> = None;
        for &rect in self.rects.iter() {
            match DamageRect::try_covering(rect, surface) {
                Ok(Some(rect)) => match &mut region {
                    Some(region) => region.insert(rect),
                    None => region = Some(Region::new(rect)),
                },
                Ok(None) => {}
                Err(_) => return DamageRegion::Full(FullReason::NonFinite),
            }
        }
        region.map_or(DamageRegion::Unchanged, DamageRegion::Region)
    }
}

/// Brings `next`'s subtree bounds up to date and returns the patch's damage
/// against `base`, on a surface of `surface` device pixels.
pub(crate) fn patch_damage(
    base: &VersionInner,
    next: &mut VersionInner,
    facts: &PatchFacts<'_>,
    surface: (u32, u32),
    spares: &mut Spares<NodeRecord>,
    scratch: &mut DamageScratch,
) -> (DamageRegion, FootprintCost) {
    let mut cost = FootprintCost::default();
    let DamageScratch {
        rects,
        moved,
        bounds,
        pairs,
        unmoved,
        replaced,
        content,
        closures,
    } = scratch;
    moved.clear();
    if next.holders.of(Feature::Follower).next().is_some()
        && !(facts.share && replaced_beside_links(base, next, facts))
    {
        let changes = Changes::new(base, next, facts, replaced);
        moved_followers(base, next, &changes, &mut cost, pairs, unmoved, moved);
    }
    bounds.run(base, next, facts, moved, spares, &mut cost.bounds_reads);

    let (old, new) = (Geometry::new(base), Geometry::new(next));
    let mut footprints = Footprints::new(rects);
    for &key in facts.touched.as_slice() {
        // Nothing adds to the whole window.
        if footprints.full.is_some() {
            break;
        }
        if Some(key) == facts.skip {
            continue;
        }
        let (Some(before), Some(after)) = (base.record(key), next.record(key)) else {
            // Created: its parent's new slot damages it. Retired: no slot
            // names it, so it is drawn nowhere.
            continue;
        };
        if std::sync::Arc::ptr_eq(before.content(), after.content()) {
            continue;
        }
        content_damage(
            key,
            (before.content(), after.content()),
            old,
            new,
            &mut footprints,
            content,
            facts,
        );
    }
    // The boundaries a scroll places stand in one parent, one after another: the chain into it is
    // folded once for the run, and once for both versions where the patch left it.
    let mut placed = PlacedLanding::new([old, new], facts);
    for &key in facts.placed.as_slice() {
        // Nothing adds to the whole window.
        if footprints.full.is_some() {
            break;
        }
        if Some(key) == facts.skip {
            continue;
        }
        let (Some(before), Some(after)) = (base.record(key), next.record(key)) else {
            continue;
        };
        if before.placement() != after.placement() {
            for reach in placed.reaches(key) {
                footprints.add(reach);
            }
        }
    }
    cost.placed_chains += placed.chains;
    for &(before, after) in moved.iter() {
        if footprints.full.is_some() {
            break;
        }
        footprints.add(old.entry_reach(before.node, before.entry));
        footprints.add(new.entry_reach(after.node, after.entry));
    }
    let region = footprints.region(surface);
    let damage = close_filtered(
        region,
        &[(old, base), (new, next)],
        surface,
        &mut cost,
        closures,
    );
    (damage, cost)
}

/// Where the subtrees of the boundaries a patch placed land, read through a landing of their
/// parent that is kept while the next one stands in the same.
struct PlacedLanding<'v, 'f> {
    /// The version before the patch and the one after it,
    versions: [Geometry<'v>; 2],
    facts: &'f PatchFacts<'f>,
    /// and the landing of the last parent in each.
    landings: [Option<ContentLanding<'v>>; 2],
    /// The last parent both versions place a boundary in, and whether the patch left it and the way
    /// to it: the later landing then serves both.
    shared: Option<(NodeKey, bool)>,
    chains: u64,
}

impl<'v, 'f> PlacedLanding<'v, 'f> {
    fn new(versions: [Geometry<'v>; 2], facts: &'f PatchFacts<'f>) -> Self {
        Self {
            versions,
            facts,
            landings: [None, None],
            shared: None,
            chains: 0,
        }
    }

    /// Where `key`, placed in both versions, lands before the patch and after it. With sharing off
    /// each is read through its own chain.
    fn reaches(&mut self, key: NodeKey) -> [Reach; 2] {
        let [before, after] = self.versions.map(|version| version.parent(key));
        if self.facts.share
            && let Some(parent) = after.filter(|_| before == after)
        {
            let one = match self.shared {
                Some((last, one)) if last == parent => one,
                _ => {
                    !self.facts.touched.contains(parent)
                        && same_chain(parent, self.versions[1], self.facts)
                }
            };
            self.shared = Some((parent, one));
            if one {
                return self.through(1, parent, self.versions, key);
            }
        }
        let mut reach = |at: usize, parent: Option<NodeKey>| {
            let version = self.versions[at];
            if let Some(parent) = parent.filter(|_| self.facts.share) {
                self.through(at, parent, [version], key)[0]
            } else {
                self.chains += 1;
                version.subtree_reach(key)
            }
        };
        [reach(0, before), reach(1, after)]
    }

    /// Where `key` lands as each of `versions` places it, through the landing of `parent` in the
    /// version at `at`.
    fn through<const N: usize>(
        &mut self,
        at: usize,
        parent: NodeKey,
        versions: [Geometry<'v>; N],
        key: NodeKey,
    ) -> [Reach; N] {
        let landing = &mut self.landings[at];
        if landing.as_ref().map(ContentLanding::node) != Some(parent) {
            *landing = None;
        }
        let landing = landing.get_or_insert_with(|| self.versions[at].landing(parent, true));
        let read = landing.chains();
        let reaches = landing.child_reaches(versions, key);
        self.chains += landing.chains() - read;
        reaches
    }
}

/// The working vectors of [`SceneVersion::texture_damage`],
/// [`SceneVersion::track_damage`] and [`SceneVersion::close_damage`], kept by
/// the raster side between frames so a frame allocates only when it outgrows
/// them. Each call clears what it uses before it reads it.
///
/// [`SceneVersion::close_damage`]: super::SceneVersion::close_damage
/// [`SceneVersion::texture_damage`]: super::SceneVersion::texture_damage
/// [`SceneVersion::track_damage`]: super::SceneVersion::track_damage
#[derive(Debug, Default)]
pub struct RedrawScratch {
    /// The users' footprints, in surface pixels.
    rects: Vec<Rect<f64>>,
    closures: Closures,
}

/// Whether `layer` shows otherwise at `to` than at `from`.
pub(super) fn moves(layer: &Layer, from: TrackTime, to: TrackTime) -> bool {
    match layer {
        Layer::Transform(transform) => transform.sample(from) != transform.sample(to),
        Layer::Opacity(opacity) => opacity.composite_at(from) != opacity.composite_at(to),
        Layer::ColorFilter(filter) => filter.color_filter_at(from) != filter.color_filter_at(to),
        Layer::MeshMotion(mesh) => mesh.track().moves_between(from, to),
        Layer::PictureMotion(picture) => picture.moves_between(from, to),
        Layer::ImageFilter(filter) => filter.filter_at(from) != filter.filter_at(to),
        Layer::BackdropFilter(filter) => filter.moves_between(from, to),
        _ => moving_clip(layer).is_some_and(|track| track.shape_at(from) != track.shape_at(to)),
    }
}

/// The track the shape of a clip follows, where `layer` is one that cuts.
fn moving_clip(layer: &Layer) -> Option<&ClipTrack> {
    match layer {
        Layer::ClipRRect(clip) if clip.is_clipping() => clip.track(),
        Layer::ClipSuperellipse(clip) if clip.is_clipping() => clip.track(),
        _ => None,
    }
}

/// The damage the tracks of `version` make as they move on from `from` to `to`, on a surface
/// of `surface` device pixels (ADR-0530 §1): where each layer that a track shows otherwise at
/// the two times stood and where it stands, closed over what filters read at either. The way
/// between was never drawn. It costs the version's tracked nodes, the depth and the scope of
/// each effect that moved, one inside another that moved left out, and as the closure of a
/// patch's damage where anything moved.
pub(crate) fn track_damage(
    version: &VersionInner,
    (from, to): (TrackTime, TrackTime),
    surface: (u32, u32),
    scratch: &mut RedrawScratch,
) -> DamageRegion {
    if from == to {
        return DamageRegion::Unchanged;
    }
    let geometry = Geometry::new(version);
    let (before, after) = (geometry.at(from), geometry.at(to));
    let RedrawScratch { rects, closures } = scratch;
    let mut footprints = Footprints::new(rects);
    for key in version.holders.of(Feature::Track) {
        let Some(record) = version.record(key) else {
            continue;
        };
        let content = record.content();
        // The end of the last scope damaged at both times, which holds all under it.
        let mut held = 0;
        for (entry, layer) in content.tracked_effects() {
            if entry.get() < held || !moves(layer, from, to) {
                continue;
            }
            if let Some(track) = moving_clip(layer) {
                clip_damage(after, (key, entry), track, (from, to), &mut footprints);
                continue;
            }
            if let Layer::Transform(_) = layer {
                held = content.scope_end(entry.get());
                footprints.add(before.entry_reach(key, entry));
            }
            // A filter is drawn at both times within the reach of the strongest blur of the
            // motion, and a backdrop filter shows in its box alone: the closure adds what it
            // reads around it.
            footprints.add(after.entry_reach(key, entry));
        }
    }
    let region = footprints.region(surface);
    if region == DamageRegion::Unchanged {
        return region;
    }
    close_filtered(
        region,
        &[(before, version), (after, version)],
        surface,
        &mut FootprintCost::default(),
        closures,
    )
}

/// The radius, in device pixels, from which the renderer cuts every corner of a clip by the curve
/// itself. A smaller one it may draw as a square corner, and the box a little smaller to make up
/// for what the curve leaves out, or by a mask, which rounds every edge (`ClipSlot::placed` of
/// `flui-engine`, whose least bend is 1.05).
const CURVED: f64 = 2.0;

/// Whether the renderer cuts the edges of two shapes alike where they stand alike, under a map of
/// this `scale` ([`ToSurface::even_scale`]): the map is even, each corner is square in both or cut by
/// its curve in both, one line parts the corners, and the radii leave a device pixel of each side
/// between them. The renderer moves a side to the line between two pixels and fits the radii to it
/// anew, so one that they fill could lose or win a little of every corner.
fn cut_alike(shapes: [&RRect; 2], scale: Option<f64>) -> bool {
    let [ones, others] = shapes.map(|shape| {
        let corners = [
            shape.top_left,
            shape.top_right,
            shape.bottom_right,
            shape.bottom_left,
        ];
        corners.map(|corner| corner.x)
    });
    let Some(scale) = scale else {
        return false;
    };
    let fits = |[one, other]: [f64; 2], side: f64| {
        let taken = one + other;
        taken == 0.0 || taken + 1.0 / scale <= side
    };
    let parted = |shape: &RRect, [tl, tr, br, bl]: [f64; 4]| {
        let (width, height) = (shape.width(), shape.height());
        fits([tl, tr], width)
            && fits([bl, br], width)
            && fits([tl, bl], height)
            && fits([tr, br], height)
            && (fits([tl.max(bl), tr.max(br)], width) || fits([tl.max(tr), bl.max(br)], height))
    };
    let bends = |radius: f64| radius * scale >= CURVED;
    parted(shapes[0], ones)
        && parted(shapes[1], others)
        && (ones.into_iter().zip(others))
            .all(|(one, other)| (one == 0.0 && other == 0.0) || bends(one.min(other)))
}

/// Adds what the clip `entry` of `node` shows otherwise at one of two times than at the other: the
/// strips along its sides and the boxes of its corners that moved ([`difference`]), or the whole
/// clip where the renderer may cut the edges that stand otherwise too ([`cut_alike`]).
fn clip_damage(
    geometry: Geometry<'_>,
    (node, entry): (NodeKey, EntryIndex),
    track: &ClipTrack,
    (from, to): (TrackTime, TrackTime),
    footprints: &mut Footprints<'_>,
) {
    let (from, to) = (track.shape_at(from), track.shape_at(to));
    let Some(chain) = geometry.entry_chain(node, entry) else {
        return;
    };
    let reach = |rect: Rect| map_out_spread(&chain, Scope::drawn(Reach::Rect(rect)));
    if !cut_alike([&from, &to], ToSurface::through(&chain).even_scale()) {
        footprints.add(reach(from.rect.union(&to.rect)));
        return;
    }
    let mut placed: SmallVec<[Rect; 4]> = SmallVec::new();
    for part in difference(&from, &to) {
        match reach(part) {
            Reach::Rect(part) => {
                let part = placed
                    .iter()
                    .fold(part, |part, &before| beside(part, before));
                placed.push(part);
                footprints.add(Reach::Rect(part));
            }
            other => footprints.add(other),
        }
    }
}

/// `rect`, a box on the surface, without the end of it that the pixels of `other` hold whole, where
/// that leaves any of it. Two strips that meet in a line would both take the pixels along it, and
/// rects that share a pixel are joined into their bounding box ([`Region::insert`]): here the box
/// around the clip.
fn beside(rect: Rect, other: Rect) -> Rect {
    /// What [`DamageRect::try_covering`] adds past the whole pixels of each of the two.
    const MARGINS: f64 = 2.0 * DamageRect::AA_MARGIN as f64;
    let Rect { mut min, mut max } = rect;
    let pixels = Rect::from_ltrb(
        other.min.x.floor() - MARGINS,
        other.min.y.floor() - MARGINS,
        other.max.x.ceil() + MARGINS,
        other.max.y.ceil() + MARGINS,
    );
    let spans = |least: f64, most: f64, min: f64, max: f64| least <= min && max <= most;
    if spans(other.min.x, other.max.x, min.x, max.x) {
        if spans(other.min.y, pixels.max.y, min.y, min.y) {
            min.y = pixels.max.y;
        } else if spans(pixels.min.y, other.max.y, max.y, max.y) {
            max.y = pixels.min.y;
        }
    } else if spans(other.min.y, other.max.y, min.y, max.y) {
        if spans(other.min.x, pixels.max.x, min.x, min.x) {
            min.x = pixels.max.x;
        } else if spans(pixels.min.x, other.max.x, max.x, max.x) {
            max.x = pixels.min.x;
        }
    }
    let left = Rect { min, max };
    if left.is_empty() { rect } else { left }
}

/// [`SceneVersion::close_damage`](super::SceneVersion::close_damage) over `scratch`.
pub(crate) fn close_damage(
    version: &VersionInner,
    region: DamageRegion,
    surface: (u32, u32),
    at: TrackTime,
    scratch: &mut RedrawScratch,
) -> DamageRegion {
    close_filtered(
        region,
        &[(Geometry::shown(version).at(at), version)],
        surface,
        &mut FootprintCost::default(),
        &mut scratch.closures,
    )
}

/// The damage new images of `textures` make in `version`, on a surface of
/// `surface` device pixels: the footprint of every attached entry that draws
/// one, closed over what filters read (ADR-0304 §9). It costs the users of
/// `textures`, each by the depth of its node, read off the texture index;
/// when they damage anything, the closure reads the version's filtered
/// nodes too.
pub(crate) fn texture_damage(
    version: &VersionInner,
    textures: impl IntoIterator<Item = flui_painting::paint::TextureId>,
    surface: (u32, u32),
    scratch: &mut RedrawScratch,
) -> DamageRegion {
    let geometry = Geometry::new(version);
    let RedrawScratch { rects, closures } = scratch;
    let mut footprints = Footprints::new(rects);
    for texture in textures {
        for user in version.textures.get(texture.get()).into_iter().flatten() {
            footprints.add(geometry.entry_reach(user.node, user.entry));
        }
    }
    let region = footprints.region(surface);
    if region == DamageRegion::Unchanged {
        return region;
    }
    close_filtered(
        region,
        &[(geometry, version)],
        surface,
        &mut FootprintCost::default(),
        closures,
    )
}

/// The followers of `next` that stand elsewhere than their pair in `base`, as `(before, after)` addresses, into `moved`, ascending by the address after. A follower is paired
/// with the one of the same rank on the same link in the same node.
///
/// The two are compared as the scene shows them, so one that a leader's clip, its own or that of a
/// follower on its chain, hides in one version alone has moved. One hidden in both is compared with
/// no clip consulted, since the stored bounds hold it where it would stand.
///
/// With `facts.share` a follower [`UnmovedCheck`] holds is passed over without being resolved.
fn moved_followers(
    base: &VersionInner,
    next: &VersionInner,
    changes: &Changes<'_>,
    cost: &mut FootprintCost,
    pairs: &mut FollowerPairs,
    unmoved: &mut UnmovedScratch,
    moved: &mut Vec<(Address, Address)>,
) {
    let facts = changes.facts;
    let resolutions = Cell::new(0);
    let [old, new] = [base, next].map(|version| Geometry::new(version).counted(&resolutions));
    let [old_shown, new_shown] =
        [base, next].map(|version| Geometry::shown(version).counted(&resolutions));
    pairs.fill(
        base,
        next,
        facts.touched.as_slice(),
        &mut cost.pairing_reads,
    );
    let mut unmoved_check = UnmovedCheck::new(base, next, changes, unmoved);
    for node in next.holders.of(Feature::Follower) {
        let content = next.record(node).map(NodeRecord::content);
        for (_, entry) in content.into_iter().flat_map(|content| content.followers()) {
            let after = Address { node, entry };
            if facts.share && unmoved_check.holds(after) {
                continue;
            }
            let Some(before) = pairs.before(base, next, after) else {
                continue;
            };
            // One the root does not reach stands where its own nodes put it, and nowhere
            // on the surface.
            let attached = old.is_attached(before.node) == new.is_attached(after.node);
            let shown = old_shown.resolve(before, 0);
            // A clip hides a follower and moves none, so one shown in both stands where it would
            // with no clip consulted.
            let stays = attached
                && shown == new_shown.resolve(after, 0)
                && (shown.is_ok() || old.resolve(before, 0) == new.resolve(after, 0));
            if !stays {
                moved.push((before, after));
            }
        }
    }
    debug_assert!(
        moved.is_sorted_by_key(|(_, after)| (after.node.table_key(), after.entry)),
        "BUG: the nodes that hold a follower are read ascending, and so are their entries"
    );
    cost.followers_resolved = cost.followers_resolved.saturating_add(resolutions.get());
}

/// How the followers of each republished boundary pair across the patch:
/// per node, sorted by table key, its followers' entries after the patch
/// with the entry each continues, sorted by the entry after.
#[derive(Debug, Default)]
struct FollowerPairs {
    /// Each republished node's table key and its range of `pairs`.
    nodes: Vec<(u64, std::ops::Range<usize>)>,
    pairs: Vec<(EntryIndex, EntryIndex)>,
    keys: Vec<NodeKey>,
    old: Vec<(u64, EntryIndex)>,
    new: Vec<(u64, EntryIndex)>,
}

impl FollowerPairs {
    /// The pairing of every node the patch republished, built in one pass
    /// over each content's links.
    fn fill(
        &mut self,
        base: &VersionInner,
        next: &VersionInner,
        touched: &[NodeKey],
        reads: &mut u64,
    ) {
        self.nodes.clear();
        self.pairs.clear();
        self.keys.clear();
        self.keys.extend_from_slice(touched);
        self.keys.sort_unstable_by_key(|key| key.table_key());
        self.keys.dedup();
        for &key in &self.keys {
            let (Some(before), Some(after)) = (base.record(key), next.record(key)) else {
                continue;
            };
            if before.content().shares_lists(after.content()) {
                continue;
            }
            let start = self.pairs.len();
            pair_followers(
                before.content(),
                after.content(),
                reads,
                [&mut self.old, &mut self.new],
                &mut self.pairs,
            );
            self.nodes.push((key.table_key(), start..self.pairs.len()));
        }
    }

    /// The follower in `base` that `after` (in `next`) continues: the same
    /// entry when the node kept its content or the lists of its effects, the one of the same link and
    /// rank among that link's followers when it was republished.
    fn before(&self, base: &VersionInner, next: &VersionInner, after: Address) -> Option<Address> {
        let (old, new) = (base.record(after.node)?, next.record(after.node)?);
        if old.content().shares_lists(new.content()) {
            return Some(after);
        }
        let at = self
            .nodes
            .binary_search_by_key(&after.node.table_key(), |(key, _)| *key)
            .ok()?;
        let pairs = &self.pairs[self.nodes[at].1.clone()];
        let pair = pairs
            .binary_search_by_key(&after.entry, |(entry, _)| *entry)
            .ok()?;
        Some(Address {
            node: after.node,
            entry: pairs[pair].1,
        })
    }
}

/// Appends to `pairs` each follower of `after` with the follower of `before`
/// of the same link and rank among that link's followers, sorted by the
/// entry in `after`, counting each link it reads into `reads`; `lists` holds
/// the two contents' followers while they pair.
fn pair_followers(
    before: &BoundaryContent,
    after: &BoundaryContent,
    reads: &mut u64,
    lists: [&mut Vec<(u64, EntryIndex)>; 2],
    pairs: &mut Vec<(EntryIndex, EntryIndex)>,
) {
    let followers =
        |content: &BoundaryContent, out: &mut Vec<(u64, EntryIndex)>, reads: &mut u64| {
            *reads = reads.saturating_add(u64::try_from(content.links().len()).unwrap_or(u64::MAX));
            out.clear();
            out.extend((content.followers()).map(|(link, entry)| (link.id(), entry)));
            // Within a link, by entry: its followers in paint order.
            out.sort_unstable();
        };
    let [old, new] = lists;
    followers(before, old, reads);
    followers(after, new, reads);
    let start = pairs.len();
    let mut cursor = 0;
    let mut previous: Option<(u64, usize)> = None;
    for &(link, entry) in new.iter() {
        let rank = match previous {
            Some((last, rank)) if last == link => rank + 1,
            _ => 0,
        };
        previous = Some((link, rank));
        while cursor < old.len() && old[cursor].0 < link {
            cursor += 1;
        }
        if let Some(&(other, before_entry)) = old.get(cursor + rank)
            && other == link
        {
            pairs.push((entry, before_entry));
        }
    }
    pairs[start..].sort_unstable_by_key(|(entry, _)| *entry);
}

/// An entry's pairing key: its kind, then its owner or node, then its ordinal. An owner is the
/// render id itself, whose whole word orders and compares it (ADR-0565 §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PairingKey {
    Chunk(RenderId, u32),
    Effect(RenderId, u32),
    Slot(u64),
}

/// The key a `Publish` pairs an entry by: a chunk and an effect by owner and
/// ordinal, a slot by its node.
fn pairing_key(entry: &Entry) -> PairingKey {
    match entry {
        Entry::Chunk { chunk, .. } => PairingKey::Chunk(chunk.owner(), chunk.ordinal()),
        Entry::Effect { owner, ordinal, .. } => PairingKey::Effect(*owner, *ordinal),
        Entry::Slot { node, .. } => PairingKey::Slot(node.key().table_key()),
    }
}

/// Whether the paired entries at `old_index` of `before` and `index` of
/// `after` draw as before, their own part of the stream.
pub(super) fn same_entry(
    before: &BoundaryContent,
    old_index: usize,
    after: &BoundaryContent,
    index: usize,
) -> bool {
    match (&before.entries()[old_index], &after.entries()[index]) {
        (Entry::Chunk { chunk: a, .. }, Entry::Chunk { chunk: b, .. }) => {
            std::sync::Arc::ptr_eq(a, b) || a.version() == b.version()
        }
        (Entry::Effect { .. }, Entry::Effect { .. }) => {
            match (
                before.effect_layer(EntryIndex::at(old_index)),
                after.effect_layer(EntryIndex::at(index)),
            ) {
                (Some(a), Some(b)) => a.same_effect(b),
                _ => false,
            }
        }
        (Entry::Slot { node: a, .. }, Entry::Slot { node: b, .. }) => a == b,
        _ => false,
    }
}

/// Damages what a republished content changed: each entry that is new,
/// gone, changed, under a changed effect chain or out of its old paint order
/// is damaged under the version it is drawn in, at the top of each changed
/// scope.
fn content_damage(
    key: NodeKey,
    (before, after): (&BoundaryContent, &BoundaryContent),
    old: Geometry<'_>,
    new: Geometry<'_>,
    footprints: &mut Footprints<'_>,
    scratch: &mut ContentScratch,
    facts: &PatchFacts<'_>,
) {
    if before.shares_stream(after) {
        effects_damage(key, (before, after), [old, new], footprints, scratch, facts);
        chunks_damage(key, (before, after), [old, new], footprints, scratch, facts);
        return;
    }
    let ContentScratch {
        pair,
        order,
        order_moved,
        stable,
        kept,
        old_keys,
        new_keys,
        tails,
        links,
        in_place,
        tops: _,
        reaches: _,
    } = scratch;
    let (old_entries, new_entries) = (before.entries(), after.entries());
    // A content republished entry for entry in its old order (a layer
    // update, a repaint that drew the same objects) pairs each entry with the
    // one at its own position: no sort and no reordering to find.
    let aligned = old_entries.len() == new_entries.len()
        && old_entries
            .iter()
            .zip(new_entries)
            .all(|(old, new)| pairing_key(old) == pairing_key(new));
    pair.clear();
    order_moved.clear();
    if aligned {
        pair.extend((0..new_entries.len()).map(Some));
    } else {
        pair_by_key(old_entries, new_entries, [old_keys, new_keys], pair);
        order.clear();
        order.extend(
            pair.iter()
                .enumerate()
                .filter_map(|(index, old_index)| old_index.map(|old_index| (index, old_index))),
        );
        out_of_order(order, tails, links, in_place, order_moved);
    }
    // A new entry is stable when it continues an old one that draws the same
    // under the continuation of the same parent.
    stable.clear();
    stable.resize(new_entries.len(), false);
    kept.clear();
    kept.resize(old_entries.len(), false);
    for (index, entry) in new_entries.iter().enumerate() {
        let Some(old_index) = pair[index] else {
            continue;
        };
        let old_entry = &old_entries[old_index];
        let same_parent = match (entry.parent(), old_entry.parent()) {
            (None, None) => true,
            (Some(parent), Some(old_parent)) => {
                stable[parent.get()] && pair[parent.get()] == Some(old_parent.get())
            }
            _ => false,
        };
        if same_parent && same_entry(before, old_index, after, index) {
            stable[index] = true;
            kept[old_index] = true;
        }
    }
    // Paired entries out of their old order: every one outside a longest run
    // still in order moved past another, by the rule the differ uses.
    for &(index, old_index) in order_moved.iter() {
        stable[index] = false;
        kept[old_index] = false;
    }
    let top = |entries: ContentEntries<'_>, flags: &[bool], index: usize| {
        !flags[index]
            && entries[index]
                .parent()
                .is_none_or(|parent| flags[parent.get()])
    };
    // A content that moved many chunks (a list that dropped its first rows)
    // damages each under both versions: each version's chain into the
    // content is folded once for all of them.
    let mut landing = new.landing(key, facts.share);
    for index in 0..new_entries.len() {
        if top(new_entries, stable, index) {
            footprints.add(landing.entry_reach(EntryIndex::at(index)));
        }
    }
    // Its own effects may differ, the way to it does not.
    landing.turn_to(old, facts.share && same_chain(key, new, facts));
    for index in 0..old_entries.len() {
        if top(old_entries, kept, index) {
            footprints.add(landing.entry_reach(EntryIndex::at(index)));
        }
    }
}

/// Damages what a composited-layer update changed: `after` shares
/// `before`'s stream, so only the effects whose layer changed draw
/// differently, and each topmost one (none of the effects it sits under
/// changed) damages its scope under both versions, as the general pairing
/// would. It costs the blocks of layers the two contents do not share
/// ([`BoundaryContent::changed_effects`]) and the scopes of the changed ones.
fn effects_damage(
    key: NodeKey,
    (before, after): (&BoundaryContent, &BoundaryContent),
    [old, new]: [Geometry<'_>; 2],
    footprints: &mut Footprints<'_>,
    scratch: &mut ContentScratch,
    facts: &PatchFacts<'_>,
) {
    let ContentScratch { tops, reaches, .. } = scratch;
    let entries = after.entries();
    // The topmost of the changed effects, each with whether one under it changed
    // too: they come in paint order, an effect before those in its scope.
    tops.clear();
    for position in before.changed_effects(after) {
        let effect = after.effect_scope(position);
        match tops.last_mut() {
            Some((top, under_changed)) if effect.entry.get() < top.end() => *under_changed = true,
            _ => tops.push((effect, false)),
        }
    }
    // An effect none of whose descendants changed, over slots that draw the
    // same in both versions, holds the same inside under both: it is folded
    // once and taken through each version's own effect. The chain into the
    // space that holds it is read once when the patch left every node above
    // the boundary, and the boundary's placement, as they were and no
    // follower sits on it.
    let chain_kept = facts.share && same_chain(key, new, facts);
    let structural = after.structural();
    reaches.clear();
    reaches.reserve(tops.len());
    for &(effect, under_changed) in tops.iter() {
        let (index, end) = (effect.entry, effect.end());
        let from = structural.partition_point(|entry| *entry <= index);
        let to = structural.partition_point(|entry| entry.get() < end);
        let slots_same = structural[from..to]
            .iter()
            .all(|entry| match &entries[entry.get()] {
                Entry::Slot { node, .. } => new.same_slot(old, node.key()),
                Entry::Effect { .. } | Entry::Chunk { .. } => true,
            });
        reaches.push(if facts.share && !under_changed && slots_same {
            let inside = new.effect_inside(key, index);
            let new_chain = new.entry_chain(key, index);
            let old_chain = if chain_kept {
                None
            } else {
                old.entry_chain(key, index)
            };
            let reach = |geometry, chain: Option<&_>| {
                chain.map_or(Reach::Nothing, |chain| {
                    Geometry::effect_reach(geometry, chain, key, index, inside)
                })
            };
            (
                reach(new, new_chain.as_ref()),
                reach(
                    old,
                    if chain_kept {
                        new_chain.as_ref()
                    } else {
                        old_chain.as_ref()
                    },
                ),
            )
        } else {
            (new.entry_reach(key, index), old.entry_reach(key, index))
        });
    }
    for &(reach, _) in reaches.iter() {
        footprints.add(reach);
    }
    for &(_, reach) in reaches.iter() {
        footprints.add(reach);
    }
}

/// Damages the chunks a repaint drew again in place: `after` shares `before`'s stream, so each
/// stands where it stood, and damages where it reaches under both versions. One under an effect
/// that changed is in that one's damage, which [`effects_damage`] left in `scratch`. It costs the
/// chunks that changed.
fn chunks_damage(
    key: NodeKey,
    (before, after): (&BoundaryContent, &BoundaryContent),
    [old, new]: [Geometry<'_>; 2],
    footprints: &mut Footprints<'_>,
    scratch: &ContentScratch,
    facts: &PatchFacts<'_>,
) {
    let changed = || {
        before.changed_chunks(after).filter(|at| {
            let above = scratch.tops.partition_point(|(top, _)| top.entry < *at);
            (above.checked_sub(1)).is_none_or(|above| at.get() >= scratch.tops[above].0.end())
        })
    };
    if changed().next().is_none() {
        return;
    }
    let mut landing = new.landing(key, facts.share);
    for at in changed() {
        footprints.add(landing.entry_reach(at));
    }
    landing.turn_to(old, facts.share && same_chain(key, new, facts));
    for at in changed() {
        footprints.add(landing.entry_reach(at));
    }
}

/// Whether both versions read one chain from the surface into `key`'s
/// content: the patch placed neither `key` nor any node above it,
/// republished none above it, and no follower is on the way (a follower's
/// transform is resolved in each version on its own).
fn same_chain(key: NodeKey, new: Geometry<'_>, facts: &PatchFacts<'_>) -> bool {
    if facts.placed.contains(key) || new.holds_followers(key) {
        return false;
    }
    let mut at = key;
    while let Some(parent) = new.parent(at) {
        if facts.touched.contains(parent)
            || facts.placed.contains(parent)
            || new.holds_followers(parent)
        {
            return false;
        }
        at = parent;
    }
    // One the patch took out of the scene is damaged whole by the slot that is gone.
    true
}

/// Fills `pair` so `pair[j]` is the old entry new entry `j` continues, by
/// pairing key; a key that repeats pairs its first occurrences only. `keys`
/// holds the two streams' keys while they pair.
fn pair_by_key(
    old_entries: ContentEntries<'_>,
    new_entries: ContentEntries<'_>,
    keys: [&mut Vec<(PairingKey, usize)>; 2],
    pair: &mut Vec<Option<usize>>,
) {
    let [old_keys, new_keys] = keys;
    old_keys.clear();
    old_keys.extend(
        old_entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (pairing_key(entry), index)),
    );
    new_keys.clear();
    new_keys.extend(
        new_entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (pairing_key(entry), index)),
    );
    old_keys.sort_unstable();
    new_keys.sort_unstable();
    pair.clear();
    pair.resize(new_entries.len(), None);
    let (mut i, mut j) = (0, 0);
    while i < old_keys.len() && j < new_keys.len() {
        match old_keys[i].0.cmp(&new_keys[j].0) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                pair[new_keys[j].1] = Some(old_keys[i].1);
                let repeated = old_keys[i].0;
                while i < old_keys.len() && old_keys[i].0 == repeated {
                    i += 1;
                }
                while j < new_keys.len() && new_keys[j].0 == repeated {
                    j += 1;
                }
            }
        }
    }
}

/// Fills `out` with the `(new, old)` pairs, listed in new order, that lie
/// outside a longest run whose old indexes increase; `tails`, `links` and
/// `in_place` are its working vectors.
fn out_of_order(
    order: &[(usize, usize)],
    tails: &mut Vec<usize>,
    links: &mut Vec<Option<usize>>,
    in_place: &mut Vec<bool>,
    out: &mut Vec<(usize, usize)>,
) {
    // Patience sort: `tails[k]` ends the best increasing run of length
    // `k + 1`; `links` walks each run back.
    tails.clear();
    links.clear();
    links.resize(order.len(), None);
    for (index, &(_, old)) in order.iter().enumerate() {
        let length = tails.partition_point(|&tail| order[tail].1 < old);
        links[index] = length.checked_sub(1).map(|shorter| tails[shorter]);
        if length == tails.len() {
            tails.push(index);
        } else {
            tails[length] = index;
        }
    }
    in_place.clear();
    in_place.resize(order.len(), false);
    let mut cursor = tails.last().copied();
    while let Some(index) = cursor {
        in_place[index] = true;
        cursor = links[index];
    }
    out.clear();
    out.extend(
        order
            .iter()
            .zip(in_place.iter())
            .filter_map(|(&pair, &stays)| (!stays).then_some(pair)),
    );
}

/// `region` closed over what the entries of the attached filtered nodes of
/// both versions read and write.
///
/// A backdrop filter, a chunk that reads the destination and an image filter
/// that reads any of its input cost their chain each. A node's other
/// foreground image filters are read, all in one fold of its content, only
/// once the region meets the node's subtree footprint, which holds all they
/// write: a patch pays for the filtered content its damage reaches, not for
/// every filter in the scene.
pub(crate) fn close_filtered(
    region: DamageRegion,
    versions: &[(Geometry<'_>, &VersionInner)],
    surface: (u32, u32),
    cost: &mut FootprintCost,
    closures: &mut Closures,
) -> DamageRegion {
    let DamageRegion::Region(_) = region else {
        return region;
    };
    closures.clear();
    let mut waiting: SmallVec<[_; 8]> = SmallVec::new();
    for &(geometry, version) in versions {
        for key in version.holders.of(Feature::Closure) {
            let Some(record) = version.record(key) else {
                continue;
            };
            if !geometry.is_attached(key) {
                continue;
            }
            if direct_closures(
                geometry,
                key,
                record.content(),
                surface,
                closures,
                &mut cost.filter_input_reads,
            ) {
                waiting.push((geometry, version, key, geometry.subtree_reach(key)));
            }
        }
    }
    let mut region = close_over(region, closures, surface);
    loop {
        let DamageRegion::Region(current) = &region else {
            return region;
        };
        let before = waiting.len();
        waiting.retain(|&mut (geometry, version, key, reach)| {
            if !meets(current, reach, surface) {
                return true;
            }
            for (at, space, input) in geometry.filter_inputs(key, &mut cost.filter_input_reads) {
                let Some(layer @ Layer::ImageFilter(filter)) = version
                    .record(key)
                    .and_then(|record| record.content().effect_layer(at.entry))
                else {
                    continue;
                };
                // The others have none, or were read at once.
                if FilterReads::of(filter.filter()) != FilterReads::Near {
                    continue;
                }
                match input {
                    Reach::Rect(content) => {
                        closures.push_shown(layer, &space.ctm, content, |drawn| {
                            space.shows(drawn, surface)
                        });
                    }
                    Reach::Nothing => {}
                    // It holds a camera, or draws anywhere: the whole of what the filter shows.
                    Reach::Unbounded | Reach::NonFinite => {
                        closures.push(over_all_of(geometry.entry_reach(at.node, at.entry)));
                    }
                }
            }
            false
        });
        if waiting.len() == before {
            return region;
        }
        region = close_over(region, closures, surface);
    }
}

/// Pushes the closures of `key`'s entries that cost their chain alone: its
/// backdrop filters, and the chunks that read the destination and the
/// foreground image filters that read any of their input
/// ([`FilterReads::Any`]), each the whole of what the clips above it let it
/// draw. Whether it holds foreground image filters that read near, read once
/// the damage reaches it.
///
/// Visits only the content's closure entries, each counted in `reads`: a
/// node's ordinary chunks cost nothing here however many it holds.
fn direct_closures(
    geometry: Geometry<'_>,
    key: NodeKey,
    content: &BoundaryContent,
    surface: (u32, u32),
    out: &mut Closures,
    reads: &mut u64,
) -> bool {
    let mut foreground = false;
    for index in content.closure_entries() {
        *reads = reads.saturating_add(1);
        let Some(entry) = content.entries().get(index.get()) else {
            continue;
        };
        let whole = match entry {
            Entry::Effect { .. } => match content
                .effect_layer(index)
                .expect("BUG: an effect entry has a layer")
            {
                layer @ Layer::BackdropFilter(_) => {
                    let at = Address {
                        node: key,
                        entry: index,
                    };
                    if let Some(space) = geometry.effect_space(at) {
                        out.push_shown(layer, &space.ctm, Rect::ZERO, |drawn| {
                            space.shows(drawn, surface)
                        });
                    }
                    false
                }
                Layer::ImageFilter(filter) => {
                    let reads = FilterReads::of(filter.filter());
                    foreground |= reads == FilterReads::Near;
                    reads == FilterReads::Any
                }
                _ => false,
            },
            Entry::Chunk { chunk, .. } => chunk.reads_destination(),
            Entry::Slot { .. } => false,
        };
        if whole {
            out.push(over_all_of(geometry.entry_reach(key, index)));
        }
    }
    foreground
}

/// The closure of an entry that shows in `reach` and reads any of it.
fn over_all_of(reach: Reach) -> Closure {
    match reach {
        Reach::Rect(bounds) => Closure::Bounded {
            reads: bounds,
            writes: bounds,
        },
        Reach::Nothing => Closure::None,
        Reach::Unbounded | Reach::NonFinite => Closure::Unbounded,
    }
}

/// Whether `reach`, grown by a pixel of rounding on each side, meets a rect
/// of `region`; one with no finite bound meets every region.
fn meets(region: &Region, reach: Reach, surface: (u32, u32)) -> bool {
    match reach {
        Reach::Nothing => false,
        Reach::Rect(rect) => match DamageRect::try_covering(rect.expand(1.0), surface) {
            Ok(Some(rect)) => region.rects().iter().any(|damage| damage.overlaps(rect)),
            Ok(None) => false,
            Err(_) => true,
        },
        Reach::Unbounded | Reach::NonFinite => true,
    }
}
