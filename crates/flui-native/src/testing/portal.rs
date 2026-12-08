//! A portal request's ask for a window's parent, answered on an owner of the
//! test's own: what a desktop portal provider asks a Linux window, whichever
//! host made it.

use flui_foundation::sync::CrossThreadMutex;
use std::sync::Arc;

use flui_platform::capability::{
    Completion, CompletionSource, OwnerJob, OwnerPoster, OwnerScope, PendingCompletions,
};
use flui_platform::{PortalParent, PortalParentAnswer};

use crate::host_window::HostWindow;

/// One portal request's ask for a window's parent
/// ([`PlatformWindow::portal_parent`](flui_platform::PlatformWindow::portal_parent)),
/// answered on an owner of the test's own: the answer is taken with
/// [`Self::answer`] once the platform's loop has run long enough for the
/// window system to name the window (a Wayland compositor its export).
pub struct PortalParentRequest {
    completion: Completion<PortalParent>,
    pending: PendingCompletions,
    posted: Arc<CrossThreadMutex<Vec<OwnerJob>>>,
}

impl std::fmt::Debug for PortalParentRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PortalParentRequest")
            .field("completion", &self.completion)
            .finish_non_exhaustive()
    }
}

impl PortalParentRequest {
    /// Ask `window` for its portal parent.
    #[must_use]
    pub fn ask(window: &dyn HostWindow) -> Self {
        let pending = PendingCompletions::new();
        let posted = Arc::new(CrossThreadMutex::new(Vec::new()));
        let sink = Arc::clone(&posted);
        let poster = OwnerPoster::new(move |job| {
            sink.lock().push(job);
            Ok(())
        });
        let (completion, answer) = CompletionSource::new(poster, pending.clone()).pending();
        window.portal_parent(PortalParentAnswer::from(answer));
        Self {
            completion,
            pending,
            posted,
        }
    }

    /// The parent, once the window answered: the request holds it (and with
    /// it a Wayland window's export) until it is dropped. `None` before the
    /// answer, and after it was taken.
    pub fn answer(&mut self) -> Option<PortalParent> {
        let jobs = std::mem::take(&mut *self.posted.lock());
        for job in jobs {
            job.run(&OwnerScope::new(&self.pending));
        }
        self.completion
            .poll()
            .map(|outcome| outcome.expect("BUG: a window answers its portal parent"))
    }
}
