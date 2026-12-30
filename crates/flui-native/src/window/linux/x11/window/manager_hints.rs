//! What an X11 window tells its window manager to hold beyond its mode: its
//! size hints (`WM_NORMAL_HINTS`: the limits, the resize steps and the
//! proportion the user's resize keeps), its level (`_NET_WM_STATE_ABOVE`,
//! `_NET_WM_STATE_BELOW`), its request for attention (`WM_HINTS`,
//! `_NET_WM_STATE_DEMANDS_ATTENTION`), its title (`_NET_WM_NAME`, `WM_NAME`),
//! its icon (`_NET_WM_ICON`) and its decorations (`_MOTIF_WM_HINTS`).

use std::time::Instant;

use x11rb::connection::Connection as _;
use x11rb::errors::ConnectionError;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, PropMode};
use x11rb::wrapper::ConnectionExt as _;

use flui_foundation::geometry::Size;
use flui_platform::{WindowIcon, WindowLevel, WindowMode};

use super::super::hints::{
    SizeLimits, motif_hints, net_wm_icon, resize_steps, size_limits, wm_hints,
};
use super::super::mode::with_level;
use super::super::placement::device_extent;
use super::{FixedSize, StateAction, X11Window};

impl X11Window {
    /// The content size of the window now, in device pixels.
    pub(super) fn content_device(&self) -> Size<i32> {
        self.xcb()
            .get_geometry(self.xid)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map_or(Size::new(1, 1), |geometry| {
                Size::new(i32::from(geometry.width), i32::from(geometry.height))
            })
    }

    /// The user cannot resize the window from now on: it is held at the size
    /// it was last asked for or read at in normal mode, or at the one it
    /// returns to that mode with.
    pub(super) fn fix_the_size(&self) {
        let fixed = if self.settled_in_normal_mode() {
            FixedSize::At(self.normal_content())
        } else {
            FixedSize::AsItReturns
        };
        self.record.borrow_mut().fixed = Some(fixed);
    }

    /// The window is in normal mode and on its way to no other.
    fn settled_in_normal_mode(&self) -> bool {
        self.record.borrow().mode == WindowMode::Normal
            && self.cell.mode_in_flight(Instant::now()).is_none()
    }

    /// The content size of the window in normal mode, in device pixels: a
    /// size asked for and not answered yet, else the one last read.
    fn normal_content(&self) -> Size<i32> {
        let normal = self.record.borrow().normal.geometry();
        normal
            .and_then(|normal| {
                let (content, scale) = (normal.content_size(), self.scale());
                Some(Size::new(
                    i32::from(device_extent(content.width(), scale)?),
                    i32::from(device_extent(content.height(), scale)?),
                ))
            })
            .unwrap_or_else(|| self.content_device())
    }

    /// Whether the limits leave a window of a fixed size free: while it
    /// covers the screen or was asked to, until it is back in normal mode
    /// where that says its size, and as they were while it is minimized or
    /// asked to be, since it comes back in the mode it left.
    fn lifts_its_limits(&self) -> bool {
        let asked = self.cell.mode_in_flight(Instant::now());
        let settled = self.settled_in_normal_mode();
        let record = self.record.borrow();
        let is = |mode| record.mode == mode || asked == Some(mode);
        match record.fixed {
            None => false,
            Some(FixedSize::AsItReturns) => !settled,
            Some(FixedSize::At(_)) => {
                is(WindowMode::Maximized)
                    || is(WindowMode::Fullscreen)
                    || (is(WindowMode::Minimized) && record.limits_lifted)
            }
        }
    }

    /// Write the size hints again where the fixed size they hold is one the
    /// window's mode does not have, or the other way round.
    pub(super) fn hold_the_size_of_the_mode(&self) {
        let fixed = self.record.borrow().fixed;
        if fixed.is_none() {
            return;
        }
        if fixed == Some(FixedSize::AsItReturns) && self.settled_in_normal_mode() {
            self.fix_the_size();
        }
        if self.record.borrow().limits_lifted == self.lifts_its_limits() {
            return;
        }
        self.write_size_hints(None);
        if let Err(error) = self.xcb().flush() {
            tracing::debug!(%error, "cannot set an X11 window's size hints");
        }
    }

    /// Write `WM_NORMAL_HINTS` from the limits, the resize steps and the
    /// proportion the window keeps, and the place it opens at, `position`,
    /// in device pixels at the window's scale.
    pub(super) fn write_size_hints(&self, position: Option<(i16, i16)>) {
        let lifted = self.lifts_its_limits();
        let (constraints, fixed, increments, aspect) = {
            let record = self.record.borrow();
            (
                record.constraints,
                record.fixed,
                record.resize_increments,
                record.aspect_ratio,
            )
        };
        let scale = self.scale();
        let limits = if lifted {
            SizeLimits::default()
        } else {
            let held = match fixed {
                Some(FixedSize::At(size)) => Some(size),
                Some(FixedSize::AsItReturns) | None => None,
            };
            size_limits(constraints, held, scale)
        };
        self.record.borrow_mut().limits_lifted = lifted;
        let steps = resize_steps(increments, aspect, limits.min, scale);
        let hints = WmSizeHints {
            position: position.map(|(x, y)| {
                (
                    WmSizeHintsSpecification::ProgramSpecified,
                    i32::from(x),
                    i32::from(y),
                )
            }),
            min_size: limits.min,
            max_size: limits.max,
            size_increment: steps.increment,
            base_size: steps.base,
            aspect: steps.aspect.map(|(width, height)| {
                let ratio = x11rb::properties::AspectRatio::new(width, height);
                (ratio, ratio)
            }),
            win_gravity: Some(xproto::Gravity::NORTH_WEST),
            ..WmSizeHints::default()
        };
        if let Err(error) = hints.set_normal_hints(self.xcb(), self.xid) {
            tracing::debug!(%error, "cannot set an X11 window's size hints");
        }
    }

    /// Keep the window above the others, below them, or neither
    /// (`_NET_WM_STATE_ABOVE`, `_NET_WM_STATE_BELOW`): asked of the window
    /// manager for a window it manages, written in the window's own
    /// `_NET_WM_STATE` for one not mapped yet, which the window manager reads
    /// as it maps it. The snapshot reads the level the window manager keeps.
    pub(super) fn set_level(&self, level: WindowLevel) {
        let levels = self.atoms.levels;
        if self.unmapped() {
            if let Some(atoms) = with_level(&self.own_net_wm_state(), level, &levels) {
                self.seed_state(&atoms);
            }
            return;
        }
        match level {
            WindowLevel::Normal => {
                self.send_state(StateAction::Remove, levels.above, levels.below);
            }
            WindowLevel::AlwaysOnTop => {
                self.send_state(StateAction::Remove, levels.below, 0);
                self.send_state(StateAction::Add, levels.above, 0);
            }
            WindowLevel::AlwaysOnBottom => {
                self.send_state(StateAction::Remove, levels.above, 0);
                self.send_state(StateAction::Add, levels.below, 0);
            }
        }
    }

    /// Write `atoms` as the `_NET_WM_STATE` of the window, which is not mapped
    /// yet: the window manager reads them there as it maps it, and ignores a
    /// request about a window it does not manage.
    pub(super) fn seed_state(&self, atoms: &[u32]) {
        if let Err(error) = self.xcb().change_property32(
            PropMode::REPLACE,
            self.xid,
            self.atoms.net_wm_state,
            AtomEnum::ATOM,
            atoms,
        ) {
            tracing::debug!(%error, "cannot set an X11 window's state before it is mapped");
        }
    }

    /// Ask for the user's attention, or take the request back: in the window's
    /// `WM_HINTS` (`UrgencyHint`), the mark of ICCCM, which the window takes
    /// back itself, and of the window manager as
    /// `_NET_WM_STATE_DEMANDS_ATTENTION`, the mark a panel shows, which the
    /// window manager takes back once the window is seen. It makes that mark
    /// itself for an activation it refused, so the window asks for the end of
    /// one it never asked for too.
    pub(super) fn ask_attention(&self, asks: bool) {
        self.record.borrow_mut().asks_attention = asks;
        if let Err(error) = self.xcb().change_property32(
            PropMode::REPLACE,
            self.xid,
            AtomEnum::WM_HINTS,
            AtomEnum::WM_HINTS,
            &wm_hints(asks),
        ) {
            tracing::debug!(%error, "cannot write an X11 window's hints");
        }
        let mark = self.atoms.demands_attention;
        if self.unmapped() {
            self.seed_attention(asks);
        } else if asks {
            self.send_state(StateAction::Add, mark, 0);
        } else {
            self.send_state(StateAction::Remove, mark, 0);
        }
    }

    /// Mark the window, which is not mapped yet, as one that `asks` for
    /// attention, where the window manager reads it as it maps it.
    fn seed_attention(&self, asks: bool) {
        let mark = self.atoms.demands_attention;
        let mut atoms = self.own_net_wm_state();
        atoms.retain(|atom| *atom != mark);
        atoms.extend(asks.then_some(mark));
        self.seed_state(&atoms);
    }

    /// As a hidden window is shown, before it is mapped: a window manager
    /// empties the state of one it lets go of, and may do so after the window
    /// wrote its mark. Never for a window it manages, whose state is the
    /// manager's to write.
    pub(super) fn keep_attention(&self) {
        if self.record.borrow().asks_attention {
            self.seed_attention(true);
        }
    }

    /// The user came to the window, or it is hidden: it asks for nothing more.
    /// The window manager takes back a mark of its own itself.
    pub(super) fn end_attention(&self) {
        let asked = self.record.borrow().asks_attention;
        if asked {
            self.ask_attention(false);
        }
    }

    /// Set the title in `_NET_WM_NAME` (UTF-8) and `WM_NAME`, which older
    /// window managers read, and name the window to a screen reader by it.
    pub(super) fn write_title(&self, title: &str) {
        let net_name = self.xcb().change_property8(
            PropMode::REPLACE,
            self.xid,
            self.atoms.net_wm_name,
            self.atoms.utf8_string,
            title.as_bytes(),
        );
        let name = self.xcb().change_property8(
            PropMode::REPLACE,
            self.xid,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        );
        if let Err(error) = net_name.and(name) {
            tracing::debug!(%error, "cannot set an X11 window's title");
        }
        self.facets.accessibility.title_changed(title);
    }

    /// Set `_NET_WM_ICON`, or remove it for `None`, which leaves the window
    /// manager the icon of the desktop entry the window's class names.
    pub(super) fn write_icon(&self, icon: Option<&WindowIcon>) -> Result<(), ConnectionError> {
        let icon_atom = self.atoms.net_wm_icon;
        match icon {
            Some(icon) => self.xcb().change_property32(
                PropMode::REPLACE,
                self.xid,
                icon_atom,
                AtomEnum::CARDINAL,
                &net_wm_icon(icon),
            ),
            None => self.xcb().delete_property(self.xid, icon_atom),
        }
        .map(drop)
    }

    /// Set `_MOTIF_WM_HINTS` to `decorated`.
    pub(super) fn write_decorations(&self, decorated: bool) {
        if let Err(error) = self.xcb().change_property32(
            PropMode::REPLACE,
            self.xid,
            self.atoms.motif_wm_hints,
            self.atoms.motif_wm_hints,
            &motif_hints(decorated),
        ) {
            tracing::debug!(%error, "cannot set an X11 window's decorations");
        }
    }
}
