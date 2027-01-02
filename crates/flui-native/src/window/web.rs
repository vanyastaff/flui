//! The web window: [`WebWindow`], the page's one window, wrapping a
//! `<canvas>`, and the window-owned DOM subscriptions it registers
//! ([`Registration`]): only the exact canvas may have a live owner.
//!
//! The page has one window and the loop keeps its callbacks
//! (`owner::web`), so the window position tracks nothing of its own.

// This module is one of the workspace's sanctioned `unsafe` FFI islands —
// `wasm-bindgen`'s JS interop requires it, and the window's `Send`/`Sync`
// claims rest on the page having one thread, which `owner::web` enforces
// by refusing a `+atomics` build. The workspace lint `unsafe_code = "warn"` is
// opted out here, at the module boundary, rather than for the whole crate.
#![expect(
    unsafe_code,
    reason = "`wasm-bindgen` JS interop requires `unsafe`, and the window's `Send`/`Sync` claims rest on the page having one thread"
)]

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use flui_foundation::geometry::Size;
use wasm_bindgen::{JsCast, prelude::*};

use crate::{
    host,
    host::WindowFacets,
    host::WindowPositions,
    host_window::HostWindow,
    owner::OpenWindowError,
    owner::web::WebLoop,
    owner::window_delivery::WindowDelivery,
    text::WindowTextInput,
    window::screen_on::ScreenOn,
    window::state::{ReportedFacts, Sample, SampledGeometry, WindowStateCell},
};
use flui_platform::{
    AdmittedCommand, ApplyError, Brightness, Cursor, CursorError, CursorGrab, CursorImage,
    PlatformWindow, Unsupported, UnsupportedReason, WindowCapabilities, WindowCommand,
    WindowExecutionState, WindowGeometry, WindowId, WindowLevel, WindowMode, WindowOptions,
    WindowState,
};

use crate::owner::web::event::holds_pointer_lock;
use crate::owner::web::listener::{CanvasListener, HeardOnCanvas};
use crate::owner::web::{
    Accepting, CanvasEditor, CanvasFocus, CanvasKeys, CanvasRef, CanvasRegistration, CanvasTimer,
    HostDisplays, HostSlots, PointerCustody,
};

pub(crate) mod history;
mod leaving;
mod native_views;
mod page_screen;
mod root;
mod screen;

use crate::window::cursor_png;
use crate::window::keyboard::page::{
    layout_bottom, overlaid_keyboard, viewport_keyboard, virtual_keyboard,
};

use root::PageRoot;

/// Web window wrapping a `<canvas>` element
pub struct WebWindow {
    id: WindowId,
    canvas: web_sys::HtmlCanvasElement,
    /// What the window put in the page: the canvas's root or the page
    /// canvas's hosts. `None` once the window retired, which took them out.
    root: RefCell<Option<PageRoot>>,
    /// The hosts after the canvas, which the root keeps.
    slots: HostSlots,
    state: Rc<RefCell<WebWindowState>>,
    delivery: Rc<WindowDelivery>,
    registration: RefCell<Option<Registration>>,
    retire_frame_slot: RefCell<Option<Box<dyn FnOnce()>>>,
    drag: RefCell<Option<Box<dyn crate::owner::web::CanvasDrag>>>,
    /// What the table's window-level positions made for the window once its
    /// canvas registered; `None` before and once it retired.
    /// Its text input is the editor over the canvas and the field it serves.
    facets: RefCell<Option<WindowFacets>>,
    /// The platform's display state, which names the screen this window is on.
    displays: Rc<dyn HostDisplays>,
    /// How any thread asks for a frame: set when the loop opens the window.
    redraw: std::cell::OnceCell<Arc<crate::owner::web::FrameRequests>>,
    /// The published window state (ADR-0237).
    snapshot: Arc<WindowStateCell>,
    /// The last image cursor made into a CSS `cursor` value, with that
    /// value: an image the presentation sends again is not encoded again.
    cursor_image: RefCell<Option<(CursorImage, String)>>,
    /// Single-entry browser history and `popstate` bridge for system Back.
    system_navigation: Rc<history::WebSystemNavigation>,
    screen_on: ScreenOn<screen::LitScreen>,
    /// The question before the page goes, while the window holds unsaved work.
    leaving: RefCell<Option<leaving::LeaveQuestion>>,
    /// Whether the page is wanted fullscreen, and the orientation it holds.
    page_screen: Rc<page_screen::PageScreen>,
    native_views: Rc<native_views::PageViews>,
}

/// What the layout, focus and visibility observers need to republish the
/// window state after they changed it.
#[derive(Clone)]
pub(crate) struct StatePublisher {
    cell: Arc<WindowStateCell>,
    canvas: web_sys::HtmlCanvasElement,
    slots: HostSlots,
    state: Rc<RefCell<WebWindowState>>,
    delivery: Rc<WindowDelivery>,
    displays: Rc<dyn HostDisplays>,
}

impl StatePublisher {
    /// The page's report of the window now; a box that is no extent costs it
    /// its geometry and nothing else.
    fn sample(&self) -> Sample {
        sample_state(
            &self.canvas,
            &self.slots,
            &self.state,
            self.displays.current_display(),
            self.delivery.hovered(),
        )
    }

    /// The published state for a caller that reads the window
    /// (`PlatformWindow::state`), read from the page again first when
    /// something invalidated it. A revision the read publishes is announced
    /// at the owner's turn, never from the read.
    fn current(&self) -> WindowState {
        self.cell.read(&self.delivery, || self.sample())
    }

    /// The page reported a change: read the window again, and raise
    /// `WindowHandler::state_changed` when that produced a new revision.
    pub(crate) fn publish(&self) {
        self.cell.publish_report(&self.delivery, || self.sample());
    }

    /// Tells that the browser turns no screen: the window has neither
    /// orientation capability from then on.
    fn turns_no_screen(&self) -> Rc<dyn Fn()> {
        let publisher = self.clone();
        Rc::new(move || {
            publisher.state.borrow_mut().turns_no_screen = true;
            publisher.publish();
        })
    }

    /// Read the page again for the window's state publisher, announcing
    /// nothing.
    fn read(&self) -> crate::owner::window_delivery::Publication {
        self.cell.refresh(&self.delivery, || self.sample())
    }
}

/// Have the page's document leave fullscreen, if something of it is.
fn leave_fullscreen(canvas: &web_sys::HtmlCanvasElement) {
    if let Some(document) = canvas.owner_document()
        && document.fullscreen_element().is_some()
    {
        document.exit_fullscreen();
    }
}

/// Whether `canvas` is fullscreen, or an element that holds it: another element
/// of the page (a video) can be fullscreen while this window is not, and an
/// application that wraps the canvas in a container makes that container
/// fullscreen.
fn is_fullscreen(canvas: &web_sys::HtmlCanvasElement) -> bool {
    canvas.owner_document().is_some_and(|document| {
        document
            .fullscreen_element()
            .is_some_and(|element| element.contains(Some(canvas)))
    })
}

/// The window as the page reports it now. A canvas has no frame, no global
/// position and no limits of its own; the layout sets its size.
fn sample_state(
    canvas: &web_sys::HtmlCanvasElement,
    slots: &HostSlots,
    state: &RefCell<WebWindowState>,
    display: Option<flui_platform::DisplayId>,
    hovered: bool,
) -> Sample {
    let (title, size, focused, hidden, execution, turns_no_screen, metrics) = {
        let state = state.borrow();
        (
            state.title.clone(),
            Size::new(state.width, state.height),
            state.focused,
            state.hidden,
            state.execution,
            state.turns_no_screen,
            // The backing store is the drawable area; an empty box is none.
            flui_foundation::geometry::WindowMetrics::try_new(
                flui_foundation::geometry::DeviceSize::new(
                    i32::try_from(state.backing.width).unwrap_or(i32::MAX),
                    i32::try_from(state.backing.height).unwrap_or(i32::MAX),
                ),
                state.scale_factor,
            )
            .ok(),
        )
    };
    let fullscreen = is_fullscreen(canvas);
    let geometry = flui_platform::WindowExtent::try_new(size).map(|extent| SampledGeometry {
        outer: WindowGeometry::unplaced(extent),
        content: extent,
        normal: None,
    });
    Sample::read(geometry, |state| {
        let state = state
            .with_mode(if fullscreen {
                WindowMode::Fullscreen
            } else {
                WindowMode::Normal
            })
            // A page cannot hide its canvas from the user: it is shown.
            .with_visible(true)
            .with_title(Some(title))
            .with_resizable(false)
            .with_frame(flui_platform::WindowFrame::None)
            .with_display(display);
        ReportedFacts {
            metrics,
            brightness: page_appearance(),
            // The viewport's unsafe bands where they cover the canvas, and the
            // keyboard over it.
            insets: flui_platform::WindowInsets::ZERO
                .try_with_safe_area(safe_area_over(canvas, slots, size))
                .unwrap_or(flui_platform::WindowInsets::ZERO)
                .with_keyboard(keyboard_over(canvas, size.height)),
            execution,
            occluded: hidden,
            hovered,
            // A page has no activation apart from the canvas's focus.
            focus: flui_platform::WindowFocus::reported(focused, focused),
            capabilities: page_capabilities(turns_no_screen),
            // The user can resize the browser window, which this host does
            // not read as a placement: it cannot tell.
            interaction: flui_platform::WindowInteraction::Unknown,
            // The page's pointer lock, as the browser holds it: it answers a
            // request later, and ends the lock on Escape and on blur.
            cursor_grab: if holds_pointer_lock(canvas) {
                CursorGrab::Locked
            } else {
                CursorGrab::None
            },
            // A page has no levels among the desktop's windows.
            level: WindowLevel::Normal,
            // No material: the page draws nothing behind the canvas.
            backdrop: false,
        }
        .onto(state)
    })
}

/// The soft keyboard over `canvas`, at rest where it is: the browser names
/// no motion. Where the browser has `navigator.virtualKeyboard`, which the
/// window asks to overlay the page's content, the keyboard's own
/// rectangle; otherwise the layout viewport below the visual viewport, which
/// the keyboard takes when it shrinks only the visual viewport (Safari and
/// Firefox). A page zoomed in by a pinch has a smaller
/// visual viewport with no keyboard, so it reports none; a keyboard that
/// resizes the layout viewport resizes the canvas instead and covers none of
/// it. Where the keyboard rests is `keyboard::placement`'s rule, shared with
/// iOS: a docked keyboard's rectangle reaches the layout viewport's bottom,
/// or the canvas's where the canvas ends above it, and one that ends above
/// that floats. The rule is read in the page's own CSS pixels, and the
/// keyboard then goes out in the logical pixels of a window `logical_height`
/// tall, whatever transform scales the canvas on screen.
fn keyboard_over(
    canvas: &web_sys::HtmlCanvasElement,
    logical_height: f64,
) -> flui_platform::SoftKeyboard {
    use crate::window::keyboard;
    let hidden = flui_platform::SoftKeyboard::HIDDEN;
    let Some(window) = web_sys::window() else {
        return hidden;
    };
    let Some(frame) = overlaid_keyboard(&window)
        .or_else(|| viewport_keyboard(&window))
        // A keyboard with no area covers nothing, and the canvas is not
        // laid out again to say so.
        .filter(|frame| frame.width > 0.0 && frame.height > 0.0)
    else {
        return hidden;
    };
    // The frames are in client coordinates: into the canvas's.
    let bounds = canvas.get_bounding_client_rect();
    let layout = layout_bottom(&window).map_or(f64::INFINITY, |bottom| bottom - bounds.top());
    let placement = keyboard::placement(
        Size::new(bounds.width(), bounds.height()),
        keyboard::Frame {
            x: frame.x - bounds.left(),
            y: frame.y - bounds.top(),
            ..frame
        },
        layout.min(bounds.height()),
    );
    // The box a transform scales is measured scaled, and the window's size
    // is not.
    let scale = logical_height / bounds.height();
    if !scale.is_finite() || scale <= 0.0 {
        return hidden;
    }
    flui_platform::SoftKeyboard::try_at_rest(keyboard::scaled(placement, scale)).unwrap_or(hidden)
}

/// The safe area of `canvas`, a window `logical` in size: the bands of the
/// layout viewport that `env(safe-area-inset-*)` names unsafe (a notch, the
/// rounded corners, a home indicator), read from the text-input host's
/// padding, where they cover the canvas (`safe_area::within`). The bands
/// are all zero unless the page asks to cover the whole display
/// (`viewport-fit=cover`, which the page `flui-cli` writes does), and the
/// canvas is not measured then.
fn safe_area_over(
    canvas: &web_sys::HtmlCanvasElement,
    slots: &HostSlots,
    logical: Size<f64>,
) -> flui_foundation::geometry::EdgeInsets {
    use crate::window::safe_area;
    let zero = flui_foundation::geometry::EdgeInsets::ZERO;
    let edges = slots.unsafe_edges();
    if edges == zero {
        return zero;
    }
    // The bands are edges of the layout viewport, whose size is the
    // window's inner size; `documentElement.clientHeight` is the document's
    // height in quirks mode, which would put the bottom band below the page.
    let Some(window) = web_sys::window() else {
        return zero;
    };
    let side = |size: Result<JsValue, JsValue>| size.ok().as_ref().and_then(JsValue::as_f64);
    let (Some(width), Some(height)) = (side(window.inner_width()), side(window.inner_height()))
    else {
        return zero;
    };
    let viewport = Size::new(width, height);
    let bounds = canvas.get_bounding_client_rect();
    safe_area::within(
        viewport,
        edges,
        safe_area::Placement {
            x: bounds.left(),
            y: bounds.top(),
            width: bounds.width(),
            height: bounds.height(),
        },
        logical,
    )
}

/// The user's color scheme as the page sees it (`prefers-color-scheme`).
fn page_appearance() -> Brightness {
    if dark_scheme_query().is_some_and(|query| query.matches()) {
        Brightness::Dark
    } else {
        Brightness::Light
    }
}

struct WebWindowState {
    title: String,
    width: f64,
    height: f64,
    scale_factor: flui_foundation::geometry::DevicePixelRatio,
    /// Whether the last pixel ratio read was refused, so a run of refusals
    /// is reported once.
    scale_streak: crate::display::scale::ScaleStreak,
    /// The canvas's backing store, which is the surface's physical size.
    backing: DeviceSize,
    focused: bool,
    /// The document is hidden (a background tab, a minimized browser window, a
    /// locked screen): the canvas stays shown and is occluded.
    hidden: bool,
    /// What the Page Lifecycle API last said: a frozen page runs no script.
    execution: WindowExecutionState,
    /// The browser answered that it turns no screen, as every desktop's does.
    turns_no_screen: bool,
}

/// The canvas's current CSS box in CSS pixels and the device pixel ratio,
/// read from the live layout. `None` when the box is empty — a canvas that
/// is `display: none`, or not yet laid out — since an empty surface is not
/// a size to configure a swapchain for.
fn layout_size(canvas: &web_sys::HtmlCanvasElement) -> Option<(f64, f64, f64)> {
    let window = web_sys::window()?;
    let width = canvas.client_width();
    let height = canvas.client_height();
    (width > 0 && height > 0).then(|| (width as f64, height as f64, window.device_pixel_ratio()))
}

/// The page's `prefers-color-scheme: dark` query; `None` where the browser
/// cannot evaluate it, which reads as light.
pub(crate) fn dark_scheme_query() -> Option<web_sys::MediaQueryList> {
    web_sys::window()?
        .match_media("(prefers-color-scheme: dark)")
        .ok()
        .flatten()
}

/// A canvas size in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeviceSize {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl DeviceSize {
    /// `logical × scale`, rounded: the device pixels a box probably covers.
    /// The browser snaps a box to device pixels from its position too, so
    /// this can be a pixel off the size it really laid out.
    fn estimate(width: f64, height: f64, scale: f64) -> Self {
        Self {
            width: (width * scale).round() as u32,
            height: (height * scale).round() as u32,
        }
    }
}

/// Size the canvas's backing store so the surface renders one texel per
/// device pixel, through the canvas's one writer (`CanvasWrites`), which
/// skips an unchanged side: assigning `width`/`height` clears a canvas even to
/// the same value.
fn apply_backing_size(writes: &crate::owner::web::CanvasWrites, size: DeviceSize) {
    writes.set_store_size(size.width, size.height);
}

/// Pin, as its inline CSS size, each side of a page canvas's box that is the
/// size of its backing store. A side the page leaves to the canvas's own size
/// (no CSS width or height, or `auto`) is as many CSS pixels as the
/// `width`/`height` attributes, where [`apply_backing_size`] writes the store
/// computed from that box: unpinned, the box grows at every report at a pixel
/// ratio above 1 or with padding, and shrinks below 1.
///
/// Scaling the store past the box finds those sides (past it, so that a CSS
/// minimum the box sits on hides none): a side laid out from the store's size
/// moves. One the page sized, or one laid out from the store's aspect ratio
/// alone (a CSS width with an `auto` height), stays and is left to the page.
/// The pin is the computed size, which is the box under any `box-sizing`. It
/// is set once, when the window opens, before any surface draws into the
/// store the probe clears, and as an inline style it outranks a page rule
/// that applies later: a page that restyles the canvas gives it a CSS size.
fn pin_store_sized_box(
    window: &web_sys::Window,
    canvas: &web_sys::HtmlCanvasElement,
    writes: &crate::owner::web::CanvasWrites,
) {
    let store = (canvas.width(), canvas.height());
    let before = (canvas.client_width(), canvas.client_height());
    // One whole factor for both sides keeps the store's aspect ratio.
    let (width, height) = (store.0.max(1), store.1.max(1));
    let factor = before
        .0
        .unsigned_abs()
        .div_ceil(width)
        .max(before.1.unsigned_abs().div_ceil(height))
        .saturating_add(1);
    writes.set_store_size(width.saturating_mul(factor), height.saturating_mul(factor));
    let after = (canvas.client_width(), canvas.client_height());
    writes.set_store_size(store.0, store.1);
    if after == before {
        return;
    }
    let Some(computed) = window.get_computed_style(canvas).ok().flatten() else {
        tracing::warn!("the canvas has no computed style; its box follows its backing store");
        return;
    };
    let style = canvas.style();
    for (side, follows_store) in [
        ("width", after.0 != before.0),
        ("height", after.1 != before.1),
    ] {
        if follows_store && let Ok(size) = computed.get_property_value(side) {
            let _ = style.set_property(side, &size);
        }
    }
}

impl WebWindow {
    /// Create a new WebWindow backed by a `<canvas>` element.
    ///
    /// The page's own `<canvas id="flui-canvas">` when it supplies one, with
    /// the text-input and semantics hosts inserted after it; otherwise a root
    /// of the host's own (`flui-view`, fixed over the viewport) appended to
    /// `<body>`, holding a canvas and the two hosts (see `root`).
    ///
    /// # Size: the canvas's CSS box is the window
    ///
    /// A browser has no window to size; it has a page with a layout. The
    /// window's logical size is therefore the canvas's CSS box, read from
    /// the live layout, and it is the page's to set: a canvas the page put
    /// in the document keeps whatever styling the page gave it (`width:
    /// 100vw; height: 100vh`, a fixed frame, a flex child — all fine), and
    /// a canvas this constructor creates fills its root, which covers the
    /// layout viewport (`position: fixed; inset: 0`) rather than `100vh`,
    /// which on a phone is the viewport with the browser's toolbars hidden
    /// and runs under them while they show; that is what an application
    /// with no page of its own means. A side the page leaves to
    /// the canvas's own size is the backing store's, which the window
    /// writes, so it is pinned at the box it has when the window opens (see
    /// `pin_store_sized_box`). The requested
    /// `width`/`height` are the fallback only for a canvas whose box is
    /// empty at construction (`display: none`, or not yet laid out) and are
    /// applied as its CSS size then; a caller that wants a fixed size
    /// otherwise sets it in CSS. The backing store follows the box at the
    /// device pixel ratio, and the window keeps both in step with the
    /// layout afterwards (a `ResizeObserver` on the canvas plus the window's
    /// `resize` event for zoom), dispatching a resize to the embedder each
    /// time they change.
    ///
    /// # Errors
    /// [`OpenWindowError::Backend`] when the browser environment lacks the
    /// pieces this needs (no global window/document/body) or the canvas
    /// element cannot be created.
    pub(crate) fn try_new(
        id: WindowId,
        title: &str,
        width: f64,
        height: f64,
        displays: Rc<dyn HostDisplays>,
        delivery: WindowDelivery,
    ) -> Result<Self, OpenWindowError> {
        fn backend(message: impl Into<String>) -> OpenWindowError {
            OpenWindowError::Backend {
                message: message.into(),
            }
        }

        let window = web_sys::window().ok_or_else(|| backend("no global window"))?;
        let document = window.document().ok_or_else(|| backend("no document"))?;

        // The page's own canvas, or a root of the host's own. A page canvas
        // with a live owner is refused before anything is added beside it or
        // its sizing, focusability or title changes; the claim compares the
        // actual DOM object, never its label.
        let (root, claim) = if let Some(canvas) =
            PageRoot::page_canvas(&document).map_err(backend)?
        {
            let claim = CanvasClaim::acquire(&canvas)?;
            let root = PageRoot::adopt(&document, canvas).map_err(|error| {
                backend(format!("the page's canvas could not be hosted: {error:?}"))
            })?;
            (root, claim)
        } else {
            let root = PageRoot::make(&document)
                .map_err(|error| backend(format!("the page root could not be made: {error:?}")))?;
            let claim = CanvasClaim::acquire(root.canvas())?;
            (root, claim)
        };
        let canvas = root.canvas().clone();
        let slots = root.slots().clone();

        if root.is_page_canvas() {
            pin_store_sized_box(&window, &canvas, &slots.canvas_writes);
        }

        // The layout's box is the size; the requested size is the fallback
        // for a canvas that has none yet, and becomes its CSS size then —
        // including for a canvas this constructor created, whose viewport
        // styling above is then overridden by the fixed size: a page that
        // gives the canvas no box at construction (a `display: none`
        // ancestor, say) gets the requested size rather than nothing.
        let (width, height, reported_scale) = layout_size(&canvas).unwrap_or_else(|| {
            let style = canvas.style();
            let _ = style.set_property("width", &format!("{width}px"));
            let _ = style.set_property("height", &format!("{height}px"));
            (width, height, window.device_pixel_ratio())
        });
        // The pixel ratio by the hosts' one rule; nothing is borrowed here.
        let mut scale_streak = crate::display::scale::ScaleStreak::default();
        let (scale_factor, refused) = scale_streak.read(reported_scale, "devicePixelRatio");
        if let Some(refused) = refused {
            refused.report();
        }
        let backing = DeviceSize::estimate(width, height, scale_factor.get());
        apply_backing_size(&slots.canvas_writes, backing);

        // Make canvas focusable for keyboard events
        if let Err(error) = slots.canvas_writes.set("tabindex", "0") {
            tracing::debug!(?error, "the canvas takes no focus from the keyboard");
        }

        // Every touch on the canvas is the application's: with the default
        // `touch-action`, the browser claims a touch that moves past its
        // slop for its own panning or zooming and cancels the pointer, so a
        // swipe, a drag or a pinch dies a few pixels in. Set inline, so a
        // page's stylesheet cannot hand the gestures back to the browser.
        let _ = canvas.style().set_property("touch-action", "none");

        // The focus the application shows is a widget's. The browser's own
        // ring would stand around the whole canvas at the first key press.
        let _ = canvas.style().set_property("outline", "none");

        // Set page title
        document.set_title(title);

        let state = WebWindowState {
            title: title.to_string(),
            width,
            height,
            scale_factor,
            scale_streak,
            backing,
            focused: effective_focus(&canvas),
            hidden: document.hidden(),
            execution: WindowExecutionState::Running,
            turns_no_screen: false,
        };

        let state = Rc::new(RefCell::new(state));
        let initial = sample_state(&canvas, &slots, &state, displays.current_display(), false);
        let delivery = Rc::new(delivery);
        let system_navigation = history::WebSystemNavigation::new(&delivery);
        let registration = Registration::new(&canvas, claim);
        let native_views = native_views::PageViews::new(
            &canvas,
            registration.editor_slot(),
            &state,
            &delivery,
            registration.accepting(),
            &registration.heard,
        );
        Ok(Self {
            id,
            registration: RefCell::new(Some(registration)),
            retire_frame_slot: RefCell::new(None),
            drag: RefCell::new(None),
            facets: RefCell::new(None),
            canvas,
            root: RefCell::new(Some(root)),
            slots,
            state,
            delivery,
            displays,
            redraw: std::cell::OnceCell::new(),
            snapshot: Arc::new(WindowStateCell::open(initial)),
            cursor_image: RefCell::new(None),
            system_navigation,
            screen_on: ScreenOn::default(),
            leaving: RefCell::new(None),
            page_screen: Rc::default(),
            native_views,
        })
    }

    /// The handle by which an observer republishes this window's state.
    pub(crate) fn publisher(&self) -> StatePublisher {
        StatePublisher {
            cell: Arc::clone(&self.snapshot),
            canvas: self.canvas.clone(),
            slots: self.slots.clone(),
            state: Rc::clone(&self.state),
            delivery: Rc::clone(&self.delivery),
            displays: Rc::clone(&self.displays),
        }
    }

    /// A handle for the window's layout-tracking listeners:
    /// re-reads the canvas's CSS box and the device pixel ratio, and, when
    /// either or the backing size changed, resizes the backing store, updates
    /// the tracked size and dispatches a resize followed by a frame request.
    /// A no-op when nothing changed (a `ResizeObserver` reports once on
    /// registration, and a `resize` event fires for scrolls on some mobile
    /// browsers).
    fn layout_sync(&self) -> LayoutSync {
        LayoutSync {
            canvas: self.canvas.clone(),
            state: Rc::clone(&self.state),
            delivery: Rc::clone(&self.delivery),
            publisher: self.publisher(),
            observed: Cell::new(None),
        }
    }

    /// Register the canvas's listeners: the drag transport's first, so the
    /// drag source learns of a press before the press is dispatched (the
    /// runtime may start a session from inside that dispatch); then the
    /// input's, which end the pointer sequences a lost focus or a hidden page
    /// leaves before the window's own listeners report the change (its
    /// callback may close the window); then the window's own, and its text
    /// input over the input's key route. Failure rolls back the installed
    /// prefix through the registration's `Drop`.
    pub(crate) fn install(
        &self,
        input_latency: flui_platform::InputLatency,
        transfer: &Rc<dyn crate::owner::web::HostDrag>,
        input: &dyn crate::owner::web::HostInput,
        positions: &WindowPositions<CanvasRef>,
        retire_frame_slot: impl FnOnce() + 'static,
    ) -> Result<(), OpenWindowError> {
        let mut registration = self
            .registration
            .borrow_mut()
            .take()
            .expect("BUG: newly opened window owns its registration");
        let drag = Rc::clone(transfer).register(&self.canvas, &self.delivery, &mut registration)?;
        let pixel_ratio = {
            let state = Rc::clone(&self.state);
            Rc::new(move || state.borrow().scale_factor)
        };
        let keys = input.register(
            &self.canvas,
            &self.delivery,
            input_latency,
            pixel_ratio,
            &mut registration,
        )?;
        let focus = self.register_focus_events(&keys, &mut registration)?;
        let canvas = CanvasRef {
            canvas: self.canvas.clone(),
            slots: self.slots.clone(),
            accepting: registration.accepting(),
            heard: Rc::clone(&registration.heard),
            keys,
            editor: Rc::clone(&focus) as Rc<dyn CanvasEditor>,
            field: Rc::default(),
            views: self.native_views.scope(),
        };
        let facets = positions.for_window(&canvas);
        let visibility = Rc::new(self.visibility_sync(Rc::clone(&registration.accepting)));
        let observer = Rc::clone(&visibility);
        registration.listen(
            visibility.document.as_ref(),
            "visibilitychange",
            Rc::new({
                let views = Rc::clone(&self.native_views);
                move |_: web_sys::Event| {
                    observer.sync();
                    views.visibility_changed();
                }
            }),
        )?;
        self.register_layout_events(&mut registration)?;
        self.register_appearance_events(&mut registration)?;
        self.register_page_lifecycle_events(&mut registration)?;
        self.register_fullscreen_events(&mut registration)?;
        self.register_pointer_lock_events(&mut registration)?;
        self.register_keyboard_events(&mut registration)?;
        self.register_context_loss_events(&mut registration)?;
        self.register_history_events(&mut registration)?;
        // Host registration calls can change native state before its listeners
        // exist. Reconcile after successful installation, before Created.
        focus.sync();
        visibility.sync();
        drag.arm();
        *self.drag.borrow_mut() = Some(drag);
        *self.facets.borrow_mut() = Some(facets);
        *self.registration.borrow_mut() = Some(registration);
        *self.retire_frame_slot.borrow_mut() = Some(Box::new(retire_frame_slot));
        Ok(())
    }

    /// The window's focus: the canvas's focus area gaining or losing the
    /// page's focus, a move within it being no change.
    fn register_focus_events(
        &self,
        keys: &Rc<dyn CanvasKeys>,
        registration: &mut Registration,
    ) -> Result<Rc<FocusSync>, OpenWindowError> {
        let focus = Rc::new(self.focus_sync(registration.editor_slot(), Rc::clone(keys)));
        let browser = web_sys::window().expect("BUG: construction verified browser");
        let settled = registration.timer({
            let (focus, views) = (Rc::clone(&focus), Rc::clone(&self.native_views));
            move || {
                focus.sync();
                views.keyboard_moved();
            }
        });
        for target in [self.canvas.as_ref(), browser.as_ref()] {
            for kind in ["focus", "blur"] {
                let (focus, settled) = (Rc::clone(&focus), Rc::clone(&settled));
                let views = Rc::clone(&self.native_views);
                let canvas = self.canvas.clone();
                registration.listen(
                    target,
                    kind,
                    Rc::new(move |event: web_sys::Event| {
                        if views.are_in_the_page() {
                            // A press in an `iframe` takes the focus from the canvas first and
                            // names the `iframe` later, by no event of this page.
                            settled.arm(std::time::Duration::ZERO);
                        } else if !is_focus_handoff(&canvas, &event) {
                            focus.sync();
                        }
                    }),
                )?;
            }
        }
        Ok(focus)
    }

    /// Keep the canvas's backing store and the window's tracked size in step
    /// with its CSS box — see `WebWindow::try_new`'s "Size" section. A
    /// `ResizeObserver` on the canvas sees every layout change (a viewport
    /// resize under `100vw`, a container reflow, a style change). Where the
    /// browser observes the device-pixel content box (Chrome, Firefox), a report
    /// carries the exact backing size, and observers of the CSS content and border
    /// boxes report a reflow or a change of padding that leaves the rounded
    /// device-pixel box as it was. A window dragged to a display of another
    /// scale moves the device pixel ratio and keeps its CSS box: Safari's CSS-box
    /// observer and the window's `resize` event miss that, and the device-pixel
    /// box misses it while its rounded size stays (a small canvas), so a
    /// pixel-ratio watch of the window's own reports it everywhere. `resize` is
    /// kept for page zoom, which also arms a watch the browser refused.
    /// `LayoutSync::sync` is a no-op when nothing changed, so the overlapping
    /// sources cost nothing.
    fn register_layout_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let sync = Rc::new(self.layout_sync());
        let (observer_sync, views) = (Rc::clone(&sync), Rc::clone(&self.native_views));
        registration.observe(move |report| {
            observer_sync.observe(report);
            // A press may come before the frame of the new size.
            views.stand_with_the_canvas();
        })?;
        let ratio_sync = Rc::clone(&sync);
        // Owned by the `resize` listener, so the registration's teardown removes
        // the query with it.
        let ratio = self.displays.watch_pixel_ratio(
            &Accepting::reading(&registration.accepting),
            Box::new(move || ratio_sync.sync()),
        );
        let browser =
            web_sys::window().expect("BUG: window construction verified browser environment");
        let (slots, views) = (self.slots.clone(), Rc::clone(&self.native_views));
        registration.listen(
            browser.as_ref(),
            "resize",
            Rc::new(move |_: web_sys::Event| {
                if let Some(ratio) = &ratio {
                    ratio.arm_if_unarmed();
                }
                // A rotation resizes the viewport and moves the safe area.
                slots.forget_unsafe_edges();
                sync.sync();
                views.stand_with_the_canvas();
            }),
        )?;
        self.register_orientation_events(registration)
    }

    /// `popstate` on `window`: reconciles multi-entry browser Back, Forward and
    /// history jumps (ADR-0546) and single-entry Back sentinels through
    /// [`WebSystemNavigation`].
    fn register_history_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let browser =
            web_sys::window().expect("BUG: window construction verified browser environment");
        let system_navigation = Rc::clone(&self.system_navigation);
        registration.listen(
            browser.as_ref(),
            "popstate",
            Rc::new(move |event: web_sys::Event| {
                system_navigation.handle_popstate(&event);
            }),
        )
    }

    /// A turn of the screen half a circle (landscape left to landscape
    /// right) changes no size, so no resize reports it, yet swaps the
    /// left and right safe-area bands: `screen.orientation`'s `change`, or
    /// the window's `orientationchange` where the browser has no
    /// `screen.orientation`, reads them again.
    fn register_orientation_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let browser =
            web_sys::window().expect("BUG: window construction verified browser environment");
        let orientation = browser
            .screen()
            .ok()
            .and_then(|screen| {
                js_sys::Reflect::get(&screen, &JsValue::from_str("orientation")).ok()
            })
            .and_then(|orientation| orientation.dyn_into::<web_sys::EventTarget>().ok());
        let (target, kind) = orientation.as_ref().map_or_else(
            || {
                (
                    AsRef::<web_sys::EventTarget>::as_ref(&browser),
                    "orientationchange",
                )
            },
            |orientation| (orientation, "change"),
        );
        let slots = self.slots.clone();
        let publisher = self.publisher();
        registration.listen(
            target,
            kind,
            Rc::new(move |_: web_sys::Event| {
                slots.forget_unsafe_edges();
                publisher.publish();
            }),
        )
    }

    /// Report `prefers-color-scheme` flips. The query list fires `change` only
    /// when its `matches` flips, so every event is a real change; a browser that
    /// cannot evaluate the query has nothing to report.
    fn register_appearance_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let Some(query) = dark_scheme_query() else {
            return Ok(());
        };
        let delivery = Rc::clone(&self.delivery);
        registration.listen(
            query.as_ref(),
            "change",
            Rc::new(move |_: web_sys::Event| {
                delivery.publish_state();
            }),
        )
    }

    /// `freeze` and `resume` (Page Lifecycle): a frozen page runs no script at
    /// all, so the window is `Suspended` from the last event it can handle until
    /// `resume`. A browser without the API never raises them and the window stays
    /// `Running`.
    fn register_page_lifecycle_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let document = self.document();
        let execution = Rc::new(self.execution_sync());
        for (kind, state) in [
            ("freeze", WindowExecutionState::Suspended),
            ("resume", WindowExecutionState::Running),
        ] {
            let execution = Rc::clone(&execution);
            registration.listen(
                document.as_ref(),
                kind,
                Rc::new(move |_: web_sys::Event| execution.set(state)),
            )?;
        }
        Ok(())
    }

    /// `fullscreenchange` and `fullscreenerror`: the browser answers
    /// `requestFullscreen`, Escape and the user's own exit with these events, so
    /// the published state is read again here and nowhere else. A page that is
    /// there is given the orientation it holds.
    fn register_fullscreen_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let document = self.document();
        for kind in ["fullscreenchange", "fullscreenerror"] {
            let publisher = self.publisher();
            let (canvas, screen) = (self.canvas.clone(), Rc::clone(&self.page_screen));
            let (views, redraw) = (Rc::clone(&self.native_views), self.redraw.get().cloned());
            registration.listen(
                document.as_ref(),
                kind,
                Rc::new(move |_: web_sys::Event| {
                    if is_fullscreen(&canvas) {
                        screen.ask_again(publisher.turns_no_screen());
                    }
                    if views.covering_changed()
                        && let Some(redraw) = &redraw
                    {
                        flui_platform::RedrawRequester::request_redraw(&**redraw);
                    }
                    publisher.publish();
                }),
            )?;
        }
        Ok(())
    }

    /// `pointerlockchange` and `pointerlockerror`: the browser answers
    /// `requestPointerLock` later, and ends a lock on Escape, on blur and when
    /// the tab is hidden, with these events, so the snapshot's grab is read
    /// again here. A lock the canvas still holds when the window retires is
    /// let go: nothing would hold the pointer for it afterwards.
    fn register_pointer_lock_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let document = self.document();
        for kind in ["pointerlockchange", "pointerlockerror"] {
            let publisher = self.publisher();
            registration.listen(
                document.as_ref(),
                kind,
                Rc::new(move |_: web_sys::Event| {
                    publisher.publish();
                }),
            )?;
        }
        let canvas = self.canvas.clone();
        registration.on_retire(Box::new(move || release_pointer_lock(&canvas)));
        Ok(())
    }

    /// The keyboard moving over the canvas: `navigator.virtualKeyboard`'s
    /// `geometrychange` where the browser has it, which the page then asks to
    /// overlay its content until the window retires, and whatever moves the
    /// canvas in the viewport without a layout of its own (the page or an
    /// ancestor scrolling, the visual viewport resizing or panning as the
    /// browser scrolls the focused field into view).
    fn register_keyboard_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        let browser =
            web_sys::window().expect("BUG: window construction verified browser environment");
        let overlays = JsValue::from_str("overlaysContent");
        if let Some(keyboard) = virtual_keyboard(&browser) {
            // The window lays its content out around the keyboard itself
            // (ADR-0277 §4): the browser keeps the viewport whole and does not
            // scroll the canvas, and names the keyboard's rectangle instead.
            // The setting is the page's, so the page gets back what it had
            // when the window retires or fails to install; a browser that
            // refuses keeps reporting through the viewport.
            let previous = js_sys::Reflect::get(&keyboard, &overlays).unwrap_or(JsValue::FALSE);
            let _ = js_sys::Reflect::set(&keyboard, &overlays, &JsValue::TRUE);
            let restored = keyboard.clone();
            registration.on_retire(Box::new(move || {
                let _ = js_sys::Reflect::set(&restored, &overlays, &previous);
            }));
            let publisher = self.publisher();
            registration.listen(
                &keyboard,
                "geometrychange",
                Rc::new(move |_: web_sys::Event| {
                    publisher.publish();
                }),
            )?;
        }
        let publisher = self.publisher();
        let slots = self.slots.clone();
        let moved = crate::owner::web::listener::viewport_listeners(
            &Accepting::reading(&registration.accepting),
            move || {
                // A visual-viewport change or an orientation change can move
                // the safe area.
                slots.forget_unsafe_edges();
                publisher.publish();
            },
        )?;
        registration.listeners.extend(moved);
        Ok(())
    }

    /// Tell the presentation when the canvas's WebGL context goes and comes back,
    /// as the surface becoming unavailable and available again.
    ///
    /// The browser takes a context away whenever it reclaims GPU memory, often from
    /// a tab nobody is looking at. `preventDefault` on the loss is what asks the
    /// browser to restore the context later; without it the context is gone for
    /// good. Everything built on the lost context is dead either way, so the
    /// restoration is reported too and the presentation rebuilds on it.
    fn register_context_loss_events(
        &self,
        registration: &mut Registration,
    ) -> Result<(), OpenWindowError> {
        for (kind, change) in [
            ("webglcontextlost", flui_platform::SurfaceChange::Release),
            (
                "webglcontextrestored",
                flui_platform::SurfaceChange::Rebuild,
            ),
        ] {
            let delivery = Rc::clone(&self.delivery);
            registration.listen(
                self.canvas.as_ref(),
                kind,
                Rc::new(move |event: web_sys::Event| {
                    if change == flui_platform::SurfaceChange::Release {
                        event.prevent_default();
                    }
                    delivery.dispatch_surface_change(change);
                }),
            )?;
        }
        Ok(())
    }

    /// The document the canvas is in.
    fn document(&self) -> web_sys::Document {
        self.canvas
            .owner_document()
            .expect("BUG: window construction verified the canvas document")
    }

    fn focus_sync(&self, editor: EditorSlot, keys: Rc<dyn CanvasKeys>) -> FocusSync {
        FocusSync {
            canvas: self.canvas.clone(),
            editor,
            keys,
            state: Rc::clone(&self.state),
            observed: Cell::new(self.state.borrow().focused),
            publisher: self.publisher(),
        }
    }

    /// The handle by which the window's Page Lifecycle listeners
    /// set the window's execution state.
    fn execution_sync(&self) -> ExecutionSync {
        ExecutionSync {
            state: Rc::clone(&self.state),
            delivery: Rc::clone(&self.delivery),
        }
    }

    fn visibility_sync(&self, accepting: Rc<Cell<bool>>) -> VisibilitySync {
        VisibilitySync {
            document: self
                .canvas
                .owner_document()
                .expect("BUG: window construction verified the canvas document"),
            state: Rc::clone(&self.state),
            observed: Cell::new(self.state.borrow().hidden),
            accepting,
            publisher: self.publisher(),
        }
    }

    /// What fills the screen when the window does.
    fn filling(&self) -> web_sys::Element {
        (self.root.borrow().as_ref()).map_or_else(|| self.canvas.clone().into(), PageRoot::filling)
    }

    fn retire(&self, notify_close: bool) {
        let registration = self.registration.borrow_mut().take();
        let Some(registration) = registration else {
            return;
        };
        // The registration is taken, so no later retirement runs: every step
        // below runs whichever one before it panics (a drag's or a facet's
        // detach, the frame slot's retirement, a listener's drop, `closed`,
        // the handler's release). The first panic resumes at the end.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        failure.contain(|| registration.fence());
        let drag = self.drag.borrow_mut().take();
        if let Some(drag) = drag {
            failure.contain(|| drag.retire());
        }
        let facets = self.facets.borrow_mut().take();
        if let Some(facets) = facets {
            failure.contain(|| facets.text.detach());
            failure.contain(|| facets.accessibility.detach());
            failure.contain(|| drop(facets));
        }
        let retire_frame_slot = self.retire_frame_slot.borrow_mut().take();
        if let Some(retire) = retire_frame_slot {
            failure.contain(retire);
        }
        failure.contain(|| self.system_navigation.retire());
        failure.contain(|| self.screen_on.let_go());
        let leaving = self.leaving.borrow_mut().take();
        failure.contain(|| drop(leaving));
        failure.contain(|| self.page_screen.retire(&self.filling()));
        failure.contain(|| drop(registration));
        self.native_views.close(&mut failure);
        // Every listener is gone and the text input and accessibility took
        // their elements out: the root goes, or the page canvas's hosts.
        let root = self.root.borrow_mut().take();
        failure.contain(|| drop(root));
        if notify_close {
            failure.contain(|| self.delivery.dispatch_close());
        }
        failure.contain(|| self.delivery.clear());
        failure.resume();
    }
}

impl Drop for WebWindow {
    fn drop(&mut self) {
        // A panic out of a drop while unwinding aborts: the retirement's is
        // contained here.
        crate::owner::panic_boundary::contain_owner_callback(|| self.retire(false));
    }
}

/// The window's focus, as the canvas's focus area has it: the canvas and the
/// editor its text input names on the canvas's claim.
pub(crate) struct FocusSync {
    canvas: web_sys::HtmlCanvasElement,
    editor: EditorSlot,
    keys: Rc<dyn CanvasKeys>,
    state: Rc<RefCell<WebWindowState>>,
    observed: Cell<bool>,
    publisher: StatePublisher,
}

/// The text input's editor joins the canvas's focus area, and a focus move
/// it makes reaches the window.
impl CanvasEditor for FocusSync {
    fn set(&self, editor: Option<&web_sys::HtmlElement>) {
        self.editor.set(editor);
    }

    fn set_semantics(&self, host: Option<&web_sys::HtmlElement>) {
        self.editor.set_semantics(host);
    }

    fn is_handoff(&self, event: &web_sys::Event) -> bool {
        is_focus_handoff(&self.canvas, event)
    }

    fn sync(&self) {
        FocusSync::sync(self);
    }
}

impl FocusSync {
    pub(crate) fn sync(&self) {
        let focused = effective_focus(&self.canvas);
        if self.observed.replace(focused) == focused {
            return;
        }
        // A grab ends with the focus: the browser ends a lock when the page
        // loses it, and the window when focus leaves the canvas within the
        // page.
        if !focused {
            release_pointer_lock(&self.canvas);
            self.keys.focus_left();
        }
        // Committed where the snapshot reads it, then published.
        self.state.borrow_mut().focused = focused;
        self.publisher.cell.invalidate();
        self.publisher.publish();
    }
}

pub(crate) struct VisibilitySync {
    pub(crate) document: web_sys::Document,
    state: Rc<RefCell<WebWindowState>>,
    observed: Cell<bool>,
    accepting: Rc<Cell<bool>>,
    publisher: StatePublisher,
}

impl VisibilitySync {
    pub(crate) fn sync(&self) {
        let hidden = self.document.hidden();
        // A host getter can synchronously retire this registration.
        if !self.accepting.get() || self.observed.replace(hidden) == hidden {
            return;
        }
        // A hidden page holds no pointer, as a hidden window does not.
        if hidden {
            release_pointer_lock(&self.publisher.canvas);
        }
        // Committed where the snapshot reads it, then published.
        self.state.borrow_mut().hidden = hidden;
        self.publisher.cell.invalidate();
        self.publisher.publish();
    }
}

/// Records what the Page Lifecycle API says about the page and reports each
/// change once; see [`WebWindow::execution_sync`].
pub(crate) struct ExecutionSync {
    state: Rc<RefCell<WebWindowState>>,
    delivery: Rc<WindowDelivery>,
}

impl ExecutionSync {
    /// The page is frozen (`Suspended`) or runs again (`Running`). The state
    /// borrow ends before the snapshot is published, which runs embedder
    /// callbacks.
    pub(crate) fn set(&self, next: WindowExecutionState) {
        {
            let mut state = self.state.borrow_mut();
            if state.execution == next {
                return;
            }
            state.execution = next;
        }
        self.delivery.publish_state();
    }
}

/// See [`WebWindow::layout_sync`].
pub(crate) struct LayoutSync {
    canvas: web_sys::HtmlCanvasElement,
    state: Rc<RefCell<WebWindowState>>,
    delivery: Rc<WindowDelivery>,
    publisher: StatePublisher,
    /// The device-pixel size the `ResizeObserver` last reported, with the
    /// CSS box it was reported for.
    observed: Cell<Option<ObservedSize>>,
}

/// A `ResizeObserverEntry`'s `devicePixelContentBoxSize`: the device pixels
/// the browser laid the box out at, exact where the estimate can be a pixel
/// off, while it holds ([`Self::holds`]).
#[derive(Clone, Copy)]
struct ObservedSize {
    css: (f64, f64),
    device: DeviceSize,
}

impl ObservedSize {
    /// Whether this is still the device size of a `width`×`height` box at
    /// `scale`: the box is the one it was reported for, and `scale` can lay
    /// that box out at this size. `clientWidth`/`clientHeight` are snapped to
    /// whole CSS pixels, up to one off the size laid out, and the device box
    /// to whole device pixels, up to one off that size times `scale`.
    ///
    /// It holds across a ratio change the device-pixel observer does not
    /// report: the observer reports one that moves the device box, so one it
    /// does not report left the box as it was, which the estimate at the new
    /// ratio may not be. A size the ratio contradicts is in other pixels: the
    /// box at the old ratio, which the pixel-ratio watch replaces before the
    /// observer reports the new one, or the screen's own, which Chrome's
    /// device emulation reports while `devicePixelRatio` is the emulated
    /// ratio.
    fn holds(self, width: f64, height: f64, scale: f64) -> bool {
        let slack = scale + 1.0;
        self.css == (width, height)
            && (f64::from(self.device.width) - width * scale).abs() <= slack
            && (f64::from(self.device.height) - height * scale).abs() <= slack
    }
}

impl LayoutSync {
    /// A `ResizeObserver` reported the canvas, with its device-pixel size
    /// where the browser gives one and it can be used: record it for the
    /// current CSS box, replacing the last, and sync.
    pub(crate) fn observe(&self, device: Option<DeviceSize>) {
        let observed = device
            .zip(layout_size(&self.canvas))
            .map(|(device, (width, height, _))| ObservedSize {
                css: (width, height),
                device,
            });
        self.observed.set(observed);
        self.sync();
    }

    /// Bring the backing store and the tracked size up to the layout; see
    /// [`WebWindow::layout_sync`]. The backing store is the observed device
    /// size while it holds ([`ObservedSize::holds`]), and the estimate
    /// otherwise: a `resize` event can run before the observer reports the
    /// new box. The state borrow ends before the dispatch, which runs
    /// embedder callbacks.
    pub(crate) fn sync(&self) {
        let Some((width, height, reported_scale)) = layout_size(&self.canvas) else {
            return;
        };
        // The pixel ratio by the hosts' one rule; a refusal is reported once
        // the state is let go.
        let (scale_factor, refused) = self
            .state
            .borrow_mut()
            .scale_streak
            .read(reported_scale, "devicePixelRatio");
        if let Some(refused) = refused {
            refused.report();
        }
        let backing = self
            .observed
            .get()
            .filter(|observed| observed.holds(width, height, scale_factor.get()))
            .map_or_else(
                || DeviceSize::estimate(width, height, scale_factor.get()),
                |observed| observed.device,
            );
        let changed = {
            let mut state = self.state.borrow_mut();
            let changed = state.width != width
                || state.height != height
                || state.scale_factor != scale_factor
                || state.backing != backing;
            state.width = width;
            state.height = height;
            state.scale_factor = scale_factor;
            state.backing = backing;
            changed
        };
        if !changed {
            return;
        }
        apply_backing_size(&self.publisher.slots.canvas_writes, backing);
        self.publisher.publish();
        self.delivery.dispatch_request_frame();
    }
}

impl crate::host_window::CoreHostWindow for WebWindow {
    fn window_delivery(&self) -> &WindowDelivery {
        &self.delivery
    }
}

impl WebWindow {
    /// What the window's text input answers; `None` before its canvas
    /// registered and once it retired.
    fn text_input_of(&self) -> Option<WindowTextInput> {
        let text = self
            .facets
            .borrow()
            .as_ref()
            .map(|facets| Rc::clone(&facets.text))?;
        // Read with no borrow held: the store host is the field's.
        text.window_text_input()
    }
}

impl crate::host_window::HostWindow for WebWindow {
    /// A hidden page gets no animation frames, and the browser tells no covering.
    fn occluded_surface(&self) -> flui_platform::OccludedSurface {
        flui_platform::OccludedSurface::Discarded
    }

    fn accessibility(&self) -> Option<Rc<dyn flui_semantics::platform::PlatformAccessibility>> {
        self.facets
            .borrow()
            .as_ref()
            .map(|facets| Rc::clone(&facets.accessibility) as _)
    }

    /// The browser's text size is linear: nothing is captured.
    fn capture_text_sizing(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        let text = self
            .facets
            .borrow()
            .as_ref()
            .map(|facets| Rc::clone(&facets.text));
        text.map_or(Ok(crate::TextSizingCaptureState::Unsupported), |text| {
            text.capture_sizing()
        })
    }

    /// The canvas's `EditContext` or hidden textarea, serving the focused
    /// field's store; `None` once the window closed.
    fn text_store_host(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Option<Rc<dyn flui_platform::text::store::TextStoreHost>> {
        self.text_input_of().and_then(WindowTextInput::store_host)
    }
}

/// What a window honours in every browser.
const fn window_capabilities() -> WindowCapabilities {
    let mut capabilities = WindowCapabilities::NONE.into_parts();
    capabilities.sets_title = flui_platform::WindowCapability::Native;
    capabilities.enters_fullscreen = flui_platform::WindowCapability::Native;
    capabilities.native_views = flui_platform::WindowCapability::Native;
    // The page keeps its tab: the canvas is retired and its embedder told.
    capabilities.closes = flui_platform::WindowCapability::Emulated;
    // A browser names when an animation frame starts (the
    // `requestAnimationFrame` timestamp), never when the frame it painted
    // reached the screen: the presentation report stays the platform's
    // absence, as a page's system gesture edges do. Every browser can tell
    // the keyboard from its visual viewport (`keyboard_over`), which is an
    // estimate; `page_capabilities` says where it names the keyboard itself.
    capabilities.reports_keyboard_inset = flui_platform::WindowCapability::Emulated;
    // A CSS `cursor` takes an image as a data URL (`image_cursor`).
    capabilities.cursor_image = flui_platform::Availability::Native;
    // The Pointer Lock API holds the pointer for the canvas; the web keeps no
    // pointer inside an element otherwise.
    capabilities.locks_cursor = flui_platform::WindowCapability::Native;
    capabilities.confines_cursor = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_PLATFORM,
    );
    // `page_capabilities` says where the browser keeps a screen on.
    capabilities.keeps_screen_on = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE,
    );
    // And where it turns one.
    capabilities.turns_screen = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE,
    );
    capabilities.locks_orientation = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE,
    );
    // A page is not stacked among the desktop's windows, and the browser
    // window, not the page, is what the user resizes.
    capabilities.keeps_on_top = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_PLATFORM,
    );
    capabilities.keeps_on_bottom = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_PLATFORM,
    );
    capabilities.sets_resize_increments = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_PLATFORM,
    );
    capabilities.sets_aspect_ratio = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_PLATFORM,
    );
    capabilities.into_capabilities()
}

/// What this page's window honours, known before it exists
/// (`Platform::window_capabilities`): [`window_capabilities`], with the
/// keyboard reported natively where the browser has `navigator.virtualKeyboard`,
/// a screen kept on where it has `navigator.wakeLock`, and one turned and held
/// where it has `screen.orientation.lock`, until it answers that it
/// `turns_no_screen`.
fn page_capabilities(turns_no_screen: bool) -> WindowCapabilities {
    let mut capabilities = window_capabilities().into_parts();
    if web_sys::window()
        .and_then(|window| virtual_keyboard(&window))
        .is_some()
    {
        capabilities.reports_keyboard_inset = flui_platform::WindowCapability::Native;
    }
    if screen::has_wake_locks() {
        capabilities.keeps_screen_on = flui_platform::WindowCapability::Native;
    }
    if !turns_no_screen && page_screen::has_orientation_lock() {
        capabilities.turns_screen = flui_platform::WindowCapability::Native;
        capabilities.locks_orientation = flui_platform::WindowCapability::Native;
    }
    capabilities.into_capabilities()
}

impl std::fmt::Debug for WebWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebWindow")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl host::Window<WebLoop> for WebWindow {
    /// The page's one window is the loop's to track (its callbacks).
    type Shared = WindowPositions<CanvasRef>;
    /// A window by its canvas and what registered beside it.
    type Ref = CanvasRef;

    fn open(
        owner: &WebLoop,
        positions: &Rc<WindowPositions<CanvasRef>>,
        options: WindowOptions,
        handler: Rc<dyn flui_platform::WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        tracing::debug!("a window is opening");
        // Refused for what a command is refused for; a canvas takes no limits.
        let content = options.geometry()?.content;

        let id = owner.window_ids.next()?;
        let window = Self::try_new(
            id,
            &options.title,
            content.width(),
            content.height(),
            Rc::clone(&owner.displays),
            owner.window_delivery(handler),
        )?;
        let _ = window.redraw.set(Arc::new(owner.frame_requests()));
        // What waits in the window's FIFO (a revision a read published, the
        // state cell's diagnostics) is delivered in an owner turn the page
        // posts, not left for the window's next delivery.
        window
            .delivery
            .resume_through_signal(&owner.signal, &owner.turn);
        let views = Rc::downgrade(&window.native_views);
        window
            .native_views
            .follow_through(crate::owner::signal::OwnerSignal::owner_wake(
                &owner.signal,
                &owner.turn,
                move || {
                    if let Some(views) = views.upgrade() {
                        views.follow();
                    }
                },
            ));

        // The RAF loop and the owner's wake reach the window's delivery
        // through the loop's owner-local slot.
        let delivery = Rc::clone(&window.delivery);
        let retiring = Rc::clone(&delivery);
        let window_slot = Rc::downgrade(&owner.window);
        let transfer = Rc::clone(&owner.drag);
        window.install(
            options.input_latency,
            &transfer,
            &*owner.input,
            positions,
            move || {
                let removed = window_slot.upgrade().and_then(|slot| {
                    let mut slot = slot.borrow_mut();
                    if slot
                        .as_ref()
                        .is_some_and(|current| Rc::ptr_eq(current, &retiring))
                    {
                        slot.take()
                    } else {
                        None
                    }
                });
                drop(removed);
            },
        )?;
        *owner.window.borrow_mut() = Some(delivery);

        let window = Rc::new(window);
        window
            .delivery
            .publish_through_owner(&window, |window: &WebWindow| window.publisher().read());
        Ok(window)
    }

    fn capabilities(_: &WebLoop, _: &WindowPositions<CanvasRef>) -> WindowCapabilities {
        page_capabilities(false)
    }

    fn frame_inset(
        _: &WebLoop,
        _: &WindowPositions<CanvasRef>,
        _: flui_foundation::geometry::DevicePixelRatio,
    ) -> Size<f64> {
        // A canvas has no title bar or borders: its outer size is its content size.
        Size::new(0.0, 0.0)
    }

    /// The web's display handle, which carries no pointer.
    fn display_connection(
        _: &WebLoop,
        _: &WindowPositions<CanvasRef>,
    ) -> std::sync::Arc<dyn flui_platform::DisplayConnection> {
        std::sync::Arc::new(crate::display_connection::PointerlessDisplay::Web)
    }
}

impl PlatformWindow for WebWindow {
    fn id(&self) -> WindowId {
        self.id
    }

    /// A page is told no gesture distances; the consumer keeps its own.
    fn gesture_geometry(
        &self,
    ) -> Result<Option<flui_platform::GestureGeometry>, flui_platform::PreferenceQueryError> {
        Ok(None)
    }

    /// A page's canvas shares no desktop with other windows of the process.
    fn window_at(&self, _: flui_foundation::geometry::Point<f64>) -> flui_platform::WindowAt {
        flui_platform::WindowAt::Unknown
    }

    /// The canvas is on the page from the start; there is no reveal to defer.
    fn reveal_after_first_frame(&self) {}

    /// Served by the page's next animation frame: the request marks the
    /// window's frame demand, and the platform's `requestAnimationFrame` loop,
    /// which runs only while a frame is asked for, delivers it; a loop that
    /// stood still is resumed by the owner turn the request wakes. Never
    /// inside this call: a frame that asks for the next one (a running
    /// animation) would get it at once, at the same frame time, inside its own
    /// dispatch, in a loop that holds the page's only thread.
    fn request_redraw(&self) {
        if let Some(redraw) = self.redraw.get() {
            flui_platform::RedrawRequester::request_redraw(&**redraw);
        }
    }

    /// Never asked: a page tells no covering and keeps no covered canvas's
    /// surface (`occluded_surface`), so no frame is owed to one (ADR-0389).
    fn request_frame_at(&self, _: Option<flui_platform::EventTime>) {}

    /// The same request as [`request_redraw`](PlatformWindow::request_redraw),
    /// from the page's only thread or any other.
    fn redraw_requester(&self) -> Arc<dyn flui_platform::RedrawRequester> {
        match self.redraw.get() {
            Some(redraw) => Arc::clone(redraw) as _,
            None => Arc::new(|| {}),
        }
    }

    fn surface_target(&self) -> Arc<dyn flui_platform::SurfaceTarget> {
        Arc::new(WebSurface {
            canvas: self.canvas.clone(),
            retirement: self.delivery.retirement(),
            native_views: Rc::downgrade(&self.native_views),
        })
    }

    // ==================== State and commands (ADR-0237) ====================

    fn state(&self) -> WindowState {
        self.publisher().current()
    }

    fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
        if self.registration.borrow().is_none() {
            return Err(ApplyError::Closed);
        }
        let command = command.against(&self.snapshot.published_capabilities())?;
        match command {
            // A page cannot close its tab: closing the window retires the
            // canvas's registration and tells the embedder.
            WindowCommand::Close => {
                self.retire(true);
                return Ok(());
            }
            WindowCommand::SetTitle(title) => {
                self.state.borrow_mut().title.clone_from(&title);
                if let Some(document) = web_sys::window().and_then(|w| w.document()) {
                    document.set_title(&title);
                }
            }
            WindowCommand::SetMode(WindowMode::Fullscreen) => {
                self.page_screen
                    .enter_fullscreen(&self.filling())
                    .map_err(|error| ApplyError::failed(format!("{error:?}")))?;
            }
            WindowCommand::SetMode(WindowMode::Normal) => {
                self.page_screen.withdraw_fullscreen();
                leave_fullscreen(&self.canvas);
            }
            WindowCommand::HoldOrientation(orientation) => {
                self.page_screen
                    .hold(orientation, self.publisher().turns_no_screen());
            }
            // Only a focused canvas on a shown page asks: the browser grants
            // the lock to such a page alone, and the window holds a grab only
            // while it has the focus. The browser answers later, with
            // `pointerlockchange`, or `pointerlockerror` for a refusal (no
            // user gesture, a lock the user just left with Escape), each of
            // which publishes; a request this window does not send, or one the
            // browser throws at, is published at once, so the snapshot says
            // what is held on every path. The browser holds the locked pointer
            // where it was, over the element, however the page lays the
            // canvas out afterwards: there is no point to put back.
            WindowCommand::SetCursorGrab(CursorGrab::Locked) => {
                let (focused, hidden) = {
                    let state = self.state.borrow();
                    (state.focused, state.hidden)
                };
                let asked = if focused && !hidden && !holds_pointer_lock(&self.canvas) {
                    request_pointer_lock(&self.canvas)
                        .map_err(|error| ApplyError::failed(format!("{error:?}")))
                } else {
                    Ok(())
                };
                self.publisher().publish();
                return asked;
            }
            WindowCommand::SetCursorGrab(CursorGrab::None) => release_pointer_lock(&self.canvas),
            // A page has one level, asks for its user through no API and is
            // drawn by a browser that shares what it shows.
            WindowCommand::SetLevel(WindowLevel::Normal)
            | WindowCommand::RequestAttention(None)
            | WindowCommand::ExcludeFromCapture(false) => {}
            // Answered at the owner's next turn, through the window's handler.
            WindowCommand::NativeView(command) => {
                self.native_views.ask(command);
                return Ok(());
            }
            WindowCommand::KeepScreenOn(on) => {
                self.screen_on
                    .keep(on, || Ok::<_, ApplyError>(screen::LitScreen::ask()))?;
            }
            // Every other command is refused by `admit` through a capability
            // this backend leaves `Unavailable`.
            other => return Err(crate::window::state::not_carried_out(&other)),
        }
        // The page answers a fullscreen or pointer-lock request later, with
        // `fullscreenchange` or `pointerlockchange`; the title is ours to
        // report at once.
        self.publisher().publish();
        Ok(())
    }

    fn mark_unsaved_work(&self, held: bool) {
        if self.registration.borrow().is_none() {
            return;
        }
        let question = held.then(leaving::LeaveQuestion::ask).flatten();
        let earlier = self.leaving.replace(question);
        drop(earlier);
    }

    /// The browser paces `requestAnimationFrame` to the display; a page asks
    /// for no rate.
    fn set_frame_rate_hint(&self, _hint: flui_platform::FrameRateHint) -> Result<(), Unsupported> {
        Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
    }

    /// The parts of the window whose presses are a native view's. A page cannot keep the
    /// browser's or the system's edge swipes out of part of its canvas, so a
    /// [`SystemGestureExclusion`](flui_platform::input::regions::InputRegionKind) region
    /// changes nothing.
    fn set_input_regions(
        &self,
        regions: &[flui_platform::input::regions::InputRegion],
    ) -> Result<(), Unsupported> {
        self.native_views.cut_for(regions);
        Ok(())
    }

    fn drag_source(&self) -> Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>> {
        self.drag.borrow().as_ref().map(|drag| drag.source())
    }

    fn haptics(&self) -> Option<Rc<dyn flui_platform::haptics::PlatformHaptics>> {
        self.facets
            .borrow()
            .as_ref()
            .map(|facets| Rc::clone(&facets.haptics))
    }

    fn system_chrome(&self) -> Option<Rc<dyn flui_platform::PlatformSystemChrome>> {
        self.facets
            .borrow()
            .as_ref()
            .map(|facets| Rc::clone(&facets.chrome))
    }

    fn system_navigation(&self) -> Option<Rc<dyn flui_platform::PlatformSystemNavigation>> {
        if self.root.borrow().is_none() {
            return None;
        }
        Some(Rc::clone(&self.system_navigation) as Rc<dyn flui_platform::PlatformSystemNavigation>)
    }

    fn text_input(&self) -> Option<Rc<dyn flui_platform::PlatformTextInput>> {
        self.text_input_of().and_then(WindowTextInput::ime)
    }

    /// The canvas's CSS `cursor`: an icon by its CSS name, `none` for a
    /// hidden cursor, and an image as a PNG data URL with its hotspot, the
    /// arrow behind it for a browser that refuses the image. The last image's
    /// value is kept, so an image sent again is not encoded again.
    fn set_cursor(&self, cursor: &Cursor) -> Result<(), CursorError> {
        let value = match cursor {
            Cursor::Icon(icon) => icon.name().to_owned(),
            Cursor::Hidden => "none".to_owned(),
            Cursor::Image(image) => {
                let kept = self
                    .cursor_image
                    .borrow()
                    .as_ref()
                    .filter(|(kept, _)| kept == image)
                    .map(|(_, value)| value.clone());
                if let Some(value) = kept {
                    value
                } else {
                    let value = image_cursor(image)?;
                    *self.cursor_image.borrow_mut() = Some((image.clone(), value.clone()));
                    value
                }
            }
        };
        self.native_views.show_cursor(&value);
        self.canvas
            .style()
            .set_property("cursor", &value)
            .map_err(|error| CursorError::failed(format!("{error:?}")))
    }
}

/// `image` as a CSS `cursor` value: a PNG data URL at the image's hotspot, with the arrow for a
/// browser that shows no image. A CSS cursor is measured in CSS pixels, so the image shows one
/// pixel per CSS pixel whatever the page's scale.
///
/// # Errors
/// [`CursorError::Platform`] when the page has no window to encode through.
fn image_cursor(image: &CursorImage) -> Result<String, CursorError> {
    let page = web_sys::window()
        .ok_or_else(|| CursorError::failed("the page has no window".to_owned()))?;
    // `btoa` takes each byte as the character of its value.
    let bytes: String = cursor_png::encode(image)
        .into_iter()
        .map(char::from)
        .collect();
    let encoded = page
        .btoa(&bytes)
        .map_err(|error| CursorError::failed(format!("{error:?}")))?;
    let (x, y) = image.hotspot();
    Ok(format!(
        "url(\"data:image/png;base64,{encoded}\") {x} {y}, auto"
    ))
}

/// Let the page's pointer lock go when `canvas` holds it; a lock another
/// element holds is not this window's to end. The browser says so later,
/// with `pointerlockchange`.
fn release_pointer_lock(canvas: &web_sys::HtmlCanvasElement) {
    if holds_pointer_lock(canvas)
        && let Some(document) = canvas.owner_document()
    {
        document.exit_pointer_lock();
    }
}

/// A canvas window's surface target (ADR-0254 §5): the canvas element, until
/// the window retires.
struct WebSurface {
    canvas: web_sys::HtmlCanvasElement,
    retirement: crate::owner::window_delivery::Retirement,
    native_views: std::rc::Weak<native_views::PageViews>,
}

// SAFETY: the target holds a JavaScript object and a count of the window's
// views, which belong to the thread of the page that made them. This crate
// builds the web host for `wasm32-unknown-unknown` without the `atomics` target
// feature, where the page's one thread is the only thread: the target is made,
// read and dropped there, so no other thread can reach either.
#[cfg(not(target_feature = "atomics"))]
unsafe impl Send for WebSurface {}
// SAFETY: see `Send` above: with one thread, a shared reference is never
// used concurrently.
#[cfg(not(target_feature = "atomics"))]
unsafe impl Sync for WebSurface {}

impl raw_window_handle::HasWindowHandle for WebSurface {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        use raw_window_handle::{RawWindowHandle, WebCanvasWindowHandle, WindowHandle};

        if self.retirement.is_retired() {
            return Err(raw_window_handle::HandleError::Unavailable);
        }
        // The handle points at the canvas object this target holds.
        let obj: &wasm_bindgen::JsValue = self.canvas.as_ref();
        let ptr = std::ptr::NonNull::new(
            std::ptr::from_ref(obj)
                .cast_mut()
                .cast::<std::ffi::c_void>(),
        )
        .expect("BUG: a reference can never be null");
        let raw = RawWindowHandle::WebCanvas(WebCanvasWindowHandle::new(ptr));
        // SAFETY: the pointer is to the canvas `JsValue` this target owns,
        // valid for the borrow of `self` the handle carries.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl raw_window_handle::HasDisplayHandle for WebSurface {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        use raw_window_handle::{DisplayHandle, RawDisplayHandle, WebDisplayHandle};

        // As `window_handle`: a retired window has no surface to make.
        if self.retirement.is_retired() {
            return Err(raw_window_handle::HandleError::Unavailable);
        }
        let raw = RawDisplayHandle::Web(WebDisplayHandle::new());
        // SAFETY: a web display handle carries no fields: there is nothing
        // for `borrow_raw` to keep valid.
        Ok(unsafe { DisplayHandle::borrow_raw(raw) })
    }
}

impl flui_platform::SurfaceTarget for WebSurface {
    /// The page presents on its animation frames: there is nothing to arm
    /// before a present, so it returns at once. A browser reports no time a
    /// frame reached the screen, so there is nothing to ask for either.
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    fn native_view_layer(&self) -> Option<flui_platform::native_view::NativeViewLayer> {
        self.native_views.upgrade()?.layer()
    }

    fn native_views_of_frame(&self, frame: flui_platform::native_view::NativeViewsOfFrame<'_>) {
        if let Some(views) = self.native_views.upgrade() {
            views.of_frame(frame);
        }
    }

    /// The browser shows what a script did to the page and what it drew on a canvas in one
    /// step, so views moved here move with the frame.
    fn native_views_settled(&self, presented: bool) {
        if let Some(views) = self.native_views.upgrade() {
            views.settled(presented);
        }
    }

    /// Does nothing. The surface names the page's canvas element, which the
    /// page owns and a close leaves in the document, and this target, leaked,
    /// holds the element; no native window is destroyed to keep. On the
    /// page's one thread no raster thread runs beside the owner either
    /// (ADR-0305 §10), so none can be left presenting after the close.
    fn keep_past_close(&self) {}
}

#[wasm_bindgen(inline_js = "
const ownerKey = Symbol.for('flui.canvas.input-owner');
export function claimCanvas(canvas) {
    if (canvas[ownerKey]) throw new Error('canvas already has a live FLUI input owner');
    const token = { pointerAdmissions: new Set() };
    Object.defineProperty(canvas, ownerKey, { value: token, configurable: true });
    return token;
}
export function releaseCanvas(canvas, token) {
    if (canvas[ownerKey] === token) delete canvas[ownerKey];
}
export function effectiveCanvasFocus(canvas) {
    if (!canvas.ownerDocument?.hasFocus()) return false;
    return isOwnedFocus(canvas, canvas.getRootNode().activeElement);
}
// The canvas, an editor in the text-input host beside it, an element of its
// semantics host, or one of its native views.
export function isOwnedFocus(canvas, node) {
    if (node === canvas) return true;
    const owner = canvas[ownerKey];
    if (!node || !owner) return false;
    return !!owner.editor?.contains(node) || node === owner.pane
        || !!owner.semantics?.contains(node) || !!owner.views?.contains(node);
}
export function holdsFocus(canvas, element) {
    return element.contains(canvas.getRootNode().activeElement);
}
export function setCanvasEditor(canvas, token, editor) {
    if (canvas[ownerKey] === token) token.editor = editor;
}
export function setCanvasSemantics(canvas, token, host) {
    if (canvas[ownerKey] === token) token.semantics = host;
}
// The elements the window's native views brought around the canvas: what holds
// them, and the pane that takes the pointer in the canvas's place.
export function setCanvasStage(token, views, pane) {
    token.views = views;
    token.pane = pane;
}
// Observe the device-pixel content box where the browser has it (Chrome,
// Firefox); Safari rejects the box, and its content box is observed instead.
// True when the device-pixel box is.
export function observeCanvas(observer, canvas) {
    try {
        observer.observe(canvas, { box: 'device-pixel-content-box' });
        return true;
    } catch {
        observer.observe(canvas);
        return false;
    }
}
export function observeBox(observer, canvas, box) { observer.observe(canvas, { box }); }
// The last entry's device-pixel content box as [width, height]; [] when the
// entry has none, or when the canvas has any padding, a fraction of a pixel
// included: the window's size is the padding box (`clientWidth`), which the
// content box does not measure. The box sizes are logical: a vertical writing
// mode puts the width in blockSize.
export function devicePixelSize(entries) {
    const entry = entries[entries.length - 1];
    const box = entry?.devicePixelContentBoxSize?.[0];
    if (!box) return [];
    const style = globalThis.getComputedStyle?.(entry.target);
    if (!style) return [];
    const sides = [style.paddingTop, style.paddingRight, style.paddingBottom, style.paddingLeft];
    if (sides.some(side => parseFloat(side) !== 0)) return [];
    const vertical = /^(vertical|sideways)/.test(style.writingMode ?? '');
    const width = vertical ? box.blockSize : box.inlineSize;
    const height = vertical ? box.inlineSize : box.blockSize;
    const valid = size => Number.isInteger(size) && size > 0;
    return valid(width) && valid(height) ? [width, height] : [];
}
export function disconnectObserver(observer) { observer.disconnect(); }
// A browser that answers with a promise rejects it for a refusal it also
// reports as `pointerlockerror`, which the window reads: the rejection is
// handled here so that it is not reported a second time as an error.
export function requestPointerLock(canvas) {
    const answer = canvas.requestPointerLock();
    if (answer && typeof answer.catch === 'function') answer.catch(() => {});
}
export function admitPointerCapture(canvas, token, id) {
    if (canvas[ownerKey] !== token) return false;
    token.pointerAdmissions.add(id);
    return true;
}
export function retirePointerCapture(token, id) { token.pointerAdmissions.delete(id); }
export function releasePointerCapture(canvas, token, id) {
    const belongsToNewOwner = () => {
        const current = canvas[ownerKey];
        return current && current !== token && current.pointerAdmissions.has(id);
    };
    if (belongsToNewOwner()) return;
    const holder = token.pane?.hasPointerCapture(id) ? token.pane : canvas;
    const captured = holder.hasPointerCapture(id);
    // The host query itself can synchronously close/reopen the registration.
    if (captured && !belongsToNewOwner()) holder.releasePointerCapture(id);
}
")]
extern "C" {
    #[wasm_bindgen(catch, js_name = claimCanvas)]
    fn claim_canvas(canvas: &web_sys::HtmlCanvasElement) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = releaseCanvas)]
    fn release_canvas(canvas: &web_sys::HtmlCanvasElement, token: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = effectiveCanvasFocus)]
    pub(crate) fn effective_focus(canvas: &web_sys::HtmlCanvasElement) -> bool;
    #[wasm_bindgen(js_name = isOwnedFocus)]
    pub(crate) fn is_owned_focus(canvas: &web_sys::HtmlCanvasElement, node: &JsValue) -> bool;
    #[wasm_bindgen(js_name = holdsFocus)]
    fn holds_focus(canvas: &web_sys::HtmlCanvasElement, element: &web_sys::Element) -> bool;
    #[wasm_bindgen(js_name = setCanvasEditor)]
    fn set_canvas_editor(canvas: &web_sys::HtmlCanvasElement, token: &JsValue, editor: &JsValue);
    #[wasm_bindgen(js_name = setCanvasSemantics)]
    fn set_canvas_semantics(canvas: &web_sys::HtmlCanvasElement, token: &JsValue, host: &JsValue);
    #[wasm_bindgen(js_name = setCanvasStage)]
    fn set_canvas_stage(token: &JsValue, views: &JsValue, pane: &JsValue);
    #[wasm_bindgen(catch, js_name = observeCanvas)]
    fn observe_canvas(
        observer: &web_sys::ResizeObserver,
        canvas: &web_sys::HtmlCanvasElement,
    ) -> Result<bool, JsValue>;
    #[wasm_bindgen(catch, js_name = observeBox)]
    fn observe_box(
        observer: &web_sys::ResizeObserver,
        canvas: &web_sys::HtmlCanvasElement,
        r#box: &str,
    ) -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = devicePixelSize)]
    fn device_pixel_size(entries: &JsValue) -> Vec<u32>;
    #[wasm_bindgen(catch, js_name = disconnectObserver)]
    fn disconnect_observer(observer: &web_sys::ResizeObserver) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = requestPointerLock)]
    fn request_pointer_lock(canvas: &web_sys::HtmlCanvasElement) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = releasePointerCapture)]
    fn release_capture(
        canvas: &web_sys::HtmlCanvasElement,
        token: &JsValue,
        id: i32,
    ) -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = admitPointerCapture)]
    fn admit_capture(canvas: &web_sys::HtmlCanvasElement, token: &JsValue, id: i32) -> bool;
    #[wasm_bindgen(js_name = retirePointerCapture)]
    fn retire_capture(token: &JsValue, id: i32);
}

/// Whether `event` (a `blur` or `focusout`) only moves focus within the
/// canvas's focus area (between the canvas, its text editor and its semantics
/// host), which the window does not see as a focus change.
pub(crate) fn is_focus_handoff(
    canvas: &web_sys::HtmlCanvasElement,
    event: &web_sys::Event,
) -> bool {
    matches!(event.type_().as_str(), "blur" | "focusout")
        && event
            .dyn_ref::<web_sys::FocusEvent>()
            .and_then(web_sys::FocusEvent::related_target)
            .is_some_and(|next| is_owned_focus(canvas, &next))
}

fn backend(error: JsValue) -> OpenWindowError {
    OpenWindowError::Backend {
        message: format!("DOM registration failed: {error:?}"),
    }
}

fn report(error: JsValue) {
    crate::owner::panic_boundary::contain_owner_callback(|| {
        tracing::warn!(
            ?error,
            "DOM subscription retirement failed; delivery remains fenced"
        );
    });
}

pub(crate) struct CanvasClaim {
    canvas: web_sys::HtmlCanvasElement,
    token: JsValue,
}

impl CanvasClaim {
    pub(crate) fn acquire(canvas: &web_sys::HtmlCanvasElement) -> Result<Self, OpenWindowError> {
        Ok(Self {
            canvas: canvas.clone(),
            token: claim_canvas(canvas).map_err(backend)?,
        })
    }

    fn capture_owner(&self) -> PointerCaptureOwner {
        PointerCaptureOwner {
            canvas: self.canvas.clone(),
            token: self.token.clone(),
        }
    }
}

/// Native capture custody belongs to a registration, not its cached buttons.
/// A retired body may still be returning from a host call after a new owner
/// has admitted the same pointer on this canvas.
#[derive(Clone)]
pub(crate) struct PointerCaptureOwner {
    canvas: web_sys::HtmlCanvasElement,
    token: JsValue,
}

impl PointerCaptureOwner {
    pub(crate) fn admit(&self, id: i32) -> bool {
        admit_capture(&self.canvas, &self.token, id)
    }
    pub(crate) fn forget(&self, id: i32) {
        retire_capture(&self.token, id);
    }
    pub(crate) fn release(&self, id: i32) {
        self.forget(id);
        if let Err(error) = release_capture(&self.canvas, &self.token, id) {
            report(error);
        }
    }
}

impl Drop for CanvasClaim {
    fn drop(&mut self) {
        if let Err(error) = release_canvas(&self.canvas, &self.token) {
            report(error);
        }
    }
}

struct ResizeSubscription {
    observer: web_sys::ResizeObserver,
    closure: Option<Closure<dyn Fn(JsValue)>>,
    _body: Rc<dyn Fn(Option<DeviceSize>)>,
}

impl Drop for ResizeSubscription {
    fn drop(&mut self) {
        if let Err(error) = disconnect_observer(&self.observer) {
            if let Some(closure) = self.closure.take() {
                let _ = closure.into_js_value();
            }
            report(error);
        }
    }
}

/// A registration-owned `setTimeout` slot: one pending deadline at a time,
/// cleared when re-armed and when the registration retires. Its body runs
/// only while the registration accepts, through a weak reference like a
/// listener's.
pub(crate) struct DeadlineTimer {
    closure: Closure<dyn Fn()>,
    pending: Rc<Cell<Option<i32>>>,
    _body: Rc<dyn Fn()>,
}

impl DeadlineTimer {
    /// Run the body once `delay` has passed, replacing a pending run.
    pub(crate) fn arm(&self, delay: std::time::Duration) {
        let Some(window) = web_sys::window() else {
            return;
        };
        if let Some(id) = self.pending.take() {
            window.clear_timeout_with_handle(id);
        }
        let millis = i32::try_from(delay.as_millis()).unwrap_or(i32::MAX);
        match window.set_timeout_with_callback_and_timeout_and_arguments_0(
            self.closure.as_ref().unchecked_ref(),
            millis,
        ) {
            Ok(id) => self.pending.set(Some(id)),
            Err(error) => report(error),
        }
    }

    /// Clear the pending run, if any.
    pub(crate) fn cancel(&self) {
        if let (Some(id), Some(window)) = (self.pending.take(), web_sys::window()) {
            window.clear_timeout_with_handle(id);
        }
    }
}

impl Drop for DeadlineTimer {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) struct Registration {
    pub(crate) accepting: Rc<Cell<bool>>,
    canvas: web_sys::HtmlCanvasElement,
    listeners: Vec<CanvasListener>,
    /// Those of them on the canvas that a pointer brings.
    heard: Rc<HeardOnCanvas>,
    observers: Vec<ResizeSubscription>,
    timers: Vec<Rc<DeadlineTimer>>,
    /// What the features registered to run as the registration retires.
    retiring: Vec<Box<dyn FnOnce()>>,
    claim: CanvasClaim,
}

/// The canvas window's registration, which its input and the drag transport
/// add their listeners and timers to.
impl CanvasRegistration for Registration {
    fn listen(
        &mut self,
        target: &web_sys::EventTarget,
        kind: &'static str,
        body: Rc<dyn Fn(web_sys::Event)>,
    ) -> Result<(), OpenWindowError> {
        // A refused add drops its token at once, which attempts removal; the
        // installed prefix is removed when the registration rolls back.
        let accepting = Accepting::reading(&self.accepting);
        let listener = if *target == *AsRef::<web_sys::EventTarget>::as_ref(&self.canvas) {
            (self.heard).install(&self.canvas, kind, &accepting, body)?
        } else {
            CanvasListener::install_body(target, kind, &accepting, false, body)?
        };
        self.listeners.push(listener);
        Ok(())
    }

    fn accepting(&self) -> Accepting {
        Accepting::reading(&self.accepting)
    }

    fn timer(&mut self, body: Box<dyn Fn()>) -> Rc<dyn CanvasTimer> {
        Registration::timer(self, body)
    }

    fn on_retire(&mut self, retire: Box<dyn FnOnce()>) {
        self.retiring.push(retire);
    }

    fn custody(&self) -> Rc<dyn PointerCustody> {
        Rc::new(self.capture_owner())
    }

    fn focus(&self) -> Rc<dyn CanvasFocus> {
        Rc::new(FocusArea(self.canvas.clone()))
    }
}

impl CanvasTimer for DeadlineTimer {
    fn arm(&self, delay: std::time::Duration) {
        DeadlineTimer::arm(self, delay);
    }
}

impl PointerCustody for PointerCaptureOwner {
    fn admit(&self, id: i32) -> bool {
        PointerCaptureOwner::admit(self, id)
    }

    fn forget(&self, id: i32) {
        PointerCaptureOwner::forget(self, id);
    }

    fn release(&self, id: i32) {
        PointerCaptureOwner::release(self, id);
    }
}

/// A canvas's focus area: the canvas and the editor named on its claim.
struct FocusArea(web_sys::HtmlCanvasElement);

impl CanvasFocus for FocusArea {
    fn has_focus(&self) -> bool {
        effective_focus(&self.0)
    }
}

impl Registration {
    pub(crate) fn new(canvas: &web_sys::HtmlCanvasElement, claim: CanvasClaim) -> Self {
        Self {
            accepting: Rc::new(Cell::new(true)),
            canvas: canvas.clone(),
            listeners: Vec::new(),
            heard: Rc::default(),
            observers: Vec::new(),
            timers: Vec::new(),
            retiring: Vec::new(),
            claim,
        }
    }

    /// A deadline timer whose body runs only while this registration
    /// accepts; retirement clears it.
    pub(crate) fn timer(&mut self, body: impl Fn() + 'static) -> Rc<DeadlineTimer> {
        let body: Rc<dyn Fn()> = Rc::new(body);
        let weak = Rc::downgrade(&body);
        let accepting = Rc::clone(&self.accepting);
        let pending: Rc<Cell<Option<i32>>> = Rc::default();
        let fired = Rc::clone(&pending);
        let closure = Closure::<dyn Fn()>::new(move || {
            fired.set(None);
            if accepting.get()
                && let Some(body) = weak.upgrade()
            {
                body();
            }
        });
        let timer = Rc::new(DeadlineTimer {
            closure,
            pending,
            _body: body,
        });
        self.timers.push(Rc::clone(&timer));
        timer
    }

    /// Observe the canvas's size; `body` gets each report's device-pixel
    /// size where the browser gives one and it can be used. Each observer
    /// reports only a change of its own box, so three watch the canvas: the
    /// device-pixel content box where the browser has it (Chrome, Firefox),
    /// else the CSS content box (Safari); the CSS content box beside a
    /// device-pixel one, as padding inside a `border-box` canvas or a reflow
    /// can move it while the rounded device box stays; and the border box,
    /// as padding around a `content-box` canvas grows the window's padding
    /// box (`clientWidth`) and neither content box. Every entry carries the
    /// device-pixel size where the browser has it, so any report replaces the
    /// last. A browser without `ResizeObserver` is left to the window's
    /// `resize` subscription.
    pub(crate) fn observe(
        &mut self,
        body: impl Fn(Option<DeviceSize>) + 'static,
    ) -> Result<(), OpenWindowError> {
        let body: Rc<dyn Fn(Option<DeviceSize>)> = Rc::new(body);
        let Some(device) = self.subscribe(&body) else {
            return Ok(());
        };
        let css_boxes: &[&str] = if observe_canvas(&device, &self.canvas).map_err(backend)? {
            &["content-box", "border-box"]
        } else {
            &["border-box"]
        };
        for &css_box in css_boxes {
            if let Some(observer) = self.subscribe(&body) {
                observe_box(&observer, &self.canvas, css_box).map_err(backend)?;
            }
        }
        Ok(())
    }

    /// A `ResizeObserver` that calls `body` with each report's device-pixel
    /// size while this registration accepts; `None` in a browser without one.
    fn subscribe(
        &mut self,
        body: &Rc<dyn Fn(Option<DeviceSize>)>,
    ) -> Option<web_sys::ResizeObserver> {
        let weak = Rc::downgrade(body);
        let accepting = Rc::clone(&self.accepting);
        let closure = Closure::<dyn Fn(JsValue)>::new(move |entries: JsValue| {
            if accepting.get()
                && let Some(body) = weak.upgrade()
            {
                body(match device_pixel_size(&entries)[..] {
                    [width, height] => Some(DeviceSize { width, height }),
                    _ => None,
                });
            }
        });
        let observer = match web_sys::ResizeObserver::new(closure.as_ref().unchecked_ref()) {
            Ok(observer) => observer,
            Err(error) => {
                crate::owner::panic_boundary::contain_owner_callback(|| {
                    tracing::warn!(
                        ?error,
                        "ResizeObserver unavailable; using window resize subscription"
                    );
                });
                return None;
            }
        };
        self.observers.push(ResizeSubscription {
            observer: observer.clone(),
            closure: Some(closure),
            _body: Rc::clone(body),
        });
        Some(observer)
    }

    pub(crate) fn fence(&self) {
        self.accepting.set(false);
    }

    pub(crate) fn capture_owner(&self) -> PointerCaptureOwner {
        self.claim.capture_owner()
    }

    /// The canvas's claim, as the text input names its editor on it.
    pub(crate) fn editor_slot(&self) -> EditorSlot {
        EditorSlot {
            canvas: self.claim.canvas.clone(),
            token: self.claim.token.clone(),
        }
    }
}

/// Where a canvas's owner names the text editor beside it, so the canvas's
/// focus area includes it.
#[derive(Clone)]
pub(crate) struct EditorSlot {
    canvas: web_sys::HtmlCanvasElement,
    token: JsValue,
}

impl EditorSlot {
    /// `editor` and every element in it are now part of the canvas's focus
    /// area; `None` when none is.
    pub(crate) fn set(&self, editor: Option<&web_sys::HtmlElement>) {
        let editor = editor.map_or(JsValue::NULL, |editor| JsValue::from(editor.clone()));
        set_canvas_editor(&self.canvas, &self.token, &editor);
    }

    /// `host` and what it holds are now part of the canvas's focus area;
    /// `None` when no semantics host is.
    pub(crate) fn set_semantics(&self, host: Option<&web_sys::HtmlElement>) {
        let host = host.map_or(JsValue::NULL, |host| JsValue::from(host.clone()));
        set_canvas_semantics(&self.canvas, &self.token, &host);
    }

    /// `stage`, what holds the window's native views and the pane that takes the pointer for the
    /// canvas, is part of the canvas's focus area; `None` when there are none.
    fn set_stage(&self, stage: Option<(&web_sys::HtmlElement, &web_sys::HtmlElement)>) {
        let (views, pane) = stage.map_or((JsValue::NULL, JsValue::NULL), |(views, pane)| {
            (JsValue::from(views.clone()), JsValue::from(pane.clone()))
        });
        set_canvas_stage(&self.token, &views, &pane);
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.fence();
        // Each in a boundary of its own, so one that panics leaves the next
        // run: what a feature ends there (the pointers it captured) may
        // synchronously dispatch a loss.
        for retire in std::mem::take(&mut self.retiring) {
            crate::owner::panic_boundary::contain_owner_callback(retire);
        }
        let observers = std::mem::take(&mut self.observers);
        let listeners = std::mem::take(&mut self.listeners);
        for timer in std::mem::take(&mut self.timers) {
            timer.cancel();
        }
        drop(observers);
        for listener in listeners {
            drop(listener);
        }
    }
}
