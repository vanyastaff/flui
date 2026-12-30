//! The system's engine of web pages behind `WebPage` and `WebView` of `flui-widgets` (ADR-0597 §5).
//!
//! An application that shows a web page registers [`WebPagePlugin`]. What a page may do, how long it
//! lives and what the application reads of it is `flui_platform::web_page`, the same on every
//! system; an engine here asks it before the page goes anywhere, and reports.
//!
//! | System | The engine |
//! |---|---|
//! | the Web | an `iframe`, only under [`WebPageRules::anywhere`], and [`PageEngine::Unguarded`] without it: the browser asks nobody where it goes |
//! | the others | none yet: a page there is [`PageEngine::Refused`] with `NotYetOnThisHost`, and its widget shows the placeholder |
//!
//! [`PageEngine::Refused`]: flui_platform::web_page::PageEngine::Refused
//! [`PageEngine::Unguarded`]: flui_platform::web_page::PageEngine::Unguarded
//! [`WebPageRules::anywhere`]: flui_platform::web_page::WebPageRules::anywhere

#[cfg(target_arch = "wasm32")]
mod web;

use flui_platform::capability::{CapabilityRegistrar, Plugin, ProviderContext};
use flui_platform::web_page::{WebPageCapability, WebPages};
#[cfg(not(target_arch = "wasm32"))]
use flui_platform::{Unsupported, UnsupportedReason};

/// The provider of web pages for the system the application runs on.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct WebPagePlugin;

impl WebPagePlugin {
    /// The plugin for the current system.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl Plugin for WebPagePlugin {
    fn register(&self, registrar: &mut CapabilityRegistrar) {
        #[cfg(target_arch = "wasm32")]
        registrar.provide::<WebPageCapability>(|ctx: &ProviderContext<'_>| {
            Ok(WebPages::new(web::Frames, ctx.completions().clone()))
        });
        #[cfg(not(target_arch = "wasm32"))]
        registrar.provide::<WebPageCapability>(|_: &ProviderContext<'_>| {
            let why = UnsupportedReason::NotYetOnThisHost;
            Err::<WebPages, _>(Unsupported::of::<WebPageCapability>(why))
        });
    }
}
