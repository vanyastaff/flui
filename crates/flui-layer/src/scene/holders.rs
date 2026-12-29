//! The nodes of a version whose content holds an effect some pass looks for, so that the pass
//! reads those nodes and not the scene.

use flui_foundation::panic::FirstPanic;

use super::content::BoundaryContent;
use super::id::NodeKey;
use super::table::{Spares, Table, TableCost};

/// What a pass looks for in a content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Feature {
    /// An effect or a chunk that reads pixels outside the content under it.
    Closure,
    /// A track (ADR-0439 §4).
    Track,
    /// A follower.
    Follower,
    /// An annotated region.
    Annotation,
    /// A native view (ADR-0577).
    NativeView,
}

impl Feature {
    pub(crate) const ALL: [Self; 5] = [
        Self::Closure,
        Self::Track,
        Self::Follower,
        Self::Annotation,
        Self::NativeView,
    ];
}

/// The nodes whose content holds one of each [`Feature`], by slot, attached or not.
#[derive(Debug, Clone, Default)]
pub(crate) struct Holders([Table<NodeKey>; Feature::ALL.len()]);

/// What the tables of [`Holders`] nobody reads any more held alone, for the next writes.
#[derive(Debug, Default)]
pub(crate) struct HolderSpares([Spares<NodeKey>; Feature::ALL.len()]);

impl Holders {
    /// The nodes that hold `feature`, by slot.
    pub(crate) fn of(&self, feature: Feature) -> impl Iterator<Item = NodeKey> + '_ {
        self.0[feature as usize].iter().map(|(_, key)| *key)
    }

    /// Whether `node` holds `feature`.
    pub(crate) fn contains(&self, feature: Feature, node: NodeKey) -> bool {
        self.0[feature as usize].get(node.table_key()) == Some(&node)
    }

    /// Adds `node`, whose content is `content`.
    pub(crate) fn insert(
        &mut self,
        node: NodeKey,
        content: &BoundaryContent,
        cost: &mut TableCost,
    ) {
        for feature in Feature::ALL {
            if content.holds(feature) {
                self.0[feature as usize].insert(node.table_key(), node, cost);
            }
        }
    }

    /// Takes out `node`, whose content was `content`.
    pub(crate) fn remove(
        &mut self,
        node: NodeKey,
        content: &BoundaryContent,
        cost: &mut TableCost,
    ) {
        for feature in Feature::ALL {
            if content.holds(feature) {
                self.0[feature as usize].remove(node.table_key(), cost);
            }
        }
    }

    pub(crate) fn lend_spares(&mut self, spares: &mut HolderSpares) {
        for (table, spares) in self.0.iter_mut().zip(&mut spares.0) {
            table.lend_spares(spares);
        }
    }

    pub(crate) fn return_spares(&mut self, spares: &mut HolderSpares) {
        for (table, spares) in self.0.iter_mut().zip(&mut spares.0) {
            table.return_spares(spares);
        }
    }

    pub(crate) fn harvest(self, spares: &mut HolderSpares, failed: &mut FirstPanic) {
        for (table, spares) in self.0.into_iter().zip(&mut spares.0) {
            table.harvest(spares, failed);
        }
    }
}

impl HolderSpares {
    /// Moves `other`'s spares in, up to each cap; the rest are freed.
    pub(crate) fn absorb(&mut self, other: &mut Self) {
        for (own, other) in self.0.iter_mut().zip(&mut other.0) {
            own.absorb(other);
        }
    }

    /// Spares held, of every kind.
    #[cfg(feature = "testing")]
    pub(crate) fn len(&self) -> usize {
        self.0.iter().map(Spares::len).sum()
    }
}
