//! An embedder's surfaces: a surface embedded in a presentation's window
//! shows a subtree of that presentation's render tree, and its input arrives
//! in the local coordinates of the subtree's root (ADR-0207 §5).

use flui_foundation::{PresentationId, RenderId};
use flui_interaction::ids::{EmbeddedSurfaceId, InputSurface};

use super::UiRuntime;

/// Why an embedded surface could not be minted, bound or released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EmbedSurfaceError {
    /// This runtime hosts no presentation of that id.
    #[error("this ui runtime hosts no presentation {0:?}")]
    UnknownPresentation(PresentationId),
    /// The presentation's gesture binding minted every surface identity; it
    /// refuses permanently rather than reissue one.
    #[error("the presentation minted every embedded surface identity")]
    SurfaceIdsExhausted,
    /// The presentation has no binding for that surface: it was not minted by
    /// [`UiRuntime::embed_surface`], or it was released.
    #[error("the presentation shows no subtree on embedded surface {0:?}")]
    UnboundSurface(EmbeddedSurfaceId),
}

impl From<flui_interaction::ids::SurfaceIdsExhausted> for EmbedSurfaceError {
    fn from(_: flui_interaction::ids::SurfaceIdsExhausted) -> Self {
        Self::SurfaceIdsExhausted
    }
}

impl UiRuntime {
    /// Embed a surface in `presentation_id`'s window that shows the subtree
    /// under `root`. Pointer input the host reports on it through
    /// [`handle_input_on`](Self::handle_input_on) is in `root`'s local
    /// coordinates, hit-tests that subtree, and keeps its own contacts, hover,
    /// coalescing and latches apart from the window's (ADR-0207 §5).
    ///
    /// # Errors
    ///
    /// [`EmbedSurfaceError::UnknownPresentation`] for a presentation this
    /// runtime does not host, and [`EmbedSurfaceError::SurfaceIdsExhausted`]
    /// once its gesture binding minted every identity.
    pub fn embed_surface(
        &self,
        presentation_id: PresentationId,
        root: RenderId,
    ) -> Result<InputSurface, EmbedSurfaceError> {
        let presentation = self
            .presentations
            .get(presentation_id)
            .ok_or(EmbedSurfaceError::UnknownPresentation(presentation_id))?;
        Ok(presentation.embed_surface(root)?)
    }

    /// Show the subtree under `root` on `surface`, embedded before by
    /// [`embed_surface`](Self::embed_surface). The next input on it hit-tests
    /// the new subtree, and a frame is asked for so that its hover refresh
    /// moves the surface's still devices to what the new subtree has under
    /// them.
    ///
    /// # Errors
    ///
    /// [`EmbedSurfaceError::UnknownPresentation`], or
    /// [`EmbedSurfaceError::UnboundSurface`] for a surface the presentation
    /// has not bound or has released.
    pub fn rebind_surface(
        &self,
        presentation_id: PresentationId,
        surface: EmbeddedSurfaceId,
        root: RenderId,
    ) -> Result<(), EmbedSurfaceError> {
        let presentation = self
            .presentations
            .get(presentation_id)
            .ok_or(EmbedSurfaceError::UnknownPresentation(presentation_id))?;
        if presentation.rebind_surface(surface, root) {
            self.request_redraw_for(presentation);
            Ok(())
        } else {
            Err(EmbedSurfaceError::UnboundSurface(surface))
        }
    }

    /// Stop showing a subtree on `surface`. Its input hits nothing from now
    /// on, and a frame is asked for so that its hover refresh exits the
    /// regions the surface's devices hovered. The identity is not reissued.
    ///
    /// # Errors
    ///
    /// [`EmbedSurfaceError::UnknownPresentation`], or
    /// [`EmbedSurfaceError::UnboundSurface`] for a surface the presentation
    /// has not bound or has released.
    pub fn release_surface(
        &self,
        presentation_id: PresentationId,
        surface: EmbeddedSurfaceId,
    ) -> Result<(), EmbedSurfaceError> {
        let presentation = self
            .presentations
            .get(presentation_id)
            .ok_or(EmbedSurfaceError::UnknownPresentation(presentation_id))?;
        if presentation.release_surface(surface) {
            self.request_redraw_for(presentation);
            Ok(())
        } else {
            Err(EmbedSurfaceError::UnboundSurface(surface))
        }
    }
}
