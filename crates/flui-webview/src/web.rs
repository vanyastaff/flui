//! A page in an `iframe`, which the browser guards from the application and tells little of.
//!
//! What is asked for is a frame of its own: one that is sent on from the page would add to the
//! browser's history, and its `sandbox` holds from the next document on. The browser says that a
//! frame has loaded, an error's page too, and not where the frame is or that it went elsewhere.
//!
//! A page that rests is moved to a hidden element of the document by `moveBefore`, which keeps it
//! alive. A browser without it ends the page of a frame that moves: a resting page is lost there,
//! and one that goes from a view to another loads again.

use std::cell::RefCell;
use std::fmt;
use std::rc::{Rc, Weak};

use flui_platform::native_view::{
    FocusSide, NativeViewError, NativeViewEvents, NativeViewMounting,
};
use flui_platform::web_page::{
    EngineEnd, EnginePage, GoingBy, GoingTo, NavigationDecision, NavigationEnd, NavigationId,
    PageFacts, PageMessage, PageStep, PageTarget, WebPageEngine,
};
use js_sys::{Array, Function, JsString, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::{Document, HtmlElement, HtmlIFrameElement, MessageEvent, Window};

#[cfg(test)]
mod tests;

/// What a page at an address may do in its frame: neither the window around it, nor a window of its
/// own, a download or a dialog. One of the application's own origin reaches it all the same.
const SANDBOX: &str = "allow-scripts allow-same-origin allow-forms";
/// Of a text too, whose origin is nobody's and not the application's.
const SANDBOX_OF_A_TEXT: &str = "allow-scripts allow-forms";

/// Pages in `iframe`s.
#[derive(Debug)]
pub(crate) struct Frames;

impl WebPageEngine for Frames {
    fn asks_where_a_page_goes(&self) -> bool {
        false
    }

    fn open(&self, end: EngineEnd) -> Box<dyn EnginePage> {
        end.made();
        end.facts(PageFacts::never());
        Box::new(FramePage(Rc::new(Page {
            end,
            state: RefCell::default(),
        })))
    }
}

struct FramePage(Rc<Page>);

struct Page {
    end: EngineEnd,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    /// The element the frame is in: a view's, or the hidden one.
    parent: Option<HtmlElement>,
    /// Who shows it; `None` while it rests.
    view: Option<NativeViewEvents>,
    /// Where the frame is while no view shows it.
    hidden_element: Option<HiddenElement>,
    frame: Option<Frame>,
    hearing: Option<Hearing>,
    /// What a screen reader calls the frame.
    label: String,
}

/// The browser's exception in place of an element.
fn failed(error: &JsValue) -> NativeViewError {
    NativeViewError::Platform(format!("{error:?}"))
}

impl Page {
    fn go(self: &Rc<Self>, to: &PageTarget) {
        // The frame before it goes first, so that no address is loaded twice at once.
        let before = self.state.borrow_mut().frame.take();
        drop(before);
        let asked = match to {
            PageTarget::Address(address) => GoingTo::Address(address.as_str()),
            PageTarget::Text(_) => GoingTo::Text,
            _ => return,
        };
        let NavigationDecision::Go(navigation, _) = self.end.may_go(asked, GoingBy::Other) else {
            return;
        };
        self.end.began(navigation);
        let parent = self.state.borrow().parent.clone();
        let made = parent
            .ok_or_else(|| JsValue::from_str("the page is in no element"))
            .and_then(|parent| {
                self.hear(&parent)?;
                Frame::put(self, &parent, to, navigation)
            });
        match made {
            Ok(frame) => {
                frame.name(&self.state.borrow().label);
                self.state.borrow_mut().frame = Some(frame);
            }
            Err(error) => self.end.lost(&failed(&error).to_string()),
        }
    }

    /// Hears the page's messages, once some origin is named.
    fn hear(self: &Rc<Self>, parent: &HtmlElement) -> Result<(), JsValue> {
        let is_heard = self.end.rules().is_some_and(|rules| rules.hears_some());
        if is_heard && self.state.borrow().hearing.is_none() {
            let hearing = Hearing::begin(self, parent)?;
            self.state.borrow_mut().hearing = Some(hearing);
        }
        Ok(())
    }

    /// The frame has what it was sent for, or the browser's page of an error.
    fn loaded(&self, navigation: NavigationId) {
        let (is_first, view) = {
            let mut state = self.state.borrow_mut();
            let frame = state.frame.as_mut();
            let frame = frame.filter(|frame| frame.navigation == navigation);
            let Some(frame) = frame else {
                return;
            };
            let is_first = !std::mem::replace(&mut frame.has_loaded, true);
            (is_first, state.view.clone())
        };
        if !is_first {
            // It went elsewhere by itself.
            return;
        }
        self.end.committed(navigation);
        self.end.ended(navigation, NavigationEnd::Finished);
        if let Some(view) = view {
            view.ready();
        }
    }

    fn show_in(&self, mounting: NativeViewMounting) {
        let Some(parent) = mounting.container.get::<HtmlElement>().cloned() else {
            self.end.lost("the window holds no element");
            return;
        };
        let mut frame = self.state.borrow_mut().frame.take();
        if let Some(frame) = &mut frame {
            frame.move_to(&parent);
        }
        let is_ready = frame.as_ref().is_some_and(|frame| frame.has_loaded);
        let hidden_element = {
            let mut state = self.state.borrow_mut();
            state.frame = frame;
            state.parent = Some(parent);
            state.view = Some(mounting.events.clone());
            state.hidden_element.take()
        };
        drop(hidden_element);
        if is_ready {
            mounting.events.ready();
        }
    }

    fn rest(&self) {
        let (parent, frame) = {
            let mut state = self.state.borrow_mut();
            state.view = None;
            (state.parent.take(), state.frame.take())
        };
        let hidden_element = parent.and_then(|parent| HiddenElement::beside(&parent).ok());
        let is_kept = hidden_element.as_ref().is_some_and(|hidden_element| {
            (frame.as_ref()).is_none_or(|frame| frame.is_kept_in(&hidden_element.0))
        });
        {
            let mut state = self.state.borrow_mut();
            state.frame = frame;
            state.parent = hidden_element
                .as_ref()
                .map(|hidden_element| hidden_element.0.clone());
            state.hidden_element = hidden_element;
        }
        if !is_kept {
            self.end
                .lost("the browser ends a page that is off the screen");
        }
    }
}

impl EnginePage for FramePage {
    fn go(&self, to: &PageTarget) {
        self.0.go(to);
    }

    fn step(&self, step: PageStep) {
        match step {
            // A frame that never came is no page to stay at, and the browser lets nobody stop it.
            PageStep::Stop => {
                let mut state = self.0.state.borrow_mut();
                let frame = state.frame.take_if(|frame| !frame.has_loaded);
                drop(state);
                drop(frame);
            }
            // The history is the browser's, one with the application's own page, and a reload is the
            // target asked for again.
            PageStep::Back | PageStep::Forward | PageStep::Reload => {}
        }
    }

    fn place(&self, at: Option<NativeViewMounting>) {
        match at {
            Some(mounting) => self.0.show_in(mounting),
            None => self.0.rest(),
        }
    }

    fn labelled(&self, label: &str) {
        let mut state = self.0.state.borrow_mut();
        label.clone_into(&mut state.label);
        if let Some(frame) = &state.frame {
            frame.name(label);
        }
    }

    fn focus(&self, _from: FocusSide) {
        // The browser gives it to the first thing of the page, whichever side it comes from.
        let frame = (self.0.state.borrow().frame.as_ref()).map(|frame| frame.element.clone());
        if let Some(frame) = frame {
            let _ = frame.focus();
        }
    }
}

/// The frame of one target. Dropping it ends the page in it.
struct Frame {
    element: HtmlIFrameElement,
    loaded: Closure<dyn FnMut()>,
    navigation: NavigationId,
    has_loaded: bool,
}

impl Frame {
    /// Puts a frame of `to` into `parent`, which begins to load at once.
    fn put(
        page: &Rc<Page>,
        parent: &HtmlElement,
        to: &PageTarget,
        navigation: NavigationId,
    ) -> Result<Self, JsValue> {
        let element: HtmlIFrameElement = document_of(parent)?
            .create_element("iframe")?
            .unchecked_into();
        element.set_attribute("style", "border:0;width:100%;height:100%")?;
        let page = Rc::downgrade(page);
        let loaded = Closure::new(move || {
            if let Some(page) = Weak::upgrade(&page) {
                page.loaded(navigation);
            }
        });
        element.add_event_listener_with_callback("load", loaded.as_ref().unchecked_ref())?;
        let frame = Self {
            element,
            loaded,
            navigation,
            has_loaded: false,
        };
        match to {
            PageTarget::Address(address) => {
                frame.element.set_attribute("sandbox", SANDBOX)?;
                frame.element.set_src(address.as_str());
            }
            PageTarget::Text(text) => {
                frame.element.set_attribute("sandbox", SANDBOX_OF_A_TEXT)?;
                frame.element.set_srcdoc(text);
            }
            _ => return Err(JsValue::from_str("a target of a later version")),
        }
        parent.append_child(&frame.element)?;
        Ok(frame)
    }

    /// A page of another origin tells its title to nobody outside, a screen reader's user included.
    fn name(&self, label: &str) {
        self.element.set_title(label);
    }

    /// Goes to `parent` with its page, or without it, which then loads again.
    fn move_to(&mut self, parent: &HtmlElement) {
        if !self.is_kept_in(parent) {
            self.has_loaded = false;
            let _ = parent.append_child(&self.element);
        }
    }

    /// Goes to `parent` with its page, if the browser can.
    fn is_kept_in(&self, parent: &HtmlElement) -> bool {
        let move_before = Reflect::get(parent, &JsValue::from_str("moveBefore"));
        let move_before = move_before
            .ok()
            .and_then(|it| it.dyn_into::<Function>().ok());
        move_before.is_some_and(|move_before| {
            let to = Array::of2(&self.element, &JsValue::NULL);
            Reflect::apply(&move_before, parent, &to).is_ok()
        })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let loaded = self.loaded.as_ref().unchecked_ref();
        let _ = (self.element).remove_event_listener_with_callback("load", loaded);
        self.element.remove();
    }
}

/// The hidden element of a page that rests, as large as the view was: a page laid out anew loses its
/// place.
struct HiddenElement(HtmlElement);

impl HiddenElement {
    fn beside(view: &HtmlElement) -> Result<Self, JsValue> {
        let document = document_of(view)?;
        let body = document.body().ok_or("the document has no body")?;
        let hidden: HtmlElement = document.create_element("div")?.unchecked_into();
        let (width, height) = (view.offset_width(), view.offset_height());
        let style = format!(
            "position:fixed;left:0;top:0;width:{width}px;height:{height}px;\
             visibility:hidden;pointer-events:none;z-index:-1"
        );
        hidden.set_attribute("style", &style)?;
        hidden.set_attribute("aria-hidden", "true")?;
        hidden.set_attribute("inert", "")?;
        body.append_child(&hidden)?;
        Ok(Self(hidden))
    }
}

impl Drop for HiddenElement {
    fn drop(&mut self) {
        self.0.remove();
    }
}

/// The messages to the application's window, of which the page's are heard.
struct Hearing {
    window: Window,
    heard: Closure<dyn FnMut(MessageEvent)>,
}

impl Hearing {
    fn begin(page: &Rc<Page>, parent: &HtmlElement) -> Result<Self, JsValue> {
        let window = document_of(parent)?.default_view().ok_or("no window")?;
        let page = Rc::downgrade(page);
        let heard = Closure::new(move |event: MessageEvent| {
            let Some(page) = Weak::upgrade(&page) else {
                return;
            };
            let speaks = {
                let state = page.state.borrow();
                let frame = state.frame.as_ref();
                frame.and_then(|frame| frame.element.content_window())
            };
            // A frame inside the page, another one and the application itself speak here too.
            let is_the_page = speaks
                .is_some_and(|window| event.source().is_some_and(|by| Object::is(&by, &window)));
            if let (true, Ok(text)) = (is_the_page, event.data().dyn_into::<JsString>()) {
                // One that is too long is counted, and no more of it is copied than tells so.
                let text = text.slice(0, PageMessage::MAX_LEN as u32 + 1);
                page.end.heard(&event.origin(), &String::from(text));
            }
        });
        window.add_event_listener_with_callback("message", heard.as_ref().unchecked_ref())?;
        Ok(Self { window, heard })
    }
}

impl Drop for Hearing {
    fn drop(&mut self) {
        let heard = self.heard.as_ref().unchecked_ref();
        let _ = (self.window).remove_event_listener_with_callback("message", heard);
    }
}

impl fmt::Debug for FramePage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FramePage").finish_non_exhaustive()
    }
}

fn document_of(element: &HtmlElement) -> Result<Document, JsValue> {
    Ok(element.owner_document().ok_or("out of a document")?)
}
