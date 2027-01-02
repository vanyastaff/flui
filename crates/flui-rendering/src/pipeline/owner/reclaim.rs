//! What the owner gives back when the system asks for memory
//! (ADR-0237 decision 9).
//!
//! A queue keeps the room its largest frame grew, so a later frame of that
//! size does not grow it again: a frame that marks every row of a long table
//! leaves its queues that wide for the owner's life. So do the buffers a subtree
//! removal fills and the child lists a layout walk reuses. Under memory pressure that room is
//! the easy memory, and the next burst grows it back.

use flui_foundation::memory::MemoryPressureLevel;

use super::PipelineOwner;

impl PipelineOwner {
    /// Gives back memory for `level`: the room the dirty queues grew beyond
    /// the work they hold now, the buffers subtree removals and layouts keep
    /// for the next, at every level, since a later burst rebuilds them. Pending work
    /// stays queued, so the next frame does what it would have done.
    ///
    /// Inside a frame phase the queues are being iterated and keep their
    /// room; the next notice frees it.
    pub fn reclaim(&mut self, _level: MemoryPressureLevel) {
        self.scheduler.release_room();
        self.pending_lazy_hosts.get_mut().shrink();
        self.release_removal_buffers();
        self.layout_buffers.release_room();
        self.transform_paths.release_room();
        self.render_tree.release_empty_layout_caches();
    }

    /// The bytes the dirty queues hold, used or not.
    #[must_use]
    pub fn dirty_queue_room_bytes(&self) -> usize {
        self.scheduler.room_bytes()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Size;
    use flui_foundation::inspect::{Fields, Inspect};
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_foundation::{RenderId, Variable};

    use crate::TextContextHandle;
    use crate::constraints::BoxConstraints;
    use crate::context::BoxLayoutContext;
    use crate::parent_data::BoxParentData;
    use crate::pipeline::owner::tree_edit::KEPT_REMOVED;
    use crate::pipeline::{PipelineCell, PipelineOwner};
    use crate::protocol::BoxProtocol;
    use crate::traits::{RenderBox, RenderObject};

    fn grown_owner() -> PipelineOwner {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        for raw in 1..=1_000 {
            owner
                .scheduler
                .add_node_needing_layout(RenderId::new(raw), 0);
        }
        owner
    }

    /// What the 1 000 queued marks need once the burst's room is gone.
    fn needed() -> usize {
        1_000 * std::mem::size_of::<crate::pipeline::dirty::DirtyNode>()
            + (RenderId::new(1_000).index() as usize + 1) * std::mem::size_of::<u32>()
    }

    #[test]
    fn the_owner_reports_and_gives_back_its_queues_room_at_every_level() {
        for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
            let mut owner = grown_owner();
            let grown = owner.dirty_queue_room_bytes();
            assert_eq!(grown, owner.scheduler.room_bytes());
            assert!(grown > needed());
            owner.reclaim(level);
            assert_eq!(owner.dirty_queue_room_bytes(), needed(), "{level:?}");
            assert_eq!(
                owner.queued_for_layout().len(),
                1_000,
                "the queued work stays"
            );
        }
    }

    #[test]
    fn a_cell_reclaims_unless_its_owner_is_checked_out() {
        let cell = PipelineCell::new(grown_owner());
        let grown = cell.with(PipelineOwner::dirty_queue_room_bytes);
        let reclaimed = cell.with(|_| cell.reclaim(MemoryPressureLevel::Critical));
        assert!(
            !reclaimed,
            "a checked-out owner is left for the next notice"
        );
        assert_eq!(cell.with(PipelineOwner::dirty_queue_room_bytes), grown);
        assert!(grown > needed());
        assert!(cell.reclaim(MemoryPressureLevel::Critical));
        assert_eq!(cell.with(PipelineOwner::dirty_queue_room_bytes), needed());
    }

    /// A box that lays out nothing, over any number of children.
    #[derive(Debug)]
    struct Holder;

    impl Inspect for Holder {
        fn kind(&self) -> &'static str {
            "Holder"
        }

        fn inspect(&self, _: &mut Fields<'_>) {}
    }

    impl RenderBox for Holder {
        type Arity = Variable;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            Ok(ctx.constraints().smallest())
        }
    }

    /// The room of the three buffers a teardown fills: its members, the ids of the subtree it
    /// takes out and the nodes.
    fn removal_room(owner: &PipelineOwner) -> [usize; 3] {
        [
            owner.teardown.capacity(),
            owner.subtree_buffers.capacity(),
            owner.removed_nodes.capacity(),
        ]
    }

    /// `owner`, which a page of `rows` rows just left.
    fn left_by_a_page(owner: PipelineOwner, rows: usize) -> PipelineCell {
        let holder = || Box::new(Holder) as Box<dyn RenderObject<BoxProtocol>>;
        let cell = PipelineCell::new(owner);
        let page = cell.with_mut(|owner| {
            let root = owner.insert(holder());
            let rows = (0..rows).map(|_| {
                owner
                    .insert_child_render_object(root, holder())
                    .expect("the root is in the tree")
            });
            std::iter::once(root).chain(rows).collect::<Vec<_>>()
        });
        cell.with_teardown(&page, || {});
        assert!(
            !cell.with(|owner| owner.render_tree().contains(page[0])),
            "the page left"
        );
        cell
    }

    #[test]
    fn the_buffers_a_removal_grew_are_given_back() {
        let owner = PipelineOwner::new(TextContextHandle::standalone());
        let cell = left_by_a_page(owner, 100);
        let room = cell.with(removal_room);
        assert!(room.iter().all(|&room| room > 100), "{room:?}");
        assert!(cell.reclaim(MemoryPressureLevel::Moderate));
        assert_eq!(cell.with(removal_room), [0; 3]);
    }

    /// The room the render objects of a page took to be destroyed does not stay past what is kept,
    /// however large the page: here the buffer has the room a page of thousands left it with.
    #[test]
    fn a_large_page_leaves_no_more_room_for_objects_than_a_screen() {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        owner.removed_nodes.reserve_exact(5 * KEPT_REMOVED);
        let [_, _, room] = left_by_a_page(owner, 4).with(removal_room);
        assert_eq!(room, KEPT_REMOVED);
    }

    /// The child lists a layout keeps for the next one go too.
    #[test]
    fn the_child_lists_of_a_layout_are_given_back() {
        const ROWS: usize = 100;

        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        let holder = || Box::new(Holder) as Box<dyn RenderObject<BoxProtocol>>;
        let root = owner.set_root_render_object(holder());
        for _ in 0..ROWS {
            owner
                .insert_child_render_object(root, holder())
                .expect("the root is in the tree");
        }
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(10.0, 10.0))));
        owner.layout_pass().run_layout().expect("the tree lays out");
        assert!(owner.layout_buffers.room_bytes() > ROWS * 24);
        owner.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(owner.layout_buffers.room_bytes(), 0);
    }

    #[test]
    fn pending_lazy_hosts_give_back_their_room_on_reclaim() {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        {
            let hosts = owner.pending_lazy_hosts.get_mut();
            for raw in 1..=100 {
                hosts.insert(RenderId::new(raw));
            }
            hosts.clear();
            assert!(hosts.capacity() > 0);
        }
        owner.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(owner.pending_lazy_hosts.get_mut().capacity(), 0);
    }
}
