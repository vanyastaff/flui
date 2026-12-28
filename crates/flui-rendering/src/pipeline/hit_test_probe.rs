//! The render tree's answer to "what is under this position right now".
//!
//! Pointer dispatch resolves a hit-test path once, at `PointerDown`, and
//! replays that cached route for every later `Move`/`Up` — so a gesture that
//! travels over something new never learns about it. Drag-target discovery
//! needs the opposite: a fresh test at the pointer's *current* global position
//! on every move, independent of where the drag went down.
//!
//! The capability is declared in `flui-interaction`, where UI runtime identity and
//! thread affinity already live, and implemented here, where the tree is.

use flui_foundation::geometry::Offset;
use flui_interaction::pointer::{HitTestProbe, HitTestResult, InteractionDispatchError};

use super::{PipelineCell, PipelineOwner, WeakPipelineCell};

/// A [`HitTestProbe`] backed by a live [`PipelineCell`].
///
/// Installed on a UI runtime's interaction lane at construction, so widget code
/// reaching `LifecycleContext::hit_test_handle()` tests against the same tree
/// pointer dispatch walks — not a parallel registry that would drift from it.
///
/// Holds the cell **weakly**. The lane outlives any one presentation, so a
/// strong clone here would keep a closed presentation's whole render tree —
/// and its dirty-request receiver — alive, turning handles that are supposed
/// to fail closed after a close into ones that quietly keep working.
///
/// Liveness is a **separate** signal from that weak reference, because the two
/// are different facts. `LifecycleContext::pipeline_owner()` hands out a strong
/// `PipelineCell`, and a widget that stores one keeps the tree's allocation
/// alive past its presentation's close; a probe treating "the allocation is
/// freed" as "the presentation closed" would go on answering from a detached
/// tree. In a UI runtime that hosts several presentations the runtime ticket
/// stays valid too, since a sibling presentation is still live, so nothing
/// else would catch it. The presentation
/// therefore owns a token, and dropping the presentation drops it regardless of
/// who still holds the tree.
#[derive(Debug, Clone)]
pub struct PipelineHitTestProbe {
    pipeline: WeakPipelineCell,
    alive: std::rc::Weak<()>,
}

impl PipelineHitTestProbe {
    /// Probe `pipeline`'s render tree for as long as `alive` upgrades.
    ///
    /// `alive` is a weak handle on a token the PRESENTATION owns — see the
    /// type's docs for why the tree's own liveness is not enough.
    #[must_use]
    pub fn new(pipeline: &PipelineCell, alive: std::rc::Weak<()>) -> Self {
        Self {
            pipeline: pipeline.downgrade(),
            alive,
        }
    }
}

impl PipelineHitTestProbe {
    /// The tree, while its presentation is open.
    fn pipeline(&self) -> Result<PipelineCell, InteractionDispatchError> {
        // The presentation's own token first: a tree someone else is keeping
        // alive is still a tree its presentation has shut.
        if self.alive.upgrade().is_none() {
            return Err(InteractionDispatchError::OwnerGone);
        }
        self.pipeline
            .upgrade()
            .ok_or(InteractionDispatchError::OwnerGone)
    }

    /// What `read` says of the committed tree.
    fn read<R>(
        &self,
        read: impl FnOnce(&PipelineOwner) -> R,
    ) -> Result<R, InteractionDispatchError> {
        // Incomplete layout and an active checkout both make geometry unavailable.
        // This call can legitimately land in either state. Reporting the tree busy is the
        // honest answer -- an empty path would read as "the drag is over
        // nothing" and make every target it was over fire a leave.
        self.pipeline()?
            .try_with_layout(read)
            .ok_or(InteractionDispatchError::TreeBusy)
    }
}

impl HitTestProbe for PipelineHitTestProbe {
    fn probe(
        &self,
        position: Offset<f64>,
        kind: flui_interaction::events::PointerKind,
        result: &mut HitTestResult,
    ) -> Result<(), InteractionDispatchError> {
        self.read(|owner| owner.hit_test_with_popups(position, kind, result))
            .map(|_hit| ())
    }

    fn shows_popup_at(&self, position: Offset<f64>) -> Result<bool, InteractionDispatchError> {
        // A tree that holds no popup shows none, whatever its layout is doing: a window not laid
        // out yet has no page to wait for.
        let without = self
            .pipeline()?
            .try_with(|owner| owner.popup_roots().next().is_none());
        if without == Some(true) {
            return Ok(false);
        }
        self.read(|owner| owner.shows_popup_at(position))
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Offset, Size};
    use flui_interaction::pointer::{HitTestProbe, HitTestResult, InteractionDispatchError};

    use super::{PipelineCell, PipelineHitTestProbe};
    use crate::{
        PipelineOwner,
        constraints::BoxConstraints,
        context::BoxLayoutContext,
        parent_data::BoxParentData,
        protocol::BoxProtocol,
        traits::{RenderBox, RenderObject},
    };

    /// A leaf that claims every hit inside its own size — the default
    /// `RenderBox::hit_test`, spelled out so this test does not depend on
    /// which catalog types happen to be hit-testable.
    #[derive(Debug)]
    struct HittableLeaf {
        size: Size,
    }

    impl flui_foundation::inspect::Inspect for HittableLeaf {
        fn kind(&self) -> &'static str {
            "HittableLeaf"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderBox for HittableLeaf {
        type Arity = flui_foundation::Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
        ) -> crate::RenderResult<Size> {
            Ok(ctx.constraints().constrain(self.size))
        }
    }

    /// A laid-out one-node tree, 20x20 at the origin.
    fn laid_out_cell() -> PipelineCell {
        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        let root = owner.insert(Box::new(HittableLeaf {
            size: Size::new(20.0, 20.0),
        }) as Box<dyn RenderObject<BoxProtocol>>);
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(20.0, 20.0))));

        let cell = PipelineCell::new(owner);
        crate::testing::SceneHost::new()
            .run_cell_frame(&cell)
            .expect("a one-node tree lays out and paints");
        cell
    }

    #[test]
    fn a_checked_out_tree_is_reported_busy_rather_than_answered_empty() {
        let cell = laid_out_cell();
        let open = std::rc::Rc::new(());
        let probe = PipelineHitTestProbe::new(&cell, std::rc::Rc::downgrade(&open));

        // Hold the tree the way a frame phase does, then ask from inside.
        let verdict = cell.with_mut(|_owner| {
            let mut result = HitTestResult::new();
            probe.probe(
                Offset::new(10.0, 10.0),
                flui_interaction::events::PointerKind::Touch,
                &mut result,
            )
        });

        assert_eq!(
            verdict.unwrap_err(),
            InteractionDispatchError::TreeBusy,
            "a position that hits when the tree is free must report BUSY, not \
             an empty path, while a frame holds it -- an empty path there is a \
             lie the caller cannot detect, and would read as a drag over \
             nothing"
        );
    }

    #[test]
    fn a_tree_without_popups_shows_none_while_its_layout_is_not_whole() {
        let cell = PipelineCell::new(PipelineOwner::new(
            crate::pipeline::TextContextHandle::standalone(),
        ));
        cell.withdraw_layout();
        let open = std::rc::Rc::new(());
        let probe = PipelineHitTestProbe::new(&cell, std::rc::Rc::downgrade(&open));
        let past_the_edge = Offset::new(100_000.0, 10.0);

        let mut result = HitTestResult::new();
        let kind = flui_interaction::events::PointerKind::Touch;
        assert_eq!(
            probe.probe(past_the_edge, kind, &mut result),
            Err(InteractionDispatchError::TreeBusy),
            "it has no whole layout"
        );
        assert_eq!(probe.shows_popup_at(past_the_edge), Ok(false));

        cell.with_mut(|_owner| {
            assert_eq!(
                probe.shows_popup_at(past_the_edge),
                Err(InteractionDispatchError::TreeBusy),
                "a frame holds the tree"
            );
        });
    }
}
