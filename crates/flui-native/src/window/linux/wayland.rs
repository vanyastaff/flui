//! The Wayland window: an `xdg_toplevel` on a `wl_surface`, sized through its
//! `wp_viewport`, as the native Wayland host opens it.
//!
//! Two halves:
//!
//! - the pure ones, checked on every host: [`configure`], what a configure
//!   the compositor sends means for the window (its states, the size it
//!   takes, what the compositor lets it do); [`frame`], when it delivers a
//!   frame; [`decoration`], who draws its frame; [`client_frame`], the frame
//!   it draws itself where the compositor draws none; [`scale`], the scale its
//!   buffer is drawn at; [`presented`], when the compositor showed a commit;
//!   `foreign`, how a portal names it (read by tests until the window reference carries it);
//!   [`activation`], the token it asks to be activated with;
//! - `toplevel`: `WaylandWindow`, the `PlatformWindow` over the protocol
//!   objects, and the dispatch of those objects on the owner's queue
//!   (`owner::linux::wayland::WaylandState`).
//!
//! # What the compositor decides
//!
//! A Wayland client neither places its window nor reads where it is, and
//! never hears that it was minimized. The window's capabilities say so, and
//! the commands are refused at admission.
//! It cannot focus it: an activation is a request with a token, which the
//! compositor grants or turns into a request for the user's attention
//! ([`activation`]). What the compositor tells the window comes in a configure:
//! the toplevel's states (maximized, fullscreen, activated, tiled, suspended)
//! and, when it sizes the window itself, the size. The window takes the
//! configure up on the owner's next turn and publishes what it says; one that
//! only sizes the window is acknowledged when the frame laid out at its size
//! starts, so that frame's present commits it ([`frame::ConfigureCommit`]),
//! and any other is acknowledged and committed at once. A window is
//! shown once the compositor maps it, with its first frame, which the
//! surface's entering an output says.
//!
//! No request of xdg-shell hides a window. A hidden one is a surface without
//! the toplevel role, which its client destroys and makes again
//! (`toplevel::role`); one opened with `visible: false` has none until it is
//! first shown.
//!
//! # Size and scale
//!
//! The window's size is logical. Where the compositor offers `wp_viewporter`,
//! the surface's destination is the logical size and the buffer is drawn at
//! the scale the compositor prefers for the surface: a fractional one
//! (`wp_fractional_scale_v1`), else a whole one (`wl_surface` version 6),
//! else the largest of the outputs the surface is on ([`scale`]). Any buffer
//! size is then valid while a resize is under way. Without the viewporter the
//! buffer is drawn at scale 1 and the compositor scales it.
//!
//! A configure that leaves the size to the window, before it took any other
//! size, holds the size it opened at within the bounds the compositor
//! recommends (`configure_bounds`, version 4: the output's work area), so a
//! window asked for larger than the screen opens within it. The bounds are
//! a hint: a size the window asks for later is not held to them.
//!
//! # Outputs and occlusion
//!
//! The window is on the first output its surface entered that it has not
//! left, so a window the compositor moves to another output names that
//! output's display, whatever its scale. A window the compositor suspends
//! (covered, on a hidden workspace, its outputs off) is occluded and is
//! given no frame until it is shown again ([`frame`]).
//!
//! # The frame and the portals
//!
//! Where the compositor offers `xdg-decoration`, the window asks it for a
//! frame as its options and commands say, and has the frame the compositor
//! answers with. Where the compositor offers none (Weston, GNOME), or answers
//! that the frame is the client's, a window that wants a frame draws its own
//! on subsurfaces around its content: a title bar with its title and buttons,
//! and margins its edges are resized from ([`client_frame`]). Its geometry is
//! then the title bar and the content, its outer size includes the title bar,
//! and the size a configure gives loses the title bar to the content. A
//! window whose application draws the title bar (`WindowFrame::AppTitleBar`)
//! asks the compositor for no frame and draws the margins alone; the presses
//! on its content are answered from the chrome regions (ADR-0286 §11).
//!
//! Where the compositor offers `xdg-foreign`, the window exports itself for
//! each portal request that names it as a dialog's parent
//! (`PlatformWindow::portal_parent`): the request holds the export and
//! releases it as it ends, so the handle names the window only while a
//! request needs it.
//!
//! Where it offers `xdg-toplevel-icon`, the window hands it the icon it opens
//! with and each one after ([`icon`]), which the next commit shows.
//!
//! # The surface
//!
//! The `wl_surface` outlives the window's role: a surface target holds it, so
//! the raster thread's swapchain is never left with a destroyed surface. The
//! window destroys its `xdg_toplevel` and `xdg_surface` once its handler (and
//! the renderer it owns) let go, and the surface itself goes with the last
//! target.

#[cfg(wayland_host)]
pub(crate) use toplevel::{WaylandWindow, WaylandWindows};

pub(crate) mod activation;
pub(crate) mod client_frame;
pub(crate) mod commits;
pub(crate) mod configure;
pub(crate) mod decoration;
pub(crate) mod frame;
pub(crate) mod icon;
pub(crate) mod presented;
pub(crate) mod scale;

#[cfg(wayland_host)]
mod screen;
#[cfg(wayland_host)]
mod toplevel;
