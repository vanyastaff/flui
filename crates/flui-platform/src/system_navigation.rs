//! System back navigation and route-location reporting for a window
//! (ADR-0255, ADR-0330 §5, ADR-0546, ADR-0547).
//!
//! Platforms whose shell owns a back gesture or browser history stack need two
//! facts from the window's route tree: whether the window handles a system
//! Back action right now, and which path its URL owner currently shows.
//! Android registers its `OnBackInvokedCallback` only while `handles_back` is
//! `true` so predictive Back animates an exit to the home screen at the root
//! route, and the web backend mirrors `stack` / `location` into
//! `window.history` (multi-entry for routers, single-entry sentinel for home
//! apps). Incoming system Back actions arrive through
//! [`WindowHandler::back_requested`](crate::WindowHandler::back_requested),
//! browser history traversals through
//! [`WindowHandler::location_requested`](crate::WindowHandler::location_requested),
//! and live predictive-back gesture updates through
//! [`WindowHandler::back_gesture`](crate::WindowHandler::back_gesture).

/// Screen edge where a platform predictive-back gesture originated (Android 14+
/// `BackEvent.EDGE_LEFT` / `BackEvent.EDGE_RIGHT`, ADR-0547).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackGestureEdge {
    /// Gesture started from the left edge of the screen.
    Left,
    /// Gesture started from the right edge of the screen.
    Right,
}

/// Live predictive-back gesture update delivered by the platform shell
/// (Android 14+ `OnBackAnimationCallback`, ADR-0547).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum BackGestureEvent {
    /// The user started a predictive-back swipe from `edge` at `(touch_x, touch_y)`.
    Started {
        /// Screen edge where the swipe began.
        edge: BackGestureEdge,
        /// Initial touch X coordinate in logical pixels, from the screen or the window as the system counts.
        touch_x: f32,
        /// Initial touch Y coordinate in logical pixels, as `touch_x`.
        touch_y: f32,
    },
    /// The swipe moved to normalized `progress` in `0.0..=1.0`.
    Progressed {
        /// Normalized gesture progress (`0.0` at start, `1.0` fully swiped).
        progress: f32,
        /// Screen edge where the swipe began.
        edge: BackGestureEdge,
        /// Current touch X coordinate in logical pixels, from the screen or the window as the system counts.
        touch_x: f32,
        /// Current touch Y coordinate in logical pixels, as `touch_x`.
        touch_y: f32,
    },
    /// The user released past the commit threshold to complete the back pop.
    Committed,
    /// The user cancelled the swipe and returned to the current screen.
    Cancelled,
}

/// What a window's route tree reports to the platform's system-navigation
/// shell after a frame or navigation edit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct SystemNavigationState {
    /// Whether the window handles a system Back action instead of leaving it
    /// to the host shell.
    pub handles_back: bool,
    /// The route path currently shown by the window's URL owner, if it has
    /// one (`/` or `/settings`, for example).
    pub location: Option<String>,
    /// Printed paths of the active flat route stack, bottom to top (ADR-0546).
    /// Empty for home apps without a `Router` or when the router is vacant.
    pub stack: Vec<String>,
}

impl SystemNavigationState {
    /// A window state with `handles_back` and `location` and no flat stack
    /// (single-entry sentinel mode on the web).
    #[must_use]
    pub fn new(handles_back: bool, location: Option<String>) -> Self {
        Self {
            handles_back,
            location,
            stack: Vec::new(),
        }
    }

    /// A window state carrying `handles_back`, `location`, and the active flat
    /// route `stack` bottom to top (multi-entry browser history on the web,
    /// ADR-0546).
    #[must_use]
    pub fn with_stack(handles_back: bool, location: Option<String>, stack: Vec<String>) -> Self {
        Self {
            handles_back,
            location,
            stack,
        }
    }
}

/// A window's system-navigation capability: reporting whether the route tree
/// intercepts system Back and which route path it shows.
///
/// Owner thread only (`!Send` / `!Sync`). Calls to [`set_state`](Self::set_state)
/// arrive deduplicated from the runtime after each frame, input or navigation
/// edit; incoming Back requests arrive on the window's
/// [`WindowHandler::back_requested`](crate::WindowHandler::back_requested)
/// (ADR-0254 §4).
pub trait PlatformSystemNavigation: std::any::Any {
    /// Report the window's current back-interception state and route location
    /// to the platform shell.
    fn set_state(&self, state: &SystemNavigationState);
}
