//! Hot-reload hooks on the render pipeline owner.

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;

use crate::parent_data::ParentData;

use super::PipelineOwner;

impl PipelineOwner {
    /// Reassemble every render object in the tree and mark layout, compositing
    /// bits, paint, and semantics dirty.
    ///
    /// Called during hot reload after the worker dylib is swapped. Preserves
    /// render object identity (same `RenderId`, same in-tree state) while
    /// forcing a full rebuild pass on the next frame.
    ///
    /// The layout flag is set here directly, not by the invalidation walk, so what that walk
    /// does to each node it visits besides is done here too. A node's layout cache is
    /// discarded: the reload may have changed the code a memoized intrinsic, dry layout or
    /// baseline came from, and a parent laid out again would read the old answer under the
    /// same key. Its layout poison is lifted: the reload is the usual cure of a layout that
    /// failed until it was poisoned, and the pass this asks for skips a poisoned node.
    ///
    /// Each render object's own [`reassemble`](crate::traits::RenderObject::reassemble) hook
    /// runs after every node is marked: a hook is code this owner does not own, and one that
    /// panics leaves no node without its marks, its cleared cache or its lifted poison. The
    /// hooks after it still run, and the first panic is raised when the last has returned.
    ///
    /// All four marks are made: layout, compositing bits, paint and
    /// semantics, plus a child walk. A hot reload can change code that affects
    /// compositing or semantics without touching layout or paint, so omitting
    /// those two marks would leave the changed behaviour invisible until
    /// something else dirtied those phases — the mark-and-skip divergence this
    /// method exists to avoid.
    ///
    /// `mark_needs_semantics` remains gated on semantics being enabled
    /// ([`PipelineOwner::semantics_enabled`]); marking is a no-op when
    /// semantics are off.
    pub fn reassemble(&mut self) {
        let Some(root_id) = self.root_id else {
            return;
        };

        let ids: Vec<RenderId> = self.render_tree.collect_subtree_ids(root_id);
        let node_count = ids.len();

        for &id in &ids {
            let depth = self
                .render_tree
                .get(id)
                .map_or(0, |node| node.depth() as usize);
            if let Some(node) = self.render_tree.get_mut(id) {
                node.clear_layout_cache();
            }
            self.layout_poison.unpoison(id);
            // Enqueue and set the layout flag — `run_layout` skips queue
            // entries whose `needs_layout()` is already false (layout.rs).
            if let Some(node) = self.render_tree.get(id) {
                node.mark_layout_flag();
            }
            self.add_node_needing_layout(id, depth);
            self.mark_needs_compositing_bits_update(id);
            self.mark_needs_paint(id);
            self.mark_needs_semantics(id);
        }

        tracing::info!(
            nodes = node_count,
            "PipelineOwner::reassemble — render objects marked for hot reload"
        );

        let mut first = FirstPanic::new();
        for id in ids {
            if let Some(node) = self.render_tree.get_mut(id) {
                first.contain(|| node.reassemble());
            }
        }
        first.resume();
    }

    /// Whether [`rebox_render_object`](Self::rebox_render_object) would move the render object at
    /// `id`: it is an `R` whose size and alignment are `R`'s as this image compiled it. A caller
    /// that moves something else with it (an element, ADR-0394 §2) asks first, so that it moves
    /// both or neither.
    #[must_use]
    pub fn can_rebox_render_object<P, R>(&self, id: RenderId) -> bool
    where
        P: crate::protocol::Protocol,
        R: crate::traits::RenderObject<P>,
    {
        self.render_tree
            .get(id)
            .and_then(P::entry)
            .is_some_and(crate::storage::RenderEntry::holds_render_object_of::<R>)
    }

    /// Moves the render object at `id` behind the vtable this image compiled for `R`, so that
    /// every call through the tree runs this image's code (ADR-0394 §2), and marks it for layout
    /// (which repaints it), compositing bits and semantics, which that code may answer differently.
    ///
    /// Returns whether it moved: `false` when `id` is stale, holds another type or one of `R`'s
    /// `TypeId` whose size or alignment differs from `R`'s here, in which case nothing changed.
    /// Monomorphized in the image that calls it, which is what moves the render object; no code
    /// of the render object runs.
    #[must_use]
    pub fn rebox_render_object<P, R>(&mut self, id: RenderId) -> bool
    where
        P: crate::protocol::Protocol,
        R: crate::traits::RenderObject<P>,
    {
        let moved = self
            .render_tree
            .get_mut(id)
            .and_then(P::entry_mut)
            .is_some_and(crate::storage::RenderEntry::rebox_render_object::<R>);
        if moved {
            self.apply_render_update_impact(
                id,
                crate::RenderUpdateImpact::LAYOUT
                    | crate::RenderUpdateImpact::COMPOSITING_BITS
                    | crate::RenderUpdateImpact::SEMANTICS,
            );
        }
        moved
    }

    /// Moves the parent data of the node at `id` behind the vtable this image compiled for `T`,
    /// for the adopt of the parent-data view's element that wrote it (ADR-0394 §2), and marks
    /// the node's render parent, which reads it, for layout.
    ///
    /// Returns whether it moved: `false` when `id` is stale, has no parent data, or holds
    /// another type or one of `T`'s `TypeId` whose size or alignment differs from `T`'s here, in
    /// which case nothing changed. No code of the parent data runs.
    #[must_use]
    pub fn rebox_parent_data<T: ParentData>(&mut self, id: RenderId) -> bool {
        let Some(node) = self.render_tree.get_mut(id) else {
            return false;
        };
        let fits = node.parent_data().is_some_and(|parent_data| {
            let erased: &dyn std::any::Any = parent_data;
            erased.is::<T>()
                && size_of_val(parent_data) == size_of::<T>()
                && align_of_val(parent_data) == align_of::<T>()
        });
        if !fits {
            return false;
        }
        let erased: Box<dyn std::any::Any> = node
            .take_parent_data()
            .expect("BUG: the parent data was read above");
        let Ok(parent_data) = erased.downcast::<T>() else {
            unreachable!("BUG: the TypeId was compared above")
        };
        node.set_parent_data(parent_data);
        if let Some(parent) = self.render_tree.parent(id) {
            self.apply_render_update_impact(parent, crate::RenderUpdateImpact::LAYOUT);
        }
        true
    }
}
