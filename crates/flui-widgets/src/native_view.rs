//! [`NativeView`]: a view of the system inside the interface, a web page or a map (ADR-0577).

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::panic::commit;
use flui_foundation::{CreationSite, NativeViewId};
use flui_interaction::focus::{FocusCause, FocusNode};
use flui_objects::{RenderNativeView, SubtreeAnchor};
use flui_platform::SubmitError;
use flui_platform::native_view::{FocusSide, NativeViewError, NativeViewEvent, NativeViewSource};
use flui_rendering::protocol::BoxProtocol;
use flui_view::handler::{ValueCallback, value_callback};
use flui_view::prelude::*;
use flui_view::{WindowNativeView, impl_render_view};

use crate::{Focus, LimitedBox, SizedBox, TickerMode};

/// The size of a view on an axis nothing bounds: what CSS gives a frame that names none.
const UNBOUNDED: (f64, f64) = (300.0, 150.0);

/// Shows a view of the system in the interface: a web page, a map, a player of protected video.
///
/// `source` makes the view, once, as the widget is mounted; another source of a later build is not
/// read, so an application that wants another view gives the widget another key. The view takes all
/// the room it is given (300 by 150 on an axis nothing bounds), scrolls, fades, is clipped and is
/// covered as any widget is: what is drawn after it lies over it.
///
/// Until the view has something to show, and wherever a frame cannot show it, the
/// [`placeholder`](Self::placeholder) is there: on a system that shows no such views, under a
/// filter or a shader, on the surface of a popup, and once the view went down. Its animations
/// stand still while the view hides it.
///
/// Tab goes into the view from the side it comes from, through what is in it, and on to what
/// stands after it; the view is one stop of the page while it is not entered. A press on the view
/// takes the focus from the field that had it. A screen reader finds what the view says of itself
/// where the view stands among the other widgets.
///
/// ```rust
/// use flui_platform::native_view::{MountedNativeView, NativeViewSource};
/// use flui_widgets::prelude::*;
/// use flui_widgets::NativeView;
///
/// struct Map;
/// impl MountedNativeView for Map {}
///
/// let map = NativeViewSource::new(|mounting| {
///     // `mounting.container.get::<T>()` is the host's parent for the system's view.
///     mounting.events.ready();
///     Ok(Box::new(Map))
/// });
/// let _shown = NativeView::new(map).placeholder(Text::new("The map is on its way"));
/// ```
#[derive(Clone, StatefulView)]
pub struct NativeView {
    /// `None` where there is nothing to show yet, and the placeholder stands.
    source: Option<NativeViewSource>,
    placeholder: Child,
    on_event: Option<ValueCallback<NativeViewEvent>>,
    focus_node: Option<Rc<FocusNode>>,
    #[view(site)]
    site: CreationSite,
}

impl NativeView {
    /// The view `source` makes.
    #[must_use]
    #[track_caller]
    pub fn new(source: NativeViewSource) -> Self {
        Self::of(Some(source))
    }

    /// The view `source` makes, or its placeholder alone.
    #[track_caller]
    pub(crate) fn of(source: Option<NativeViewSource>) -> Self {
        Self {
            source,
            placeholder: Child::empty(),
            on_event: None,
            focus_node: None,
            site: CreationSite::here(),
        }
    }

    /// What is seen in the view's place while it cannot be: nothing without this.
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl IntoView) -> Self {
        self.placeholder = Child::some(placeholder.into_view());
        self
    }

    /// The view's place in the page's focus, for an application that brings the keyboard to the
    /// view by itself: focusing `node` does. It takes the focus once the view is ready.
    #[must_use]
    pub fn focus_node(mut self, node: Rc<FocusNode>) -> Self {
        self.focus_node = Some(node);
        self
    }

    /// Calls `callback` with what becomes of the view. After [`NativeViewEvent::Gone`] it hears
    /// nothing more: the view was not made, as on a system that shows none
    /// ([`NativeViewError::Unsupported`]), or went down by itself.
    #[must_use]
    #[track_caller]
    pub fn on_event<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, NativeViewEvent) -> R + 'static,
        R: EventOutcome,
    {
        self.on_event = Some(value_callback(callback));
        self
    }
}

impl NativeView {
    /// The focus node of the view.
    fn stop(&self) -> Rc<FocusNode> {
        let given = self.focus_node.clone();
        given.unwrap_or_else(|| FocusNode::with_debug_label("NativeView"))
    }
}

impl std::fmt::Debug for NativeView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeView").finish_non_exhaustive()
    }
}

/// The state of a [`NativeView`]: the view the window made for it.
pub struct NativeViewState {
    stands: SubtreeAnchor,
    view_change: Rc<ViewChange>,
}

impl std::fmt::Debug for NativeViewState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeViewState")
            .field("view", &self.view_change.view)
            .finish_non_exhaustive()
    }
}

/// What the window's word of the view changes.
struct ViewChange {
    /// Empty in a window that shows no such view.
    view: OnceCell<WindowNativeView>,
    /// The view's stop in the page's focus.
    stop: RefCell<Rc<FocusNode>>,
    /// The view has the keyboard, or was asked to take it.
    has_keyboard: Cell<bool>,
    /// The frame on the screen shows it, as the window said last.
    is_seen: Cell<bool>,
    /// The view has something to show.
    is_ready: Signal<bool>,
    /// The frame on the screen shows it, over the placeholder.
    is_placed: Signal<bool>,
    /// The callback of the latest build.
    on_event: RefCell<Option<ValueCallback<NativeViewEvent>>>,
    writer: WriterSource,
}

impl ViewChange {
    fn hear(&self, event: NativeViewEvent) {
        let on_event = self.on_event.borrow().clone();
        match event {
            NativeViewEvent::Placed => self.is_seen.set(true),
            NativeViewEvent::NotPlaced(_) | NativeViewEvent::Gone(_) => self.is_seen.set(false),
            _ => {}
        }
        self.follow_the_keyboard(&event);
        self.writer.write(|ctx| {
            let (ready, placed) = match &event {
                NativeViewEvent::Ready => (Some(true), None),
                NativeViewEvent::Placed => (None, Some(true)),
                NativeViewEvent::NotPlaced(_) => (None, Some(false)),
                NativeViewEvent::Gone(_) => (Some(false), Some(false)),
                _ => (None, None),
            };
            for (signal, value) in [(self.is_ready, ready), (self.is_placed, placed)] {
                if let Some(value) = value {
                    // A widget off the tree shows neither.
                    let _ = signal.set_if_changed(ctx, value);
                }
            }
            if let Some(on_event) = on_event {
                on_event(ctx, event);
            }
        });
    }
}

/// The keyboard is in one of two places the system keeps apart, the interface and the view, and
/// the page's focus is on the view's stop while it is in the view. A view out of sight has none:
/// its stop may have the page's focus, and the keyboard comes with the frame that shows the view.
impl ViewChange {
    /// The page's focus came to the stop, or left it. A widget of the placeholder may have it,
    /// which is under the stop and no business of the view's.
    fn focus_moved(&self) {
        let has_focus = self.is_seen.get() && self.stop.borrow().has_primary_focus();
        // What the view did by itself needs no word to it.
        if self.has_keyboard.replace(has_focus) == has_focus {
            return;
        }
        let Some(view) = self.view.get() else { return };
        let stop = Rc::clone(&self.stop.borrow());
        let asked = if has_focus {
            let goes_back = stop.focus_cause() == Some(FocusCause::TraversalBack);
            view.focus(if goes_back {
                FocusSide::End
            } else {
                FocusSide::Start
            })
        } else {
            view.unfocus()
        };
        if let Err(error) = asked {
            tracing::debug!(%error, "the window did not move the keyboard");
        }
    }

    /// The keyboard went where `event` says, and the page's focus follows it.
    fn follow_the_keyboard(&self, event: &NativeViewEvent) {
        let stop = Rc::clone(&self.stop.borrow());
        match event {
            NativeViewEvent::Focused => {
                self.has_keyboard.set(true);
                if self.is_seen.get() {
                    let _ = stop.request_focus();
                }
                // A script of the view took it before the user sees the view, or a page around it
                // that takes no focus: back it goes.
                self.focus_moved();
            }
            NativeViewEvent::Unfocused => {
                self.has_keyboard.set(false);
                if stop.has_primary_focus() {
                    stop.unfocus();
                }
            }
            NativeViewEvent::Leaves(side) => {
                self.has_keyboard.set(false);
                if !stop.has_primary_focus() {
                    return;
                }
                match side {
                    FocusSide::Start => stop.previous_focus(),
                    FocusSide::End => stop.next_focus(),
                };
                // Where nothing else in the page takes the focus, round it goes into the view.
                self.focus_moved();
            }
            NativeViewEvent::Gone(_) => self.has_keyboard.set(false),
            NativeViewEvent::Placed | NativeViewEvent::NotPlaced(_) => self.focus_moved(),
            _ => {}
        }
    }
}

/// Opens the view of `source` in the window of `ctx`, whose word on it goes to `view_change`.
fn open(
    ctx: &dyn LifecycleContext,
    source: &NativeViewSource,
    stands: &SubtreeAnchor,
    view_change: &Rc<ViewChange>,
) -> Result<WindowNativeView, NativeViewError> {
    let window = ctx.window().ok_or_else(|| {
        NativeViewError::Platform("the interface is shown in no window".to_owned())
    })?;
    let view_change: Weak<ViewChange> = Rc::downgrade(view_change);
    let opened = window.open_native_view(source.clone(), stands.clone(), move |event| {
        if let Some(view_change) = view_change.upgrade() {
            view_change.hear(event);
        }
    });
    opened.map_err(|error: SubmitError| match error.unsupported() {
        Some(unsupported) => NativeViewError::Unsupported(unsupported),
        None => NativeViewError::Platform(error.to_string()),
    })
}

impl StatefulView for NativeView {
    type State = NativeViewState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let stands = SubtreeAnchor::new();
        let view_change = Rc::new(ViewChange {
            view: OnceCell::new(),
            stop: RefCell::new(self.stop()),
            has_keyboard: Cell::new(false),
            is_seen: Cell::new(false),
            is_ready: ctx.signal(false),
            is_placed: ctx.signal(false),
            on_event: RefCell::new(self.on_event.clone()),
            writer: ctx.writer_source(),
        });
        let opened = self.source.as_ref();
        match opened.map(|source| open(ctx, source, &stands, &view_change)) {
            None => {}
            Some(Ok(view)) => {
                let is_first = view_change.view.set(view).is_ok();
                debug_assert!(is_first, "BUG: a widget opens one view");
            }
            Some(Err(error)) => {
                // After the frame: a build writes no signal.
                let view_change = Rc::downgrade(&view_change);
                if let Some(frame) = ctx.post_frame_handle() {
                    let _ = frame.schedule(move |_: &_| {
                        if let Some(view_change) = view_change.upgrade() {
                            view_change.hear(NativeViewEvent::Gone(error));
                        }
                    });
                }
            }
        }
        NativeViewState {
            stands,
            view_change,
        }
    }
}

impl ViewState<NativeView> for NativeViewState {
    fn build(&self, view: &NativeView, ctx: &dyn BuildContext) -> impl IntoView {
        let is_ready = self.view_change.is_ready.get(ctx);
        let opened = self.view_change.view.get().filter(|_| is_ready);
        let is_seen = self.view_change.is_placed.get(ctx);
        let mut filling = SizedBox::expand();
        if let Some(placeholder) = view.placeholder.as_ref() {
            filling = filling.child(TickerMode::new(placeholder.clone()).enabled(!is_seen));
        }
        let place = Place {
            stands: self.stands.clone(),
            shown: opened.map(WindowNativeView::id),
            is_seen,
            child: Child::some(filling.into_view()),
        };
        let view_change = Rc::downgrade(&self.view_change);
        // The view says by itself whether it has the focus.
        let stop = Focus::new(place)
            .focus_node(Rc::clone(&self.view_change.stop.borrow()))
            .include_semantics(false)
            .can_request_focus(opened.is_some())
            .descendants_are_focusable(!is_seen)
            .on_focus_change(move |_ctx, _has_focus| {
                if let Some(view_change) = view_change.upgrade() {
                    view_change.focus_moved();
                }
            });
        LimitedBox::new(UNBOUNDED.0, UNBOUNDED.1).child(stop)
    }

    fn did_update_view(&mut self, old_view: &NativeView, new_view: &NativeView) {
        let node = |view: &NativeView| view.focus_node.as_ref().map(Rc::as_ptr);
        if node(old_view) != node(new_view) {
            self.view_change.stop.replace(new_view.stop());
        }
        let latest = new_view.on_event.clone();
        commit(&self.view_change.on_event, |on_event, outbox| {
            outbox.release(std::mem::replace(on_event, latest));
        });
    }
}

/// The hole the view shows through, over the placeholder.
#[derive(Clone, Debug)]
struct Place {
    stands: SubtreeAnchor,
    shown: Option<NativeViewId>,
    is_seen: bool,
    child: Child,
}

impl ConfiguredView for Place {
    type Protocol = BoxProtocol;
    type Render = RenderNativeView;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderNativeView>,
    ) -> RenderNativeView {
        RenderNativeView::new(self.stands.clone())
            .showing(self.shown)
            .seen(self.is_seen)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Place);
