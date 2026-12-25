//! An embedder's surfaces: a surface embedded in a presentation's window
//! shows a subtree of that presentation's render tree, and its input arrives
//! in the local coordinates of the subtree's root (ADR-0207 §5).

use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, PresentationId, RenderId};
use flui_interaction::ids::{EmbeddedSurfaceId, InputSurface};

use super::UiRuntime;
use crate::presentation::PresentationState;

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
    /// The root is not a node of the presentation's render tree: removed, a
    /// stale generation, or another presentation's.
    #[error("render node {0:?} is not in the presentation's render tree")]
    UnknownRoot(RenderId),
    /// The root is a sliver: a surface's positions are a box's local
    /// coordinates, which a sliver does not have.
    #[error("render node {0:?} is a sliver, not a box")]
    SliverRoot(RenderId),
    /// A frame holds the presentation's render tree, so the root could not be
    /// checked. Retry outside the frame.
    #[error("the presentation's render tree is held by a frame")]
    RenderTreeBusy,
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
    /// runtime does not host; [`EmbedSurfaceError::UnknownRoot`] for a `root`
    /// not in its render tree and [`EmbedSurfaceError::SliverRoot`] for a
    /// sliver; [`EmbedSurfaceError::RenderTreeBusy`] while a frame holds the
    /// tree; and [`EmbedSurfaceError::SurfaceIdsExhausted`] once its gesture
    /// binding minted every identity. A refused root mints nothing.
    pub fn embed_surface(
        &self,
        presentation_id: PresentationId,
        root: RenderId,
    ) -> Result<InputSurface, EmbedSurfaceError> {
        let presentation = self
            .presentations
            .get(presentation_id)
            .ok_or(EmbedSurfaceError::UnknownPresentation(presentation_id))?;
        presentation.embed_surface(root)
    }

    /// Show the subtree under `root` on `surface`, embedded before by
    /// [`embed_surface`](Self::embed_surface). What the surface had open
    /// ends first, so no input reaches the new subtree in the old one's
    /// coordinates: its held pointer input is dropped, its contacts hear a
    /// `Cancel` and the rest of each is refused until a fresh Down, the arena
    /// contests its Downs opened end without a winner (one a double tap holds
    /// after its contact ended included), its latches end, and its hovering
    /// sources exit what they hovered and are forgotten until their next
    /// motion. A frame is asked for.
    ///
    /// # Errors
    ///
    /// [`EmbedSurfaceError::UnknownPresentation`];
    /// [`EmbedSurfaceError::UnboundSurface`] for a surface the presentation
    /// has not bound or has released; and the refusals of a `root`
    /// [`embed_surface`](Self::embed_surface) lists. A refusal changes
    /// nothing.
    ///
    /// # Panics
    ///
    /// The first panic of a handler the end of the surface's input ran, once
    /// the surface is rebound and the frame asked for.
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
        presentation.rebind_surface(surface, root)?;
        self.end_surface_input(presentation, surface);
        Ok(())
    }

    /// Stop showing a subtree on `surface`. What the surface had open ends as
    /// [`rebind_surface`](Self::rebind_surface) ends it, and its pointer input
    /// is refused from now on. A frame is asked for. The identity is not
    /// reissued.
    ///
    /// # Errors
    ///
    /// [`EmbedSurfaceError::UnknownPresentation`], or
    /// [`EmbedSurfaceError::UnboundSurface`] for a surface the presentation
    /// has not bound or has released.
    ///
    /// # Panics
    ///
    /// As [`rebind_surface`](Self::rebind_surface).
    pub fn release_surface(
        &self,
        presentation_id: PresentationId,
        surface: EmbeddedSurfaceId,
    ) -> Result<(), EmbedSurfaceError> {
        let presentation = self
            .presentations
            .get(presentation_id)
            .ok_or(EmbedSurfaceError::UnknownPresentation(presentation_id))?;
        if !presentation.release_surface(surface) {
            return Err(EmbedSurfaceError::UnboundSurface(surface));
        }
        self.end_surface_input(presentation, surface);
        Ok(())
    }

    /// The surface popup `popup` of `presentation_id`'s window takes its pointer input on: the host
    /// reports a press on the popup through [`handle_input_on`](Self::handle_input_on) with it, at
    /// the point in the page's coordinates. The runtime embeds it with the frame that commits the
    /// popup's page and releases it with the one that commits a tree without the page, which ends
    /// what it had open; `None` before and after (ADR-0536 §6).
    #[must_use]
    pub fn popup_surface(
        &self,
        presentation_id: PresentationId,
        popup: PopupId,
    ) -> Option<InputSurface> {
        self.presentations
            .get(presentation_id)?
            .popup_surface(popup)
    }

    /// The surface of `presentation_id`'s window a recording names, for a replay: the window, or the
    /// embedded surface of that identity while it shows a subtree. A popup's is minted by the
    /// runtime as its page is committed, so a replay of the same frames finds the same identity.
    #[must_use]
    pub fn recorded_surface(
        &self,
        presentation_id: PresentationId,
        recorded: crate::RecordedSurface,
    ) -> Option<InputSurface> {
        self.presentations
            .get(presentation_id)?
            .recorded_surface(recorded)
    }

    /// End what `surface` had open, inside this runtime's owner scope, then
    /// ask for a frame, also when a handler the end ran panicked.
    fn end_surface_input(&self, presentation: &PresentationState, surface: EmbeddedSurfaceId) {
        let mut ended = FirstPanic::new();
        let _: Option<()> =
            ended.contain(|| self.enter(|_| presentation.end_surface_input(surface)));
        self.request_redraw_for(presentation);
        ended.resume();
    }
}
