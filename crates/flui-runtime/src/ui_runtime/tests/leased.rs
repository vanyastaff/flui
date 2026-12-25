//! A window vended to the agent, with the driver lease the tests ask it through (ADR-0421 §1).

use std::ops::Deref;

use flui_foundation::PresentationId;
use flui_foundation::trail::Trail;
use flui_protocol::session::ClientRole;
use flui_protocol::tree::WindowId;
use flui_view::dev_agent::{AgentWindow, WindowLease};

use super::UiRuntime;

/// A vended window and a lease on it, opened and delivered at one drain. Derefs to the lease, so
/// a test calls through it; the window is kept so the presentation keeps collecting semantics.
pub(crate) struct LeasedWindow {
    lease: WindowLease,
    window: AgentWindow,
}

impl LeasedWindow {
    /// The window's handle.
    pub(crate) fn id(&self) -> WindowId {
        self.window.id()
    }

    /// The window the lease was opened on.
    pub(crate) fn agent(&self) -> &AgentWindow {
        &self.window
    }

    /// The lease, given up: the window goes with this value.
    pub(crate) fn into_lease(self) -> WindowLease {
        self.lease
    }

    /// The lease and the window apart, so a test ends the lease and keeps the window vended.
    pub(crate) fn into_parts(self) -> (WindowLease, AgentWindow) {
        (self.lease, self.window)
    }
}

impl Deref for LeasedWindow {
    type Target = WindowLease;

    fn deref(&self) -> &WindowLease {
        &self.lease
    }
}

impl UiRuntime {
    /// Vend `presentation`'s window and open a lease on it in `role`, delivered by one drain;
    /// `None` when the presentation is gone or the lease is refused.
    pub(crate) fn leased_window_as(
        &self,
        presentation: PresentationId,
        role: ClientRole,
    ) -> Option<LeasedWindow> {
        let window = self.dev_agent_window(presentation, &Trail::new())?;
        let mut asked = window.lease(role).ok()?;
        let _report = self.drain_commands();
        let lease = asked.try_take()?.ok()?;
        Some(LeasedWindow { lease, window })
    }

    /// As [`Self::leased_window_as`], with the window's driver lease.
    pub(crate) fn leased_window(&self, presentation: PresentationId) -> Option<LeasedWindow> {
        self.leased_window_as(presentation, ClientRole::Driver)
    }
}
