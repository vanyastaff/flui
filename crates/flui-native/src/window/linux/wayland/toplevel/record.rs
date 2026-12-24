//! What the compositor said of a window, recorded by the dispatch of its objects
//! until the owner looks.

use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::sync::CrossThreadMutex;

use web_time::Instant;

use crate::owner::linux::wayland::OutputName;
use crate::window::linux::wayland::activation::Tokens;
use crate::window::linux::wayland::configure::{GeometryConfigure, ToplevelStates, WmCapabilities};
use crate::window::linux::wayland::decoration::FrameDrawer;
use crate::window::linux::wayland::frame::{Callbacks, ConfigureCommit};
use crate::window::linux::wayland::presented;
use crate::window::linux::wayland::scale::ToldScale;

/// What the compositor said of one window since the owner last looked,
/// recorded by the dispatch of the window's objects on the owner's queue,
/// and what other threads asked of it. The user data of every object of
/// the window, so it is `Send + Sync`; nothing here runs a handler.
pub(crate) struct ToplevelRecord {
    pub(super) protocol: CrossThreadMutex<Told>,
    /// A frame was asked for.
    pub(super) redraw: AtomicBool,
    /// The frame callback that is out, if any: the compositor has not
    /// shown the last frame yet, and the next waits for it, for its grace
    /// at most, which grows while callbacks go unanswered
    /// (`frame::Callbacks`).
    pub(super) callbacks: CrossThreadMutex<Callbacks>,
    /// Where the newest configure is on its way to the commit that
    /// applies it: the owner holds and acknowledges it, the present on the
    /// raster thread commits it ([`ConfigureCommit`]).
    pub(super) configure_commit: CrossThreadMutex<ConfigureCommit>,
    /// The presentation feedbacks the surface asked for, until the
    /// compositor answers each or the window forgets it.
    pub(super) feedbacks: CrossThreadMutex<presented::CommitFeedbacks>,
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
pub(super) struct Told {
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

/// The record's frame-callback seam, which the window's settle, its
/// present and the callback's `done` each call in one line: the window
/// that keeps giving its callbacks up waits longer for each, and an older
/// callback's answer releases no newer one. Red-check: drop the give-up
/// from `deliver_frame` and the second callback waits the first grace;
/// answer every ticket in `callback_done` and the older answer releases
/// the newer callback.
#[cfg(test)]
mod record_tests {
    use std::time::Duration;

    use super::{Instant, ToplevelRecord};
    use crate::owner::frame_hold::{HOLD_GRACE, grace};

    #[test]
    fn the_record_backs_off_unanswered_callbacks_and_matches_answers_by_ticket() {
        let record = ToplevelRecord::new();
        let start = Instant::now();
        let first = record.arm_callback(start).expect("nothing out");
        record.deliver_frame(start + HOLD_GRACE);
        let second_at = start + HOLD_GRACE;
        let second = record
            .arm_callback(second_at)
            .expect("the first was given up");
        assert_eq!(
            record.callbacks.lock().gives_up_at(),
            Some(second_at + grace(1)),
            "a callback armed after one given up waits twice the grace"
        );
        record.callback_done(first, None);
        assert!(
            record
                .arm_callback(second_at + Duration::from_millis(1))
                .is_none(),
            "the older answer leaves the newer callback out"
        );
        record.callback_done(second, None);
        assert!(
            record.arm_callback(second_at).is_some(),
            "its own answer releases it"
        );
        assert_eq!(
            record.callbacks.lock().gives_up_at(),
            Some(second_at + HOLD_GRACE),
            "an answered window is paced again from the first grace"
        );
    }
}

/// A configure, complete with its serial.
#[derive(Debug, Clone, Copy)]
pub(super) struct Configure {
    pub(super) serial: u32,
    /// What it gives the window geometry, with the bounds the compositor
    /// recommended before it as `Told` holds them.
    pub(super) geometry: GeometryConfigure,
}

impl ToplevelRecord {
    pub(super) fn new() -> Self {
        Self {
            protocol: CrossThreadMutex::new(Told::default()),
            redraw: AtomicBool::new(false),
            callbacks: CrossThreadMutex::default(),
            configure_commit: CrossThreadMutex::default(),
            feedbacks: CrossThreadMutex::default(),
            close_granted: AtomicBool::new(false),
            tokens: CrossThreadMutex::new(Tokens::default()),
            frame_shown: AtomicBool::new(false),
            #[cfg(any(test, feature = "testing"))]
            tokens_counted: CrossThreadMutex::new((0, 0)),
            #[cfg(any(test, feature = "testing"))]
            suspended_by_test: AtomicBool::new(false),
        }
    }

    /// A present at `now` arms the frame callback its commit carries: the
    /// ticket the callback holds, or `None` while the window still waits
    /// on the callback out ([`Callbacks::arm`]).
    pub(super) fn arm_callback(&self, now: Instant) -> Option<u64> {
        self.callbacks.lock().arm(now)
    }

    /// The window delivers the frame it was asked for at `now`: the frame
    /// is no longer asked for, and a callback out past its grace is given
    /// up, so the next one waits longer ([`Callbacks::deliver`]).
    pub(super) fn deliver_frame(&self, now: Instant) {
        self.redraw.store(false, Ordering::Release);
        self.callbacks.lock().deliver(now);
    }

    /// The compositor answered the callback armed with `ticket`: the
    /// backoff ends and the callback out is released if it is that one or
    /// an older one ([`Callbacks::answered`]); the feedbacks asked up to
    /// `confirms` are committed, and the window has been shown.
    pub(super) fn callback_done(&self, ticket: u64, confirms: Option<u64>) {
        self.callbacks.lock().answered(ticket);
        if let Some(through) = confirms {
            self.feedbacks.lock().confirm(through);
        }
        self.frame_shown.store(true, Ordering::Release);
    }

    /// What the owner carries out now: the configure and the close
    /// request are taken, the rest is read.
    pub(super) fn take(&self) -> Told {
        let mut told = self.protocol.lock();
        let taken = told.clone();
        told.configure = None;
        told.close_requested = false;
        told.frame_answered = false;
        taken
    }
}
