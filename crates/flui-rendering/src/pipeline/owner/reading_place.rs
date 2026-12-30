//! Where a render node stands in the order the screen is read (ADR-0575).

use flui_foundation::{ReadingPlace, RenderId};

use smallvec::SmallVec;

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
        // Asked once for each candidate of a Tab press.
        let mut way = SmallVec::<[(usize, i32); 32]>::with_capacity(usize::from(tree.depth(id)?));
        let mut current = id;
        while current != root {
            let parent = tree.parent(current)?;
            way.push((
                tree.child_index(parent, current)?,
                tree.get(current)?.reading_rank(),
            ));
            current = parent;
        }
        // One step more than the way, for a caller that goes on into the content of `id`.
        let mut place = ReadingPlace::with_room(way.len() + 1);
        for (slot, rank) in way.into_iter().rev() {
            place.enter_child(slot, rank);
        }
        Some(place)
    }
}
