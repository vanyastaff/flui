//! Which popups a version shows, and when the page of each changed last.

use std::sync::Arc;

use flui_foundation::PopupId;
use smallvec::SmallVec;

use super::content::{BoundaryContent, Entry, EntryIndex};
use super::footprint::{moves, same_entry};
use super::geometry::Geometry;
use super::id::{NodeKey, SceneVersionId};
use super::version::{Address, VersionInner};
use crate::track::TrackTime;

/// The popup layers of a version and the last change of their pages. A window has a few, so each is
/// found by a walk over them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Popups {
    /// Every popup layer of the scene, in the order they were indexed.
    layers: SmallVec<[(PopupId, Address); 1]>,
    /// The version that last changed what the surface of each popup shows, for every popup the root
    /// reaches a layer of.
    changed: SmallVec<[(PopupId, SceneVersionId); 1]>,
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
    }

    /// Takes out the layers of every node `removed` names.
    pub(crate) fn unindex(&mut self, removed: impl Fn(NodeKey) -> bool) {
        self.layers.retain(|(_, at)| !removed(at.node));
    }

    /// The attached layer of `popup`, the one indexed last where a scene has two.
    pub(crate) fn layer(&self, popup: PopupId, geometry: Geometry<'_>) -> Option<Address> {
        let mut named = self.layers.iter().rev().filter(|(id, _)| *id == popup);
        named
            .find(|(_, at)| geometry.is_attached(at.node))
            .map(|(_, at)| *at)
    }

    /// The version that last changed the page of `popup`, `None` where the scene shows none.
    pub(crate) fn changed(&self, popup: PopupId) -> Option<SceneVersionId> {
        let mut pages = self.changed.iter();
        pages.find(|(id, _)| *id == popup).map(|(_, at)| *at)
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
                if record(node).is_some_and(|(a, b)| !Arc::ptr_eq(a.content(), b.content())) {
                    mark(above.node(node));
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
        next.popups.changed = pages;
    }
}

/// Whether the tracks of `version` draw anything on the page of `popup` otherwise at `to` than at
/// `from`.
pub(crate) fn page_moved(
    version: &VersionInner,
    popup: PopupId,
    (from, to): (TrackTime, TrackTime),
) -> bool {
    if from == to {
        return false;
    }
    let mut above = Above::new(Geometry::new(version));
    let mut on_page = |node, entry| above.entry(Address { node, entry }) == Some(popup);
    let mut tracked = false;
    for (_, &node) in version.tracked.iter() {
        let Some(record) = version.record(node) else {
            continue;
        };
        for (entry, layer) in record.content().tracked_effects() {
            if !moves(layer, from, to) {
                continue;
            }
            if on_page(node, entry) {
                return true;
            }
            tracked = true;
        }
    }
    // A follower on the page goes with a leader that moves anywhere in the scene.
    tracked
        && version
            .links
            .iter()
            .flat_map(|(_, users)| &users.followers)
            .any(|follower| on_page(follower.node, follower.entry))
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
    let (from, to) = (before.entry.get(), after.entry.get());
    let (held, holds) = (
        &old.entries()[from..old.scope_end(from)],
        &new.entries()[to..new.scope_end(to)],
    );
    // Where an entry stands on the page: under which of its entries.
    let under = |entry: &Entry, page: usize| {
        let parent = entry.parent()?.get();
        parent.checked_sub(page)
    };
    held.len() == holds.len()
        && held.iter().zip(holds).enumerate().all(|(at, (a, b))| {
            under(a, from) == under(b, to) && same_entry(old, from + at, new, to + at)
        })
}
