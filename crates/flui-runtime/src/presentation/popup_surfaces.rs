//! The surfaces the popups of a presentation's window take their input on (ADR-0536 §6): each is
//! an embedded surface that shows the popup's page, from the frame that commits the page to the one
//! that commits a tree without it.

use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, RenderId};
use flui_interaction::ids::{EmbeddedSurfaceId, InputSurface};
use flui_rendering::pipeline::PopupRoot;

use super::PresentationState;

/// The input surface of one popup.
#[derive(Debug, Clone, Copy)]
pub(super) struct PopupSurface {
    popup: PopupId,
    surface: EmbeddedSurfaceId,
    page: RenderId,
}

impl PresentationState {
    /// The surface `popup` takes its input on, while its page stands in the committed tree.
    pub(crate) fn popup_surface(&self, popup: PopupId) -> Option<InputSurface> {
        let surfaces = self.popup_surfaces.borrow();
        let shown = surfaces.iter().find(|shown| shown.popup == popup)?;
        Some(InputSurface::Embedded(shown.surface))
    }

    /// Follows the committed tree: binds a surface to the page of each popup it holds, and releases
    /// the surface of a popup whose page left it. What a released surface had open ends as
    /// [`UiRuntime::release_surface`](crate::UiRuntime::release_surface) ends it; a page another took
    /// the place of gives its popup a new surface. Returns the first panic of a handler that
    /// ran for it, once every surface follows.
    pub(crate) fn follow_popups(&self) -> FirstPanic {
        let mut first = FirstPanic::new();
        let mut roots: Vec<PopupRoot> = self
            .renderer()
            .root_pipeline_owner()
            .with(|owner| owner.popup_roots().collect());
        if roots.is_empty() && self.popup_surfaces.borrow().is_empty() {
            return first;
        }
        roots.reverse();
        // Committed before a handler runs: it may ask for the surface of a popup.
        let mut ended = Vec::new();
        self.popup_surfaces.borrow_mut().retain(|shown| {
            // The page inserted last stands for its popup, where two name one.
            let root = roots.iter().find(|root| root.popup == shown.popup);
            let stays = root.is_some_and(|root| root.node == shown.page);
            if !stays {
                self.release_surface(shown.surface);
                ended.push(shown.surface);
            }
            stays
        });
        for root in roots {
            if self.popup_surface(root.popup).is_some() {
                continue;
            }
            match self.embed_surface(root.node) {
                Ok(InputSurface::Embedded(surface)) => {
                    self.popup_surfaces.borrow_mut().push(PopupSurface {
                        popup: root.popup,
                        surface,
                        page: root.node,
                    });
                }
                Ok(InputSurface::Window) => {
                    unreachable!("BUG: a surface is embedded in a window, never the window")
                }
                Err(error) => {
                    first.contain(|| {
                        tracing::error!(popup = ?root.popup, %error, "a popup takes no input");
                    });
                }
            }
        }
        for surface in ended {
            first.contain(|| self.end_surface_input(surface));
        }
        first
    }
}
