//! The role that maps a window's surface, and how the window gives it and takes it
//! away: a window is shown while its surface is an `xdg_toplevel`.
//!
//! xdg-shell has no request that hides a window. Its client destroys the role
//! objects, which unmaps the window, and makes them again to show it; the
//! `wl_surface` outlives both, and so does everything that names the window by it
//! (its input, its drags, its accessibility, the renderer's target). What the
//! compositor forgets with the role is made again from what the window keeps
//! ([`AppliedState`](super::AppliedState)), by the same code that opens it.
//!
//! The renderer lets go of its swap chain before the role goes: a present over a
//! surface without a role leaves a buffer on it, with which it can take none, and
//! Mesa's `FIFO` present waits for the callback of a frame that no compositor
//! shows.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_platform::{SurfaceChange, WindowId, WindowMode};
use rustc_hash::FxHashMap;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::{Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1;
use wayland_protocols::xdg::shell::client::xdg_surface::XdgSurface;
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;

use web_time::Instant;

use super::export::Exports;
use super::surface::SurfaceHandle;
use super::{ToplevelRecord, WaylandWindow, frame_mode, set_destination};
use crate::owner::linux::wayland::{
    POPUP_VERSION, SUSPENSION_VERSION, WaylandProtocol, WaylandState,
};
use crate::window::linux::wayland::frame::last_live;

/// The role objects of a window, destroyed as it hides or once its handler
/// let go.
pub(super) struct Roles {
    pub(super) xdg_surface: XdgSurface,
    pub(super) toplevel: XdgToplevel,
    pub(super) viewport: Option<WpViewport>,
    /// The frame's negotiation, where the compositor offers one.
    pub(super) decoration: Option<ZxdgToplevelDecorationV1>,
    /// The fractional scale's reports, where the compositor gives them.
    fractional_scale: Option<WpFractionalScaleV1>,
}

impl Roles {
    /// Destroy every object, the decoration before its toplevel (the
    /// protocol's order).
    pub(super) fn destroy(self) {
        if let Some(decoration) = self.decoration {
            decoration.destroy();
        }
        if let Some(fractional_scale) = self.fractional_scale {
            fractional_scale.destroy();
        }
        if let Some(viewport) = self.viewport {
            viewport.destroy();
        }
        self.toplevel.destroy();
        self.xdg_surface.destroy();
    }
}

/// What the role objects of a window and of its popups are made with, each time it is shown.
pub(super) struct RoleMaker {
    pub(super) compositor: WlCompositor,
    pub(super) wm_base: XdgWmBase,
    pub(super) viewporter: Option<WpViewporter>,
    decoration: Option<ZxdgDecorationManagerV1>,
    fractional_scale: Option<WpFractionalScaleManagerV1>,
    queue: QueueHandle<WaylandState>,
}

impl RoleMaker {
    pub(super) fn of(protocol: &WaylandProtocol) -> Self {
        Self {
            compositor: protocol.compositor.clone(),
            wm_base: protocol.wm_base.clone(),
            viewporter: protocol.viewporter.clone(),
            decoration: protocol.decoration.clone(),
            fractional_scale: protocol.fractional_scale.clone(),
            queue: protocol.queue.clone(),
        }
    }

    /// The compositor tells a window when it suspends it.
    pub(super) fn tells_suspension(&self) -> bool {
        self.wm_base.version() >= SUSPENSION_VERSION
    }

    /// The window's popups go on surfaces of their own.
    pub(super) fn shows_popups(&self) -> bool {
        self.wm_base.version() >= POPUP_VERSION
    }

    /// Make `surface` a toplevel. It has no buffer, committed or attached.
    fn make(&self, surface: &SurfaceHandle, record: &Arc<ToplevelRecord>) -> Roles {
        let surface = &surface.0;
        let queue = &self.queue;
        let xdg_surface = self
            .wm_base
            .get_xdg_surface(surface, queue, Arc::clone(record));
        let toplevel = xdg_surface.get_toplevel(queue, Arc::clone(record));
        Roles {
            viewport: self
                .viewporter
                .as_ref()
                .map(|viewporter| viewporter.get_viewport(surface, queue, ())),
            decoration: self.decoration.as_ref().map(|manager| {
                manager.get_toplevel_decoration(&toplevel, queue, Arc::clone(record))
            }),
            fractional_scale: self
                .fractional_scale
                .as_ref()
                .map(|manager| manager.get_fractional_scale(surface, queue, Arc::clone(record))),
            toplevel,
            xdg_surface,
        }
    }
}

/// The host's shown windows, by which a window names its owner
/// (`xdg_toplevel.set_parent`) and an owner shown again finds the windows it
/// owns.
#[derive(Clone, Default)]
pub(super) struct ShownToplevels(Rc<RefCell<FxHashMap<WindowId, ShownToplevel>>>);

struct ShownToplevel {
    toplevel: XdgToplevel,
    owner: Option<WindowId>,
}

impl ShownToplevels {
    fn toplevel_of(&self, id: WindowId) -> Option<XdgToplevel> {
        (self.0.borrow().get(&id)).map(|shown_toplevel| shown_toplevel.toplevel.clone())
    }

    fn insert(&self, id: WindowId, toplevel: XdgToplevel, owner: Option<WindowId>) {
        self.0
            .borrow_mut()
            .insert(id, ShownToplevel { toplevel, owner });
    }

    pub(super) fn remove(&self, id: WindowId) {
        self.0.borrow_mut().remove(&id);
    }

    /// Name the window `id` the parent of every shown window it owns: the
    /// compositor forgot that as it was hidden, or never heard of it.
    fn adopt(&self, id: WindowId) {
        let shown_toplevels = self.0.borrow();
        let Some(owner) = shown_toplevels.get(&id) else {
            return;
        };
        for owned in shown_toplevels
            .values()
            .filter(|owned| owned.owner == Some(id))
        {
            owned.toplevel.set_parent(Some(&owner.toplevel));
        }
    }
}

impl WaylandWindow {
    /// Whether the window has its role: it is shown, or on its way there.
    pub(super) fn has_role(&self) -> bool {
        self.roles.borrow().is_some()
    }

    /// Show or hide the window as it was last asked to. Only here, at the
    /// owner's turn: a command may be applied from inside the window's
    /// handler, which could not hear of its surface before the call returns.
    ///
    /// A panic of the handler's leaves the window as it was asked to be, and
    /// is raised after that.
    pub(super) fn settle_role(&self) {
        let mut failure = FirstPanic::new();
        if !self.visible.get() && self.has_role() {
            self.take_popups(&mut failure);
            // The handler lets go of its swap chain before this returns, a
            // renderer on a thread of its own too: no present comes after it, unless
            // that thread hangs and is given up.
            failure.contain(|| {
                self.delivery
                    .dispatch_surface_change(SurfaceChange::Release);
            });
            self.surface_released.set(true);
            if !self.closed.get() {
                self.take_role();
            }
        }
        if self.visible.get() && !self.closed.get() && !self.has_role() {
            self.give_role();
            self.show_kept_icon();
            if self.surface_released.replace(false) {
                failure.contain(|| {
                    self.delivery
                        .dispatch_surface_change(SurfaceChange::Rebuild);
                });
            }
        }
        failure.resume();
    }

    /// Make the surface a toplevel that is all the window was asked to be.
    /// The compositor answers with a configure, and the first frame after it
    /// maps the window. No handler runs.
    pub(super) fn give_role(&self) {
        let surface = &self.surface.0;
        let opens_on = self.opens_on.get();
        // A surface with a buffer takes no role, and a handler that drew on while
        // the window was hidden left one.
        surface.attach(None, 0, 0);
        surface.commit();
        let roles = self.maker.make(&self.surface, &self.record);
        let toplevel = &roles.toplevel;
        // Before the first commit, so the shell matches the window to its
        // desktop entry from its first configure.
        toplevel.set_app_id(self.class.name().to_owned());
        if let Some(owner) = self.owner.and_then(|id| self.toplevels.toplevel_of(id)) {
            toplevel.set_parent(Some(&owner));
        }
        {
            let mut applied_state = self.applied_state.borrow_mut();
            toplevel.set_title(applied_state.title.clone());
            // Asked before the first commit, so the first configure says who
            // draws the frame.
            if let Some(decoration) = &roles.decoration {
                decoration.set_mode(frame_mode(applied_state.decoration_requested));
                self.record.protocol.lock().request_frame_mode();
                applied_state.decoration_answered = false;
            }
            let states = applied_state.sizing.states();
            // Both of a window that was maximized before it went fullscreen.
            if states.maximized {
                toplevel.set_maximized();
            }
            if states.fullscreen {
                // An output gone since leaves the compositor to choose.
                let output = opens_on.and_then(|output| self.live.proxy(output));
                toplevel.set_fullscreen(output.as_ref());
            }
            // A compositor that offers no frames leaves the frame to the
            // window from the start: its limits carry the title bar already.
            applied_state.limits_header =
                applied_state.own_header(self.decoration(&applied_state), states, self.viewported);
            applied_state.send_limits(toplevel);
            if let Some(viewport) = &roles.viewport {
                set_destination(viewport, applied_state.sizing.content());
            }
        }
        // The first commit carries no buffer: the compositor answers it
        // with the first configure, which the window waits for.
        surface.commit();
        self.toplevels.insert(self.id, toplevel.clone(), self.owner);
        self.adopts.set(true);
        self.roles.replace(Some(roles));
    }

    /// Unmap the window: its role objects go, and what the compositor said of
    /// them. What the window was asked to be stays, a mode still on its way
    /// included. No handler runs.
    fn take_role(&self) {
        let Some(roles) = self.roles.take() else {
            return;
        };
        self.toplevels.remove(self.id);
        // No export outlives the toplevel it names.
        Exports::release(&self.exports);
        roles.destroy();
        self.surface.0.attach(None, 0, 0);
        self.surface.0.commit();
        let on_its_way = self.state.mode_in_flight(Instant::now());
        self.state.end_mode_wait();
        {
            let mut applied_state = self.applied_state.borrow_mut();
            let constraints = applied_state.constraints;
            applied_state.sizing.unmapped(on_its_way, constraints);
            // A window hidden as it covered an output, or was about to, covers that
            // one again: the last it entered, where the compositor tells of no output
            // left, or the one it was sent to, where it has told of none yet.
            let entered = &applied_state.told.outputs;
            let on = last_live(entered, |output| self.live.contains(output))
                .or(self.opens_on.get())
                .filter(|_| applied_state.sizing.states().fullscreen);
            self.opens_on.set(on);
            applied_state.configured = false;
            applied_state.leaving_maximized = false;
            applied_state.geometry = None;
        }
        self.record.unmapped();
    }

    /// The compositor has shown the window: the windows it owns are named
    /// its own, once each time it is shown. A compositor may take no parent
    /// that is not mapped.
    pub(super) fn adopt_owned(&self) {
        if self.adopts.replace(false) {
            self.toplevels.adopt(self.id);
        }
    }

    /// Give the compositor the icon the window keeps, for its next commit.
    pub(super) fn show_kept_icon(&self) {
        let icon = self.applied_state.borrow().icon.clone();
        if let Some(icon) = icon
            && let Err(error) = self.show_icon(Some(&icon))
        {
            tracing::warn!(%error, "a Wayland window is shown without its icon");
        }
    }

    /// Take `mode` while the window is hidden: it is shown in it. A hidden
    /// window is not minimized, which says how a shown one is.
    pub(super) fn keep_mode(&self, mode: WindowMode) {
        let mut applied_state = self.applied_state.borrow_mut();
        let constraints = applied_state.constraints;
        applied_state.sizing.keep_mode(mode, constraints);
    }
}
