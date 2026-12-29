//! The native views of a headless window (ADR-0577 §5): kept and placed by the rules of every host,
//! in containers that hold nothing.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::NativeViewId;
use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_layer::Lineage;
use flui_platform::PlatformWindow;
use flui_platform::native_view::{
    FocusSide, MountedNativeView, NativeContainer, NativeViewCommand, NativeViewError,
    NativeViewEvent, NativeViewEvents, NativeViewHost, NativeViewLayer, NativeViewPlacement,
    NativeViewPlaces, NativeViewSource, NativeViewTransforms, NativeViews, NativeViewsOfFrame,
};

use super::window::HeadlessWindow;
use super::{HeadlessHost, HeadlessWindowId};

/// How many turns in a row the views of a window may ask for before the next frame. A view whose
/// answer to each turn is another event would keep the host in it.
const TURNS: usize = 16;

/// What the simulated window system keeps of a window's native views.
pub(super) struct HeadlessNativeViews {
    places: Arc<NativeViewPlaces>,
    views: NativeViews<HeadlessContainer>,
    /// The containers on the simulated screen, back to front.
    shown: RefCell<Vec<(HeadlessContainer, NativeViewPlacement)>>,
    /// What the window's handler has not heard yet.
    reports: RefCell<VecDeque<(NativeViewId, NativeViewEvent)>>,
    /// The views asked for a turn.
    is_due: Arc<AtomicBool>,
}

/// What the simulated window system has of a view. Clones are the same container.
#[derive(Clone, Debug, Default)]
pub struct HeadlessContainer(Rc<Content>);

#[derive(Debug, Default)]
struct Content {
    has_keyboard: Cell<bool>,
    is_kept_from_readers: Cell<bool>,
    /// The frame on the screen shows it.
    is_in_sight: Cell<bool>,
}

impl Default for HeadlessNativeViews {
    fn default() -> Self {
        let layer = NativeViewLayer::new(NativeViewTransforms::Affine);
        let places = Arc::new(NativeViewPlaces::new(layer));
        Self {
            views: NativeViews::new(Arc::clone(&places)),
            places,
            shown: RefCell::default(),

            reports: RefCell::default(),
            is_due: Arc::default(),
        }
    }
}

impl NativeViewHost for HeadlessWindow {
    type Container = HeadlessContainer;

    fn open_container(
        &self,
        _view: NativeViewId,
        _size: Size<f64>,
    ) -> Result<HeadlessContainer, NativeViewError> {
        Ok(HeadlessContainer::default())
    }

    fn native(&self, container: &HeadlessContainer) -> NativeContainer {
        NativeContainer::new(container.clone())
    }

    fn place(&self, container: &HeadlessContainer, place: Option<&NativeViewPlacement>) {
        container.0.is_in_sight.set(place.is_some());
        let mut shown = self.native_views.shown.borrow_mut();
        shown.retain(|(of, _)| !Rc::ptr_eq(&of.0, &container.0));
        shown.extend(place.map(|place| (container.clone(), *place)));
    }

    fn close_container(&self, container: HeadlessContainer) {
        self.place(&container, None);
    }

    fn take_keyboard(&self, container: &HeadlessContainer) -> bool {
        container.0.has_keyboard.replace(false)
    }

    /// The simulated view says itself that it has the keyboard ([`ScriptedNativeView::focused`]).
    fn look_for_keyboard(&self) {}

    fn show_to_readers(&self, container: &HeadlessContainer, does: bool) {
        container.0.is_kept_from_readers.set(!does);
    }

    fn scale(&self) -> f64 {
        self.scale_factor.get().get()
    }

    fn is_on_screen(&self) -> bool {
        self.state().mode != flui_platform::WindowMode::Minimized
    }

    fn report(&self, view: NativeViewId, event: NativeViewEvent) {
        let reports = &self.native_views.reports;
        reports.borrow_mut().push_back((view, event));
    }

    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let is_due = Arc::clone(&self.native_views.is_due);
        Arc::new(move || is_due.store(true, Ordering::Relaxed))
    }
}

impl HeadlessWindow {
    /// Play a system that shows views of its own inside the window, a web page or a map
    /// (ADR-0577): the window's capabilities say so. It keeps and places them by the rules of
    /// every host, and [`Self::native_views`] is what its screen shows. Without it the window has
    /// none, and a widget that wants one shows its fallback.
    #[must_use]
    pub fn with_native_views(mut self) -> Self {
        let mut parts = self.capabilities.into_parts();
        parts.native_views = flui_platform::WindowCapability::Native;
        self.capabilities = Self::publish(parts);
        self
    }

    /// The native views on the simulated screen, back to front, each where the frame presented
    /// last leaves its hole, in device pixels.
    #[must_use]
    pub fn native_views(&self) -> Vec<NativeViewPlacement> {
        let shown = self.native_views.shown.borrow();
        shown.iter().map(|(_, place)| *place).collect()
    }

    pub(super) fn take_native_view(&self, command: NativeViewCommand) {
        self.native_views.views.ask(self, command);
    }
}

/// What the window did with a view of a [`ScriptedNativeView`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum NativeViewCall {
    /// It was made, in a container of this logical size and so many device pixels to a logical
    /// one.
    Mounted(Size<f64>, f64),
    /// Its container took another size or scale.
    Resized(Size<f64>, f64),
    /// The keyboard was brought to it from this side.
    Focused(FocusSide),
    /// It was taken down.
    Dropped,
}

/// A system's view played by the test: its [`source`](Self::source) goes where a web page's or a
/// map's would, the test says what the view does, and [`take_calls`](Self::take_calls) is what the
/// window did with it. Clones are the same view.
#[derive(Clone, Debug, Default)]
pub struct ScriptedNativeView(Rc<Script>);

#[derive(Debug, Default)]
struct Script {
    calls: RefCell<Vec<NativeViewCall>>,
    /// Of the view made last.
    events: RefCell<Option<NativeViewEvents>>,
    /// Of the view made last, where the window is a headless one.
    container: RefCell<Option<HeadlessContainer>>,
}

impl ScriptedNativeView {
    /// A view no window has made yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// What makes the view. One mounted twice is two views, of which the test speaks for the
    /// second.
    #[must_use]
    pub fn source(&self) -> NativeViewSource {
        let script = Rc::clone(&self.0);
        NativeViewSource::new(move |mounting| {
            let made = NativeViewCall::Mounted(mounting.size, mounting.scale);
            script.calls.borrow_mut().push(made);
            script.events.replace(Some(mounting.events));
            let container = mounting.container.get::<HeadlessContainer>().cloned();
            script.container.replace(container);
            Ok(Box::new(Played(Rc::clone(&script))))
        })
    }

    /// What the window did with the view since the last call.
    #[must_use]
    pub fn take_calls(&self) -> Vec<NativeViewCall> {
        self.0.calls.take()
    }

    /// Whether the keyboard is in the view: the window or the user brought it there, and the window
    /// has not taken it back.
    #[must_use]
    pub fn has_keyboard(&self) -> bool {
        let container = self.0.container.borrow();
        (container.as_ref()).is_some_and(|held| held.0.has_keyboard.get())
    }

    /// Whether a screen reader finds what is in the view: while a frame shows it and its node is in
    /// the published semantics, and so not under a dialog.
    #[must_use]
    pub fn is_read(&self) -> bool {
        let container = self.0.container.borrow();
        (container.as_ref())
            .is_some_and(|held| held.0.is_in_sight.get() && !held.0.is_kept_from_readers.get())
    }

    /// The view has something to show.
    pub fn ready(&self) {
        self.events().ready();
    }

    /// The view goes down by itself.
    pub fn failed(&self, error: NativeViewError) {
        self.events().failed(error);
    }

    /// The user brings the keyboard to the view.
    pub fn focused(&self) {
        self.0.keyboard_comes();
        self.events().focused();
    }

    /// The user takes the keyboard from the view, by a press on an empty part of the interface.
    pub fn unfocused(&self) {
        if let Some(container) = &*self.0.container.borrow() {
            container.0.has_keyboard.set(false);
        }
        self.events().unfocused();
    }

    /// The user leaves the view by the keyboard past `side`.
    pub fn leaves(&self, side: FocusSide) {
        self.events().leaves(side);
    }

    fn events(&self) -> NativeViewEvents {
        let events = self.0.events.borrow().clone();
        events.expect("a view the window has made")
    }
}

impl Script {
    fn keyboard_comes(&self) {
        if let Some(container) = &*self.container.borrow() {
            container.0.has_keyboard.set(true);
        }
    }
}

/// The view while it is mounted.
struct Played(Rc<Script>);

impl MountedNativeView for Played {
    fn resized(&mut self, size: Size<f64>, scale: f64) {
        let resized = NativeViewCall::Resized(size, scale);
        self.0.calls.borrow_mut().push(resized);
    }

    fn focus(&mut self, from: FocusSide) {
        self.0.keyboard_comes();
        let focused = NativeViewCall::Focused(from);
        self.0.calls.borrow_mut().push(focused);
    }
}

impl Drop for Played {
    fn drop(&mut self) {
        self.0.calls.borrow_mut().push(NativeViewCall::Dropped);
    }
}

impl HeadlessHost {
    /// Gives the native views of each open window the turns they asked for, and tells the windows'
    /// widgets what came of them. The first panic of a view's code or a widget's goes to `first`.
    pub(super) fn serve_native_views(&self, first: &mut FirstPanic) {
        for open in &self.open {
            let native = &open.window.native_views;
            for _turn in 0..TURNS {
                if !native.is_due.swap(false, Ordering::Relaxed) {
                    break;
                }
                native.views.follow(&*open.window, first);
                loop {
                    let report = native.reports.borrow_mut().pop_front();
                    let Some((view, event)) = report else { break };
                    first.contain(|| self.ui_runtime().handle_native_view(open.id, view, event));
                }
            }
        }
    }

    /// Has each window's native views stand as the frames the sink presented in this pump show
    /// them.
    pub(super) fn place_native_views(&mut self) {
        let mut frames = std::mem::take(&mut self.sink.native_views);
        for (lineage, placed) in frames.drain(..) {
            let of_this_frame = self.open.iter().find(|open| {
                let ui_runtime = self.ui_runtime.as_ref();
                let totals =
                    ui_runtime.and_then(|ui| ui.presentation_scene_totals_for_test(open.id));
                totals.is_some_and(|totals| totals.version.lineage() == lineage)
            });
            if let Some(open) = of_this_frame {
                let native = &open.window.native_views;
                native.places.announce(NativeViewsOfFrame::placed(&placed));
                native.views.frame_settled(&*open.window, true);
            }
        }
        // Its room serves the next frames.
        self.sink.native_views = frames;
    }

    /// Takes the native views of `window` down as it closes.
    pub(super) fn close_native_views(&self, window: HeadlessWindowId, first: &mut FirstPanic) {
        let native = self.window_of(window);
        native.native_views.views.close(native, first);
        native.native_views.reports.borrow_mut().clear();
    }
}

/// The places of the native views in the frames one pump presented, by the scene that shows them.
pub(super) type FramesNativeViews = Vec<(Lineage, Vec<NativeViewPlacement>)>;
