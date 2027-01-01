//! What the compositor said of a window, recorded by the dispatch of its objects
//! until the owner looks.

use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::sync::CrossThreadMutex;

use web_time::Instant;

use crate::owner::frame_asked::FrameAsked;
use crate::owner::frame_hold::{FrameHold, FrameStart};
use crate::owner::linux::wayland::OutputName;
use crate::window::linux::wayland::activation::Tokens;
use crate::window::linux::wayland::commits::{Callback, Commits};
use crate::window::linux::wayland::configure::{GeometryConfigure, ToplevelStates, WmCapabilities};
use crate::window::linux::wayland::decoration::FrameDrawer;
use crate::window::linux::wayland::frame::ConfigureCommit;
use crate::window::linux::wayland::scale::ToldScale;

/// What the compositor said of one window since the owner last looked,
/// recorded by the dispatch of the window's objects on the owner's queue,
/// and what other threads asked of it. The user data of every object of
/// the window, so it is `Send + Sync`; nothing here runs a handler.
pub(crate) struct ToplevelRecord {
    pub(super) protocol: CrossThreadMutex<CompositorState>,
    /// Whether the window's next frame is asked for, and since when.
    pub(super) asked: FrameAsked,
    /// What the surface committed, and when that lets the next frame start.
    pub(super) commits: CrossThreadMutex<Commits>,
    /// Where the newest configure is on its way to the commit that
    /// applies it: the owner holds and acknowledges it, the present on the
    /// raster thread commits it ([`ConfigureCommit`]).
    pub(super) configure_commit: CrossThreadMutex<ConfigureCommit>,

    /// The handler granted a close request it was asked after the fact.
    pub(super) close_granted: AtomicBool,
    /// The activation tokens the compositor and the launcher gave the
    /// window, which it has not handed back yet.
    pub(super) tokens: CrossThreadMutex<Tokens>,
    /// The compositor answered a frame callback: it has shown the window
    /// at least once, so the window can be activated.
    pub(super) frame_shown: AtomicBool,
    /// How many activation tokens came, and how many the window handed
    /// back, for a test (`testing::wayland::compositor_report`).
    #[cfg(any(test, feature = "testing"))]
    pub(super) tokens_counted: CrossThreadMutex<(u32, u32)>,
    /// A test has every configure carry `suspended`, as a compositor of
    /// xdg-shell version 6 would (`testing::wayland::suspend`).
    #[cfg(any(test, feature = "testing"))]
    pub(super) suspended_by_test: AtomicBool,
}

/// What the compositor told the window.
#[derive(Debug, Clone, Default)]
pub(super) struct CompositorState {
    /// The toplevel's configure, waiting for its `xdg_surface.configure`.
    pub(super) toplevel: Option<(i32, i32, ToplevelStates)>,
    /// The size the last toplevel configure gave, `0` where it left
    /// the size to the window.
    pub(super) size: (i32, i32),
    /// The states of the last toplevel configure.
    pub(super) states: ToplevelStates,
    /// The last `configure_bounds`, `0` on an axis the compositor knows
    /// no bound for, as before it sends any.
    pub(super) bounds: (i32, i32),
    /// The last toplevel configure's states as the protocol sent them,
    /// before they were decoded.
    #[cfg(any(test, feature = "testing"))]
    pub(super) raw_states: Vec<u8>,
    /// How many `xdg_surface.configure` events came.
    #[cfg(any(test, feature = "testing"))]
    pub(super) configures: u32,
    /// A complete configure, waiting to be acknowledged.
    pub(super) configure: Option<Configure>,
    /// The compositor asked the window to close.
    pub(super) close_requested: bool,
    /// The outputs the surface is on, in the order entered.
    pub(super) outputs: Vec<OutputName>,
    /// What the compositor did with the role the window has now.
    pub(super) stage: Stage,
    /// The buffer scale the compositor prefers for the surface: the last
    /// one that was a ratio a screen can have (the hosts' one rule, at the
    /// event; a refused one leaves it).
    pub(super) preferred_scale: ToldScale<i32>,
    /// The fractional scale the compositor prefers, as a numerator over
    /// 120, held the same way.
    pub(super) fractional_scale: ToldScale<u32>,
    /// Who draws the frame, as the compositor last said.
    pub(super) frame: Option<FrameDrawer>,
    /// The compositor answered the window's last frame request since the
    /// owner last looked: with a frame mode, or with a configure that
    /// carried none, which leaves the mode as it was (wlroots sends no
    /// mode it already sent).
    pub(super) frame_answered: bool,
    /// The window asked for a frame mode and the compositor has not
    /// answered yet.
    pub(super) frame_asked: bool,
    /// The last frame mode as the protocol sent it.
    #[cfg(any(test, feature = "testing"))]
    pub(super) raw_frame_mode: Option<u32>,
    /// What the compositor lets the toplevel do.
    pub(super) wm: Option<WmCapabilities>,
}

/// What the compositor did with the window's role.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Stage {
    /// Nothing yet. An `enter` that arrives now is from before the window hid: the
    /// surface outlives its role, and what was sent of it is still read.
    #[default]
    Unanswered,
    /// It answered with a configure.
    Configured,
    /// The surface entered an output after that, which only a mapped one does.
    /// `CompositorState::outputs` does not say so: a compositor (sway) may send no `leave` for a
    /// surface that is hidden, and no second `enter` for one shown again.
    Entered,
}

impl CompositorState {
    /// The surface entered `output`.
    pub(super) fn entered(&mut self, output: Option<OutputName>) {
        if self.stage == Stage::Configured {
            self.stage = Stage::Entered;
        }
        if let Some(output) = output {
            // Told again after the window hid, with no `leave` between: it is the
            // last one entered all the same.
            self.outputs.retain(|entered| *entered != output);
            self.outputs.push(output);
        }
    }

    /// The compositor sent the role a configure.
    pub(super) fn configured(&mut self) {
        if self.stage == Stage::Unanswered {
            self.stage = Stage::Configured;
        }
    }

    /// The window asks for a frame mode: what the compositor said before
    /// answers the request before this one.
    pub(super) const fn request_frame_mode(&mut self) {
        self.frame_answered = false;
        self.frame_asked = true;
    }
}

/// A configure, complete with its serial.
#[derive(Debug, Clone, Copy)]
pub(super) struct Configure {
    pub(super) serial: u32,
    /// What it gives the window geometry, with the bounds the compositor
    /// recommended before it as `CompositorState` holds them.
    pub(super) geometry: GeometryConfigure,
}

impl ToplevelRecord {
    pub(super) fn new() -> Self {
        Self {
            protocol: CrossThreadMutex::new(CompositorState::default()),
            asked: FrameAsked::default(),
            commits: CrossThreadMutex::default(),
            configure_commit: CrossThreadMutex::default(),
            close_granted: AtomicBool::new(false),
            tokens: CrossThreadMutex::new(Tokens::default()),
            frame_shown: AtomicBool::new(false),
            #[cfg(any(test, feature = "testing"))]
            tokens_counted: CrossThreadMutex::new((0, 0)),
            #[cfg(any(test, feature = "testing"))]
            suspended_by_test: AtomicBool::new(false),
        }
    }

    /// What holds back the window's next frame at `now`, or would if it were asked for, where
    /// the compositor `shows` the window or not ([`Commits::hold`]).
    pub(super) fn frame_hold(&self, shows: bool, now: Instant) -> FrameHold {
        let wanted = self.asked.since();
        self.commits.lock().hold(shows, wanted, now)
    }

    /// The window starts the frame it was asked for at `now`, on a machine that `saves` energy
    /// or not.
    pub(super) fn start_frame(&self, saves: bool, now: Instant) -> FrameStart {
        self.asked.take();
        self.commits.lock().start_frame(saves, now)
    }

    /// The compositor answered the frame `callback` of a commit: it has shown the window, unless
    /// that commit is from before the window hid.
    pub(super) fn callback_done(&self, callback: Callback) {
        if self.commits.lock().taken(callback, Instant::now()) {
            self.frame_shown.store(true, Ordering::Release);
        }
    }

    /// The window lost its role: no configure of the old one is acknowledged, and nothing it
    /// committed is waited for. What the compositor said of the surface itself (its outputs, its
    /// scale) and of what it lets a window do stands.
    pub(super) fn unmapped(&self) {
        {
            let mut told = self.protocol.lock();
            told.toplevel = None;
            told.configure = None;
            told.states = ToplevelStates::default();
            told.stage = Stage::Unanswered;
        }
        *self.configure_commit.lock() = ConfigureCommit::default();
        self.commits.lock().unmapped();
        self.frame_shown.store(false, Ordering::Release);
    }

    /// What the owner carries out now: the configure and the close
    /// request are taken, the rest is read.
    pub(super) fn take(&self) -> CompositorState {
        let mut told = self.protocol.lock();
        let taken = told.clone();
        told.configure = None;
        told.close_requested = false;
        told.frame_answered = false;
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::{Stage, ToplevelRecord};

    /// The compositor tells of the surface's outputs, and the surface outlives its
    /// role: an `enter` sent before the window hid does not say that the role it has
    /// now is mapped.
    #[test]
    fn an_enter_from_before_the_window_hid_does_not_map_the_next_role() {
        let record = ToplevelRecord::new();
        let stage = || record.protocol.lock().stage;
        record.protocol.lock().configured();
        record.unmapped();
        record.protocol.lock().entered(None);
        record.protocol.lock().configured();
        assert_eq!(stage(), Stage::Configured);
        record.protocol.lock().entered(None);
        assert_eq!(stage(), Stage::Entered);
        record.protocol.lock().configured();
        assert_eq!(stage(), Stage::Entered, "a later size changes nothing");
    }
}
