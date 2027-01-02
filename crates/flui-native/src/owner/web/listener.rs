//! `addEventListener`s that remove themselves when dropped: one for the
//! observers on the page and its screen (`display::web::events`,
//! `lifecycle::web`), and one whose body runs only while a canvas's
//! registration accepts, for what a window and the features beside it listen
//! for on and around the canvas.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{Event, EventTarget, HtmlCanvasElement};

use super::Accepting;
use crate::owner::OpenWindowError;

/// Log a failed browser call; a tracing subscriber is application code, so a
/// panic in it is contained.
pub(crate) fn warn_failure(what: &str, error: &JsValue) {
    crate::owner::panic_boundary::contain_owner_callback(|| {
        tracing::warn!(?error, "{what}");
    });
}

/// One registered `addEventListener`, removed when dropped.
pub(crate) struct Listener {
    target: EventTarget,
    event: &'static str,
    callback: Option<Closure<dyn FnMut(Event)>>,
}

impl Listener {
    pub(crate) fn add(
        target: &EventTarget,
        event: &'static str,
        handler: impl FnMut(Event) + 'static,
    ) -> Result<Self, JsValue> {
        let callback = Closure::new(handler);
        target.add_event_listener_with_callback(event, callback.as_ref().unchecked_ref())?;
        Ok(Self {
            target: target.clone(),
            event,
            callback: Some(callback),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let Some(callback) = self.callback.take() else {
            return;
        };
        if let Err(error) = self
            .target
            .remove_event_listener_with_callback(self.event, callback.as_ref().unchecked_ref())
        {
            // Keep the JS trampoline valid if native removal failed; its
            // captures are inert once the observers are inactive.
            callback.forget();
            warn_failure("browser listener removal failed", &error);
        }
    }
}

/// A nonpassive `addEventListener` on or around a canvas whose body runs only
/// while the canvas's registration accepts; dropping it detaches it.
pub(crate) struct CanvasListener {
    target: EventTarget,
    kind: &'static str,
    capture: bool,
    closure: Option<Closure<dyn Fn(Event)>>,
    // The JS wrapper has only a Weak reference. Even a refused detach cannot
    // retain application captures or invoke the retired body. `None` where
    // another listener keeps the body.
    _body: Option<Rc<dyn Fn(Event)>>,
}

/// The pointer's listeners of a canvas, for the pane that takes the pointer in the canvas's place
/// while the window holds native views (`window::web::native_views`).
#[derive(Default)]
pub(crate) struct HeardOnCanvas(RefCell<Vec<(&'static str, WeakBody)>>);

/// The body of a listener that something else keeps.
type WeakBody = Weak<dyn Fn(Event)>;

impl HeardOnCanvas {
    /// Has `canvas` hear `kind`, and the pane in its place where a pointer brings it: every
    /// listener of the canvas goes this way, the window's own and those of a feature beside it.
    ///
    /// # Errors
    /// What the browser reports when the listener cannot be added.
    pub(crate) fn install(
        &self,
        canvas: &HtmlCanvasElement,
        kind: &'static str,
        accepting: &Accepting,
        body: Rc<dyn Fn(Event)>,
    ) -> Result<CanvasListener, OpenWindowError> {
        self.note(kind, &body);
        CanvasListener::install_body(canvas, kind, accepting, false, body)
    }

    /// The canvas hears `kind` with `body`; one that no pointer brings is not noted.
    fn note(&self, kind: &'static str, body: &Rc<dyn Fn(Event)>) {
        const BROUGHT_BY_A_POINTER: [&str; 6] = [
            "pointer",
            "lostpointer",
            "wheel",
            "contextmenu",
            "drag",
            "gesture",
        ];
        if kind == "drop"
            || BROUGHT_BY_A_POINTER
                .iter()
                .any(|start| kind.starts_with(start))
        {
            self.0.borrow_mut().push((kind, Rc::downgrade(body)));
        }
    }

    /// Has every one of them hear `pane` too, in the order the canvas got them, for as long as the
    /// canvas has them.
    ///
    /// # Errors
    /// What the browser reports when a listener cannot be added.
    pub(crate) fn on(
        &self,
        pane: &EventTarget,
        accepting: &Accepting,
    ) -> Result<Vec<CanvasListener>, OpenWindowError> {
        self.on_kinds(pane, accepting, |_| true)
    }

    /// [`Self::on`] for the listeners of the kinds `takes` holds for.
    ///
    /// # Errors
    /// What the browser reports when a listener cannot be added.
    pub(crate) fn on_kinds(
        &self,
        pane: &EventTarget,
        accepting: &Accepting,
        takes: impl Fn(&str) -> bool,
    ) -> Result<Vec<CanvasListener>, OpenWindowError> {
        (self.0.borrow().iter())
            .filter(|(kind, _)| takes(kind))
            .map(|(kind, body)| CanvasListener::attach(pane, kind, accepting, false, body, None))
            .collect()
    }
}

impl CanvasListener {
    /// A listener for `kind` on `target`, outside a registration's
    /// installation: one a window's text input attaches to its editor while
    /// the window lives. Its body runs only while `accepting` holds.
    ///
    /// # Errors
    /// What the browser reports when the listener cannot be added.
    pub(crate) fn install(
        target: &EventTarget,
        kind: &'static str,
        accepting: &Accepting,
        body: impl Fn(Event) + 'static,
    ) -> Result<Self, OpenWindowError> {
        Self::install_in_phase(target, kind, accepting, false, body)
    }

    /// [`Self::install`] in the capture phase when `capture` holds, which
    /// sees the events of descendants that do not bubble (`scroll`).
    ///
    /// # Errors
    /// What the browser reports when the listener cannot be added.
    pub(crate) fn install_in_phase(
        target: &EventTarget,
        kind: &'static str,
        accepting: &Accepting,
        capture: bool,
        body: impl Fn(Event) + 'static,
    ) -> Result<Self, OpenWindowError> {
        Self::install_body(target, kind, accepting, capture, Rc::new(body))
    }

    /// [`Self::install_in_phase`] for a body handed over behind its `Rc`, of
    /// which the listener keeps the only strong reference.
    ///
    /// # Errors
    /// What the browser reports when the listener cannot be added.
    pub(crate) fn install_body(
        target: &EventTarget,
        kind: &'static str,
        accepting: &Accepting,
        capture: bool,
        body: Rc<dyn Fn(Event)>,
    ) -> Result<Self, OpenWindowError> {
        debug_assert_eq!(
            Rc::strong_count(&body),
            1,
            "BUG: a listener keeps the only strong reference to its body"
        );
        let weak = Rc::downgrade(&body);
        Self::attach(target, kind, accepting, capture, &weak, Some(body))
    }

    /// A listener that runs `body` while it lives, and keeps it where `kept` is it.
    fn attach(
        target: &EventTarget,
        kind: &'static str,
        accepting: &Accepting,
        capture: bool,
        body: &WeakBody,
        kept: Option<Rc<dyn Fn(Event)>>,
    ) -> Result<Self, OpenWindowError> {
        let weak = Weak::clone(body);
        let accepting = accepting.clone();
        let closure = Closure::<dyn Fn(Event)>::new(move |event| {
            if accepting.get()
                && let Some(body) = weak.upgrade()
            {
                body(event);
            }
        });
        let options = web_sys::AddEventListenerOptions::new();
        options.set_passive(false);
        options.set_capture(capture);
        // Own the token before calling the host: a replaced add method might
        // install a listener and then throw. Dropping it still attempts removal.
        let listener = Self {
            target: target.clone(),
            kind,
            capture,
            closure: Some(closure),
            _body: kept,
        };
        target
            .add_event_listener_with_callback_and_add_event_listener_options(
                kind,
                listener
                    .closure
                    .as_ref()
                    .expect("BUG: live listener owns closure")
                    .as_ref()
                    .unchecked_ref(),
                &options,
            )
            .map_err(|error| OpenWindowError::Backend {
                message: format!("DOM registration failed: {error:?}"),
            })?;
        Ok(listener)
    }
}

impl Drop for CanvasListener {
    fn drop(&mut self) {
        let Some(closure) = self.closure.take() else {
            return;
        };
        if let Err(error) = self.target.remove_event_listener_with_callback_and_bool(
            self.kind,
            closure.as_ref().unchecked_ref(),
            self.capture,
        ) {
            // A host-replaced removal method can leave JS referring to this
            // function. Transfer the weak-only wrapper to wasm-bindgen's GC
            // lifetime instead of invalidating a still-referenced trampoline.
            let _ = closure.into_js_value();
            warn_failure(
                "DOM subscription retirement failed; delivery remains fenced",
                &error,
            );
        }
    }
}

/// Listeners that run `moved` while `accepting` holds, when the page or one
/// of the canvas's ancestors scrolls, or the viewport resizes or pans under a
/// pinch zoom: each moves the canvas in the viewport without its own layout
/// changing, so what is placed over it in viewport coordinates (the text
/// input's editor, the semantics host) is placed again. `scroll` does not
/// bubble, so it is caught on the window in the capture phase; the browser
/// fires each at most once per frame.
///
/// # Errors
/// What the browser reports when a listener cannot be added, or that the
/// page has no window.
pub(crate) fn viewport_listeners(
    accepting: &Accepting,
    moved: impl Fn() + Clone + 'static,
) -> Result<Vec<CanvasListener>, OpenWindowError> {
    let window = web_sys::window().ok_or_else(|| OpenWindowError::Backend {
        message: "there is no window".to_owned(),
    })?;
    let mut targets: Vec<(EventTarget, bool)> = vec![(window.clone().into(), true)];
    // Not every browser has a visual viewport.
    if let Ok(viewport) = js_sys::Reflect::get(&window, &JsValue::from_str("visualViewport"))
        && let Ok(viewport) = viewport.dyn_into::<EventTarget>()
    {
        targets.push((viewport, false));
    }
    let mut listeners = Vec::new();
    for (target, capture) in &targets {
        for kind in ["scroll", "resize"] {
            let moved = moved.clone();
            listeners.push(CanvasListener::install_in_phase(
                target,
                kind,
                accepting,
                *capture,
                move |_| moved(),
            )?);
        }
    }
    Ok(listeners)
}
