//! Marking every live element for a build: hot reload, and a presentation
//! that starts or stops collecting its semantics tree.

use std::rc::Rc;

use flui_foundation::ElementId;

use super::{BuildOwner, RebuildReason};
use crate::dev_reload::{Adoptions, ImageCode};
use crate::tree::ElementTree;

impl BuildOwner {
    /// Mark every live element dirty so the next [`build_scope`](Self::build_scope)
    /// re-runs all `build()` methods, after adopting into the image of the UI runtime's version
    /// each element whose code is an earlier image's (ADR-0394 §2).
    ///
    /// `image` is that image's code, as the reload hook lent it; the owner keeps it until the
    /// next reassemble to a version, and adopts into it each element an update or a mount finds
    /// behind until then. `None`, a rebuild the loaded code asked for, adopts into the image kept.
    /// Returns the view types still behind, those found since the last
    /// [`take_adoptions`](Self::take_adoptions) included, and keeps them for the next one. A
    /// build without `reload` keeps no image, and no element is behind.
    ///
    /// Used by hot reload. **Does not** unmount elements or dispose `State` — stateful
    /// elements keep their in-tree `ViewState` across the call.
    ///
    /// Both halves are required, and for a while only one was here: the drain
    /// skips any element whose own `is_dirty()` is false (its guard exists so a
    /// clean entry that reached the heap through an inherited-dependency change
    /// cannot have its children reconciled away), so marking the *heap* without
    /// marking the *element* queued work the drain then dropped — a hot reload
    /// that rebuilt nothing. `tree.mark_needs_build` sets the flag;
    /// `schedule_build_for` orders the entry. The external-inbox drain works the
    /// same two-step way.
    pub fn reassemble(
        &mut self,
        tree: &mut ElementTree,
        image: Option<Rc<dyn ImageCode>>,
    ) -> Adoptions {
        #[cfg(any(flui_dev_reload, feature = "testing"))]
        let adoptions = {
            if let Some(image) = image {
                self.kept_image.image = Some(image);
            }
            let mut adoptions = std::mem::take(&mut self.kept_image.adoptions);
            if let Some(image) = &self.kept_image.image {
                tree.adopt_behind(&**image, &mut adoptions);
            }
            // Kept for [`take_adoptions`](Self::take_adoptions) too: a reassemble no reload loop
            // asked for (a command of the UI runtime) still has its refusal raised.
            self.kept_image.adoptions = adoptions.clone();
            adoptions
        };
        // Without `reload` no element is behind.
        #[cfg(not(any(flui_dev_reload, feature = "testing")))]
        let adoptions = {
            let _ = image;
            Adoptions::default()
        };
        self.mark_every_element(tree, RebuildReason::HotReload);
        tracing::info!(
            count = self.dirty_count(),
            behind = adoptions.behind().len(),
            "BuildOwner::reassemble — all elements marked dirty for hot reload"
        );
        adoptions
    }

    /// What was done since the last reassemble or call with each element an update or a mount
    /// found behind (ADR-0394 §2), taken: the view types still behind, and the first refused,
    /// which raises to a restart. Empty in a build without `reload`.
    pub fn take_adoptions(&mut self) -> Adoptions {
        #[cfg(any(flui_dev_reload, feature = "testing"))]
        let adoptions = std::mem::take(&mut self.kept_image.adoptions);
        #[cfg(not(any(flui_dev_reload, feature = "testing")))]
        let adoptions = Adoptions::default();
        adoptions
    }

    /// Record whether the presentation collects its semantics tree. A change
    /// marks every live element dirty, so the next
    /// [`build_scope`](Self::build_scope) pushes each render view's
    /// configuration again and what exists only for a collected tree is
    /// registered or released in that pass. Returns whether anything was
    /// marked. The change is rare (assistive technology attaches, an agent
    /// takes the tree), so it costs one full build instead of a dependency
    /// every element with a semantics action would carry.
    pub fn set_collects_semantics(&mut self, tree: &mut ElementTree, collects: bool) -> bool {
        if self.collects_semantics == collects {
            return false;
        }
        self.collects_semantics = collects;
        self.mark_every_element(tree, RebuildReason::DependencyChange) > 0
    }

    /// Mark every live element dirty for `reason`; returns how many.
    fn mark_every_element(&mut self, tree: &mut ElementTree, reason: RebuildReason) -> usize {
        let ids: Vec<(ElementId, usize)> = tree
            .iter_nodes()
            .map(|(id, node)| (id, node.depth()))
            .collect();
        let marked = ids.len();
        for (id, depth) in ids {
            tree.mark_needs_build(id);
            self.schedule_build_for(id, depth, reason);
        }
        marked
    }
}
