//! The surfaces embedded in a presentation's window and the render subtree
//! each shows (ADR-0207 §5).
//!
//! An embedded surface reports positions in the local coordinates of the
//! root of the subtree it shows, so a hit test on it walks from that root.
//! The window walks from the tree's own root. A surface with no bound root
//! shows nothing and hits nothing.

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_interaction::events::PointerKind;
use flui_interaction::ids::{EmbeddedSurfaceId, InputSurface, SurfaceIdsExhausted};
use flui_interaction::pointer::HitTestResult;

use super::PresentationState;
use crate::renderer_binding::ViewHitTest;

impl PresentationState {
    /// Mint a surface embedded in this presentation's window that shows the
    /// subtree under `root`. Its identity comes from the presentation's
    /// gesture binding, which keeps its contacts, hover and latches apart
    /// from the window's.
    pub(crate) fn embed_surface(
        &self,
        root: RenderId,
    ) -> Result<InputSurface, SurfaceIdsExhausted> {
        let surface = self.gestures.embed_surface()?;
        if let InputSurface::Embedded(id) = surface {
            self.embedded_roots.borrow_mut().insert(id, root);
        }
        Ok(surface)
    }

    /// Show the subtree under `root` on `surface`, bound before by
    /// [`Self::embed_surface`]. Returns `false`, binding nothing, for a
    /// surface this presentation has not bound or has released: an identity
    /// its gesture binding has yet to mint must not find a root waiting.
    pub(crate) fn rebind_surface(&self, surface: EmbeddedSurfaceId, root: RenderId) -> bool {
        match self.embedded_roots.borrow_mut().get_mut(&surface) {
            Some(bound) => {
                *bound = root;
                true
            }
            None => false,
        }
    }

    /// Stop showing a subtree on `surface`: its hit tests find nothing from
    /// now on, so the next hover refresh exits the regions its devices hover.
    /// Returns whether it was bound.
    pub(crate) fn release_surface(&self, surface: EmbeddedSurfaceId) -> bool {
        self.embedded_roots.borrow_mut().remove(&surface).is_some()
    }

    /// Hit-test the tree `surface` shows at `position`, in that surface's
    /// coordinates, for a pointer of `kind`. A surface with no bound root
    /// answers with an empty path: the pointer is over nothing.
    pub(crate) fn hit_test_surface(
        &self,
        surface: InputSurface,
        result: &mut HitTestResult,
        position: Offset,
        kind: PointerKind,
    ) -> ViewHitTest {
        match surface {
            InputSurface::Window => self.renderer().hit_test(result, position, kind),
            InputSurface::Embedded(id) => {
                // Copied out before the walk: a render object's hit test may
                // rebind or release a surface.
                let root = self.embedded_roots.borrow().get(&id).copied();
                match root {
                    Some(root) => self.renderer().hit_test_from(result, root, position, kind),
                    None => ViewHitTest::Answered { panic: None },
                }
            }
        }
    }
}
