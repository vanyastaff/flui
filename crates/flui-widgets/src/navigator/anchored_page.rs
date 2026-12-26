//! The page of a [`PopupRoute`](super::PopupRoute) that hangs from an anchor
//! (ADR-0536 §3, §9, §10): on a popup of the window, past its edge, where the
//! window has room for one, and in the overlay otherwise. The
//! page owns the popup, from its first build to its disposal, however its
//! route left; a popup that is taken away takes the route with it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::{PopupId, TextDirection};
use flui_objects::RenderPopup;
use flui_platform::popup::{PlacementSide, PopupArea, PopupEvent, PopupPlacement};
use flui_platform::{WindowExtent, WindowMode, WindowState};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::*;
use flui_view::{
    BoxedView, Child, ConfiguredView, RebuildReason, RenderObjectContext, WindowPopup,
    WindowSubscription,
};

use super::page_handle::PageHandle;
use crate::overlay::{PlacedPage, PopupRoom};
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
    /// The popup the page is on. None in the overlay, and none once disposed.
    on_popup: Option<OnPopup>,
}

/// A page's popup, with what its window says of the room around it.
struct OnPopup {
    popup: Rc<WindowPopup>,
    around: Rc<Around>,
    _subscription: WindowSubscription,
}

/// What a page on a popup is laid out by, kept current by what the window reports.
struct Around {
    /// `Screen` or `Compositor`, as the window last reported it.
    area: RefCell<PopupArea>,
    /// Where the window system put the page last, in the window's coordinates, where it is the one
    /// to place it.
    placed: Cell<Option<(Rect, PlacementSide)>>,
}

impl OnPopup {
    /// A popup of the window that takes the route of `ctx`'s page with it as
    /// it is taken away, where the window has room for one past its edge. A change
    /// of that room, a place the window system gives the popup and the window coming on the screen
    /// rebuild the element of `ctx`.
    fn open(ctx: &dyn LifecycleContext) -> Option<Self> {
        let window = ctx.window()?;
        let state = window.state().ok()?;
        if !has_room(&state.popup_area) {
            return None;
        }
        let route = PageHandle::get_of(ctx)?;
        let around = Rc::new(Around {
            area: RefCell::new(state.popup_area.clone()),
            placed: Cell::new(None),
        });
        let rebuild = ctx.rebuild_handle();
        let (placed_in, placed) = (Rc::downgrade(&around), rebuild.clone());
        let popup = window
            .open_popup(move |event| match event {
                PopupEvent::Dismissed(_) => route.remove(),
                PopupEvent::Placed { rect, side, .. } => {
                    let Some(around) = placed_in.upgrade() else {
                        return;
                    };
                    // The same place says something new of a page that asked for more since.
                    around.placed.set(Some((rect, side)));
                    placed.schedule(RebuildReason::StateChange);
                }
                _ => {}
            })
            .inspect_err(|error| {
                tracing::debug!(%error, "a popup route's page stays inside its window");
            })
            .ok()?;
        let known = Rc::downgrade(&around);
        // A window off the screen is asked for nothing, so the page asks for a
        // frame as the window comes back.
        let was_seen = Cell::new(on_screen(&state));
        let (_, subscription) = window
            .subscribe(move |state| {
                let Some(known) = known.upgrade().filter(|_| has_room(&state.popup_area)) else {
                    return;
                };
                let seen = on_screen(state);
                let back = seen && !was_seen.get();
                was_seen.set(seen);
                if back || *known.area.borrow() != state.popup_area {
                    known.area.replace(state.popup_area.clone());
                    rebuild.schedule(RebuildReason::StateChange);
                }
            })
            .ok()?;
        Some(Self {
            popup: Rc::new(popup),
            around,
            _subscription: subscription,
        })
    }
}

/// Whether a popup of a window that reports `area` goes past its edge.
fn has_room(area: &PopupArea) -> bool {
    matches!(area, PopupArea::Screen(_) | PopupArea::Compositor { .. })
}

/// Whether the window can have a popup on the screen.
fn on_screen(state: &WindowState) -> bool {
    state.visible && state.mode != WindowMode::Minimized
}

impl StatefulView for AnchoredPage {
    type State = AnchoredPageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        AnchoredPageState {
            memory: PlacementMemory::new(),
            on_popup: (!self.inside_window).then(|| OnPopup::open(ctx)).flatten(),
        }
    }
}

impl ViewState<AnchoredPage> for AnchoredPageState {
    /// The popup leaves the screen with its page, in the build that removed
    /// it: the state itself is dropped after the frame (ADR-0541).
    fn dispose(&mut self) {
        drop(self.on_popup.take());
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
        let Some(on) = &self.on_popup else {
            return CustomSingleChildLayout::new(layout).child(view.page.clone());
        };
        let Some(room) = on.room_in_overlay(anchor, ctx) else {
            return CustomSingleChildLayout::new(layout).child(view.page.clone());
        };
        let page = PopupSurface {
            popup: on.popup.id(),
            shown: !matches!(room, PopupRoom::Output { placed: None, .. }),
            page: Child::some(view.page.clone()),
        };
        CustomSingleChildLayout::new(layout.on_popup(&on.popup, room)).child(page)
    }
}

impl OnPopup {
    /// The room for a popup of `anchor`. `anchor` and the answer are in the coordinates of the
    /// overlay above `ctx`.
    fn room_in_overlay(&self, anchor: Rect, ctx: &dyn BuildContext) -> Option<PopupRoom> {
        let overlay = overlay_corner(ctx).unwrap_or(Point::ZERO) - Point::ZERO;
        match &*self.around.area.borrow() {
            PopupArea::Screen(monitors) => {
                let monitor = monitors.holding(anchor.translate(overlay));
                Some(PopupRoom::Monitor(monitor.translate(-overlay)))
            }
            PopupArea::Compositor { output } => Some(PopupRoom::Output {
                size: output.get(),
                placed: self.around.placed.get().map(|(page, side)| {
                    let asked = self
                        .popup
                        .asked_size()
                        .map_or(page.size(), WindowExtent::get);
                    PlacedPage::new(page.translate(-overlay), side, asked)
                }),
            }),
            _ => None,
        }
    }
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
    /// Whether the page has its place.
    shown: bool,
    page: Child,
}

impl ConfiguredView for PopupSurface {
    type Protocol = BoxProtocol;
    type Render = RenderPopup;

    fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&RenderPopup>) -> RenderPopup {
        RenderPopup::new(self.popup).shown(self.shown)
    }

    flui_view::single_child_view_children!(page);
}

flui_view::impl_render_view!(PopupSurface);
