//! The browser's question before a page with unsaved work goes (ADR-0645).
//!
//! A page that listens to `beforeunload` may be kept out of the back/forward
//! cache, so the listener is there only while a window of the page holds
//! work. The browser asks in its own words, and only a user who touched the
//! page; a phone that ends a page in the background asks nobody, so what
//! matters is still written as the page is hidden (`crate::lifecycle::web`).

use crate::owner::web::listener::Listener;

/// The listener that has the browser ask; dropping it takes the question back.
pub(super) struct LeaveQuestion {
    _listener: Listener,
}

impl LeaveQuestion {
    /// `None` where the browser refuses the listener.
    pub(super) fn ask() -> Option<Self> {
        let window = web_sys::window()?;
        let listener = Listener::add(window.as_ref(), "beforeunload", |event| {
            event.prevent_default();
            // Before Chrome 119 a page asked with the value alone.
            let _ = js_sys::Reflect::set(&event, &"returnValue".into(), &true.into());
        });
        listener
            .inspect_err(|error| tracing::warn!(?error, "the page cannot ask before it goes"))
            .ok()
            .map(|listener| Self {
                _listener: listener,
            })
    }
}
