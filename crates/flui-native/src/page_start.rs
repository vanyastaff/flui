//! What a page hears of the application's start, as events on its `window`:
//! `flui-first-frame` once a frame has been drawn, and `flui-start-failed`,
//! whose `detail.reason` is `browser` where the browser gives the application
//! no GPU context and `crash` where `Application::run` returned an error. The script
//! `flui build web` writes (`flui.js`) shows the
//! page loading until the first and the reason at the second; a page of the
//! application's own may listen for either.

use wasm_bindgen::JsValue;
use web_sys::{CustomEvent, CustomEventInit, Event};

/// How far the application came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageStart {
    /// It drew its first frame.
    FirstFrame,
    /// The browser has neither WebGPU nor WebGL 2 to draw with, now or later.
    NoGraphics,
    /// It ended before it drew.
    Ended,
}

/// Tell the page's scripts of `start`, from a task of its own: a listener is
/// the page's code and may call into the application, so it runs once
/// nothing of the caller's is borrowed.
pub fn announce(start: PageStart) {
    wasm_bindgen_futures::spawn_local(async move {
        let event = match start {
            PageStart::FirstFrame => Event::new("flui-first-frame"),
            PageStart::NoGraphics => start_failed("browser"),
            PageStart::Ended => start_failed("crash"),
        };
        let (Some(window), Ok(event)) = (web_sys::window(), event) else {
            return;
        };
        if let Err(error) = window.dispatch_event(&event) {
            tracing::debug!(?error, "the page did not hear of the start");
        }
    });
}

/// The event `flui.js` raises itself for a module that did not load: one the
/// page may take over with `preventDefault()`.
fn start_failed(reason: &str) -> Result<Event, JsValue> {
    let detail = js_sys::Object::new();
    js_sys::Reflect::set(&detail, &"reason".into(), &reason.into())?;
    let init = CustomEventInit::new();
    init.set_cancelable(true);
    init.set_detail(&detail);
    CustomEvent::new_with_event_init_dict("flui-start-failed", &init).map(Event::from)
}
