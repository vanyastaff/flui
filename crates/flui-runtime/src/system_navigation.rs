//! Reporting a presentation's system-Back readiness and route location to its
//! window (ADR-0255, ADR-0330 §5).
//!
//! After each frame build and after each navigation edit or system-Back turn,
//! the presentation inspects its [`UrlOwnerSlot`] and sends a
//! [`SystemNavigationState`] to [`PlatformWindow::system_navigation`] only when
//! `handles_back` or `location` changed since the last delivery.

use std::cell::RefCell;

use flui_foundation::panic::catch;
use flui_platform::{PlatformWindow, SystemNavigationState};
use flui_view::__runtime::UrlOwnerSlot;

/// Coalesces system-navigation state updates for one presentation's window.
#[derive(Debug, Default)]
pub(crate) struct SystemNavigationCoalescer {
    delivered: RefCell<Option<SystemNavigationState>>,
}

impl SystemNavigationCoalescer {
    /// Sync `url_owner`'s current `handles_back` and `location` to `window`
    /// when `window` exposes a system-navigation facet and either field changed.
    pub(crate) fn sync(&self, window: &dyn PlatformWindow, url_owner: &UrlOwnerSlot) {
        let Some(system_nav) = window.system_navigation() else {
            return;
        };
        let handles_back = url_owner.handles_back();
        let location = url_owner.location();
        let location_str = location
            .as_ref()
            .map(flui_view::navigation::RoutePath::as_str);
        let stack: Vec<String> = url_owner
            .stack()
            .into_iter()
            .map(|path| path.to_string())
            .collect();
        if let Some(last) = self.delivered.borrow().as_ref()
            && last.handles_back == handles_back
            && last.location.as_deref() == location_str
            && last.stack == stack
        {
            return;
        }
        let next =
            SystemNavigationState::with_stack(handles_back, location_str.map(str::to_owned), stack);
        let previous = self.delivered.replace(Some(next.clone()));
        if let Err(payload) = catch(|| {
            system_nav.set_state(&next);
        }) {
            if self.delivered.borrow().as_ref() == Some(&next) {
                self.delivered.replace(previous);
            }
            payload.raise();
        }
    }

    /// Forget the last delivery so the next frame or edit resends the current
    /// state after a detached surface reattaches.
    pub(crate) fn forget_delivery(&self) {
        *self.delivered.borrow_mut() = None;
    }
}
