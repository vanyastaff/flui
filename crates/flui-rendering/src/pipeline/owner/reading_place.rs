//! Where a render node stands in the order the screen is read (ADR-0575).

use flui_foundation::{ReadingPlace, RenderId};

use super::PipelineOwner;

impl PipelineOwner {
    /// Where `id` stands in the reading order, the order the semantics walk comes to the nodes in.
    /// It needs no semantics tree.
    ///
    /// `None` when `id` does not hang from the root.
    #[must_use]
    pub fn reading_place(&self, id: RenderId) -> Option<ReadingPlace> {
        let tree = &self.render_tree;
        let root = self.root_id()?;
        let mut way = Vec::new();
        let mut current = id;
        while current != root {
            let parent = tree.parent(current)?;
            way.push((
                tree.child_index(parent, current)?,
                tree.get(current)?.reading_rank(),
            ));
            current = parent;
        }
        let mut place = ReadingPlace::default();
        for (slot, rank) in way.into_iter().rev() {
            place.enter_child(slot, rank);
        }
        Some(place)
    }
}
