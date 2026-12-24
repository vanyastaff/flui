//! What keeps a page's screen on: the browser's screen wake lock
//! (`navigator.wakeLock`), which a page has in a secure context alone.
//!
//! The browser lets a lock go as its page is hidden, and gives it back to no
//! page that is shown again: whoever keeps the screen on asks again then, as
//! `WindowHandle::keep_screen_on` of `flui-view` does.

use std::cell::OnceCell;
use std::rc::Rc;

use js_sys::{Promise, Reflect};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    /// The browser's `WakeLock`, which `web-sys` has behind its unstable APIs.
    type WakeLocks;
    #[wasm_bindgen(method, catch)]
    fn request(this: &WakeLocks, kind: &str) -> Result<Promise, JsValue>;

    #[derive(Debug)]
    type WakeLockSentinel;
    #[wasm_bindgen(method, catch)]
    fn release(this: &WakeLockSentinel) -> Result<Promise, JsValue>;
}

/// The page's wake locks; `None` in a browser without them and in a page that
/// is not secure.
fn wake_locks() -> Option<WakeLocks> {
    let navigator = web_sys::window()?.navigator();
    Reflect::get(&navigator, &"wakeLock".into())
        .ok()
        .filter(|locks| !locks.is_undefined() && !locks.is_null())
        .map(JsCast::unchecked_into)
}

/// Whether the page can keep its screen on.
pub(super) fn has_wake_locks() -> bool {
    wake_locks().is_some()
}

/// The screen kept on until this is dropped. The browser gives the lock later;
/// one it gives after the drop is let go at once.
#[derive(Debug)]
pub(super) struct LitScreen(Rc<OnceCell<WakeLockSentinel>>);

impl LitScreen {
    pub(super) fn ask() -> Self {
        let held = Rc::new(OnceCell::new());
        if let Some(locks) = wake_locks() {
            let wanted = Rc::downgrade(&held);
            let asked = locks.request("screen");
            wasm_bindgen_futures::spawn_local(async move {
                let given = async { JsFuture::from(asked?).await };
                let sentinel = match given.await {
                    Ok(sentinel) => sentinel.unchecked_into::<WakeLockSentinel>(),
                    Err(refusal) => {
                        // A page of another site in a frame, a hidden page, a
                        // battery that runs low.
                        tracing::debug!(?refusal, "the browser keeps no screen on");
                        return;
                    }
                };
                match wanted.upgrade() {
                    Some(held) => {
                        let _ = held.set(sentinel);
                    }
                    None => let_go(&sentinel),
                }
            });
        }
        Self(held)
    }
}

impl Drop for LitScreen {
    fn drop(&mut self) {
        if let Some(sentinel) = self.0.get() {
            let_go(sentinel);
        }
    }
}

fn let_go(sentinel: &WakeLockSentinel) {
    // Its promise only says when, and a lock the browser took back lets go of
    // nothing.
    if let Err(error) = sentinel.release() {
        tracing::debug!(?error, "a screen wake lock is not let go");
    }
}
