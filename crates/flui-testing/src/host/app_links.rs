//! The application's own links on a headless host: a service's provider opens
//! one as a pressed notification does, and the next turn opens it in the
//! primary window, as a runner does.

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::capability::{AppLinkRefused, AppLinkRoute, AppLinks, HostBridge, WaitingLinks};
use flui_view::navigation::{OpenDeclarations, OpenedUrl};

/// The links the application declares and those its services opened.
///
/// The host's own: with it end the links its providers hold.
#[derive(Default)]
pub(super) struct KitLinks(Arc<CrossThreadMutex<Links>>);

/// What the providers hold.
struct Route(Arc<CrossThreadMutex<Links>>);

#[derive(Default)]
struct Links {
    declarations: OpenDeclarations,
    page_origin: Option<OpenedUrl>,
    /// Opened, and not yet in a window.
    waiting: WaitingLinks,
    /// Every one opened, in order.
    opened: Vec<String>,
}

impl KitLinks {
    /// Admit the links of `declarations` from now on; the providers of
    /// `bridge` see that the application has links of its own.
    pub(super) fn declare(&self, declarations: OpenDeclarations, bridge: &HostBridge) {
        self.0.lock().declarations = declarations;
        self.route(bridge);
    }

    /// Admit the links of the page at `origin` too.
    pub(super) fn set_page_origin(&self, origin: &str, bridge: &HostBridge) {
        self.0.lock().page_origin = OpenedUrl::parse(origin).ok();
        self.route(bridge);
    }

    fn route(&self, bridge: &HostBridge) {
        let has_links = {
            let links = self.0.lock();
            links.page_origin.is_some() || !links.declarations.declared_url_schemes().is_empty()
        };
        bridge.route_app_links(if has_links {
            Ok(AppLinks::new(Route(Arc::clone(&self.0))))
        } else {
            Err(AppLinks::UNDECLARED)
        });
    }

    /// Those not yet in a window, in order.
    pub(super) fn take_waiting(&self) -> Vec<String> {
        self.0.lock().waiting.take().into_iter().collect()
    }

    /// Every link a service opened, in order.
    pub(super) fn opened(&self) -> Vec<String> {
        self.0.lock().opened.clone()
    }
}

impl Drop for KitLinks {
    fn drop(&mut self) {
        self.0.lock().waiting.end();
    }
}

impl AppLinkRoute for Route {
    fn admits(&self, link: &str) -> bool {
        let links = self.0.lock();
        OpenedUrl::parse(link)
            .is_ok_and(|url| links.declarations.owns(&url, links.page_origin.as_ref()))
    }

    fn open(&self, link: String) -> Result<(), AppLinkRefused> {
        let mut links = self.0.lock();
        links.waiting.push(link.clone())?;
        links.opened.push(link);
        Ok(())
    }
}
