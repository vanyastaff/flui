//! The surfaces the popups of a presentation's window take their input on (ADR-0536 §6): each shows
//! its popup's page, from the frame that commits the page to the one that commits a tree without it.

use flui_foundation::PopupId;
use flui_foundation::geometry::Point;
use flui_foundation::panic::FirstPanic;
use flui_interaction::ids::InputSurface;
use flui_rendering::pipeline::PopupRoot;

use super::PresentationState;

impl PresentationState {
    /// Follows the committed tree: the surface of each popup it holds shows the popup's page, and
    /// that of a popup whose page left it shows nothing. What a popup had open over a page it no
    /// longer shows ends as [`UiRuntime::rebind_surface`](crate::ui_runtime::UiRuntime::rebind_surface) ends it.
    /// Returns the first panic of a render object asked for its popup, which leaves every surface as
    /// it was, or of a handler that ran, once every surface follows.
    pub(crate) fn follow_popups(&self) -> FirstPanic {
        let mut first = FirstPanic::new();
        let Some(roots) = first.contain(|| -> Vec<PopupRoot> {
            self.renderer()
                .root_pipeline_owner()
                .with(|owner| owner.popup_roots().collect())
        }) else {
            return first;
        };
        // The page inserted last stands for its popup, where two name one.
        let mut ended: Vec<PopupId> = Vec::new();
        self.surface_roots.borrow_mut().retain(|surface, page| {
            let InputSurface::Popup(popup) = *surface else {
                return true;
            };
            let now = roots.iter().rev().find(|root| root.popup == popup);
            let stays = now.is_some_and(|root| root.node == *page);
            if !stays {
                ended.push(popup);
            }
            stays
        });
        // A popup shows nothing while its handlers run, so what they report on it is refused rather
        // than ended with the page it left.
        for popup in ended {
            first.contain(|| {
                self.held_pointer_input()
                    .borrow_mut()
                    .drop_surface(InputSurface::Popup(popup));
                self.gestures.withdraw_popup(popup);
            });
        }
        let mut shown = self.surface_roots.borrow_mut();
        for root in roots {
            shown.insert(InputSurface::Popup(root.popup), root.node);
        }
        drop(shown);
        first
    }

    /// Asks the window for what this frame's layout gave a place, before the frame is painted: to
    /// make each new native view
    /// ([`WindowSource::mount_laid_out`](flui_view::__runtime::WindowSource::mount_laid_out)) and to
    /// show each popup
    /// ([`WindowSource::show_laid_out`](flui_view::__runtime::WindowSource::show_laid_out)). A frame
    /// of a window with no popup open reads nothing of the tree.
    pub(crate) fn show_laid_out(&self) {
        let Some(window) = self.window_control.borrow().clone() else {
            return;
        };
        if window.awaits_native_views() {
            let sizes = self.renderer().root_pipeline_owner().clone();
            window.mount_laid_out(|node| sizes.with(|owner| owner.box_size(node)));
        }
        if !window.has_popups() {
            return;
        }
        let corners: Vec<(PopupId, Point<f64>)> =
            self.renderer().root_pipeline_owner().with(|owner| {
                owner
                    .popup_roots()
                    .filter_map(|root| {
                        let corner = owner.local_to_global(root.node, Point::ZERO, None)?;
                        Some((root.popup, corner))
                    })
                    .collect()
            });
        window.show_laid_out(|popup| {
            let mut pages = corners.iter().rev();
            pages.find_map(|(id, corner)| (*id == popup).then_some(*corner))
        });
    }

    /// Tells the window which of its native views an assistive technology finds in the tree this
    /// frame published: every one while none is published.
    pub(crate) fn show_native_views_to_readers(&self) {
        let Some(window) = self.window_control.borrow().clone() else {
            return;
        };
        window.show_views_to_readers(|view| {
            self.pipeline().with(|pipeline| {
                let semantics = pipeline.semantics_owner();
                (semantics.and_then(|owner| owner.publishes_native_view(view))).unwrap_or(true)
            })
        });
    }
}
