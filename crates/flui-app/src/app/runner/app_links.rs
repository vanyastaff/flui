//! The application's own links, opened by a service of its own: a pressed
//! notification hands its link here, from any thread, and the owner's next
//! turn routes it as one the operating system opened the running application
//! with ([`OpenRouting::route_owed`](super::opened::OpenRouting::route_owed)).

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_native::PlatformProxy;
use flui_platform::capability::{AppLinkRefused, AppLinkRoute, WaitingLinks};
use flui_view::navigation::{OpenDeclarations, OpenedUrl};

/// The links waiting for the owner, shared with the services that open them.
#[derive(Clone)]
pub(super) struct AppLinkQueue(Arc<Shared>);

struct Shared {
    declarations: OpenDeclarations,
    /// The origin of the page the run is in on the Web.
    page_origin: Option<OpenedUrl>,
    owner: PlatformProxy,
    waiting: CrossThreadMutex<WaitingLinks>,
}

impl AppLinkQueue {
    /// Links admitted by `declarations` and `page_origin`, for the run that
    /// `owner` wakes.
    pub(super) fn new(
        declarations: OpenDeclarations,
        page_origin: Option<OpenedUrl>,
        owner: PlatformProxy,
    ) -> Self {
        Self(Arc::new(Shared {
            declarations,
            page_origin,
            owner,
            waiting: CrossThreadMutex::new(WaitingLinks::new()),
        }))
    }

    /// The links that wait, in the order they came.
    pub(super) fn take(&self) -> Vec<String> {
        self.0.waiting.lock().take().into_iter().collect()
    }

    /// Refuse every link from now on; how many waited.
    pub(super) fn end(&self) -> usize {
        self.0.waiting.lock().end()
    }
}

impl AppLinkRoute for AppLinkQueue {
    fn admits(&self, link: &str) -> bool {
        OpenedUrl::parse(link)
            .is_ok_and(|url| self.0.declarations.owns(&url, self.0.page_origin.as_ref()))
    }

    fn open(&self, link: String) -> Result<(), AppLinkRefused> {
        self.0.waiting.lock().push(link)?;
        self.0.owner.wake().map_err(|_| AppLinkRefused::Ending)
    }
}
