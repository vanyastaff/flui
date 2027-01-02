//! The host's accepted display snapshot, and the windows that follow it
//! (ADR-0236).
//!
//! The platform samples; the host commits the snapshot it accepted *before*
//! anyone is told, then derives, for every live window, which display that
//! window is on and what that display's refresh period is, and delivers the
//! result to the window's presentation as an ordinary window observation. The
//! presentation compares it with the value it holds and acts only on a real
//! difference, so the host may deliver its derivation after every sample
//! without waking windows whose display did not change. A window whose
//! delivery failed part-way keeps the previous value and receives the same
//! derivation again on the next sample.

use std::cell::RefCell;
use std::rc::Rc;

use flui_platform::PlatformWindow;
use flui_platform::{DisplayColor, DisplaySnapshot, FrameRateHint};
use flui_runtime::frame_rate_demand::FrameRateDemand;
use flui_runtime::owner::DisplayUpdate;

use super::owner_dispatch::PresentationDispatcher;

/// A window whose display the host keeps current.
struct FollowedWindow {
    dispatcher: PresentationDispatcher,
    /// Weak: the window's own callback table holds the hint that reaches the
    /// host, so a strong reference here would keep a closed window alive.
    window: std::rc::Weak<dyn PlatformWindow>,
    /// The refresh rate the runtime last asked for on this window's behalf.
    demand: FrameRateDemand,
}

#[derive(Default)]
struct DisplayState {
    accepted: Option<DisplaySnapshot>,
    windows: Vec<FollowedWindow>,
    /// The message of the last failed sample, so a source that fails on every
    /// owner turn is reported once, not once per turn.
    last_failure: Option<String>,
}

/// Accepted display state of one installed host incarnation.
#[derive(Default)]
pub(super) struct DisplayHost {
    state: RefCell<DisplayState>,
}

impl DisplayHost {
    /// Commit `snapshot` as the host's view of the displays. Nothing is
    /// delivered here: the caller notifies windows after this returns.
    pub(super) fn accept(&self, snapshot: DisplaySnapshot) {
        let mut state = self.state.borrow_mut();
        state.accepted = Some(snapshot);
        state.last_failure = None;
    }

    /// The snapshot the host last accepted.
    pub(super) fn snapshot(&self) -> Option<DisplaySnapshot> {
        self.state.borrow().accepted.clone()
    }

    /// Record a failed sample. Returns whether this failure differs from the
    /// previous one and so deserves a diagnostic; the accepted snapshot stays.
    pub(super) fn note_failure(&self, message: String) -> bool {
        let mut state = self.state.borrow_mut();
        let new = state.last_failure.as_deref() != Some(message.as_str());
        state.last_failure = Some(message);
        new
    }

    /// Follow `window` from now on.
    pub(super) fn follow(
        &self,
        dispatcher: PresentationDispatcher,
        window: &Rc<dyn PlatformWindow>,
    ) {
        self.state.borrow_mut().windows.push(FollowedWindow {
            dispatcher,
            window: Rc::downgrade(window),
            demand: FrameRateDemand::Idle,
        });
    }

    /// The open windows, each with its presentation, in the order they opened.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(super) fn followed_windows(
        &self,
    ) -> Vec<(flui_foundation::PresentationAddress, Rc<dyn PlatformWindow>)> {
        (self.state.borrow().windows.iter())
            .filter_map(|followed_window| {
                Some((
                    followed_window.dispatcher.address,
                    followed_window.window.upgrade()?,
                ))
            })
            .collect()
    }

    /// The runtime's demand for the refresh rate changed: remember it and
    /// pass it to the window of `address`. A presentation nobody follows has
    /// no window to ask.
    pub(super) fn set_frame_rate_demand(
        &self,
        address: flui_foundation::PresentationAddress,
        demand: FrameRateDemand,
    ) {
        let window = {
            let mut state = self.state.borrow_mut();
            let Some(followed_window) = state
                .windows
                .iter_mut()
                .find(|followed_window| followed_window.dispatcher.address == address)
            else {
                return;
            };
            followed_window.demand = demand;
            followed_window.window.upgrade()
        };
        // The window answers outside any host borrow: it is platform code.
        if let Some(window) = window {
            request_rate(window.as_ref(), demand);
        }
    }

    /// Send the window of `address` the demand it holds again, after its native
    /// surface was replaced and the request that rode on the old one is gone.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn reapply_frame_rate(&self, address: flui_foundation::PresentationAddress) {
        let (window, demand) = {
            let state = self.state.borrow();
            let Some(followed_window) = state
                .windows
                .iter()
                .find(|followed_window| followed_window.dispatcher.address == address)
            else {
                return;
            };
            (followed_window.window.upgrade(), followed_window.demand)
        };
        if let Some(window) = window {
            request_rate(window.as_ref(), demand);
        }
    }

    /// Stop following the window of `address`.
    pub(super) fn unfollow(&self, address: flui_foundation::PresentationAddress) {
        self.state
            .borrow_mut()
            .windows
            .retain(|followed_window| followed_window.dispatcher.address != address);
    }

    /// The colour profile of the display `window` is on, by the accepted
    /// snapshot: what the window's surface is configured for (ADR-0256).
    /// `None` before the first sample, and as [`color_on`] answers.
    pub(super) fn color_of(&self, window: &dyn PlatformWindow) -> Option<DisplayColor> {
        color_on(&self.snapshot()?, window)
    }

    /// What `window` is on according to the accepted snapshot; unknown before
    /// the first sample, for a window naming no display, and for one the
    /// snapshot does not hold.
    pub(super) fn derive(&self, window: &dyn PlatformWindow) -> DisplayUpdate {
        let snapshot = self.snapshot();
        // The window answers outside any host borrow: it is platform code.
        let id = window.state().display;
        DisplayUpdate::new(snapshot.and_then(|snapshot| snapshot.window_display(id)))
    }

    /// The derived display of every live followed window. Windows that are gone
    /// are forgotten.
    pub(super) fn updates(&self) -> Vec<(PresentationDispatcher, DisplayUpdate)> {
        let live: Vec<(PresentationDispatcher, Rc<dyn PlatformWindow>)> = {
            let mut state = self.state.borrow_mut();
            state
                .windows
                .retain(|followed_window| followed_window.window.strong_count() > 0);
            state
                .windows
                .iter()
                .filter_map(|followed_window| {
                    Some((
                        followed_window.dispatcher,
                        followed_window.window.upgrade()?,
                    ))
                })
                .collect()
        };
        live.into_iter()
            .map(|(dispatcher, window)| (dispatcher, self.derive(window.as_ref())))
            .collect()
    }
}

/// The colour `snapshot` gives the display `window` is on: `None` for a window
/// naming no display or one the snapshot does not hold, and where the platform
/// reports no colour for the display (the renderer then reads what the surface
/// reports).
pub(in crate::app) fn color_on(
    snapshot: &DisplaySnapshot,
    window: &dyn PlatformWindow,
) -> Option<DisplayColor> {
    // The window answers before the snapshot is searched: it is platform code.
    let id = window.state().display?;
    snapshot.get(id)?.color.ok()
}

/// Ask `window` for the rate `demand` names. A window whose capabilities
/// leave the hint `Unavailable` refuses it: the system then picks the rate,
/// as it would for no request, and the demand is kept for a surface that
/// takes one.
fn request_rate(window: &dyn PlatformWindow, demand: FrameRateDemand) {
    if let Err(refused) = window.set_frame_rate_hint(hint_for(demand)) {
        tracing::trace!(%refused, ?demand, "the window takes no refresh-rate request");
    }
}

/// The window request for a runtime demand.
fn hint_for(demand: FrameRateDemand) -> FrameRateHint {
    match demand {
        FrameRateDemand::Active => FrameRateHint::High,
        // The demand enum grows; an unknown one leaves the rate to the system.
        FrameRateDemand::Idle | _ => FrameRateHint::Default,
    }
}
