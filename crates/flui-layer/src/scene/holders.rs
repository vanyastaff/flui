//! The nodes of a version whose content holds an effect some pass looks for, so that the pass
//! reads those nodes and not the scene.

use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use smallvec::SmallVec;

use super::content::BoundaryContent;
use super::id::NodeKey;
use super::table::{Table, TableCost};
use super::version::SPARE_VERSIONS;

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
///
/// Versions share the tables until a node comes to hold one or holds it no more, so a patch
/// that does neither costs one reference count, however many features there are. `None` where no
/// node was ever added.
#[derive(Debug, Clone, Default)]
pub(crate) struct Holders(Option<Arc<Tables>>);

/// A table for each [`Feature`], in the order they are declared in.
#[derive(Debug, Default)]
struct Tables([Table<NodeKey>; Feature::ALL.len()]);

/// Emptied tables that no version reads any more, for the next writes. Each keeps the emptied
/// nodes that it held alone.
#[derive(Debug, Default)]
pub(crate) struct HolderSpares(SmallVec<[Arc<Tables>; SPARE_VERSIONS]>);

impl Holders {
    fn table(&self, feature: Feature) -> Option<&Table<NodeKey>> {
        self.0.as_deref().map(|tables| &tables.0[feature as usize])
    }

    /// The nodes that hold `feature`, by slot.
    pub(crate) fn of(&self, feature: Feature) -> impl Iterator<Item = NodeKey> + '_ {
        self.table(feature)
            .into_iter()
            .flat_map(|table| table.iter().map(|(_, key)| *key))
    }

    /// Whether `node` holds `feature`.
    pub(crate) fn contains(&self, feature: Feature, node: NodeKey) -> bool {
        self.table(feature)
            .is_some_and(|table| table.get(node.table_key()) == Some(&node))
    }

    /// Adds `node`, whose content is `content`, to the tables that do not have it yet.
    pub(crate) fn insert(
        &mut self,
        node: NodeKey,
        content: &BoundaryContent,
        spares: &mut HolderSpares,
        cost: &mut TableCost,
    ) {
        for feature in Feature::ALL {
            if content.holds(feature) && !self.contains(feature, node) {
                self.written(feature, spares)
                    .insert(node.table_key(), node, cost);
            }
        }
    }

    /// Takes `node`, whose content was `before`, out of every table but those `after` keeps it in.
    pub(crate) fn remove(
        &mut self,
        node: NodeKey,
        before: &BoundaryContent,
        after: Option<&BoundaryContent>,
        spares: &mut HolderSpares,
        cost: &mut TableCost,
    ) {
        for feature in Feature::ALL {
            if before.holds(feature) && !after.is_some_and(|after| after.holds(feature)) {
                self.written(feature, spares).remove(node.table_key(), cost);
            }
        }
    }

    /// The table of `feature`, to write: in tables no other version reads.
    fn written(&mut self, feature: Feature, spares: &mut HolderSpares) -> &mut Table<NodeKey> {
        if self
            .0
            .as_mut()
            .is_none_or(|own| Arc::get_mut(own).is_none())
        {
            let mut own = spares.0.pop().unwrap_or_default();
            if let Some(shared) = &self.0 {
                let tables =
                    Arc::get_mut(&mut own).expect("BUG: spare tables are held by their pool alone");
                for (table, shared) in tables.0.iter_mut().zip(&shared.0) {
                    table.share(shared);
                }
            }
            self.0 = Some(own);
        }
        self.0
            .as_mut()
            .and_then(Arc::get_mut)
            .map(|tables| &mut tables.0[feature as usize])
            .expect("BUG: the tables were unshared above")
    }

    /// Empties the tables into `spares` where no other version reads them.
    pub(crate) fn harvest(self, spares: &mut HolderSpares, failed: &mut FirstPanic) {
        let Some(mut own) = self.0 else {
            return;
        };
        let Some(tables) = Arc::get_mut(&mut own) else {
            return;
        };
        for table in &mut tables.0 {
            table.empty(failed);
        }
        spares.keep(own);
    }
}

impl HolderSpares {
    fn keep(&mut self, tables: Arc<Tables>) {
        if self.0.len() < SPARE_VERSIONS {
            self.0.push(tables);
        }
    }

    /// Moves `other`'s spares in, up to the cap; the rest are freed.
    pub(crate) fn absorb(&mut self, other: &mut Self) {
        for tables in other.0.drain(..) {
            self.keep(tables);
        }
    }

    /// Spares held, of every kind.
    #[cfg(feature = "testing")]
    pub(crate) fn len(&self) -> usize {
        let nodes = |tables: &Arc<Tables>| tables.0.iter().map(Table::spares).sum::<usize>();
        self.0.iter().map(|tables| 1 + nodes(tables)).sum()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::RenderId;
    use flui_foundation::geometry::Matrix4;

    use super::*;
    use crate::layer::{Effect, FollowerLayer, TransformLayer};
    use crate::link::LayerLink;
    use crate::scene::id::SceneNodeId;
    use crate::scene::owner::SceneOwner;

    fn under(effect: Effect) -> BoundaryContent {
        let mut content = BoundaryContent::builder();
        content.push_effect(effect, RenderId::new(1), 0);
        content.pop_effect();
        content.finish()
    }

    /// A version shares its tables with the one before until a node that holds a feature comes or
    /// goes: then it writes its own, in tables no version reads any more where there are some.
    #[test]
    fn versions_share_the_tables_until_one_is_written() {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let [first, second] = std::array::from_fn(|_| SceneNodeId::key(writer.mint_node()));
        let follower = under(Effect::from(FollowerLayer::new(LayerLink::new())));
        let plain = under(Effect::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
        let (mut spares, mut cost) = (HolderSpares::default(), TableCost::default());
        let shares = |one: &Holders, other: &Holders| match (&one.0, &other.0) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            _ => false,
        };

        let mut before = Holders::default();
        before.insert(first, &plain, &mut spares, &mut cost);
        assert!(before.0.is_none(), "nothing holds a feature");
        before.insert(first, &follower, &mut spares, &mut cost);

        let mut after = before.clone();
        after.insert(second, &plain, &mut spares, &mut cost);
        after.remove(second, &plain, None, &mut spares, &mut cost);
        after.remove(first, &follower, Some(&follower), &mut spares, &mut cost);
        after.insert(first, &follower, &mut spares, &mut cost);
        assert!(shares(&before, &after), "no holder came or went");

        after.insert(second, &follower, &mut spares, &mut cost);
        assert!(!shares(&before, &after));
        assert_eq!(before.of(Feature::Follower).collect::<Vec<_>>(), [first]);
        assert_eq!(
            after.of(Feature::Follower).collect::<Vec<_>>(),
            [first, second]
        );

        let mut failed = FirstPanic::default();
        let emptied = before.0.as_ref().map(Arc::as_ptr);
        before.harvest(&mut spares, &mut failed);
        let mut next = after.clone();
        next.remove(first, &follower, None, &mut spares, &mut cost);
        assert_eq!(
            next.0.as_ref().map(Arc::as_ptr),
            emptied,
            "written in a spare"
        );
        assert_eq!(next.of(Feature::Follower).collect::<Vec<_>>(), [second]);
        failed.resume();
    }
}
