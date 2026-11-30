//! Marking every live element for a build: hot reload, and a presentation
//! that starts or stops collecting its semantics tree.

use flui_foundation::ElementId;

use super::{BuildOwner, RebuildReason};
use crate::dev_reload::{Adoptions, ReassembleImage};
use crate::tree::ElementTree;

impl BuildOwner {
    /// Mark every live element dirty so the next [`build_scope`](Self::build_scope)
    /// re-runs all `build()` methods, after adopting into the image of the UI runtime's version
    /// each element whose code is an earlier image's (ADR-0394 §2).
    ///
    /// `image` says which image: the code of the version's, as the reload hook lent it, which the
    /// owner keeps until the next reassemble to a version and adopts into each element an update
    /// or a mount finds behind until then; the one kept, for a rebuild; or none. Returns the view
    /// types the pass left behind and the first it refused, and keeps them for
    /// [`take_adoptions`](Self::take_adoptions), so a reassemble no reload loop asked for still has
    /// its refusal raised; what was found before the pass is dropped, since the pass adopts every
    /// element again. A build without `reload` keeps no image, and no element is behind.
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
    pub fn reassemble(&mut self, tree: &mut ElementTree, image: ReassembleImage) -> Adoptions {
        #[cfg(any(flui_dev_reload, feature = "testing"))]
        let adoptions = {
            match image {
                ReassembleImage::Kept => {}
                ReassembleImage::Lent(image) => self.replace_kept_image(Some(image)),
                ReassembleImage::Without => self.replace_kept_image(None),
            }
            let mut adoptions = Adoptions::default();
            if let Some(image) = &self.kept_image.image {
                tree.adopt_behind(&**image, &mut adoptions);
            }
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

    /// The view types of `tree`'s elements whose code is not the image this owner keeps
    /// (ADR-0394 §2): read when the frame after a reassemble ends, for the outcome, since that
    /// frame's updates adopt by the parent's view what the pass left behind. Empty without a kept
    /// image, and in a build without `reload`.
    #[must_use]
    pub fn behind(&self, tree: &ElementTree) -> Adoptions {
        #[cfg(any(flui_dev_reload, feature = "testing"))]
        let behind = self
            .kept_image
            .image
            .as_ref()
            .map_or_else(Adoptions::default, |image| tree.behind(&**image));
        #[cfg(not(any(flui_dev_reload, feature = "testing")))]
        let behind = {
            let _ = tree;
            Adoptions::default()
        };
        behind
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
