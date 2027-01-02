//! The web host's loop: the state every position of its table reads, and the
//! `requestAnimationFrame` loop that drives its frames.
//!
//! The loop is neither `Send` nor `Sync`. The JS-backed values of the web
//! features still claim both on the page having one thread, which this module
//! enforces by refusing a `+atomics` build.

// A shared-memory build (`+atomics`, wasm threads) would let another thread
// reach those values, so it is refused here rather than left to a data race.
#[cfg(target_feature = "atomics")]
compile_error!(
    "the web backend assumes one thread; build wasm32 without the `atomics` target feature"
);

pub(crate) mod event;
mod launch;
pub(crate) mod listener;
pub(crate) mod overlay;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use flui_foundation::panic::catch;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use flui_platform::{SessionEndAnswer, SessionEndPhase};

use crate::host::{self, Loop as _};
use crate::owner::app_delivery::AppDelivery;
use crate::{
    error::PlatformError, owner::DirectOwnerHooks, owner::OwnerHooks, owner::OwnerPlatform,
    owner::signal::OwnerSignal, owner::window_delivery::WindowDelivery, platform::AppHandler,
    platform::Platform,
};
use flui_platform::transfer::DragTransport;
use flui_platform::transfer::drag::PlatformDragSource;
use flui_platform::{DisplayId, DisplaySnapshot, SystemPreferences, WindowIdMint};

use crate::owner::sources::SystemPreferenceSource;
use crate::owner::wake_deadline::{ScheduledTurn, TimedTurn, TurnTimer};
use crate::owner::watch::Watch;

/// What the web host's table names for its owner thread (ADR-0151 §10): the
/// displays, the preference source, the page's lifecycle, the clipboard, the
/// drag-and-drop transport and the input the loop holds. The owner reaches
/// them through the hooks and names no feature.
pub(crate) trait WebHost: 'static {
    /// The displays, made once per loop: the loop holds them for the table's
    /// displays position and hands them to the window it opens.
    fn displays() -> Rc<dyn HostDisplays>;

    /// The system preference source, for the table's preference position,
    /// kept until the loop quits; it wakes the owner behind `signal` when what
    /// it reads changes.
    ///
    /// # Errors
    /// [`PlatformError::Preferences`] when the browser's preference queries
    /// cannot be observed.
    fn preferences(
        signal: &Arc<OwnerSignal>,
    ) -> Result<Rc<dyn SystemPreferenceSource>, PlatformError>;

    /// The page's lifecycle, which the loop observes while it runs.
    fn page() -> Box<dyn PageLifecycle>;

    /// The clipboard, made once per loop: the loop holds it and answers the
    /// table's clipboard position from it.
    fn clipboard() -> Rc<dyn crate::NativeClipboard>;

    /// The drag-and-drop transport, made once per loop: the loop holds it and
    /// answers the table's drag position from it, and the window it opens
    /// registers its canvas through it.
    fn drag() -> Rc<dyn HostDrag>;

    /// The page's input, made once per loop: the window it opens registers its
    /// canvas's input through it.
    fn input() -> Rc<dyn HostInput>;
}

/// The page's drag-and-drop transport as the loop and its window reach it,
/// which the table makes ([`WebHost::drag`]): the platform's one
/// data-transfer source.
pub(crate) trait HostDrag: DragTransport {
    /// Listen, in `registration`, for drags over `canvas` and for the drags
    /// its window starts, dispatching to the window's `callbacks`.
    ///
    /// # Errors
    /// What the registration of a listener reports.
    fn register(
        self: Rc<Self>,
        canvas: &web_sys::HtmlCanvasElement,
        delivery: &Rc<WindowDelivery>,
        registration: &mut dyn CanvasRegistration,
    ) -> Result<Box<dyn CanvasDrag>, crate::OpenWindowError>;
}

/// The page's input as the window the loop opens reaches it, which the table
/// makes ([`WebHost::input`]): the canvas's pointer, keyboard, wheel and
/// gesture events, and what the page's input path delivers.
pub(crate) trait HostInput {
    /// What the page's input path delivers (ADR-0213), with no device present
    /// yet: the window's first input capabilities.
    fn availability(&self) -> flui_platform::input::capabilities::InputCapabilities;

    /// Listen, in `registration`, for the input of `canvas`, dispatching to
    /// the window's `callbacks`; `latency` picks the event a pointer's
    /// movement arrives as, and `pixel_ratio` answers the canvas's device
    /// pixel ratio as the window last read it, checked by the hosts' rule
    /// (`display::scale`). What the input keeps of the canvas lives in its
    /// listeners, and goes with them.
    ///
    /// # Errors
    /// What the registration of a listener reports.
    fn register(
        &self,
        canvas: &web_sys::HtmlCanvasElement,
        delivery: &Rc<WindowDelivery>,
        latency: flui_platform::InputLatency,
        pixel_ratio: Rc<dyn Fn() -> flui_foundation::geometry::DevicePixelRatio>,
        registration: &mut dyn CanvasRegistration,
    ) -> Result<Rc<dyn CanvasKeys>, crate::OpenWindowError>;
}

/// How a DOM key event reaches a canvas's window as the canvas's own: from
/// the canvas, or from the editor its text input keeps in the text-input host.
pub(crate) trait CanvasKeys {
    /// Deliver `event` as a key `state`, answering it with the result.
    fn deliver(&self, event: &web_sys::Event, state: flui_platform::input::keyboard::KeyState);

    /// Whether the window's text input composes now: a key delivered while it
    /// does is the input method's.
    fn composing(&self) -> bool;

    /// The window's text input started or ended a composition.
    fn set_composing(&self, composing: bool);

    /// The keyboard left the canvas's focus area: what is let go now is told elsewhere.
    fn focus_left(&self);
}

/// What a canvas's window keeps registered for the features listening beside
/// it: DOM listeners and deadline timers that run only while the window
/// accepts input and go when it retires or its opening rolls back, and the
/// custody of the pointers the canvas captures.
pub(crate) trait CanvasRegistration {
    /// Listen for `kind` events on `target` with `body`, handed over as
    /// `Rc::new(..)`: the listener keeps its only strong reference, and the
    /// browser's callback reaches it weakly, so a retired listener runs and
    /// keeps nothing of it.
    ///
    /// # Errors
    /// What the browser reports when the listener cannot be added.
    fn listen(
        &mut self,
        target: &web_sys::EventTarget,
        kind: &'static str,
        body: Rc<dyn Fn(web_sys::Event)>,
    ) -> Result<(), crate::OpenWindowError>;

    /// Whether the registration accepts: what a feature keeps beside its
    /// listeners reads it before it delivers.
    fn accepting(&self) -> Accepting;

    /// A deadline timer whose body runs only while the registration accepts;
    /// its retirement clears it.
    fn timer(&mut self, body: Box<dyn Fn()>) -> Rc<dyn CanvasTimer>;

    /// Run `retire` when the registration retires, once it no longer
    /// accepts and before its listeners go: what a feature holds of the
    /// canvas beyond its listeners (the pointers it captured) ends there. A
    /// registration whose opening rolls back retires too.
    fn on_retire(&mut self, retire: Box<dyn FnOnce()>);

    /// The custody of the canvas's pointer captures.
    fn custody(&self) -> Rc<dyn PointerCustody>;

    /// The canvas's focus area: the canvas and the editor its text input keeps
    /// in the text-input host.
    fn focus(&self) -> Rc<dyn CanvasFocus>;
}

/// Whether a canvas's registration, or a source a window watches, still
/// accepts, as its readers see it: they read it, and only its owner, which
/// holds the flag itself, ends it.
#[derive(Clone)]
pub(crate) struct Accepting(Rc<Cell<bool>>);

impl Accepting {
    /// A reader of `flag`, which its owner keeps and ends.
    pub(crate) fn reading(flag: &Rc<Cell<bool>>) -> Self {
        Self(Rc::clone(flag))
    }

    /// Whether it still accepts.
    pub(crate) fn get(&self) -> bool {
        self.0.get()
    }
}

/// A canvas's focus area ([`CanvasRegistration::focus`]).
pub(crate) trait CanvasFocus {
    /// Whether the canvas, or the editor in its text-input host, has the page's focus.
    fn has_focus(&self) -> bool;
}

/// Where a canvas's text input keeps its editor ([`CanvasRef::editor`]): the
/// canvas's focus area, as the window follows it.
pub(crate) trait CanvasEditor {
    /// `editor` and every element in it are now part of the canvas's focus
    /// area; `None` when none is.
    fn set(&self, editor: Option<&web_sys::HtmlElement>);

    /// `host`, the semantics host, and every element in it are now part of
    /// the canvas's focus area; `None` when there is none.
    fn set_semantics(&self, host: Option<&web_sys::HtmlElement>);

    /// Whether `event` only moves focus within the canvas's focus area
    /// (between the canvas and its editor), which the window does not see as
    /// a focus change.
    fn is_handoff(&self, event: &web_sys::Event) -> bool;

    /// The focus area's focus may have changed: the window reads it again.
    fn sync(&self);
}

/// The font size of every element a canvas window focuses for editing (the
/// text input's hidden editor, a semantics host's field): the smallest at
/// which iOS Safari does not zoom the page into a field it focuses, where a
/// field's own text is the platform's small control font.
pub(crate) const EDITOR_FONT_SIZE: &str = "16px";

/// The two hosts a canvas window's root keeps after the canvas, in this
/// order (`window::web::root`): what the window's text input and its
/// accessibility put in the page goes into them, never beside the canvas, so
/// the order holds whichever of them adds its element first.
#[derive(Clone)]
pub(crate) struct HostSlots {
    /// `flui-text-input`: the hidden editor, and the inputs of the fields the
    /// browser may fill.
    pub(crate) text_input: web_sys::HtmlElement,
    /// `flui-semantics`, last: the accessibility placeholder, then the
    /// semantics host in its place.
    pub(crate) semantics: web_sys::HtmlElement,
    /// The viewport's unsafe edges last read from the text-input host's
    /// padding; `None` until read, and once a resize, an orientation change
    /// or a visual-viewport change may have moved them.
    pub(crate) read_edges: Rc<Cell<Option<flui_foundation::geometry::EdgeInsets>>>,
    /// The canvas's attributes as the window found them, which every writer
    /// goes through.
    pub(crate) canvas_writes: Rc<CanvasWrites>,
}

/// Every attribute the window writes on its canvas, beside its inline style:
/// the backing store's size in device pixels (`width`, `height`), its
/// focusability (`tabindex`) and the keyboard an `EditContext` asks for
/// (`inputmode`, `enterkeyhint`). A page canvas gets each back as the page
/// had it.
pub(crate) const CANVAS_ATTRIBUTES: [&str; 5] =
    ["width", "height", "tabindex", "inputmode", "enterkeyhint"];

/// What a canvas held before the window wrote to it (nothing, for a canvas
/// the window made), and the one way a feature writes and restores
/// [`CANVAS_ATTRIBUTES`] and the canvas's `editContext`.
pub(crate) struct CanvasWrites {
    canvas: web_sys::HtmlCanvasElement,
    /// Each of [`CANVAS_ATTRIBUTES`] as found, `None` where absent.
    attributes: [Option<String>; CANVAS_ATTRIBUTES.len()],
    /// The canvas's `editContext` as found (`null` where none).
    edit_context: wasm_bindgen::JsValue,
}

impl CanvasWrites {
    /// What `canvas` holds now.
    pub(crate) fn of(canvas: &web_sys::HtmlCanvasElement) -> Self {
        use wasm_bindgen::JsValue;
        Self {
            canvas: canvas.clone(),
            attributes: CANVAS_ATTRIBUTES.map(|name| canvas.get_attribute(name)),
            edit_context: js_sys::Reflect::get(canvas, &JsValue::from_str("editContext"))
                .ok()
                .filter(|context| !context.is_undefined())
                .unwrap_or(JsValue::NULL),
        }
    }

    /// Write `name`, one of [`CANVAS_ATTRIBUTES`].
    ///
    /// # Errors
    /// The browser refuses the attribute.
    pub(crate) fn set(&self, name: &str, value: &str) -> Result<(), wasm_bindgen::JsValue> {
        debug_assert!(
            CANVAS_ATTRIBUTES.contains(&name),
            "BUG: every canvas attribute the window writes is in CANVAS_ATTRIBUTES"
        );
        self.canvas.set_attribute(name, value)
    }

    /// Size the canvas's backing store (`width`, `height`) to `width` by
    /// `height` device pixels, each written only when it changes: writing a
    /// canvas's size clears it, even to the same value.
    pub(crate) fn set_store_size(&self, width: u32, height: u32) {
        for (name, value, now) in [
            ("width", width, self.canvas.width()),
            ("height", height, self.canvas.height()),
        ] {
            if value != now
                && let Err(error) = self.set(name, &value.to_string())
            {
                tracing::debug!(?error, name, "the canvas kept its backing size");
            }
        }
    }

    /// Put `name` back as the canvas held it.
    pub(crate) fn restore(&self, name: &str) {
        let found = CANVAS_ATTRIBUTES
            .iter()
            .position(|listed| *listed == name)
            .and_then(|at| self.attributes.get(at))
            .and_then(Option::as_deref);
        let restored = match found {
            Some(value) => self.canvas.set_attribute(name, value),
            None => self.canvas.remove_attribute(name),
        };
        if let Err(error) = restored {
            tracing::debug!(?error, name, "the canvas kept the window's value");
        }
    }

    /// Put every attribute back as the canvas held it.
    pub(crate) fn restore_all(&self) {
        for name in CANVAS_ATTRIBUTES {
            self.restore(name);
        }
    }

    /// The canvas's `editContext` as found, which the text input puts back
    /// when it lets the canvas go.
    pub(crate) fn found_edit_context(&self) -> &wasm_bindgen::JsValue {
        &self.edit_context
    }
}

/// One canvas window as its window-level positions are made for it
/// (`host::Window::Ref`): the canvas, the hosts after it, whether its
/// registration accepts, the key route its input keeps and the focus area its
/// text input's editor joins. Public where it is defined, as the host's table
/// names it, and nameable only inside the crate.
pub struct CanvasRef {
    /// The canvas.
    pub(crate) canvas: web_sys::HtmlCanvasElement,
    /// The hosts after the canvas, which the text input's editor and the
    /// accessibility placeholder or semantics host are put in.
    pub(crate) slots: HostSlots,
    /// Whether the canvas's registration accepts.
    pub(crate) accepting: Accepting,
    /// The canvas's listeners that a pointer brings, which the text input's
    /// join.
    pub(crate) heard: Rc<listener::HeardOnCanvas>,
    /// The key route the canvas's input keeps, which a key the editor takes
    /// reaches the window by.
    pub(crate) keys: Rc<dyn CanvasKeys>,
    /// The canvas's focus area, which the text input's editor joins.
    pub(crate) editor: Rc<dyn CanvasEditor>,
    /// The field the semantics host mirrors where the tree's focus is, which
    /// the text input edits through.
    pub(crate) field: Rc<FocusedField>,
    /// What the `id`s of the native views' elements begin with.
    pub(crate) views: Rc<str>,
}

impl std::fmt::Debug for CanvasRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanvasRef").finish_non_exhaustive()
    }
}

/// What the semantics host does with a field the text input released.
pub(crate) type FieldRelease = Rc<dyn Fn(&web_sys::HtmlElement)>;

/// The text field of a canvas's window that the page holds an element for
/// ([`CanvasRef::field`]): the semantics host's `<input>` or `<textarea>`
/// where the tree's focus is, which a screen reader reads and edits as a
/// native field, or the focused field's `<input>` that the browser may fill
/// (`text::web::autofill`). While the window's text input serves the focused
/// store, it edits the store through that element instead of an editor of its
/// own, and the element's maker leaves its value to it.
#[derive(Default)]
pub(crate) struct FocusedField {
    /// The element the semantics host names.
    named: RefCell<Option<web_sys::HtmlElement>>,
    /// The focused field's element that the browser may fill.
    filled: RefCell<Option<web_sys::HtmlElement>>,
    /// The semantics host mirrors the tree: its element, or none, is the
    /// focused field's.
    mirrored: Cell<bool>,
    /// What the browser's fields do once the tree is mirrored.
    mirroring: RefCell<Option<Rc<dyn Fn()>>>,
    /// The element the text input edits a store through now.
    served: RefCell<Option<web_sys::HtmlElement>>,
    /// What the text input does when the named element changes.
    changed: RefCell<Option<Rc<dyn Fn()>>>,
    /// What the semantics host does with an element the text input stops
    /// serving a store through.
    released: RefCell<Option<FieldRelease>>,
}

impl FocusedField {
    /// The element the focused field is edited through now.
    pub(crate) fn named(&self) -> Option<web_sys::HtmlElement> {
        if self.mirrored.get() {
            self.named.borrow().clone()
        } else {
            self.filled.borrow().clone()
        }
    }

    /// The semantics host's focused field is `element` now, `None` when the
    /// tree's focus is on no mirrored field or the host is gone. The text
    /// input hears of a change with nothing here borrowed.
    pub(crate) fn name(&self, element: Option<&web_sys::HtmlElement>) {
        self.change(|| *self.named.borrow_mut() = element.cloned());
    }

    /// The focused field's element that the browser may fill is `element`
    /// now, `None` when the focused field has none. The text input hears of a
    /// change as of [`Self::name`]'s.
    pub(crate) fn name_filled(&self, element: Option<&web_sys::HtmlElement>) {
        self.change(|| *self.filled.borrow_mut() = element.cloned());
    }

    /// Another field is focused, whose element is not named yet. The text
    /// input, which says so, hears nothing.
    pub(crate) fn forget_filled(&self) {
        drop(self.filled.take());
    }

    /// The semantics host mirrors the tree from now on.
    pub(crate) fn set_mirrored(&self) {
        self.change(|| self.mirrored.set(true));
        let mirroring = self.mirroring.borrow().clone();
        if let Some(mirroring) = mirroring {
            mirroring();
        }
    }

    /// Whether the semantics host mirrors the tree.
    pub(crate) fn is_mirrored(&self) -> bool {
        self.mirrored.get()
    }

    /// Run `mirroring` once the semantics host mirrors the tree; `None` stops
    /// it.
    pub(crate) fn on_mirroring(&self, mirroring: Option<Rc<dyn Fn()>>) {
        *self.mirroring.borrow_mut() = mirroring;
    }

    fn change(&self, change: impl FnOnce()) {
        let before = self.named();
        change();
        let same = match (before, self.named()) {
            (Some(before), Some(now)) => before.is_same_node(Some(now.as_ref())),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    /// Run `changed` whenever the named element changes; `None` stops it.
    pub(crate) fn on_change(&self, changed: Option<Rc<dyn Fn()>>) {
        *self.changed.borrow_mut() = changed;
    }

    /// Run `released` with each element the text input stops serving a store
    /// through; `None` stops it.
    pub(crate) fn on_release(&self, released: Option<FieldRelease>) {
        *self.released.borrow_mut() = released;
    }

    /// The text input edits a store through `element` now, or through none.
    /// The semantics host hears of the element served before, with
    /// nothing here borrowed, and shows the element's published value again.
    pub(crate) fn serve(&self, element: Option<&web_sys::HtmlElement>) {
        let before = std::mem::replace(&mut *self.served.borrow_mut(), element.cloned());
        let Some(before) = before.filter(|before| {
            !element.is_some_and(|element| element.is_same_node(Some(before.as_ref())))
        }) else {
            return;
        };
        let released = self.released.borrow().clone();
        if let Some(released) = released {
            released(&before);
        }
    }

    /// Whether the text input edits a store through `element`, whose value
    /// is then the store's.
    pub(crate) fn serves(&self, element: &web_sys::Element) -> bool {
        self.served
            .borrow()
            .as_ref()
            .is_some_and(|served| served.is_same_node(Some(element.as_ref())))
    }
}

/// A deadline timer of a canvas's registration
/// ([`CanvasRegistration::timer`]): one pending run at a time, cleared when
/// the registration retires.
pub(crate) trait CanvasTimer {
    /// Run the body once `delay` has passed, replacing a pending run.
    fn arm(&self, delay: std::time::Duration);
}

/// The custody of a canvas's pointer captures
/// ([`CanvasRegistration::custody`]): a capture belongs to the registration
/// that admitted it, so a retired one cannot release a pointer a newer owner
/// of the same canvas admitted.
pub(crate) trait PointerCustody {
    /// Take custody of pointer `id`; `false` when another registration holds
    /// it.
    fn admit(&self, id: i32) -> bool;

    /// Give up custody of `id` without releasing its capture.
    fn forget(&self, id: i32);

    /// Give up custody of `id` and release its capture.
    fn release(&self, id: i32);
}

/// What a canvas's drag registration leaves its window.
pub(crate) trait CanvasDrag {
    /// The drag source the window hands out.
    fn source(&self) -> Rc<dyn PlatformDragSource>;

    /// Make the canvas draggable, once its whole registration succeeded.
    fn arm(&self);

    /// Put the canvas's draggable attribute back as the page had it.
    fn retire(&self);
}

/// The clipboard position: the clipboard the host's [`WebHost::clipboard`]
/// made, which the loop holds.
impl host::Clipboard<WebLoop> for WebLoop {
    fn clipboard(owner: &WebLoop) -> Rc<dyn crate::NativeClipboard> {
        Rc::clone(&owner.clipboard)
    }
}

/// The drag position: the transport the host's [`WebHost::drag`] made, which
/// the loop holds.
impl host::Drag<WebLoop> for WebLoop {
    fn data_transfer(owner: &WebLoop) -> Rc<dyn DragTransport> {
        Rc::clone(&owner.drag) as Rc<dyn DragTransport>
    }
}

/// The page's lifecycle as the web loop observes it while it runs.
pub(crate) trait PageLifecycle {
    /// Observe the page until the returned watch is dropped; `report` hears
    /// each phase of the session end the page goes through.
    fn listen(&self, report: Box<dyn Fn(SessionEndPhase)>) -> Watch;
}

/// The page's screens as the loop and its window reach them, which the table
/// makes ([`WebHost::displays`]). The page has one thread, so they need not be
/// `Send`.
pub(crate) trait HostDisplays {
    /// The cached snapshot, sampled from the browser when an event
    /// invalidated it.
    ///
    /// # Errors
    /// [`PlatformError::Displays`] when the snapshot revision space is used up.
    fn snapshot(&self) -> Result<DisplaySnapshot, PlatformError>;

    /// The display the window is on; `None` when the platform has no id for it.
    fn current_display(&self) -> Option<DisplayId>;

    /// Feed one animation-frame timestamp (milliseconds): `true` when the
    /// published period changed, so the owner is woken to sample again.
    fn frame(&self, timestamp_ms: f64) -> bool;

    /// Whether the refresh estimate still needs frames: the animation-frame
    /// loop runs for it while no frame is asked for.
    fn measuring(&self) -> bool;

    /// The animation-frame loop runs again after standing still: the time
    /// since its last frame is no interval of the display's cadence.
    fn frames_resumed(&self);

    /// Keep the snapshot current from the browser's events, each of which
    /// wakes the owner behind `signal`, until the watch is dropped.
    fn observe(self: Rc<Self>, signal: &Arc<OwnerSignal>) -> Watch;

    /// Watch the device pixel ratio for a window's layout: `on_change` runs
    /// each time it changes while `active` holds, until the watch is dropped.
    /// `None` in a browser without media queries.
    fn watch_pixel_ratio(
        &self,
        active: &Accepting,
        on_change: Box<dyn Fn()>,
    ) -> Option<Box<dyn PixelRatioWatch>>;
}

/// A window's watch of the device pixel ratio
/// ([`HostDisplays::watch_pixel_ratio`]).
pub(crate) trait PixelRatioWatch {
    /// Arm now if the browser refused the last query, and report a change that
    /// went unseen meanwhile.
    fn arm_if_unarmed(&self);
}

/// The self-referencing `requestAnimationFrame` callback slot: the closure
/// re-schedules itself through this handle, so it is created empty and filled
/// once the closure exists.
type RafClosureSlot = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

/// The web host's loop: the browser state every position of its table reads.
///
/// The page has one thread and one canvas window; the browser's own event loop
/// is the loop, and this holds what the positions reach through it.
/// [`WebPlatform`](crate::WebPlatform) is its platform.
pub struct WebLoop {
    /// Whose wakes and timers the owner signal's `Send + Sync` hook
    /// carries: it finds the loop by this key in [`PageLoop`], on the page's
    /// one thread.
    key: Arc<PageKey>,
    /// Whether the loop runs: set by `run`, cleared at its quit; the
    /// animation frame loop reads it before each frame.
    running: Rc<Cell<bool>>,
    /// Issues the id of every window the page opens, never one twice: a
    /// window opened after the first retired is another window.
    pub(crate) window_ids: WindowIdMint,
    /// The page's open window: the callbacks the RAF loop dispatches frames
    /// to. Set when `open_window` creates the single browser window, taken
    /// when it retires.
    pub(crate) window: Rc<RefCell<Option<Rc<WindowDelivery>>>>,
    /// The clipboard the table made, which answers the clipboard position.
    clipboard: Rc<dyn crate::NativeClipboard>,
    /// What the page delivers to the application's handler, which `run` binds.
    pub(crate) app: Rc<AppDelivery>,
    /// The one HTML drag-and-drop transport every canvas shares, as the table
    /// made it.
    pub(crate) drag: Rc<dyn HostDrag>,
    /// The page's input, as the table made it: the window registers its
    /// canvas's input through it.
    pub(crate) input: Rc<dyn HostInput>,
    pub(crate) signal: Arc<OwnerSignal>,
    /// The application's wake callback between owner turns.
    pub(crate) turn: Rc<crate::owner::signal::OwnerTurnSlot>,
    /// The system preference source the table made; present until the platform
    /// quits.
    preferences: RefCell<Option<Rc<dyn SystemPreferenceSource>>>,
    /// The screens, as the table made them; shared with the window.
    pub(crate) displays: Rc<dyn HostDisplays>,
    /// The browser listeners that keep `displays` current; present while the
    /// platform runs.
    display_observers: RefCell<Option<Watch>>,
    /// The page's lifecycle, as the table made it.
    page: Box<dyn PageLifecycle>,
    /// The listeners that report the page being hidden and shown again; present
    /// while the platform runs.
    page_observers: RefCell<Option<Watch>>,
    /// The frames the window asks for: the animation-frame loop runs while
    /// one is asked for.
    frames: Arc<crate::owner::frame_demand::FrameDemand>,
    /// The running animation-frame loop: its closure, and whether it stopped
    /// for want of a request.
    raf: RefCell<Option<(RafClosureSlot, Rc<Cell<bool>>)>>,
    /// The launch values the page was started with, taken off it as the loop was made.
    launch: crate::owner::page_launch::PageLaunch,
    /// Counts the frames the page's window produced or failed, so a wake
    /// deadline repeated without a frame having run does not spin
    /// ([`WakeDeadline`](crate::owner::wake_deadline::WakeDeadline)).
    frame_count: crate::owner::wake_deadline::FrameCount,
    /// Coalesces `WindowDelivery::after_each_run` notices into one microtask
    /// that re-arms the owner's turn and wake deadlines outside any unwind.
    rearm_posted: Cell<bool>,
    /// The page timer that asks for the application's turn deadline
    /// ([`Self::arm_turn_deadline`]).
    turn_timer: RefCell<TurnTimer>,
    /// The page's handle of that timer: one superseded by a nearer timer, or
    /// left by a run that ended, does not wait out its time in the page.
    turn_timeout: RefCell<Option<JsValue>>,
    /// The application's wake deadline, the generation of the page timer
    /// scheduled for it, and the pending timeout handle
    /// ([`Self::arm_wake_deadline`]).
    wake_deadline: RefCell<(
        crate::owner::wake_deadline::WakeDeadline,
        u64,
        Option<JsValue>,
    )>,
}

/// The identity of a loop on the page, which its wake hook and timers hold
/// weakly: no state, so the hook carries nothing of the loop across threads.
struct PageKey;

// Owner-local (ADR-0327 §5): the loop holds the page's JS-backed state and
// never leaves the page's one thread.
static_assertions::assert_not_impl_any!(WebLoop: Send, Sync);

/// A loop that ran on the page, which the owner signal's wake hook reaches.
/// The hook is `Send + Sync`, as the signal holds every host's, and the loop is
/// neither, so the hook carries only its loop's key and finds the loop here,
/// on the page's one thread. Every loop that entered and is alive has its
/// entry: a second loop on the page leaves the first one's wakes and quit
/// reaching it.
struct PageLoop {
    /// The key of the loop that entered: a hook finds the entry of its own
    /// loop's key and no other.
    key: Weak<PageKey>,
    owner: std::rc::Weak<WebLoop>,
}

thread_local! {
    static PAGE_LOOPS: RefCell<Vec<PageLoop>> = const { RefCell::new(Vec::new()) };
}

impl PageLoop {
    /// `owner` runs: the wake hook of its key reaches it from now on. The
    /// entries of loops that are gone are dropped here, so the list holds the
    /// loops alive at the last `enter` and any that died since: a dead entry
    /// finds nothing, as its loop cannot be upgraded.
    fn enter(owner: &Rc<WebLoop>) {
        let entered = PageLoop {
            key: Arc::downgrade(&owner.key),
            owner: Rc::downgrade(owner),
        };
        // The entries hold weak handles only: dropping one runs no loop code.
        PAGE_LOOPS.with_borrow_mut(|loops| {
            loops.retain(|page| page.owner.strong_count() > 0);
            loops.push(entered);
        });
    }

    /// The loop whose key is `key`, if it entered and is still alive.
    fn of(key: &Weak<PageKey>) -> Option<Rc<WebLoop>> {
        PAGE_LOOPS.with_borrow(|loops| {
            loops
                .iter()
                .find(|page| Weak::ptr_eq(&page.key, key))
                .and_then(|page| page.owner.upgrade())
        })
    }
}

impl std::fmt::Debug for WebLoop {
    // Hand-written: the loop holds JS-backed handles (the clipboard,
    // callbacks) that carry no meaningful Debug representation.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebLoop").finish_non_exhaustive()
    }
}

impl WebLoop {
    pub(crate) fn try_new<H: WebHost>() -> Result<Self, PlatformError> {
        console_error_panic_hook::set_once();
        // First, before the loop runs any of the application's code: a script the page loads
        // later must not find the launch values (the driver's token among them).
        let launch = launch::take()?;

        let key = Arc::new(PageKey);
        let weak = Arc::downgrade(&key);
        let signal = OwnerSignal::new(Arc::new(move || {
            let weak = weak.clone();
            // spawn_local posts a microtask even when the future is ready.
            // Admission stays committed before any owner callback can run.
            js_sys::futures::spawn_local(async move {
                if weak.upgrade().is_none() {
                    return;
                }
                let owner = PageLoop::of(&weak);
                let window = owner
                    .as_ref()
                    .and_then(|owner| owner.window.borrow().clone());
                // A wake is how a screen change reaches the page: the window
                // reads which screen it is on again before the owner's turn, so
                // the turn sees the display in the window's snapshot.
                // Contained, as the session-end hook is: a state callback
                // that panics must not cost the owner its turn.
                if let Some(window) = window
                    && let Err(payload) = catch(|| {
                        window.publish_state();
                    })
                {
                    tracing::error!(
                        panic = ?payload.text(),
                        "the window's state callback panicked on a wake"
                    );
                    // Destroyed under containment (ADR-0281).
                    drop(payload);
                }
                if let Some(owner) = owner {
                    // A frame request wakes the owner: the loop runs again.
                    owner.resume_frames();
                    if owner.signal.drive_in(&owner.turn) {
                        owner.quit();
                    } else {
                        owner.arm_deadlines();
                    }
                }
            });
            Ok(())
        }));
        let preferences = H::preferences(&signal)?;
        Ok(Self {
            key,
            running: Rc::default(),
            window_ids: WindowIdMint::new(),
            window: Rc::default(),
            clipboard: H::clipboard(),
            app: Rc::new(AppDelivery::new()),
            drag: H::drag(),
            input: H::input(),
            signal,
            turn: Rc::default(),
            preferences: RefCell::new(Some(preferences)),
            displays: H::displays(),
            display_observers: RefCell::new(None),
            page: H::page(),
            page_observers: RefCell::new(None),
            frames: Arc::default(),
            raf: RefCell::new(None),
            launch,
            frame_count: crate::owner::wake_deadline::FrameCount::default(),
            rearm_posted: Cell::new(false),
            turn_timer: RefCell::default(),
            turn_timeout: RefCell::default(),
            wake_deadline: RefCell::new((
                crate::owner::wake_deadline::WakeDeadline::default(),
                0,
                None,
            )),
        })
    }

    /// The page was hidden or shown again: tell the application's handler, so
    /// it saves what must survive.
    ///
    /// A page cannot be asked to wait, so the answer is not read. `pagehide`
    /// also precedes a move into the back/forward cache: a page that comes back
    /// reports `Cancelled`, and is hidden again later, which reports `Ending`
    /// again. The browser may stop the page before an asynchronous write
    /// started here finishes; only what the application hands over
    /// synchronously is certain to be accepted.
    fn report_session_phase(app: &AppDelivery, phase: SessionEndPhase) {
        let _answer = app
            .session_end(phase)
            .or_contain(SessionEndAnswer::Proceed, "the session-end handler");
    }

    /// Start the `requestAnimationFrame` loop. It runs while the window asks
    /// for frames (`frames`) or the refresh estimate is measuring, and stands
    /// still after a frame neither wanted; a request wakes the owner, whose
    /// turn resumes it ([`resume_frames`](Self::resume_frames)).
    fn start_raf_loop(&self) {
        let running = Rc::clone(&self.running);
        let window = Rc::clone(&self.window);
        let displays = Rc::downgrade(&self.displays);
        let signal = Arc::downgrade(&self.signal);
        let frames = Arc::clone(&self.frames);

        // Recursive RAF pattern: closure references itself via Rc<RefCell>
        let f: RafClosureSlot = Rc::new(RefCell::new(None));
        let g = Rc::clone(&f);
        let idle = Rc::new(Cell::new(false));
        let stopped = Rc::clone(&idle);

        *g.borrow_mut() = Some(Closure::new(move |timestamp: f64| {
            let is_running = running.get();
            let delivery = window.borrow().clone();
            if !is_running {
                return;
            }

            crate::owner::animation_frame::turn(
                &frames,
                || {
                    displays
                        .upgrade()
                        .is_some_and(|displays| displays.measuring())
                },
                || request_frame(&f),
                || stopped.set(true),
                |requested| {
                    // The callback's timestamp is the display's cadence: the
                    // refresh estimate follows it. A new published period
                    // wakes the owner, whose next turn reads the changed
                    // snapshot.
                    if let Some(displays) = displays.upgrade()
                        && displays.frame(timestamp)
                        && let Some(signal) = signal.upgrade()
                    {
                        // A failed wake leaves the signal's retry debt.
                        let _ = signal.wake();
                    }

                    if requested && let Some(ref cbs) = delivery {
                        cbs.dispatch_frame(frame_request_for_animation_frame(timestamp));
                    }
                },
            );
        }));

        // Kick off the first frame
        request_frame(&g);
        *self.raf.borrow_mut() = Some((g, idle));
    }

    /// Resume the animation-frame loop if it stood still and a frame is asked
    /// for now, or the refresh estimate restarted. The time the loop stood
    /// still is no interval of the display's cadence.
    fn resume_frames(&self) {
        let raf = self.raf.borrow();
        let Some((slot, idle)) = raf.as_ref() else {
            return;
        };
        let wanted = self.frames.pending() || self.displays.measuring();
        if idle.get() && wanted && self.running.get() {
            idle.set(false);
            self.displays.frames_resumed();
            request_frame(slot);
        }
    }

    /// How the window asks for a frame from anywhere.
    pub(crate) fn frame_requests(&self) -> FrameRequests {
        FrameRequests {
            demand: Arc::clone(&self.frames),
            signal: Arc::downgrade(&self.signal),
        }
    }

    /// Build a window's [`WindowDelivery`] wired to this loop's frame counter
    /// and deadline re-arm hook.
    pub(crate) fn window_delivery(
        &self,
        handler: Rc<dyn flui_platform::WindowHandler>,
    ) -> WindowDelivery {
        let state = Arc::downgrade(&self.key);
        WindowDelivery::counting_frames(
            handler,
            self.input.availability(),
            self.frame_count.clone(),
        )
        .after_each_run(move || {
            if let Some(owner) = PageLoop::of(&state) {
                owner.rearm_deadlines_soon();
            }
        })
    }

    /// Coalesce a window delivery's end into one microtask that refreshes both
    /// deadlines: runs no user code, so it is safe while a panic unwinds.
    fn rearm_deadlines_soon(&self) {
        if !self.signal.accepting() || self.rearm_posted.replace(true) {
            return;
        }
        let state = Arc::downgrade(&self.key);
        js_sys::futures::spawn_local(async move {
            let Some(owner) = PageLoop::of(&state) else {
                return;
            };
            owner.rearm_posted.set(false);
            if owner.signal.accepting() {
                owner.arm_deadlines();
            }
        });
    }

    /// Arm both owner deadlines (`turn_deadline` and `wake_deadline`).
    fn arm_deadlines(&self) {
        self.arm_turn_deadline();
        self.arm_wake_deadline();
    }

    /// Ask the open window for a frame when a wake deadline comes due.
    fn request_frame_for_deadline(&self) {
        if self.signal.accepting() && self.window.borrow().is_some() {
            let _ = self.frames.request();
            self.resume_frames();
        }
    }

    /// Ask the handler for its turn deadline and schedule the owner turn it
    /// asks for with a page timer (`setTimeout`): at that instant the owner
    /// gets a turn whether or not the canvas asks for frames, and no frame is
    /// asked for. Called after each owner turn and once the handler has
    /// bootstrapped. The canvas's request for a frame gives the owner a turn
    /// too, so the timer runs where the browser holds that frame back without
    /// a word (ADR-0507 §1).
    fn arm_turn_deadline(&self) {
        let answer = self.turn_answer();
        let timer = self.turn_timer.borrow_mut().arm(answer);
        if let Some(timer) = timer {
            self.schedule_turn_timer(timer);
        }
    }

    /// The handler's turn deadline, `None` once it takes no turns.
    fn turn_answer(&self) -> Option<web_time::Instant> {
        if self.signal.accepting() {
            self.app.turn_deadline().or_resume(None)
        } else {
            None
        }
    }

    /// Schedule `timer` on the page. As it fires it asks the handler again,
    /// and gives the owner the turn that is due or schedules the rest of the
    /// wait ([`TurnTimer`]).
    fn schedule_turn_timer(&self, timer: ScheduledTurn) {
        let key = Arc::downgrade(&self.key);
        let fire = Closure::once_into_js(move || {
            if let Some(owner) = PageLoop::of(&key) {
                owner.turn_timer_fired(timer);
            }
        });
        let handle = set_page_timeout(&fire, timeout_delay_ms(timer.at));
        let refused = handle.is_none();
        clear_page_timeout(self.turn_timeout.replace(handle));
        if refused {
            self.turn_timer.borrow_mut().cancel();
            tracing::warn!("the page refused the turn deadline's timer");
        }
    }

    fn turn_timer_fired(&self, timer: ScheduledTurn) {
        if !self.turn_timer.borrow_mut().fired(timer) {
            return;
        }
        self.turn_timeout.take();
        let answer = self.turn_answer();
        let turn = (self.turn_timer.borrow_mut()).asked(answer, web_time::Instant::now());
        match turn {
            TimedTurn::Due => {
                let _ = self.signal.wake();
            }
            TimedTurn::Later(timer) => self.schedule_turn_timer(timer),
            TimedTurn::Unasked => {}
        }
    }

    /// Ask the handler for its wake deadline (`AppHandler::wake_deadline`) and
    /// arm a page timer (`setTimeout`) while the animation-frame loop may stand
    /// idle: when due, asks the open window for a frame, guarded against spin
    /// by [`WakeDeadline`](crate::owner::wake_deadline::WakeDeadline) and the
    /// count of frames that actually ran.
    fn arm_wake_deadline(&self) {
        let answer = if self.signal.accepting() && self.window.borrow().is_some() {
            self.app.wake_deadline().or_resume(None)
        } else {
            None
        };
        let now = web_time::Instant::now();
        let frames = self.frame_count.get();
        let turn = {
            let mut slot = self.wake_deadline.borrow_mut();
            let before = slot.0.armed();
            match slot.0.turn(answer, now, frames) {
                crate::owner::wake_deadline::WakeTurn::Wait(at) if Some(at) == before => return,
                other => other,
            }
        };
        match turn {
            crate::owner::wake_deadline::WakeTurn::Due(_) => {
                self.schedule_wake_timer(None);
                self.request_frame_for_deadline();
            }
            crate::owner::wake_deadline::WakeTurn::Wait(at) => {
                self.schedule_wake_timer(Some(at));
            }
            crate::owner::wake_deadline::WakeTurn::Idle => {
                self.schedule_wake_timer(None);
            }
        }
    }

    /// Schedule the page timer for a wake deadline at `armed`, cancelling any
    /// timer scheduled before.
    fn schedule_wake_timer(&self, armed: Option<web_time::Instant>) {
        let (generation, previous) = {
            let mut slot = self.wake_deadline.borrow_mut();
            slot.1 = slot
                .1
                .checked_add(1)
                .expect("BUG: a wake-deadline generation fits in u64");
            (slot.1, slot.2.take())
        };
        clear_page_timeout(previous);
        let Some(at) = armed else {
            return;
        };
        let delay = timeout_delay_ms(at);
        let state = Arc::downgrade(&self.key);
        let fire = Closure::once_into_js(move || {
            let Some(owner) = PageLoop::of(&state) else {
                return;
            };
            let now = web_time::Instant::now();
            let frames = owner.frame_count.get();
            let (current, due) = {
                let mut slot = owner.wake_deadline.borrow_mut();
                let current = slot.1 == generation;
                if current {
                    slot.2 = None;
                }
                (current, current && slot.0.take_due(now, frames))
            };
            if due {
                owner.request_frame_for_deadline();
            } else if current {
                owner.schedule_wake_timer(Some(at));
            }
        });
        if let Some(handle) = set_page_timeout(&fire, delay) {
            let mut slot = self.wake_deadline.borrow_mut();
            if slot.1 == generation {
                slot.2 = Some(handle);
            } else {
                drop(slot);
                clear_page_timeout(Some(handle));
            }
        } else {
            tracing::warn!("the page refused the wake deadline's timer");
        }
    }
}

/// Delay in whole milliseconds until `at`, rounded up so a page timer never
/// fires early, and capped at `i32::MAX`.
fn timeout_delay_ms(at: web_time::Instant) -> i32 {
    let millis = at
        .saturating_duration_since(web_time::Instant::now())
        .as_micros()
        .div_ceil(1000);
    i32::try_from(millis).unwrap_or(i32::MAX)
}

/// Schedule `callback` on the global `setTimeout` (works in browsers and Node,
/// returning the raw handle for [`clear_page_timeout`]).
fn set_page_timeout(callback: &JsValue, delay_ms: i32) -> Option<JsValue> {
    let global = js_sys::global();
    let set_timeout = js_sys::Reflect::get(&global, &JsValue::from_str("setTimeout"))
        .ok()
        .and_then(|value| value.dyn_into::<js_sys::Function>().ok())?;
    set_timeout
        .call2(&JsValue::NULL, callback, &JsValue::from(delay_ms))
        .ok()
}

/// Cancel a timeout handle returned by [`set_page_timeout`].
fn clear_page_timeout(handle: Option<JsValue>) {
    let Some(handle) = handle else {
        return;
    };
    let global = js_sys::global();
    if let Some(clear_timeout) = js_sys::Reflect::get(&global, &JsValue::from_str("clearTimeout"))
        .ok()
        .and_then(|value| value.dyn_into::<js_sys::Function>().ok())
    {
        let _ = clear_timeout.call1(&JsValue::NULL, &handle);
    }
}

/// Ask the browser for the next animation frame of the loop in `slot`.
fn request_frame(slot: &RafClosureSlot) {
    if let Some(window) = web_sys::window() {
        let _ = window.request_animation_frame(
            slot.borrow()
                .as_ref()
                .expect("BUG: the RAF closure slot is filled before a frame is asked for")
                .as_ref()
                .unchecked_ref(),
        );
    }
}

/// The page window's redraw requester: it marks the window's frame demand,
/// and the first request since the loop stopped wakes the owner, whose turn
/// resumes the loop.
pub(crate) struct FrameRequests {
    demand: Arc<crate::owner::frame_demand::FrameDemand>,
    signal: Weak<OwnerSignal>,
}

impl flui_platform::RedrawRequester for FrameRequests {
    fn request_redraw(&self) {
        if self.demand.request()
            && let Some(signal) = self.signal.upgrade()
        {
            // A failed wake leaves the signal's retry debt.
            let _ = signal.wake();
        }
    }
}

impl host::Loop for WebLoop {
    fn run(
        self: Rc<Self>,
        platform: Rc<dyn Platform>,
        handler: Rc<dyn AppHandler>,
    ) -> Result<(), PlatformError> {
        tracing::info!("Starting web platform");

        self.running.set(true);

        PageLoop::enter(&self);
        self.signal.start().map_err(|error| PlatformError::Init {
            message: error.to_string(),
        })?;

        // Display events wake the owner through the same signal; they are
        // observed from here on so the first snapshot already follows them.
        *self.display_observers.borrow_mut() =
            Some(Rc::clone(&self.displays).observe(&self.signal));

        // The page being hidden is the end of the session: the browser may
        // discard it without another event.
        let app = Rc::downgrade(&self.app);
        *self.page_observers.borrow_mut() = Some(self.page.listen(Box::new(move |phase| {
            if let Some(app) = app.upgrade() {
                Self::report_session_phase(&app, phase);
            }
        })));

        // Window creation is direct and always Ready. Wake and quit use the
        // shared owner signal, posted to the browser microtask queue.
        let hooks: Rc<dyn OwnerHooks> = Rc::new(DirectOwnerHooks::with_signal(
            Rc::clone(&platform),
            Arc::clone(&self.signal),
            &self.turn,
            Arc::new(|| {}),
        ));

        // The page's address is what opened it, reported before the handler
        // is bound so it waits for `ready`: the bootstrap's first Router
        // opens on it, as Flutter's web engine reads its initial route from
        // the location, keeping `location.href` verbatim under default path
        // routing (ADR-0330 §5) and normalizing `<base href>` subpaths or
        // hash mode when configured (ADR-0546).
        if let Some(address) = crate::owner::web_url::initial_page_address() {
            self.app
                .opened(crate::owner::opened::bounded(
                    [address],
                    [],
                    0,
                    flui_platform::OpenTarget::Application,
                    flui_platform::Launch::Cold,
                ))
                .or_contain((), "the page's address");
        }

        // Run the bootstrap synchronously — the browser's event loop is
        // already running. On `Err`, do NOT install the RAF loop over a
        // half-built page — return the failure instead. The page outlives
        // `run`: the handler stays bound, and the owner capability the
        // bootstrap keeps holds the platform and hooks the delivery holds
        // weakly.
        self.app.bind(handler, &platform, &hooks);
        self.app
            .ready(OwnerPlatform::new(Rc::clone(&platform), hooks))
            .inspect_err(|_| self.quit())
            .map_err(PlatformError::bootstrap)?;

        // Start the RAF loop
        self.start_raf_loop();
        // The owner turn or frame wake the bootstrap may have asked for.
        self.arm_deadlines();

        tracing::info!("Web platform ready");
        Ok(())
    }

    fn quit(&self) {
        tracing::info!("Web platform quit requested");
        self.signal.close_in(&self.turn);
        self.turn_timer.borrow_mut().cancel();
        clear_page_timeout(self.turn_timeout.take());
        self.schedule_wake_timer(None);
        let preferences = self.preferences.borrow_mut().take();
        drop(preferences);
        let display_observers = self.display_observers.borrow_mut().take();
        drop(display_observers);
        let page_observers = self.page_observers.borrow_mut().take();
        drop(page_observers);
        self.running.set(false);
        // Shutdown is committed: the handler hears the quit once, and its
        // panic reaches the Rust boundary. The handler is let go after.
        self.app.quit_requested().or_resume(());
        self.app.release();
    }

    fn request_exit_policy_reevaluation(&self) {
        // The page ends when its tab does: with no exit policy to ask, there
        // is nothing to re-evaluate.
    }
}

impl host::Launch for WebLoop {
    fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String> {
        self.launch.value(key)
    }

    fn page_origin(&self) -> Option<String> {
        web_sys::window()?.location().origin().ok()
    }

    fn answers_the_desktop(&self) -> bool {
        true
    }
}

/// The displays position is the loop's: it answers from the screens the table
/// made ([`WebHost::displays`]).
impl host::Displays<WebLoop> for WebLoop {
    fn snapshot(owner: &WebLoop) -> Result<DisplaySnapshot, PlatformError> {
        owner.displays.snapshot()
    }
}

/// The preference position is the loop's: it reads the source the table made
/// ([`WebHost::preferences`]) while the platform runs.
impl host::Preferences<WebLoop> for WebLoop {
    fn sample(owner: &WebLoop) -> Result<SystemPreferences, PlatformError> {
        if !owner.signal.accepting() {
            return Err(PlatformError::Preferences {
                message: "browser preference owner has stopped".into(),
            });
        }
        // Sample outside the borrow: the browser's answers must not observe
        // the host's own state held.
        let Some(source) = owner.preferences.borrow().clone() else {
            return Err(PlatformError::Preferences {
                message: "browser preference source is closed".into(),
            });
        };
        let preferences = source.sample()?;
        if !owner.signal.accepting() {
            return Err(PlatformError::Preferences {
                message: "browser preference owner stopped during sampling".into(),
            });
        }
        Ok(preferences)
    }

    fn delivered(owner: &WebLoop, values: &SystemPreferences) {
        let source = owner.preferences.borrow().clone();
        if let Some(source) = source {
            source.delivered(values);
        }
    }
}

/// The lifecycle position is the loop's: the page reports the end of its
/// session (`WebHost::page`) and nothing else.
impl host::Lifecycle<WebLoop> for WebLoop {
    fn release_session_end(_: &WebLoop) {
        // A page cannot be asked to wait, so the handler's answer is never
        // read and no session end is held open.
    }

    fn session_end_support(_: &WebLoop) -> flui_platform::SessionEndSupport {
        flui_platform::SessionEndSupport::NotifyOnly
    }

    fn activate(_: &WebLoop, _: bool) {
        // A page cannot bring its tab to the front.
    }
}

/// The frame request an animation-frame callback with `timestamp` (milliseconds on the page's
/// high-resolution timeline) stands for: the vsync is the browser's own frame time, rebased by its
/// age against `performance.now()`. A timestamp the page's clock cannot place (no `performance`,
/// or one ahead of it) is the callback's own arrival.
fn frame_request_for_animation_frame(timestamp: f64) -> flui_platform::FrameRequest {
    let age_ms = web_sys::window()
        .and_then(|window| window.performance())
        .map(|performance| performance.now() - timestamp)
        .filter(|age| age.is_finite() && *age >= 0.0)
        .unwrap_or(0.0);
    crate::frame_request_aged(std::time::Duration::from_secs_f64(age_ms / 1000.0))
}
