//! The nodes of a version whose content holds an effect some pass looks for, so that the pass
//! reads those nodes and not the scene.

use flui_foundation::panic::FirstPanic;

use super::content::BoundaryContent;
use super::id::NodeKey;
use super::table::{Spares, Table};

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
/// A table is written as a node comes to hold its feature or holds it no more: a patch that does
/// neither copies the roots alone.
#[derive(Debug, Clone, Default)]
pub(crate) struct Holders([Table<NodeKey>; Feature::ALL.len()]);

impl Holders {
    /// The nodes that hold `feature`, by slot.
    pub(crate) fn of(&self, feature: Feature) -> impl Iterator<Item = NodeKey> + '_ {
        self.0[feature as usize].iter().map(|(_, key)| *key)
    }

    /// Whether `node` holds `feature`.
    pub(crate) fn contains(&self, feature: Feature, node: NodeKey) -> bool {
        self.0[feature as usize].get(node.table_key()) == Some(&node)
    }

    /// Adds `node`, whose content is `content`, to the tables that do not have it yet.
    pub(crate) fn insert(
        &mut self,
        node: NodeKey,
        content: &BoundaryContent,
        spares: &mut Spares<NodeKey>,
    ) {
        for feature in Feature::ALL {
            if content.holds(feature) && !self.contains(feature, node) {
                self.0[feature as usize].insert(node.table_key(), node, spares);
            }
        }
    }

    /// Takes `node`, whose content was `before`, out of every table but those `after` keeps it in.
    pub(crate) fn remove(
        &mut self,
        node: NodeKey,
        before: &BoundaryContent,
        after: Option<&BoundaryContent>,
        spares: &mut Spares<NodeKey>,
    ) {
        for feature in Feature::ALL {
            if before.holds(feature) && !after.is_some_and(|after| after.holds(feature)) {
                self.0[feature as usize].remove(node.table_key(), spares);
            }
        }
    }

    pub(crate) fn harvest(self, spares: &mut Spares<NodeKey>, failed: &mut FirstPanic) {
        for table in self.0 {
            table.harvest(spares, failed);
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::RenderId;
    use flui_foundation::geometry::Matrix4;

    use super::*;
    use crate::layer::{EffectLayer, FollowerLayer, TransformLayer};
    use crate::link::LayerLink;
    use crate::scene::id::SceneNodeId;
    use crate::scene::owner::SceneOwner;
    use crate::scene::table::TableCost;

    fn under(effect: EffectLayer) -> BoundaryContent {
        let mut content = BoundaryContent::builder();
        content.push_effect(effect, RenderId::new(1), 0);
        content.pop_effect();
        content.finish()
    }

    /// A node that holds a feature before and after a patch leaves its table as it is; one that
    /// comes to hold it or holds it no more writes that table alone, in the nodes of a version
    /// nobody reads any more where there are some.
    #[test]
    fn a_table_is_written_as_a_node_comes_and_goes() {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let [first, second] = std::array::from_fn(|_| SceneNodeId::key(writer.mint_node()));
        let follower = under(EffectLayer::from(FollowerLayer::new(LayerLink::new())));
        let plain = under(EffectLayer::from(TransformLayer::at_rest(
            Matrix4::IDENTITY,
        )));
        let mut spares = Spares::default();

        let mut before = Holders::default();
        before.insert(first, &plain, &mut spares);
        assert_eq!(spares.take_cost(), TableCost::default());
        before.insert(first, &follower, &mut spares);
        assert_ne!(spares.take_cost(), TableCost::default());

        let mut after = before.clone();
        after.remove(first, &follower, Some(&follower), &mut spares);
        after.insert(first, &follower, &mut spares);
        assert_eq!(
            spares.take_cost(),
            TableCost::default(),
            "it still holds it"
        );

        after.insert(second, &follower, &mut spares);
        assert_eq!(before.of(Feature::Follower).collect::<Vec<_>>(), [first]);
        assert_eq!(
            after.of(Feature::Follower).collect::<Vec<_>>(),
            [first, second]
        );

        let mut failed = FirstPanic::default();
        before.harvest(&mut spares, &mut failed);
        assert_eq!(spares.len(), 1, "the leaf it held alone");
        let mut next = after.clone();
        next.remove(first, &follower, Some(&plain), &mut spares);
        assert_eq!(spares.len(), 0, "written in it");
        assert_eq!(next.of(Feature::Follower).collect::<Vec<_>>(), [second]);
        assert_eq!(after.of(Feature::Follower).count(), 2);
        failed.resume();
    }
}
