//! Which popups a version shows, and when the page of each changed last.

use std::sync::Arc;

use flui_foundation::PopupId;
use flui_foundation::geometry::Matrix4;
use flui_painting::paint::TextureId;
use smallvec::SmallVec;

use super::content::{BoundaryContent, EntryIndex};
use super::footprint::{moves, same_entry};
use super::geometry::Geometry;
use super::holders::Feature;
use super::id::{NodeKey, SceneVersionId};
use super::version::{Address, VersionInner};
use crate::layer::Layer;
use crate::track::TrackTime;

/// The popup layers of a version and the last change of their pages. A window has a few, so each is
/// found by a walk over them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Popups {
    /// Every popup layer of the scene, in the order they were indexed.
    layers: SmallVec<[(PopupId, Address); 2]>,
    /// The version that last changed what the surface of each popup shows, for every popup the root
    /// reaches a layer of.
    changed: SmallVec<[(PopupId, SceneVersionId); 2]>,
    /// Every layer of the scene drawn over the popups too, in the order they were indexed.
    over: SmallVec<[Address; 1]>,
}

/// What a patch changed, for the pages it changed with it.
pub(crate) struct Changes<'a> {
    /// Nodes it published or retired.
    pub(crate) touched: &'a [NodeKey],
    /// Nodes it gave a placement.
    pub(crate) placed: &'a [NodeKey],
    /// Followers whose leader it moved, as the patched version has them.
    pub(crate) followers: &'a [(Address, Address)],
    /// Whether the window clears to another background, which a surface that keeps no alpha shows
    /// around a page.
    pub(crate) background: bool,
}

impl Popups {
    /// Adds the popup layers of `content`, which `node` holds.
    pub(crate) fn index(&mut self, node: NodeKey, content: &BoundaryContent) {
        for &(popup, entry) in content.popups() {
            self.layers.push((popup, Address { node, entry }));
        }
        let over = content.over_popups().iter();
        self.over.extend(over.map(|&entry| Address { node, entry }));
    }

    /// Takes out the layers of every node `removed` names.
    pub(crate) fn unindex(&mut self, removed: impl Fn(NodeKey) -> bool) {
        self.layers.retain(|(_, at)| !removed(at.node));
        self.over.retain(|at| !removed(at.node));
    }

    /// The attached layer of `popup`, the one indexed last where a scene has two.
    pub(crate) fn layer(&self, popup: PopupId, geometry: Geometry<'_>) -> Option<Address> {
        let mut named = self.layers.iter().rev().filter(|(id, _)| *id == popup);
        named
            .find(|(_, at)| geometry.is_attached(at.node))
            .map(|(_, at)| *at)
    }

    /// The layers drawn over the page of `popup` too, with the map from the space each holds to
    /// the device pixels of the page, in the order the window paints them. One on the page of a popup,
    /// or inside another, is drawn
    /// with what holds it, and one that holds the popup itself is under its page.
    pub(crate) fn over<'v>(
        &'v self,
        popup: PopupId,
        geometry: Geometry<'v>,
    ) -> impl Iterator<Item = (Address, Matrix4)> + 'v {
        let page = (!self.over.is_empty())
            .then(|| self.layer(popup, geometry))
            .flatten()
            .and_then(|at| {
                let content = geometry.record(at.node).content();
                match content.effect_layer(at.entry)? {
                    Layer::Popup(layer) => Some((at, layer.page())),
                    _ => None,
                }
            });
        page.into_iter().flat_map(move |(page_at, page)| {
            let under = move |over: Address| geometry.is_inside(page_at, over);
            // One that holds the popup draws nothing over it, so what is inside it speaks for itself.
            let held = move |at: Address| {
                Above::new(geometry).entry(at).is_some()
                    || (self.over.iter()).any(|over| !under(*over) && geometry.is_inside(at, *over))
            };
            let over = self.over.iter().copied();
            let mut over: SmallVec<[Address; 2]> = over
                .filter(|over| geometry.is_attached(over.node) && !held(*over))
                .filter(|over| !under(*over))
                .collect();
            if over.len() > 1 {
                over.sort_by_cached_key(|over| painted_at(geometry, *over));
            }
            over.into_iter()
                .filter_map(move |over| Some((over, geometry.over_page(over, page_at, page)?)))
        })
    }

    /// The version that last changed the page of `popup`, `None` where the scene shows none.
    pub(crate) fn changed(&self, popup: PopupId) -> Option<SceneVersionId> {
        let mut pages = self.changed.iter();
        pages.find(|(id, _)| *id == popup).map(|(_, at)| *at)
    }

    /// Whether the scene shows any.
    pub(crate) fn is_shown(&self) -> bool {
        !self.changed.is_empty()
    }

    /// Notes which pages `changes` of `base` changed in `next`, which has its id and its indexes.
    ///
    /// It costs the entries that stand directly in the content of each popup's layer where that
    /// content changed, and for each changed node the depth it stands at; nothing without a popup.
    pub(crate) fn follow(base: &VersionInner, next: &mut VersionInner, changes: &Changes<'_>) {
        let mut pages = std::mem::take(&mut next.popups.changed);
        pages.clear();
        let (old, new) = (Geometry::new(base), Geometry::new(next));
        for &(popup, _) in &next.popups.layers {
            if pages.iter().any(|(id, _)| *id == popup) {
                continue;
            }
            let Some(at) = next.popups.layer(popup, new) else {
                continue;
            };
            let kept = base.popups.changed(popup).filter(|_| {
                !changes.background
                    && base
                        .popups
                        .layer(popup, old)
                        .is_some_and(|before| same_page((base, before), (next, at)))
            });
            pages.push((popup, kept.unwrap_or(next.id)));
        }
        if !pages.is_empty() {
            let mut mark = |popup: Option<PopupId>| {
                let page = pages.iter_mut().find(|(id, _)| Some(*id) == popup);
                if let Some((_, changed)) = page {
                    *changed = next.id;
                }
            };
            let mut above = Above::new(new);
            let record = |node| base.record(node).zip(next.record(node));
            for &node in changes.touched {
                let Some((old, new)) = record(node).map(|(a, b)| (a.content(), b.content())) else {
                    continue;
                };
                if Arc::ptr_eq(old, new) {
                    continue;
                }
                let popup = above.node(node);
                if popup.is_some() && !same_run((old, None), (new, None)) {
                    mark(popup);
                }
                // The moved followers are paired by their rank on a link: where one came or went,
                // those after it pair with others, or with none.
                if !old
                    .followers()
                    .map(|(link, _)| link)
                    .eq(new.followers().map(|(link, _)| link))
                {
                    for (_, entry) in new.followers() {
                        mark(above.entry(Address { node, entry }));
                    }
                }
            }
            for &node in changes.placed {
                if record(node).is_some_and(|(a, b)| a.placement() != b.placement()) {
                    mark(above.node(node));
                }
            }
            for (_, follower) in changes.followers {
                mark(above.entry(*follower));
            }
        }
        note_what_is_over((base, next), &mut pages, changes);
        next.popups.changed = pages;
    }
}

/// Notes the pages that show what is drawn over the popups otherwise in the second version than in
/// the first: a layer of it came to one, left it, moved on it or holds something else.
///
/// It costs nothing where neither version has such a layer.
fn note_what_is_over(
    (base, next): (&VersionInner, &VersionInner),
    pages: &mut [(PopupId, SceneVersionId)],
    changes: &Changes<'_>,
) {
    if base.popups.over.is_empty() && next.popups.over.is_empty() {
        return;
    }
    let (old, new) = (Geometry::new(base), Geometry::new(next));
    let record = |node| base.record(node).zip(next.record(node));
    let changed_content = (changes.touched.iter().copied())
        .filter(|&node| record(node).is_none_or(|(a, b)| !Arc::ptr_eq(a.content(), b.content())));
    let moved_nodes = (changes.placed.iter().copied())
        .filter(|&node| record(node).is_none_or(|(a, b)| a.placement() != b.placement()));
    let holds_the_same = |over: Address| {
        let same = base.record(over.node).is_some_and(|before| {
            let (before, after) = (before.content(), new.record(over.node).content());
            Arc::ptr_eq(before, after)
                || (after.followers().next().is_none()
                    && over.entry.get() < before.entries().len()
                    && same_run((before, Some(over.entry)), (after, Some(over.entry))))
        });
        // A page inside it is drawn on a surface of its own.
        let inside = |node: NodeKey| {
            let slot = next.slot_of(node);
            slot.is_some_and(|slot| new.is_attached(node) && new.is_inside(slot, over))
                && Above::new(new).node(node).is_none()
        };
        let moved =
            |(_, at): &(Address, Address)| new.is_attached(at.node) && new.is_inside(*at, over);
        same && !changed_content.clone().any(inside)
            && !moved_nodes.clone().any(inside)
            && !changes.followers.iter().any(moved)
    };
    for (popup, changed) in pages {
        let mut before = base.popups.over(*popup, old);
        let kept = next.popups.over(*popup, new).all(|after| {
            before.next().is_some_and(|before| before == after) && holds_the_same(after.0)
        });
        if !kept || before.next().is_some() {
            *changed = next.id;
        }
    }
}

/// Whether the tracks of `version` draw anything on the surface of `popup` otherwise at `to` than at
/// `from`. A follower stands where its leader comes to rest, so none goes with a track that moves
/// its leader elsewhere.
pub(crate) fn page_moved(
    version: &VersionInner,
    popup: PopupId,
    (from, to): (TrackTime, TrackTime),
) -> bool {
    if from == to {
        return false;
    }
    let mut popup_contents = PopupContents::new(version, popup);
    for node in version.holders.of(Feature::Track) {
        let Some(record) = version.record(node) else {
            continue;
        };
        for (entry, layer) in record.content().tracked_effects() {
            if !moves(layer, from, to) {
                continue;
            }
            if popup_contents.holds(Address { node, entry }) {
                return true;
            }
        }
    }
    false
}

/// Whether an attached entry the surface of `popup` shows draws one of `textures`.
pub(crate) fn page_draws(
    version: &VersionInner,
    popup: PopupId,
    textures: impl IntoIterator<Item = TextureId>,
) -> bool {
    if version.popups.layers.is_empty() {
        return false;
    }
    let geometry = Geometry::new(version);
    let mut popup_contents = PopupContents::new(version, popup);
    textures
        .into_iter()
        .filter_map(|texture| version.textures.get(texture.get()))
        .flatten()
        .any(|user| geometry.is_attached(user.node) && popup_contents.holds(*user))
}

/// Where the entry at `at` is painted among all the root reaches: the entries that lead to it, from
/// the root down, which compare as they are painted.
fn painted_at(geometry: Geometry<'_>, at: Address) -> SmallVec<[usize; 8]> {
    let slots = std::iter::successors(Some(at), |at| geometry.version.slot_of(at.node));
    let mut path: SmallVec<_> = slots.map(|at| at.entry.get()).collect();
    path.reverse();
    path
}

/// What the surface of a popup shows: its page, and what is drawn over the popups on it.
struct PopupContents<'v> {
    popup: PopupId,
    above: Above<'v>,
    over: SmallVec<[Address; 1]>,
}

impl<'v> PopupContents<'v> {
    fn new(version: &'v VersionInner, popup: PopupId) -> Self {
        let geometry = Geometry::new(version);
        let over = version.popups.over(popup, geometry);
        Self {
            popup,
            above: Above::new(geometry),
            over: over.map(|(at, _)| at).collect(),
        }
    }

    /// Whether it shows the entry at `at`, which the root reaches or not.
    fn holds(&mut self, at: Address) -> bool {
        let on_page = self.above.entry(at);
        if on_page.is_some() {
            return on_page == Some(self.popup);
        }
        let geometry = self.above.geometry;
        let mut over = self.over.iter();
        over.any(|over| at == *over || geometry.is_inside(at, *over))
    }
}

/// The popup whose page a node or an entry of a version is on: that of the nearest popup layer
/// above it, since a popup on a page has a surface of its own.
struct Above<'v> {
    geometry: Geometry<'v>,
    /// The answer for the children of the parent read last, where it is one for them all.
    siblings: Option<(NodeKey, Option<PopupId>)>,
}

impl<'v> Above<'v> {
    fn new(geometry: Geometry<'v>) -> Self {
        Self {
            geometry,
            siblings: None,
        }
    }

    fn entry(&mut self, at: Address) -> Option<PopupId> {
        let content = self.geometry.version.record(at.node)?.content();
        popup_over(content, at.entry).or_else(|| self.node(at.node))
    }

    fn node(&mut self, node: NodeKey) -> Option<PopupId> {
        let parent = self.geometry.parent(node)?;
        if let Some((_, popup)) = self.siblings.filter(|(of, _)| *of == parent) {
            return popup;
        }
        let mut child = node;
        let popup = self.geometry.path_up(parent).find_map(|parent| {
            let content = self.geometry.version.record(parent)?.content();
            let slot = std::mem::replace(&mut child, parent);
            if content.popups().is_empty() {
                return None;
            }
            popup_over(content, content.slot_entry(slot)?)
        });
        let content = self.geometry.version.record(parent)?.content();
        if content.popups().is_empty() {
            self.siblings = Some((parent, popup));
        }
        popup
    }
}

/// The popup of the nearest popup layer of `content` over `entry`.
fn popup_over(content: &BoundaryContent, entry: EntryIndex) -> Option<PopupId> {
    let layers = content.popups();
    if layers.is_empty() {
        return None;
    }
    let mut above = content.entries()[entry.get()].parent();
    while let Some(effect) = above {
        if let Some((popup, _)) = layers.iter().find(|(_, at)| *at == effect) {
            return Some(*popup);
        }
        above = content.entries()[effect.get()].parent();
    }
    None
}

/// Whether the popup layers at `before` and `after` hold the same, down to the children they name.
fn same_page(
    (base, before): (&VersionInner, Address),
    (next, after): (&VersionInner, Address),
) -> bool {
    if before.node != after.node {
        return false;
    }
    let (Some(old), Some(new)) = (base.record(before.node), next.record(after.node)) else {
        return false;
    };
    let (old, new) = (old.content(), new.content());
    if Arc::ptr_eq(old, new) {
        return before.entry == after.entry;
    }
    same_run((old, Some(before.entry)), (new, Some(after.entry)))
}

/// Whether two contents hold the same, or their effects at the entries named do: what stands on
/// the page of a popup layer in them is left out, since that is drawn on another surface.
fn same_run(
    (old, from): (&BoundaryContent, Option<EntryIndex>),
    (new, to): (&BoundaryContent, Option<EntryIndex>),
) -> bool {
    let mut held = run(old, from);
    let mut holds = run(new, to);
    loop {
        match (held.next(), holds.next()) {
            (None, None) => return true,
            (Some((a, depth)), Some((b, now))) if depth == now && same_entry(old, a, new, b) => {}
            _ => return false,
        }
    }
}

/// The positions of the entries of `content`, or of its effect at `top` with what it holds, each
/// with the number of entries it stands under.
fn run(
    content: &BoundaryContent,
    top: Option<EntryIndex>,
) -> impl Iterator<Item = (usize, usize)> + '_ {
    let entries = content.entries();
    let (mut at, end) = top.map_or((0, entries.len()), |top| {
        (top.get(), content.scope_end(top.get()))
    });
    std::iter::from_fn(move || {
        while at < end
            && content
                .popups()
                .iter()
                .any(|(_, layer)| layer.get() == at && Some(*layer) != top)
        {
            at = content.scope_end(at);
        }
        if at >= end {
            return None;
        }
        let above = |entry: &EntryIndex| entries[entry.get()].parent();
        let depth = std::iter::successors(entries[at].parent(), above)
            .take_while(|parent| top.is_none_or(|top| parent.get() >= top.get()))
            .count();
        at += 1;
        Some((at - 1, depth))
    })
}
