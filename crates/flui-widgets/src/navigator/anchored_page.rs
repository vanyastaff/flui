//! The page of a [`PopupRoute`](super::PopupRoute) that hangs from an anchor
//! (ADR-0536 §3, §9, §10): on a popup of the window, past its edge, where the
//! window reports the screen around it, and in the overlay otherwise. The
//! page owns the popup, from its first build to its disposal, however its
//! route left; a popup that is taken away takes the route with it.

use std::rc::Rc;

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::{PopupId, TextDirection};
use flui_objects::RenderPopup;
use flui_platform::popup::{PopupArea, PopupEvent, PopupPlacement, WorkAreas};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::*;
use flui_view::{BoxedView, Child, ConfiguredView, RenderObjectContext, WindowPopup};

use super::page_handle::PageHandle;
use crate::{AnchoredLayout, CustomSingleChildLayout, PlacementArea, PlacementMemory};

/// Where a popup route's page hangs from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PageAnchor {
    /// The rectangle the page belongs to, in the navigator overlay's
    /// coordinates.
    pub(crate) anchor: Rect,
    pub(crate) placement: PopupPlacement,
    /// The reading direction the placement's sides follow.
    pub(crate) direction: TextDirection,
}

/// `page`, its transition included, hung from its anchor.
#[derive(Clone, StatefulView)]
pub(crate) struct AnchoredPage {
    pub(crate) anchor: PageAnchor,
    /// Keep the page in the overlay though the window shows popups.
    pub(crate) inside_window: bool,
    pub(crate) page: BoxedView,
}

pub(crate) struct AnchoredPageState {
    /// The side the page is on, for as long as it is shown.
    memory: PlacementMemory,
    /// The popup the page is on, and the monitors around the window as it opened:
    /// a window that moves among them takes the popup away. None in the overlay,
    /// and none once disposed.
    popup: Option<(Rc<WindowPopup>, WorkAreas)>,
}

impl StatefulView for AnchoredPage {
    type State = AnchoredPageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        AnchoredPageState {
            memory: PlacementMemory::new(),
            popup: self.open_popup(ctx),
        }
    }
}

impl AnchoredPage {
    /// The popup the page goes on, where its window says what is around it.
    fn open_popup(&self, ctx: &dyn LifecycleContext) -> Option<(Rc<WindowPopup>, WorkAreas)> {
        if self.inside_window {
            return None;
        }
        let window = ctx.window()?;
        let PopupArea::Screen(monitors) = window.state().ok()?.popup_area else {
            return None;
        };
        let route = PageHandle::get_of(ctx)?;
        let popup = window
            .open_popup(move |event| {
                if matches!(event, PopupEvent::Dismissed(_)) {
                    route.remove();
                }
            })
            .inspect_err(|error| {
                tracing::debug!(%error, "a popup route's page stays inside its window");
            })
            .ok()?;
        Some((Rc::new(popup), monitors))
    }
}

impl ViewState<AnchoredPage> for AnchoredPageState {
    /// The popup goes with its page, though a layout that placed the page
    /// may outlive it to the end of the frame.
    fn dispose(&mut self) {
        drop(self.popup.take());
    }

    fn build(&self, view: &AnchoredPage, ctx: &dyn BuildContext) -> impl IntoView {
        let PageAnchor {
            anchor,
            placement,
            direction,
        } = view.anchor.clone();
        let layout = AnchoredLayout::new(
            placement,
            anchor,
            PlacementArea::of(ctx),
            direction,
            self.memory.clone(),
        );
        let Some((popup, monitors)) = &self.popup else {
            return CustomSingleChildLayout::new(layout).child(view.page.clone());
        };
        let page = PopupSurface {
            popup: popup.id(),
            page: Child::some(view.page.clone()),
        };
        let screen = monitor_in_overlay(monitors, anchor, ctx);
        CustomSingleChildLayout::new(layout.on_popup(popup, screen)).child(page)
    }
}

/// The work area a popup of `anchor` goes on. `anchor` and the answer are in
/// the coordinates of the overlay above `ctx`.
fn monitor_in_overlay(monitors: &WorkAreas, anchor: Rect, ctx: &dyn BuildContext) -> Rect {
    let overlay = overlay_corner(ctx).unwrap_or(Point::ZERO) - Point::ZERO;
    let monitor = monitors.holding(anchor.translate(overlay));
    monitor.translate(-overlay)
}

/// The window point the corner of the overlay above `ctx` is at.
fn overlay_corner(ctx: &dyn BuildContext) -> Option<Point<f64>> {
    let handle = crate::Overlay::maybe_of(ctx)?;
    let overlay = handle.render_id()?;
    handle
        .pipeline_owner()?
        .try_with_layout(|owner| owner.local_to_global(overlay, Point::ZERO, None))
        .flatten()
}

/// The boundary between a window's picture and its popup's: `page` is drawn
/// on the popup's surface.
#[derive(Clone)]
struct PopupSurface {
    popup: PopupId,
    page: Child,
}

impl ConfiguredView for PopupSurface {
    type Protocol = BoxProtocol;
    type Render = RenderPopup;

    fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&RenderPopup>) -> RenderPopup {
        RenderPopup::new(self.popup)
    }

    flui_view::single_child_view_children!(page);
}

flui_view::impl_render_view!(PopupSurface);
