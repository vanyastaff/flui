//! The surfaces embedded in a presentation's window and the render subtree
//! each shows (ADR-0207 §5).
//!
//! An embedded surface reports positions in the local coordinates of the
//! root of the subtree it shows, so a hit test on it walks from that root.
//! The window walks from the tree's own root. A surface is bound only to a
//! box node of this presentation's tree; one with no bound root (released,
//! or minted by the gesture binding alone) shows nothing, hits nothing and
//! takes no pointer input.

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_interaction::ids::{EmbeddedSurfaceId, InputSurface};
use flui_interaction::pointer::{HitRevision, HitTestResult};
use flui_layer::TrackTime;
use flui_rendering::pipeline::HitQuery;

use super::PresentationState;
use crate::renderer_binding::{EnclosingMarks, ViewHitTest};
use crate::ui_runtime::EmbedSurfaceError;

impl PresentationState {
    /// Mint a surface embedded in this presentation's window that shows the
    /// subtree under `root`. Its identity comes from the presentation's
    /// gesture binding, which keeps its contacts, hover and latches apart
    /// from the window's. `root` is checked first, so a refused root mints
    /// nothing.
    pub(crate) fn embed_surface(&self, root: RenderId) -> Result<InputSurface, EmbedSurfaceError> {
        self.check_surface_root(root)?;
        let surface = self.gestures.embed_surface()?;
        let InputSurface::Embedded(id) = surface else {
            unreachable!("BUG: the gesture binding mints only embedded surfaces")
        };
        self.embedded_roots_mut().insert(id, root);
        Ok(surface)
    }

    /// Show the subtree under `root` on `surface`, bound before by
    /// [`Self::embed_surface`]. Refused, binding nothing, for a surface this
    /// presentation has not bound or has released (an identity its gesture
    /// binding has yet to mint must not find a root waiting) and for a root
    /// [`Self::embed_surface`] refuses. The caller then ends what the surface
    /// had open ([`Self::end_surface_input`]).
    pub(crate) fn rebind_surface(
        &self,
        surface: EmbeddedSurfaceId,
        root: RenderId,
    ) -> Result<(), EmbedSurfaceError> {
        if !self.shows_surface(surface) {
            return Err(EmbedSurfaceError::UnboundSurface(surface));
        }
        self.check_surface_root(root)?;
        if let Some(bound) = self.embedded_roots_mut().get_mut(&surface) {
            *bound = root;
        }
        Ok(())
    }

    /// Stop showing a subtree on `surface`: its input is refused from now on,
    /// and its hit tests find nothing. Returns whether it was bound; the
    /// caller then ends what the surface had open
    /// ([`Self::end_surface_input`]).
    pub(crate) fn release_surface(&self, surface: EmbeddedSurfaceId) -> bool {
        self.embedded_roots_mut().remove(&surface).is_some()
    }

    /// The surfaces' roots, borrowed for writing: every change counts toward
    /// [`Self::hit_revision`].
    fn embedded_roots_mut(
        &self,
    ) -> std::cell::RefMut<'_, rustc_hash::FxHashMap<EmbeddedSurfaceId, RenderId>> {
        self.embedded_roots_revision
            .set(self.embedded_roots_revision.get() + 1);
        self.embedded_roots.borrow_mut()
    }

    /// The [`HitRevision`] of what [`Self::hit_test_surface`] reads for a query about the time
    /// `at`, on every surface: the tree's ([`PipelineOwner::hit_revision`](flui_rendering::pipeline::PipelineOwner::hit_revision))
    /// joined with the surfaces' roots. `None` when the tree cannot be read now, as its hit
    /// tests would find it, or while a track moves at `at`.
    pub(crate) fn hit_revision(&self, at: TrackTime) -> Option<HitRevision> {
        let tree = self
            .renderer()
            .root_pipeline_owner()
            .try_with_layout(|owner| owner.hit_revision(at))??;
        Some(tree.join(HitRevision::new(self.embedded_roots_revision.get())))
    }

    /// Whether `surface` shows a subtree of this presentation's tree.
    pub(crate) fn shows_surface(&self, surface: EmbeddedSurfaceId) -> bool {
        self.embedded_roots.borrow().contains_key(&surface)
    }

    /// End what `surface` had open once it stops showing the subtree its input
    /// went to: its held pointer input is dropped and the sequences a replay
    /// opened on it close, then its gesture binding cancels its contacts and
    /// ends the arena contests they opened, its latches and its hover
    /// ([`GestureBinding::withdraw_surface`](flui_interaction::binding::GestureBinding::withdraw_surface)),
    /// which runs handlers.
    pub(crate) fn end_surface_input(&self, surface: EmbeddedSurfaceId) {
        // No user code runs while the queue is borrowed; the dropped rows are
        // admitted as never delivered.
        self.held_pointer_input()
            .borrow_mut()
            .drop_surface(InputSurface::Embedded(surface));
        self.gestures.withdraw_surface(surface);
    }

    /// Whether `root` may be the root of a surface's subtree: a live box node
    /// of this presentation's render tree. A sliver is refused, since a
    /// surface's positions are a box's local coordinates.
    fn check_surface_root(&self, root: RenderId) -> Result<(), EmbedSurfaceError> {
        self.renderer()
            .root_pipeline_owner()
            .try_with(|owner| match owner.render_tree().get(root) {
                None => Err(EmbedSurfaceError::UnknownRoot(root)),
                Some(node) if node.as_box().is_none() => Err(EmbedSurfaceError::SliverRoot(root)),
                Some(_) => Ok(()),
            })
            .unwrap_or(Err(EmbedSurfaceError::RenderTreeBusy))
    }

    /// Hit-test the tree `surface` shows at `position`, in that surface's
    /// coordinates, for the pointer and at the time `query` names. A surface with no bound root
    /// answers with an empty path: the pointer is over nothing.
    pub(crate) fn hit_test_surface(
        &self,
        surface: InputSurface,
        result: &mut HitTestResult,
        position: Offset,
        query: HitQuery,
    ) -> ViewHitTest {
        match surface {
            InputSurface::Window => self.renderer().hit_test(result, position, query),
            InputSurface::Embedded(id) => {
                // Copied out before the walk: a render object's hit test may
                // rebind or release a surface.
                let root = self.embedded_roots.borrow().get(&id).copied();
                match root {
                    Some(root) => self.renderer().hit_test_from(result, root, position, query),
                    None => ViewHitTest::Answered { panic: None },
                }
            }
        }
    }

    /// The marked render ancestors of `surface`'s root, nearest first (ADR-0424 §3): none for
    /// the window, whose hit path holds every mark, nor for a surface with no root.
    pub(crate) fn enclosing_marks(
        &self,
        surface: InputSurface,
        marks: &mut EnclosingMarks,
    ) -> ViewHitTest {
        let InputSurface::Embedded(id) = surface else {
            return ViewHitTest::Answered { panic: None };
        };
        let root = self.embedded_roots.borrow().get(&id).copied();
        match root {
            Some(root) => self.renderer().enclosing_marks(root, marks),
            None => ViewHitTest::Answered { panic: None },
        }
    }
}
