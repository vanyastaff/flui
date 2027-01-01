//! The native views of the page's window (ADR-0577): elements of the page, an `iframe` or a
//! `<video>` among them, that lie under the canvas and show through the holes its frames leave.
//!
//! The first view brings a [`Stage`] into the page, which goes with the last one: a window that
//! holds none has a page as it was, once no press or drag that began on the pane is under way
//! ([`PaneHold`]). Behind the canvas goes `flui-native-views`, which holds a box for each view.
//! Before the canvas goes `flui-pointer`, a clear pane that takes the pointer in its place: a browser
//! asks one box whose a press is and knows nothing of the pixels in it, so the canvas, which lies
//! over the views, would keep every press from them. The pane is cut where a press is a view's,
//! and the canvas's own listeners hear it.
//!
//! Tab leaves a view for the next element of the page, which would be another view or something
//! outside the window. While a view has the keyboard, an element that shows nothing stands on
//! each side of it to be that next element ([`ViewBox::guards`]), and the interface goes on.
//!
//! The three share the canvas's `z-index` and stand in the order of the document, so nothing of
//! the page that lies over the canvas, or under it, changes its place.

use std::cell::{Cell, OnceCell, RefCell};
use std::fmt::Write as _;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Matrix4, Size};
use flui_foundation::panic::FirstPanic;
use flui_platform::input::regions::{InputRegion, InputRegionKind};
use flui_platform::native_view::{
    FocusSide, NativeContainer, NativeViewCommand, NativeViewError, NativeViewEvent,
    NativeViewHost, NativeViewLayer, NativeViewPlacement, NativeViewPlaces, NativeViewTransforms,
    NativeViews, NativeViewsOfFrame,
};
use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::{Event, HtmlCanvasElement, HtmlElement, Node, PointerEvent};

use super::page_screen::fills_the_screen;
use super::{EditorSlot, WebWindowState, holds_focus, layout_size};
use crate::accessibility::web::aria::native_view_element;
use crate::accessibility::web::{scope, unscrolled};
use crate::owner::signal::WindowWake;
use crate::owner::web::Accepting;
use crate::owner::web::listener::{CanvasListener, HeardOnCanvas};
use crate::owner::window_delivery::WindowDelivery;

const VIEWS_TAG: &str = "flui-native-views";
const POINTER_TAG: &str = "flui-pointer";

/// The properties of the canvas a stage sets.
const SET_ON_THE_CANVAS: [&str; 6] = [
    "position",
    "left",
    "top",
    "right",
    "bottom",
    "pointer-events",
];

/// The native views of a canvas's window, and what they brought into the page.
pub(super) struct PageViews {
    this: Weak<Self>,
    canvas: HtmlCanvasElement,
    /// What the `id` of every view's element begins with.
    scope: Rc<str>,
    editor: EditorSlot,
    state: Rc<RefCell<WebWindowState>>,
    delivery: Rc<WindowDelivery>,
    accepting: Accepting,
    heard: Rc<HeardOnCanvas>,
    places: Arc<NativeViewPlaces>,
    views: NativeViews<ViewBox>,
    /// Asks for [`follow`](Self::follow) at the owner's next turn; set as the window opens.
    wake: OnceCell<WindowWake>,
    /// `None` while the window holds no view.
    stage: RefCell<Option<Stage>>,
    /// How many views the frame placed so far.
    placed: Cell<u32>,
}

/// What the page holds of a view.
#[derive(Clone)]
pub(super) struct ViewBox {
    /// Cuts the view to what the frame shows of it.
    cut: HtmlElement,
    /// Holds what the source puts into the page, at the view's own size.
    container: HtmlElement,
    /// Before the container and after it: Tab stops at one as it leaves the view.
    guards: [HtmlElement; 2],
}

/// The elements around the canvas, in the page until this is dropped.
struct Stage {
    canvas: HtmlCanvasElement,
    views: HtmlElement,
    pointer: HtmlElement,
    /// Their left, top, width and height, in CSS pixels.
    stands: [f64; 4],
    /// What keeps the pane in the page past the last view.
    hold: Rc<PaneHold>,
    /// The canvas's listeners, on the pane, and the one of the guards.
    listeners: Vec<CanvasListener>,
    /// What the canvas's inline style said before of the properties the stage sets on it.
    canvas_had: [(&'static str, String); SET_ON_THE_CANVAS.len()],
}

/// What the pane holds of the pointer: a press that began on it, which it has captured, and a drag
/// it is the source of. A browser tells an element out of the page of the end of neither.
#[derive(Default)]
struct PaneHold {
    pressed: RefCell<Vec<i32>>,
    drags: Cell<bool>,
}

impl PaneHold {
    fn is_held(&self) -> bool {
        self.drags.get() || !self.pressed.borrow().is_empty()
    }

    /// Listens to `pane`, behind the canvas's own listeners, and has `freed` called once it holds
    /// nothing.
    fn follow(
        pane: &HtmlElement,
        hold: &Rc<Self>,
        accepting: &Accepting,
        freed: &Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Vec<CanvasListener>, JsValue> {
        const TOLD_BY: [&str; 7] = [
            "pointerdown",
            "pointermove",
            "pointerup",
            "pointercancel",
            "lostpointercapture",
            "dragstart",
            "dragend",
        ];
        let listen = |kind: &'static str| {
            let (hold, freed) = (Rc::clone(hold), Arc::clone(freed));
            let heard = move |event: Event| {
                let was_held = hold.is_held();
                hold.hear(kind, &event);
                if was_held && !hold.is_held() {
                    freed();
                }
            };
            CanvasListener::install(pane, kind, accepting, heard)
                .map_err(|error| JsValue::from_str(&error.to_string()))
        };
        TOLD_BY.into_iter().map(listen).collect()
    }

    fn hear(&self, kind: &str, event: &Event) {
        match kind {
            // A refused drag has no end.
            "dragstart" => self.drags.set(!event.default_prevented()),
            "dragend" => self.drags.set(false),
            _ => {
                let Some(event) = event.dyn_ref::<PointerEvent>() else {
                    return;
                };
                // A press that ended where the pane did not hear it, over a menu of the system's.
                if kind == "pointermove" && event.buttons() != 0 {
                    return;
                }
                let pointer = event.pointer_id();
                let mut pressed = self.pressed.borrow_mut();
                pressed.retain(|held| *held != pointer);
                if kind == "pointerdown" {
                    pressed.push(pointer);
                }
            }
        }
    }
}

impl PageViews {
    /// No view yet, for the window of `canvas`, whose pointer listeners `heard` keeps.
    pub(super) fn new(
        canvas: &HtmlCanvasElement,
        editor: EditorSlot,
        state: &Rc<RefCell<WebWindowState>>,
        delivery: &Rc<WindowDelivery>,
        accepting: Accepting,
        heard: &Rc<HeardOnCanvas>,
    ) -> Rc<Self> {
        // A browser composes a WebGL canvas by its alpha, and `wgpu` lists one as opaque.
        let layer = NativeViewLayer::new(NativeViewTransforms::Affine).always_showing_alpha();
        let places = Arc::new(NativeViewPlaces::new(layer));
        Rc::new_cyclic(|this| Self {
            this: this.clone(),
            canvas: canvas.clone(),
            scope: scope("flui-native-view").into(),
            editor,
            state: Rc::clone(state),
            delivery: Rc::clone(delivery),
            accepting,
            heard: Rc::clone(heard),
            views: NativeViews::new(Arc::clone(&places)),
            places,
            wake: OnceCell::new(),
            stage: RefCell::default(),
            placed: Cell::new(0),
        })
    }

    /// Has the views followed in turns of the owner that `wake` asks for.
    pub(super) fn follow_through(&self, wake: WindowWake) {
        let is_first = self.wake.set(wake).is_ok();
        debug_assert!(is_first, "BUG: a window opens once");
    }

    /// The owner's turn a view asked for. The first panic of a source's code resumes at its end.
    pub(super) fn follow(&self) {
        let mut failure = FirstPanic::new();
        self.views.follow(self, &mut failure);
        let is_held = (self.stage.borrow().as_ref()).is_some_and(|stage| stage.hold.is_held());
        if self.places.layer().is_none() && !is_held {
            self.strike_the_stage();
        }
        failure.resume();
    }

    pub(super) fn ask(&self, command: NativeViewCommand) {
        self.views.ask(self, command);
    }

    /// Whether the window holds a view.
    pub(super) fn are_in_the_page(&self) -> bool {
        self.stage.borrow().is_some()
    }

    /// The page's focus may be in a view now, or have left it.
    pub(super) fn keyboard_moved(&self) {
        self.views.keyboard_moved(self, |held| {
            let is_in = holds_focus(&self.canvas, held.cut.as_ref());
            held.guard(is_in);
            is_in
        });
    }

    /// Tab came to the end of a view, if `target` is what stands there.
    fn on_tab_out(&self, target: &Node) {
        for (at, side) in [FocusSide::Start, FocusSide::End].into_iter().enumerate() {
            let is_guard = |held: &ViewBox| held.guards[at].is_same_node(Some(target));
            self.views.left(self, is_guard, side);
        }
    }

    /// What the `id` of every view's element begins with, for
    /// [`ElementIds`](crate::accessibility::web::aria::ElementIds).
    pub(super) fn scope(&self) -> Rc<str> {
        Rc::clone(&self.scope)
    }

    /// The page was hidden or shown: what waits for a frame of a hidden page does not come.
    pub(super) fn visibility_changed(&self) {
        if self.are_in_the_page() {
            self.waker()();
        }
    }

    /// Takes every view and the stage out of the page.
    pub(super) fn close(&self, failure: &mut FirstPanic) {
        self.views.close(self, failure);
        self.strike_the_stage();
    }

    /// Takes the stage out of the page.
    fn strike_the_stage(&self) {
        let Some(stage) = self.stage.take() else {
            return;
        };
        drop(stage);
        self.editor.set_stage(None);
    }

    /// A page's own canvas may fill the screen now, alone, or stand among the page again: what is
    /// around it neither shows nor takes a press while it does. `true` where a frame is owed to it.
    pub(super) fn covering_changed(&self) -> bool {
        let laid = self.stage.borrow().as_ref().map(Stage::lie_around);
        let Some(laid) = laid else { return false };
        if let Err(error) = laid {
            tracing::warn!(?error, "the page did not lay its native views out");
        }
        self.stand_with_the_canvas();
        true
    }

    /// Answers [`SurfaceTarget::native_view_layer`](flui_platform::SurfaceTarget).
    pub(super) fn layer(&self) -> Option<NativeViewLayer> {
        let layer = self.places.layer()?;
        // A page's own canvas that fills the screen is the one element the browser shows.
        let is_alone = fills_the_screen(self.canvas.as_ref());
        Some(if is_alone { layer.covered() } else { layer })
    }

    /// Answers [`SurfaceTarget::native_views_of_frame`](flui_platform::SurfaceTarget).
    pub(super) fn of_frame(&self, frame: NativeViewsOfFrame<'_>) {
        self.places.announce(frame);
    }

    /// Answers [`SurfaceTarget::native_views_settled`](flui_platform::SurfaceTarget).
    pub(super) fn settled(&self, presented: bool) {
        self.placed.set(0);
        self.views.frame_settled(self, presented);
        // The page may move the canvas without a word to the window.
        self.stand_with_the_canvas();
    }

    /// The canvas's cursor is `value` now, which a pointer over the pane does not see.
    pub(super) fn show_cursor(&self, value: &str) {
        if let Some(stage) = &*self.stage.borrow() {
            let _ = stage.pointer.style().set_property("cursor", value);
        }
    }

    /// Cuts the pane where `regions` give a press to a view.
    pub(super) fn cut_for(&self, regions: &[InputRegion]) {
        let stage = self.stage.borrow();
        let Some(stage) = &*stage else { return };
        // Wider than any page, so that a window that grows is covered before its next regions.
        let mut path = String::from("path(evenodd,\"M-65536-65536h196608v196608h-196608z");
        let mut is_cut = false;
        for region in regions {
            if let InputRegionKind::NativeView(_) = region.kind() {
                let rect = region.rect();
                let (width, height) = (rect.width(), rect.height());
                let _ = write!(
                    path,
                    "M{} {}h{width}v{height}h-{width}z",
                    rect.left(),
                    rect.top()
                );
                is_cut = true;
            }
        }
        path.push_str("\")");
        let shape = if is_cut { &*path } else { "none" };
        if let Err(error) = stage.pointer.style().set_property("clip-path", shape) {
            tracing::warn!(
                ?error,
                "the page's pointer pane keeps the presses of its views"
            );
        }
    }

    /// Has the stage in the page.
    fn set_the_stage(&self) -> Result<(), JsValue> {
        if self.stage.borrow().is_some() {
            return Ok(());
        }
        let mut stage = Stage::around(&self.canvas, &self.heard, &self.accepting)?;
        let this = self.this.clone();
        let stops = move |event: Event| {
            let target = event.target().and_then(|target| target.dyn_into().ok());
            if let (Some(this), Some(target)) = (this.upgrade(), target) {
                this.on_tab_out(&target);
                // From one view into another by a press, which the canvas hears nothing of.
                this.keyboard_moved();
            }
        };
        let stops = CanvasListener::install(&stage.views, "focusin", &self.accepting, stops);
        let stops = stops.map_err(|error| JsValue::from_str(&error.to_string()))?;
        stage.listeners.push(stops);
        let wake = self.waker();
        let holds = PaneHold::follow(&stage.pointer, &stage.hold, &self.accepting, &wake)?;
        stage.listeners.extend(holds);
        self.editor.set_stage(Some((&stage.views, &stage.pointer)));
        *self.stage.borrow_mut() = Some(stage);
        self.stand_with_the_canvas();
        Ok(())
    }

    /// Brings the stage over the canvas, wherever the page has laid it out and by whatever its
    /// ancestors scale it.
    pub(super) fn stand_with_the_canvas(&self) {
        let mut stage = self.stage.borrow_mut();
        let Some(stage) = &mut *stage else { return };
        let Some((width, height, _)) = layout_size(&self.canvas) else {
            return;
        };
        let [left, top, ..] = stage.stands;
        stage.stand_at([left, top, width, height]);
        let there = stage.views.get_bounding_client_rect();
        // What an ancestor's transform makes of a CSS pixel.
        let (across, down) = (there.width() / width, there.height() / height);
        if !(across > 0.0 && down > 0.0) {
            return;
        }
        let canvas = self.canvas.get_bounding_client_rect();
        let by = [
            (canvas.left() - there.left()) / across + f64::from(self.canvas.client_left()),
            (canvas.top() - there.top()) / down + f64::from(self.canvas.client_top()),
        ];
        // Finer than a layout unit of any browser, so that a rest of the division moves nothing.
        if by.iter().any(|by| by.abs() > 1.0 / 128.0) {
            stage.stand_at([left + by[0], top + by[1], width, height]);
        }
    }

    /// A box for a view, hidden, in the page.
    fn make_box(&self, view: NativeViewId, size: Size<f64>) -> Result<ViewBox, JsValue> {
        self.set_the_stage()?;
        let stage = self.stage.borrow();
        let stage = stage.as_ref().expect("BUG: the stage was just set");
        let made = ViewBox {
            cut: element(&stage.views, "div")?,
            container: element(&stage.views, "div")?,
            guards: [element(&stage.views, "div")?, element(&stage.views, "div")?],
        };
        made.container
            .set_id(&native_view_element(&self.scope, view.get()));
        style(
            &made.cut,
            &[
                ("position", "absolute"),
                ("left", "0"),
                ("top", "0"),
                ("overflow", "hidden"),
                ("overflow", "clip"),
                ("visibility", "hidden"),
            ],
        )?;
        style(
            &made.container,
            &[
                ("position", "absolute"),
                ("left", "0"),
                ("top", "0"),
                ("overflow", "hidden"),
                ("overflow", "clip"),
                ("transform-origin", "0 0"),
                // What shows until the view has painted: the browser's page colour.
                ("background-color", "canvas"),
            ],
        )?;
        made.size(size)?;
        let [before, after] = &made.guards;
        for guard in [before, after] {
            style(guard, &[("position", "absolute"), ("outline", "none")])?;
            guard.set_attribute("aria-hidden", "true")?;
        }
        made.cut
            .append_with_node_3(before, &made.container, after)?;
        stage.views.append_child(&made.cut)?;
        Ok(made)
    }

    /// CSS pixels to a device pixel of the surface, across and down.
    fn css_of_device(&self) -> (f64, f64) {
        let state = self.state.borrow();
        let side = |css: f64, device: u32| css / f64::from(device.max(1));
        (
            side(state.width, state.backing.width),
            side(state.height, state.backing.height),
        )
    }
}

impl NativeViewHost for PageViews {
    type Container = ViewBox;

    fn open_container(
        &self,
        view: NativeViewId,
        size: Size<f64>,
    ) -> Result<ViewBox, NativeViewError> {
        self.make_box(view, size)
            .map_err(|error| NativeViewError::Platform(format!("{error:?}")))
    }

    fn native(&self, held: &ViewBox) -> NativeContainer {
        NativeContainer::new(held.container.clone())
    }

    fn place(&self, held: &ViewBox, place: Option<&NativeViewPlacement>) {
        let shown = match place {
            Some(place) => {
                let over = self.placed.get();
                self.placed.set(over.saturating_add(1));
                held.stand(place, self.css_of_device(), over)
            }
            // Laid out still, so that what is in it keeps its size and its state.
            None => held.cut.style().set_property("visibility", "hidden"),
        };
        if let Err(error) = shown {
            tracing::warn!(?error, "the page did not place a native view");
        }
    }

    fn show_to_readers(&self, held: &ViewBox, does: bool) {
        let shown = if does {
            held.container.remove_attribute("aria-hidden")
        } else {
            held.container.set_attribute("aria-hidden", "true")
        };
        if let Err(error) = shown {
            tracing::warn!(
                ?error,
                "a screen reader finds a view that lies under others"
            );
        }
    }

    fn look_for_keyboard(&self) {
        self.keyboard_moved();
    }

    fn close_container(&self, held: ViewBox) {
        held.cut.remove();
    }

    fn take_keyboard(&self, held: &ViewBox) -> bool {
        let was_there = holds_focus(&self.canvas, held.cut.as_ref());
        if was_there {
            let _ = self.canvas.focus_with_options(&unscrolled());
        }
        was_there
    }

    fn scale(&self) -> f64 {
        self.state.borrow().scale_factor.get()
    }

    fn is_on_screen(&self) -> bool {
        !self.state.borrow().hidden
    }

    fn report(&self, view: NativeViewId, event: NativeViewEvent) {
        self.delivery.dispatch_native_view(view, event);
    }

    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        (self.wake.get()).map_or_else(|| Arc::new(|| {}) as _, Arc::clone)
    }
}

impl ViewBox {
    /// Has Tab stop beside the view, or go by it: the window's own Tab never comes this way, and
    /// one of the page around the canvas is not to.
    fn guard(&self, has_keyboard: bool) {
        for guard in &self.guards {
            let _ = if has_keyboard {
                guard.set_attribute("tabindex", "0")
            } else {
                guard.remove_attribute("tabindex")
            };
        }
    }

    fn size(&self, size: Size<f64>) -> Result<(), JsValue> {
        style(
            &self.container,
            &[
                ("width", &format!("{}px", size.width)),
                ("height", &format!("{}px", size.height)),
            ],
        )
    }

    /// Stands where `place` says, over the `over` views the frame placed before.
    fn stand(
        &self,
        place: &NativeViewPlacement,
        (across, down): (f64, f64),
        over: u32,
    ) -> Result<(), JsValue> {
        let (left, top) = (place.visible.left() * across, place.visible.top() * down);
        let to_the_cut = Matrix4::translation(-left, -top, 0.0)
            * Matrix4::scaling(across, down, 1.0)
            * place.transform;
        let mut matrix = String::from("matrix3d(");
        for (at, value) in to_the_cut.to_col_major_array().into_iter().enumerate() {
            let comma = if at == 0 { "" } else { "," };
            let _ = write!(matrix, "{comma}{value}");
        }
        matrix.push(')');
        self.size(place.size)?;
        style(&self.container, &[("transform", &matrix)])?;
        style(
            &self.cut,
            &[
                ("transform", &format!("translate({left}px,{top}px)")),
                ("width", &format!("{}px", place.visible.width() * across)),
                ("height", &format!("{}px", place.visible.height() * down)),
                // Never by a move in the document, which loads an `iframe` anew.
                ("z-index", &over.to_string()),
                ("visibility", "visible"),
            ],
        )
    }
}

impl Drop for Stage {
    /// Takes the elements out of the page, and gives the canvas its pointer back.
    fn drop(&mut self) {
        self.views.remove();
        self.pointer.remove();
        for (property, had) in &self.canvas_had {
            let _ = self.canvas.style().set_property(property, had);
        }
    }
}

impl Stage {
    /// The two elements around `canvas`, which `heard` listens to, in the page.
    fn around(
        canvas: &HtmlCanvasElement,
        heard: &HeardOnCanvas,
        accepting: &Accepting,
    ) -> Result<Self, JsValue> {
        let parent = canvas
            .parent_node()
            .ok_or_else(|| JsValue::from_str("the canvas is not in the document"))?;
        let views = element(&parent, VIEWS_TAG)?;
        let pointer = element(&parent, POINTER_TAG)?;
        let of_views = [
            ("overflow", "hidden"),
            ("overflow", "clip"),
            ("isolation", "isolate"),
        ];
        let of_pointer = [("touch-action", "none"), ("outline", "none")];
        for (element, more) in [(&views, &of_views[..]), (&pointer, &of_pointer)] {
            style(
                element,
                &[
                    ("display", "block"),
                    ("position", "absolute"),
                    ("left", "0"),
                    ("top", "0"),
                ],
            )?;
            style(element, more)?;
        }
        let cursor = canvas.style().get_property_value("cursor")?;
        style(&pointer, &[("cursor", &cursor)])?;
        // The drag source starts from the element under the press.
        pointer.set_draggable(canvas.draggable());
        // A press focuses the pane, which hands the focus on to the canvas.
        pointer.set_attribute("tabindex", "-1")?;
        let mut listeners = heard
            .on(&pointer, accepting)
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        let focused = canvas.clone();
        let hand_on = CanvasListener::install(&pointer, "focus", accepting, move |_: Event| {
            let _ = focused.focus_with_options(&unscrolled());
        });
        listeners.push(hand_on.map_err(|error| JsValue::from_str(&error.to_string()))?);
        let inline = canvas.style();
        let mut canvas_had = SET_ON_THE_CANVAS.map(|property| (property, String::new()));
        for (property, had) in &mut canvas_had {
            *had = inline.get_property_value(property)?;
        }
        let stage = Self {
            canvas: canvas.clone(),
            views,
            pointer,
            stands: [0.0; 4],
            hold: Rc::default(),
            listeners,
            canvas_had,
        };
        parent.insert_before(&stage.views, Some(canvas))?;
        parent.insert_before(&stage.pointer, canvas.next_sibling().as_ref())?;
        stage.lie_around()?;
        Ok(stage)
    }

    /// Lays the elements out as `canvas` is, and the canvas over the views and out of the
    /// pointer's way. While it fills the screen alone the browser has laid it out for that and
    /// shows it by itself: it takes the pointer, and the rest waits for the page.
    fn lie_around(&self) -> Result<(), JsValue> {
        let canvas = &self.canvas;
        if fills_the_screen(canvas.as_ref()) {
            return style(canvas, &[("pointer-events", "auto")]);
        }
        let computed = web_sys::window()
            .and_then(|window| window.get_computed_style(canvas).ok().flatten())
            .ok_or_else(|| JsValue::from_str("the canvas has no computed style"))?;
        let position = computed.get_property_value("position")?;
        let layer = computed.get_property_value("z-index")?;
        let stands = if position == "fixed" {
            "fixed"
        } else {
            "absolute"
        };
        for element in [&self.views, &self.pointer] {
            style(element, &[("position", stands), ("z-index", &layer)])?;
        }
        if position == "static" {
            style(canvas, &[("position", "relative"), ("inset", "auto")])?;
        }
        style(canvas, &[("pointer-events", "none")])
    }

    fn stand_at(&mut self, stands: [f64; 4]) {
        for (at, side) in ["left", "top", "width", "height"].into_iter().enumerate() {
            if self.stands[at] == stands[at] {
                continue;
            }
            let value = format!("{}px", stands[at]);
            for element in [&self.views, &self.pointer] {
                let _ = element.style().set_property(side, &value);
            }
        }
        self.stands = stands;
    }
}

/// A new element `tag`, of the document `beside` is in.
fn element(beside: &Node, tag: &str) -> Result<HtmlElement, JsValue> {
    let document = beside
        .owner_document()
        .ok_or_else(|| JsValue::from_str("the canvas has no document"))?;
    Ok(document.create_element(tag)?.unchecked_into())
}

fn style(element: &HtmlElement, properties: &[(&str, &str)]) -> Result<(), JsValue> {
    let style = element.style();
    properties
        .iter()
        .try_for_each(|(property, value)| style.set_property(property, value))
}
