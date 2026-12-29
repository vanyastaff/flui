//! What a page asks of the screen it is on (ADR-0567): to have it alone, and
//! which way up it is.
//!
//! The browser answers both later. A page that no longer wants the screen as it
//! arrives there leaves it again, and an orientation is asked for once more as
//! the page enters fullscreen, since a page in a tab is refused it.

use std::cell::Cell;
use std::rc::Rc;

use flui_platform::ScreenOrientation;
use js_sys::{Promise, Reflect};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::Element;

#[wasm_bindgen]
extern "C" {
    /// `screen.orientation`, whose `lock` `web-sys` has behind a feature for
    /// each of its words, and a browser may leave out.
    type Orientation;
    #[wasm_bindgen(method, getter, js_name = type)]
    fn stands(this: &Orientation) -> String;
    #[wasm_bindgen(method, catch)]
    fn lock(this: &Orientation, orientation: &str) -> Result<Promise, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn unlock(this: &Orientation) -> Result<(), JsValue>;

    /// An element, whose `requestFullscreen` `web-sys` has without its answer.
    type Filling;
    /// A promise, or nothing in a browser of before Fullscreen's promises.
    #[wasm_bindgen(method, catch, js_name = requestFullscreen)]
    fn request_fullscreen(this: &Filling) -> Result<JsValue, JsValue>;
}

/// The page's `screen.orientation`, where the browser can lock it.
fn orientation() -> Option<Orientation> {
    let screen = web_sys::window()?.screen().ok()?;
    let orientation = Reflect::get(&screen, &"orientation".into()).ok()?;
    if !orientation.is_object() {
        return None;
    }
    let lock = Reflect::get(&orientation, &"lock".into()).ok()?;
    lock.is_function().then(|| orientation.unchecked_into())
}

/// Whether the browser has a way to turn the screen for a page. One that never
/// does (every desktop) says so in its answer to the first request.
pub(super) fn has_orientation_lock() -> bool {
    orientation().is_some()
}

/// Whether `element` itself is what fills the screen, and no element of the page
/// around it.
pub(super) fn fills_the_screen(element: &Element) -> bool {
    let filling = element
        .owner_document()
        .and_then(|document| document.fullscreen_element());
    filling.as_ref() == Some(element)
}

fn leave(element: &Element) {
    if fills_the_screen(element)
        && let Some(document) = element.owner_document()
    {
        document.exit_fullscreen();
    }
}

/// What a window's page asked and has no answer to yet.
#[derive(Debug, Default)]
pub(super) struct PageScreen {
    /// The page is to fill the screen. No event of the page changes this: one
    /// may answer an exit asked for before, or tell of another element.
    wants_fullscreen: Rc<Cell<bool>>,
    held: Cell<Option<ScreenOrientation>>,
}

impl PageScreen {
    /// Have `element` fill the screen. Granted after the page changed its mind, it
    /// leaves again.
    ///
    /// # Errors
    /// What the browser throws at the request; a refusal comes later, by
    /// `fullscreenerror`.
    pub(super) fn enter_fullscreen(&self, element: &Element) -> Result<(), JsValue> {
        let answer = element
            .unchecked_ref::<Filling>()
            .request_fullscreen()?
            .dyn_into::<Promise>();
        self.wants_fullscreen.set(true);
        if let Ok(answer) = answer {
            let (element, wanted) = (element.clone(), Rc::clone(&self.wants_fullscreen));
            wasm_bindgen_futures::spawn_local(async move {
                match JsFuture::from(answer).await {
                    Ok(_) if !wanted.get() => leave(&element),
                    Ok(_) => {}
                    Err(refusal) => {
                        tracing::debug!(?refusal, "the browser does not make the page fullscreen");
                    }
                }
            });
        }
        Ok(())
    }

    /// The page is not to be fullscreen: a request on its way is taken back.
    pub(super) fn withdraw_fullscreen(&self) {
        self.wants_fullscreen.set(false);
    }

    /// The window retires: nothing of its own stays on the screen.
    pub(super) fn retire(&self, element: &Element) {
        self.withdraw_fullscreen();
        leave(element);
        self.let_go();
    }

    /// Hold the screen in `orientation`, or let it turn; `refused` runs where the
    /// browser turns no screen at all.
    pub(super) fn hold(&self, orientation: Option<ScreenOrientation>, refused: Rc<dyn Fn()>) {
        if orientation.is_some() {
            self.held.set(orientation);
            self.ask_again(refused);
        } else {
            self.let_go();
        }
    }

    /// Ask for the orientation held, if any: a page is given it in fullscreen
    /// alone, unless it is installed.
    pub(super) fn ask_again(&self, refused: Rc<dyn Fn()>) {
        let (Some(held), Some(screen)) = (self.held.get(), orientation()) else {
            return;
        };
        let asked = match held {
            ScreenOrientation::Portrait => screen.lock("portrait"),
            ScreenOrientation::Landscape => screen.lock("landscape"),
            ScreenOrientation::Current => screen.lock(&screen.stands()),
        };
        wasm_bindgen_futures::spawn_local(async move {
            let given = async { JsFuture::from(asked?).await };
            if let Err(refusal) = given.await {
                tracing::debug!(
                    ?refusal,
                    "the browser does not hold the screen's orientation"
                );
                let name = Reflect::get(&refusal, &"name".into()).ok();
                if name.and_then(|name| name.as_string()).as_deref() == Some("NotSupportedError") {
                    refused();
                }
            }
        });
    }

    /// Let the screen turn, as the hold ends or the window retires.
    fn let_go(&self) {
        if self.held.take().is_some()
            && let Some(screen) = orientation()
            && let Err(error) = screen.unlock()
        {
            tracing::debug!(?error, "the screen's orientation is not let go");
        }
    }
}
