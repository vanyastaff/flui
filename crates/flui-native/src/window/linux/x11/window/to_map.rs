//! What an X11 window not mapped now is mapped with: the mode and the level
//! its `_NET_WM_STATE` names, and the place of its normal mode.
//!
//! While a window is mapped the window manager keeps its `_NET_WM_STATE`; it
//! empties the property as it lets go of a window that withdraws (EWMH), and
//! places the window anew as it maps it. So a window that hides keeps both
//! here, an unmapped window's commands change them here, and it asks for
//! them again as it is shown.

use std::time::Instant;

use flui_platform::{WindowLevel, WindowMode};
use x11rb::protocol::xproto::{self, AtomEnum, ConfigureWindowAux, ConnectionExt as _, PropMode};
use x11rb::wrapper::ConnectionExt as _;

use super::super::mode::{NetWmState, with_level, with_mode};
use super::super::placement::x11_coordinates;
use super::{PROPERTY_READ_LENGTH, StateAction, X11Window};
use crate::window::desktop::DisplayFrame;

/// What the window is mapped with, meant while it is not mapped.
#[derive(Debug, Default)]
pub(super) struct ToMap {
    /// The atoms of its mode, its level and its mark for attention.
    pub(super) state: Vec<xproto::Atom>,
    /// The window has a place of its own, the one it was hidden or asked for
    /// at, which the window manager is not to choose.
    pub(super) placed: bool,
    /// The window was mapped before: the window manager may still be letting
    /// go of it, and empty its state after the window wrote it.
    was_mapped: bool,
    /// The server was asked to map the window and has not said that it did.
    on_its_way: bool,
}

impl ToMap {
    /// A window that opens, at a place of its own or not.
    pub(super) fn opening(placed: bool) -> Self {
        Self {
            placed,
            ..Self::default()
        }
    }

    /// The server was asked to map the window and has not said that it did.
    pub(super) fn is_on_its_way(&self) -> bool {
        self.on_its_way
    }
}

impl X11Window {
    /// The mapped window is about to withdraw: keep the mode and the level it
    /// has, or asked for and waits for, and its place.
    pub(super) fn keep_what_it_is_mapped_with(&self) {
        {
            // Hidden again before the server mapped it: what it was to be
            // mapped with stands, and the property is not the window's yet.
            let to_map = &mut self.record.borrow_mut().to_map;
            if std::mem::take(&mut to_map.on_its_way) {
                to_map.was_mapped = true;
                return;
            }
        }
        let (states, levels) = (self.atoms.states, self.atoms.levels);
        let mut kept = self.managed_net_wm_state();
        kept.retain(|atom| {
            [
                states.maximized_horz,
                states.maximized_vert,
                states.fullscreen,
                levels.above,
                levels.below,
            ]
            .contains(atom)
        });
        let asked = self.cell.mode_in_flight(Instant::now());
        if let Some(mode) = asked.filter(|mode| *mode != WindowMode::Minimized) {
            kept = with_mode(&kept, mode, &states).unwrap_or(kept);
        }
        if let Some(level) = self.record.borrow().level_asked {
            kept = with_level(&kept, level, &levels).unwrap_or(kept);
        }
        // Nothing answers a window no window manager manages.
        self.end_mode_wait();
        self.record.borrow_mut().to_map = ToMap {
            state: kept,
            placed: true,
            was_mapped: true,
            on_its_way: false,
        };
    }

    /// The atoms the window manager keeps in the window's `_NET_WM_STATE`
    /// now; none where they cannot be read.
    fn managed_net_wm_state(&self) -> Vec<xproto::Atom> {
        self.xcb()
            .get_property(
                false,
                self.xid,
                self.atoms.net_wm_state,
                AtomEnum::ATOM,
                0,
                PROPERTY_READ_LENGTH,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| Some(reply.value32()?.collect()))
            .unwrap_or_default()
    }

    /// Map the window in `mode`, where the window manager supports it: it
    /// reads the mode in `_NET_WM_STATE` as it maps the window, and ignores a
    /// request about a window it does not manage.
    pub(super) fn map_in_mode(&self, mode: WindowMode) {
        let support = self.support();
        let supported = match mode {
            WindowMode::Maximized => support.maximizes,
            WindowMode::Fullscreen => support.fullscreen,
            _ => true,
        };
        if supported {
            self.map_with(|state| with_mode(state, mode, &self.atoms.states));
        }
    }

    /// Map the window at `level`.
    pub(super) fn map_at_level(&self, level: WindowLevel) {
        self.map_with(|state| with_level(state, level, &self.atoms.levels));
    }

    /// Map the window with its mark for attention, or without it.
    pub(super) fn map_with_attention(&self, asks: bool) {
        let mark = self.atoms.demands_attention;
        self.map_with(|state| {
            (state.contains(&mark) != asks).then(|| {
                let others = state.iter().copied().filter(|atom| *atom != mark);
                others.chain(asks.then_some(mark)).collect()
            })
        });
    }

    /// Change the state the window is mapped with to what `changed` makes of
    /// it, and its `_NET_WM_STATE` with it; `None` leaves both.
    fn map_with(&self, changed: impl FnOnce(&[xproto::Atom]) -> Option<Vec<xproto::Atom>>) {
        let state = changed(&self.record.borrow().to_map.state);
        if let Some(state) = state {
            self.record.borrow_mut().to_map.state = state;
            self.write_the_state_to_map();
        }
    }

    /// Write the state the window is mapped with to its `_NET_WM_STATE`. A
    /// window with a place of its own takes its mode once it is mapped
    /// instead: Mutter, Xfwm and IceWM return a window they map maximized or
    /// full screen to a size or a place off by its frame, or to the screen's.
    pub(super) fn write_the_state_to_map(&self) {
        let written: Vec<xproto::Atom> = {
            let to_map = &self.record.borrow().to_map;
            let state = to_map.state.iter().copied();
            state
                .filter(|atom| !to_map.placed || !self.is_of_the_mode(*atom))
                .collect()
        };
        let written = self.xcb().change_property32(
            PropMode::REPLACE,
            self.xid,
            self.atoms.net_wm_state,
            AtomEnum::ATOM,
            &written,
        );
        if let Err(error) = written {
            tracing::debug!(%error, "cannot set an X11 window's state before it is mapped");
        }
    }

    /// The window is mapped next: write what a window manager emptied as it
    /// let go of the window, and put the window where it is to be in normal
    /// mode, the place one that opens in another mode returns to.
    pub(super) fn before_it_is_mapped(&self) {
        let (placed, was_mapped, mode) = {
            let record = self.record.borrow();
            (record.to_map.placed, record.to_map.was_mapped, record.mode)
        };
        if was_mapped || placed {
            self.write_the_state_to_map();
        }
        self.it_is_on_its_way();
        if !placed {
            return;
        }
        let normal = self.record.borrow().normal.geometry();
        let place = normal.and_then(|normal| {
            let at = normal.position()?;
            let displays = self.display_snapshot()?;
            x11_coordinates(DisplayFrame::find(&displays, at.display())?, at.at())
        });
        let mut configured = ConfigureWindowAux::new();
        if let Some((x, y)) = place {
            configured = configured.x(i32::from(x)).y(i32::from(y));
            // A window manager places a window whose hints name no position.
            self.write_size_hints(Some((x, y)));
        }
        // One that was hidden in another mode has the size of that mode.
        if normal.is_some() && (was_mapped || mode != WindowMode::Normal) {
            let content = self.normal_content();
            configured = configured
                .width(content.width.cast_unsigned())
                .height(content.height.cast_unsigned());
        }
        if let Err(error) = self.xcb().configure_window(self.xid, &configured) {
            tracing::debug!(%error, "cannot place an X11 window before it is mapped");
        }
    }

    /// The server is asked to map the window: until it says that it did, the
    /// window is in what it is mapped with, which a command changes too.
    pub(super) fn it_is_on_its_way(&self) {
        self.record.borrow_mut().to_map.on_its_way = true;
    }

    /// The window was asked for `mode` after the server was asked to map it
    /// and before it was: what it is mapped with follows.
    pub(super) fn is_mapped_in_mode_instead(&self, mode: WindowMode) {
        let mut record = self.record.borrow_mut();
        if record.to_map.on_its_way && mode != WindowMode::Minimized {
            let state = with_mode(&record.to_map.state, mode, &self.atoms.states);
            if let Some(state) = state {
                record.to_map.state = state;
            }
        }
    }

    /// The window was asked for `level` in the same time.
    pub(super) fn is_mapped_at_level_instead(&self, level: WindowLevel) {
        let mut record = self.record.borrow_mut();
        record.level_asked = Some(level);
        if record.to_map.on_its_way
            && let Some(state) = with_level(&record.to_map.state, level, &self.atoms.levels)
        {
            record.to_map.state = state;
        }
    }

    /// The window asks for attention, or no more, in the same time.
    pub(super) fn is_mapped_with_attention_instead(&self, asks: bool) {
        let mark = self.atoms.demands_attention;
        let to_map = &mut self.record.borrow_mut().to_map;
        if to_map.on_its_way {
            to_map.state.retain(|atom| *atom != mark);
            to_map.state.extend(asks.then_some(mark));
        }
    }

    fn is_of_the_mode(&self, atom: xproto::Atom) -> bool {
        let states = self.atoms.states;
        [
            states.maximized_horz,
            states.maximized_vert,
            states.fullscreen,
        ]
        .contains(&atom)
    }

    /// The server mapped the window, so its window manager manages it: ask for
    /// the state it is mapped with, all of it. A window manager still letting
    /// go of the window as it was shown empties the state the window wrote,
    /// and one that has the state does nothing; the property says neither yet.
    /// The mode comes last: Xfwm raises no full-screen window to a level.
    pub(super) fn once_it_is_mapped(&self) {
        let ToMap { mut state, .. } = std::mem::take(&mut self.record.borrow_mut().to_map);
        state.sort_by_key(|atom| self.is_of_the_mode(*atom));
        // The window manager's own properties say the mode from here on, and
        // may pass through others first.
        let of = NetWmState::from_atoms(&state, &self.atoms.states);
        let asked = self.cell.mode_in_flight(Instant::now());
        if asked != Some(WindowMode::Minimized) {
            if of.fullscreen {
                self.expect_mode(WindowMode::Fullscreen);
            } else if of.maximized_horz {
                self.expect_mode(WindowMode::Maximized);
            }
        }
        let (horz, vert) = (
            self.atoms.states.maximized_horz,
            self.atoms.states.maximized_vert,
        );
        for atom in state {
            // Both axes are one request, and the window one mode.
            if atom != vert {
                let second = if atom == horz { vert } else { 0 };
                self.send_state(StateAction::Add, atom, second);
            }
        }
    }
}
