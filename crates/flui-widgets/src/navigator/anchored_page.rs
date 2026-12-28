//! The page of a [`PopupRoute`](super::PopupRoute) that hangs from an anchor
//! (ADR-0536 §3, §9, §10): on a popup of the window, past its edge, where the
//! window has room for one, and in the overlay otherwise. The
//! page owns the popup, from its first build to its disposal, however its
//! route left; a popup that is taken away takes the route with it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::{PopupId, PressId, TextDirection};
use flui_objects::RenderPopup;
use flui_platform::popup::{PopupArea, PopupEvent, PopupPlacement};
use flui_platform::{WindowMode, WindowState};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::*;
use flui_view::{
    BoxedView, Child, ConfiguredView, RebuildHandle, RebuildReason, RenderObjectContext,
    WindowPopup, WindowSubscription,
};

use super::page_handle::PageHandle;
use crate::overlay::PopupRoom;
use crate::{AnchoredLayout, CustomSingleChildLayout, PlacementArea, PlacementMemory};

/// The rectangle a page belongs to, in the navigator overlay's coordinates.
/// Clones share it, so whoever pushed the page moves it while it is shown.
#[derive(Clone)]
pub(crate) struct AnchorRect(Rc<SharedRect>);

struct SharedRect {
    rect: Cell<Rect>,
    /// The page that hangs from it, once it is built.
    page: RefCell<Option<RebuildHandle>>,
}

impl AnchorRect {
    pub(crate) fn new(rect: Rect) -> Self {
        Self(Rc::new(SharedRect {
            rect: Cell::new(rect),
            page: RefCell::new(None),
        }))
    }

    /// Hang the page from `rect` from the next frame on, on the popup it is on.
    pub(crate) fn move_to(&self, rect: Rect) {
        if self.0.rect.replace(rect) != rect
            && let Some(page) = &*self.0.page.borrow()
        {
            page.schedule(RebuildReason::StateChange);
        }
    }
}

impl std::fmt::Debug for AnchorRect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("AnchorRect")
            .field(&self.0.rect.get())
            .finish()
    }
}

/// Where a popup route's page hangs from.
#[derive(Debug, Clone)]
pub(crate) struct PageAnchor {
    pub(crate) anchor: AnchorRect,
    pub(crate) placement: PopupPlacement,
    /// The reading direction the placement's sides follow.
    pub(crate) direction: TextDirection,
    /// The press whose callback pushed the route, known as the route is pushed.
    pub(crate) opened_by: Option<PressId>,
}

/// `page`, its transition included, hung from its anchor.
#[derive(Clone, StatefulView)]
pub(crate) struct AnchoredPage {
    pub(crate) anchor: Rc<PageAnchor>,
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
    /// `Screen` or `Compositor`, as the window last reported it, kept current by the subscription.
    area: Rc<RefCell<PopupArea>>,
    _subscription: WindowSubscription,
}

impl OnPopup {
    /// A popup of the window that takes the route of `ctx`'s page with it as
    /// it is taken away, where the window has room for one past its edge. A change
    /// of that room, a place the window system gives the popup and the window coming on the screen
    /// rebuild the element of `ctx`.
    fn open(ctx: &dyn LifecycleContext, opened_by: Option<PressId>) -> Option<Self> {
        let window = ctx.window()?;
        let state = window.state().ok()?;
        if !has_room(&state.popup_area) {
            return None;
        }
        let route = PageHandle::get_of(ctx)?;
        let area = Rc::new(RefCell::new(state.popup_area.clone()));
        let rebuild = ctx.rebuild_handle();
        let placed = rebuild.clone();
        let popup = window
            .open_popup(move |event| match event {
                PopupEvent::Dismissed(_) => route.remove(),
                // The same place says something new of a page that asked for more since.
                PopupEvent::Placed { .. } => placed.schedule(RebuildReason::StateChange),
                _ => {}
            })
            .inspect_err(|error| {
                tracing::debug!(%error, "a popup route's page stays inside its window");
            })
            .ok()?;
        let known = Rc::downgrade(&area);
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
                if back || *known.borrow() != state.popup_area {
                    known.replace(state.popup_area.clone());
                    rebuild.schedule(RebuildReason::StateChange);
                }
            })
            .ok()?;
        Some(Self {
            popup: Rc::new(match opened_by {
                Some(press) => popup.opened_by(press),
                None => popup,
            }),
            area,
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
        let page = Some(ctx.rebuild_handle());
        drop(self.anchor.anchor.0.page.replace(page));
        AnchoredPageState {
            memory: PlacementMemory::new(),
            on_popup: (!self.inside_window)
                .then(|| OnPopup::open(ctx, self.anchor.opened_by))
                .flatten(),
        }
    }
}

impl ViewState<AnchoredPage> for AnchoredPageState {
    /// The popup leaves the screen with its page, in the build that removes it.
    fn dispose(&mut self) {
        drop(self.on_popup.take());
    }

    fn build(&self, view: &AnchoredPage, ctx: &dyn BuildContext) -> impl IntoView {
        let PageAnchor {
            placement,
            direction,
            ..
        } = *view.anchor;
        let anchor = view.anchor.anchor.0.rect.get();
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
        match &*self.area.borrow() {
            PopupArea::Screen(monitors) => {
                let monitor = monitors.holding(anchor.translate(overlay));
                Some(PopupRoom::Monitor(monitor.translate(-overlay)))
            }
            PopupArea::Compositor { output } => Some(PopupRoom::Output {
                size: output.get(),
                placed: self.popup.placed().map(|place| {
                    let mut placed = place;
                    placed.rect = place.rect.translate(-overlay);
                    placed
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
