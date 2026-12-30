//! The system's engine of web pages behind `WebPage` and `WebView` of `flui-widgets` (ADR-0597 §5).
//!
//! An application that shows a web page registers [`WebPagePlugin`]. What a page may do, how long it
//! lives and what the application reads of it is `flui_platform::web_page`, the same on every
//! system; an engine here asks it before the page goes anywhere, and reports.
//!
//! | System | The engine |
//! |---|---|
//! | the Web | an `iframe`, only under [`WebPageRules::anywhere`], and [`PageEngine::Unguarded`] without it: the browser asks nobody where it goes |
//! | Windows | Edge's WebView2. Where its runtime is not installed, as Windows 10 may be without it, a page is [`PageEngine::Refused`] with `NotOnThisDevice` |
//! | macOS, iOS | WebKit's `WKWebView`. It keeps no text in its history: "back" goes past one |
//! | the others | none yet: a page there is [`PageEngine::Refused`] with `NotYetOnThisHost`, and its widget shows the placeholder |
//!
//! [`PageEngine::Refused`]: flui_platform::web_page::PageEngine::Refused
//! [`PageEngine::Unguarded`]: flui_platform::web_page::PageEngine::Unguarded
//! [`WebPageRules::anywhere`]: flui_platform::web_page::WebPageRules::anywhere

#[cfg(windows)]
mod edge;
/// What of `edge` calls nothing of the system's, so that its tests run on every one.
#[cfg(all(test, not(windows)))]
#[expect(dead_code, reason = "the engine that calls the rest is not built here")]
mod edge {
    mod kept_back;
    mod navigation;
}
#[cfg(any(windows, target_vendor = "apple", test))]
mod orders;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_vendor = "apple")]
mod webkit;
/// What of `webkit` calls nothing of the system's, so that its tests run on every one.
#[cfg(all(test, not(target_vendor = "apple")))]
mod webkit {
    mod going;
    mod menu;
    mod words;
}

use flui_platform::capability::{CapabilityRegistrar, Plugin, ProviderContext};
use flui_platform::web_page::{WebPageCapability, WebPages};
#[cfg(not(any(windows, target_arch = "wasm32")))]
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
        #[cfg(windows)]
        registrar.provide::<WebPageCapability>(|ctx: &ProviderContext<'_>| {
            Ok(WebPages::new(
                edge::Edge::new(ctx),
                ctx.completions().clone(),
            ))
        });
        #[cfg(target_vendor = "apple")]
        registrar.provide::<WebPageCapability>(|ctx: &ProviderContext<'_>| {
            // The headless host's owner thread is another than the main one.
            let main = objc2::MainThreadMarker::new().ok_or_else(|| {
                Unsupported::of::<WebPageCapability>(UnsupportedReason::NotYetOnThisHost)
            })?;
            let is_private = ctx.app_id().is_none();
            let engine = webkit::WebKit::new(main, is_private);
            Ok(WebPages::new(engine, ctx.completions().clone()))
        });
        #[cfg(not(any(windows, target_arch = "wasm32", target_vendor = "apple")))]
        registrar.provide::<WebPageCapability>(|_: &ProviderContext<'_>| {
            let why = UnsupportedReason::NotYetOnThisHost;
            Err::<WebPages, _>(Unsupported::of::<WebPageCapability>(why))
        });
    }
}
