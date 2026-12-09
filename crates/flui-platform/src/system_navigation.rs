//! System back navigation and route-location reporting for a window
//! (ADR-0255, ADR-0330 §5).
//!
//! Platforms whose shell owns a back gesture or browser history stack need two
//! facts from the window's route tree: whether the window handles a system
//! Back action right now, and which path its URL owner currently shows.
//! Android registers its `OnBackInvokedCallback` only while `handles_back` is
//! `true` so predictive Back animates an exit to the home screen at the root
//! route, and the web backend mirrors `location` into `window.history` while
//! keeping a single history sentinel armed while `handles_back` is `true`.

use std::rc::Rc;

/// What a window's route tree reports to the platform's system-navigation
/// shell after a frame or navigation edit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemNavigationState {
    /// Whether the window handles a system Back action instead of leaving it
    /// to the host shell.
    pub handles_back: bool,
    /// The route path currently shown by the window's URL owner, if it has
    /// one (`/` or `/settings`, for example).
    pub location: Option<String>,
}

impl SystemNavigationState {
    /// A window state with `handles_back` and `location`.
    #[must_use]
    pub fn new(handles_back: bool, location: Option<String>) -> Self {
        Self {
            handles_back,
            location,
        }
    }
}

/// A window's system-navigation capability: reporting whether the route tree
/// intercepts system Back and which route path it shows, and receiving system
/// Back invocations from the host shell.
///
/// Owner thread only (`!Send` / `!Sync`). Calls to [`set_state`](Self::set_state)
/// arrive deduplicated from the runtime after each frame or navigation edit.
pub trait PlatformSystemNavigation: std::any::Any {
    /// Report the window's current back-interception state and route location
    /// to the platform shell.
    fn set_state(&self, state: &SystemNavigationState);

    /// Install or clear the callback invoked on the owner thread when the
    /// platform shell delivers a system Back action (Android's
    /// `OnBackInvokedCallback` or the browser's `popstate` event).
    fn set_back_handler(&self, handler: Option<Rc<dyn Fn()>>);
}
