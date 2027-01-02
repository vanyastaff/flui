//! [`Listener`] — the lowest-level pointer-event widget: routes the raw
//! pointer events landing on its child to callbacks, each one carrying both
//! the listener's own space and the root's (`PointerDispatch`).

use flui_foundation::CreationSite;
use flui_foundation::panic::FirstPanic;
use std::rc::Rc;

use flui_foundation::geometry::Axis;
use flui_interaction::events::ScrollEvent;
use flui_interaction::gesture::PointerGestures;
use flui_interaction::pointer::{
    EventPropagation, PanZoomDispatch, PanZoomTarget, ScrollTarget, SmartZoomDispatch,
    SmartZoomTarget,
};
use flui_interaction::{events::PointerEvent, pointer::HitTestBehavior};
use flui_interaction::{
    gesture::{GestureRecognizer, RecognizerSet},
    pointer::{PointerDispatch, PointerTarget, PointerTargetHandler},
};
use flui_objects::RenderListener;
use flui_platform::input::pointer::{PanZoomEvent, PanZoomPhase};
use flui_rendering::layout::Targets;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{
    Child, ConfiguredView, EventContext, EventOutcome, IntoView, RenderObjectContext,
    RenderObjectContextError, WriterSource, impl_render_view,
};

use flui_view::handler::{Handler, RefCallback, ref_callback};

/// A pointer-event callback: receives the dispatch's [`EventContext`] and the event
/// that landed on the [`Listener`] in both spaces — see [`PointerDispatch`].
/// Stored already adapted to report its outcome.
pub(super) type PointerCallback = Rc<dyn Fn(&mut EventContext<'_>, PointerDispatch<'_>)>;

/// A trackpad pan/zoom callback routed from a [`PointerEvent::PanZoom`] update.
type PointerPanZoomCallback = RefCallback<PanZoomEvent>;

/// What an owner observes of a contact's raw end through a [`Listener`]:
/// the up, a move (a button released under another arrives as one), and
/// the cancel.
#[derive(Clone, Default)]
pub(super) struct ContactCallbacks {
    pub(super) up: Option<PointerCallback>,
    pub(super) moved: Option<PointerCallback>,
    pub(super) cancel: Option<PointerCallback>,
}

/// Store a pointer callback, adapted to report its outcome.
#[track_caller]
pub(super) fn pointer_callback<F, R>(callback: F) -> PointerCallback
where
    F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
    R: EventOutcome,
{
    let handler = Handler::new(callback);
    Rc::new(
        move |ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
            handler.enter(ctx)(ctx, dispatch).report();
        },
    )
}

/// An arbitrated scroll-signal handler: returns
/// [`EventPropagation::Stop`] to claim the tick, ending the leaf-first walk.
type ScrollClaimCallback = Rc<dyn Fn(&ScrollEvent) -> EventPropagation>;

/// The axis a listener's scroll claim scrolls along and whether it has
/// anywhere to go, for a touchpad pan to contest (ADR-0251).
#[derive(Clone)]
struct ScrollAxis {
    axis: Axis,
    can_scroll: Rc<dyn Fn() -> bool>,
}

/// An arbitrated trackpad pan-zoom handler: returns
/// [`EventPropagation::Stop`] to claim the tick, ending the leaf-first walk.
pub(super) type PanZoomClaimCallback = Rc<dyn Fn(PanZoomDispatch<'_>) -> EventPropagation>;

/// An arbitrated smart zoom handler: returns [`EventPropagation::Stop`] to
/// claim the zoom, ending the leaf-first walk.
type SmartZoomClaimCallback = Rc<dyn Fn(SmartZoomDispatch) -> EventPropagation>;

#[derive(Clone, Copy, Default)]
enum RecognizerInput {
    #[default]
    All,
    Contacts,
}

impl RecognizerInput {
    fn admits(self, event: &PointerEvent) -> bool {
        matches!(self, Self::All)
            || matches!(
                event,
                PointerEvent::Down(_)
                    | PointerEvent::Move(_)
                    | PointerEvent::ButtonChange(_)
                    | PointerEvent::Up(_)
                    | PointerEvent::Cancel(_)
                    | PointerEvent::TouchpadSwipe(_)
            )
    }
}

/// Calls callbacks in response to raw pointer events on its child.
///
/// The foundation the higher-level gesture widgets build on. Layout and paint
/// pass through; the listener registers itself in the hit-test path per its
/// [`HitTestBehavior`] (default [`DeferToChild`](HitTestBehavior::DeferToChild):
/// fires only for pointers that land on a descendant), so the matching callback
/// receives the event.
///
/// # What a callback receives
///
/// Each `on_pointer_*` callback receives the dispatch's `&mut EventContext<'_>`
/// first, so it writes a signal directly (ADR-0086):
/// `.on_pointer_down(move |ctx, _dispatch| presses.update(ctx, |n| *n += 1))`.
/// The listener has no `init_state`; it takes the owner's [`WriterSource`]
/// from the [`RenderObjectContext`] that registers its handler, and opens one
/// write per event. The two claim callbacks decide during routing and receive
/// no `ctx` (ADR-0086 §6).
///
/// Then it is handed a [`PointerDispatch`], which carries
/// the event in two spaces: `local` (this listener's own box, the value to
/// measure against its size or child offsets) and `global` (the root's space,
/// the value to compare against another widget's position or to hand to a
/// fresh hit test). FLUI's pointer events come from
/// FLUI's owned input vocabulary and hold one position each, so the pair is delivered
/// alongside the event instead of on it.
///
#[derive(Clone)]
pub struct Listener {
    recognizers: RecognizerSet,
    recognizer_input: RecognizerInput,
    on_pointer_down: Option<PointerCallback>,
    on_pointer_up: Option<PointerCallback>,
    on_pointer_move: Option<PointerCallback>,
    on_pointer_hover: Option<PointerCallback>,
    on_pointer_cancel: Option<PointerCallback>,
    on_pointer_signal: Option<PointerCallback>,
    on_scroll_claim: Option<ScrollClaimCallback>,
    scroll_axis: Option<ScrollAxis>,
    on_pointer_pan_zoom_update: Option<PointerPanZoomCallback>,
    on_pointer_pan_zoom_claim: Option<PanZoomClaimCallback>,
    on_smart_zoom_claim: Option<SmartZoomClaimCallback>,
    told_gestures: PointerGestures,
    behavior: HitTestBehavior,
    child: Child,
    site: CreationSite,
}

/// The per-kind callbacks of a [`Listener`] that has any, shared with the
/// handler the interaction lane holds.
struct RawCallbacks {
    down: Option<PointerCallback>,
    up: Option<PointerCallback>,
    moved: Option<PointerCallback>,
    hover: Option<PointerCallback>,
    cancel: Option<PointerCallback>,
    signal: Option<PointerCallback>,
    pan_zoom_update: Option<PointerPanZoomCallback>,
}

impl RawCallbacks {
    /// `listener`'s callbacks, or `None` when it has none.
    fn of(listener: &Listener) -> Option<Rc<Self>> {
        let callbacks = Self {
            down: listener.on_pointer_down.clone(),
            up: listener.on_pointer_up.clone(),
            moved: listener.on_pointer_move.clone(),
            hover: listener.on_pointer_hover.clone(),
            cancel: listener.on_pointer_cancel.clone(),
            signal: listener.on_pointer_signal.clone(),
            pan_zoom_update: listener.on_pointer_pan_zoom_update.clone(),
        };
        let any = callbacks.down.is_some()
            || callbacks.up.is_some()
            || callbacks.moved.is_some()
            || callbacks.hover.is_some()
            || callbacks.cancel.is_some()
            || callbacks.signal.is_some()
            || callbacks.pan_zoom_update.is_some();
        any.then(|| Rc::new(callbacks))
    }

    /// Route `dispatch` to the callback of its kind, inside one write
    /// `writer` opens.
    fn deliver(&self, writer: &WriterSource, dispatch: PointerDispatch<'_>) {
        let callback = match dispatch.local {
            PointerEvent::Down(_) => &self.down,
            PointerEvent::Up(_) => &self.up,
            // It repeats a reading the callback has had.
            PointerEvent::Move(update) if update.is_repeat() => return,
            PointerEvent::Move(update) if update.buttons.is_empty() => &self.hover,
            PointerEvent::Move(_) | PointerEvent::ButtonChange(_) => &self.moved,
            PointerEvent::Cancel(_) => &self.cancel,
            PointerEvent::Scroll(_) | PointerEvent::TouchpadHold(_) => &self.signal,
            PointerEvent::PanZoom(pan_zoom) => {
                if let Some(callback) = &self.pan_zoom_update
                    && matches!(pan_zoom.phase, PanZoomPhase::Update(_))
                {
                    writer.write(|ctx| callback(ctx, pan_zoom));
                }
                return;
            }
            _ => return,
        };
        if let Some(callback) = callback {
            let press = match dispatch.local {
                PointerEvent::Down(down) => down.press(),
                PointerEvent::Up(up) => up.press(),
                _ => None,
            };
            writer.write_for_press(press, |ctx| callback(ctx, dispatch));
        }
    }
}

/// The owner-local handler a [`Listener`] registers: it routes each event to
/// the callback of its kind inside one write `writer` opens, then to the
/// recognizers. A raw `Listener` never claims an event — ordinary pointer
/// delivery has no propagation result (ADR-0027).
struct ListenerHandler {
    callbacks: Option<Rc<RawCallbacks>>,
    recognizers: RecognizerSet,
    recognizer_input: RecognizerInput,
    /// Which of the gestures the recognizers take it answers an audit for.
    told_gestures: PointerGestures,
    writer: WriterSource,
}

impl PointerTargetHandler for ListenerHandler {
    // The event KIND is the same in both spaces, so the routing match reads
    // the local one and each callback receives the whole pair.
    fn deliver(&self, dispatch: PointerDispatch<'_>) {
        // The recognizers see the event even when a raw callback panicked;
        // the first panic resumes once both ran.
        let mut first = FirstPanic::new();
        let _: Option<()> = first.contain(|| {
            if let Some(callbacks) = &self.callbacks {
                callbacks.deliver(&self.writer, dispatch);
            }
        });
        let _: Option<()> = first.contain(|| {
            if self.recognizer_input.admits(dispatch.local) {
                self.recognizers.dispatch(dispatch);
            }
        });
        first.resume();
    }

    /// Whether a recognizer here would contend for the press, by the gate
    /// delivery applies ([`RecognizerSet::claims_press`]). A pointer-down
    /// callback only observes the Down and claims nothing.
    fn claims_press(&self, down: PointerDispatch<'_>) -> bool {
        self.recognizer_input.admits(down.local) && self.recognizers.claims_press(down)
    }

    fn gestures(&self) -> PointerGestures {
        self.recognizers.gestures().intersection(self.told_gestures)
    }
}

impl Default for Listener {
    #[track_caller]
    fn default() -> Self {
        Self {
            recognizers: RecognizerSet::default(),
            recognizer_input: RecognizerInput::All,
            on_pointer_down: None,
            on_pointer_up: None,
            on_pointer_move: None,
            on_pointer_hover: None,
            on_pointer_cancel: None,
            on_pointer_signal: None,
            on_scroll_claim: None,
            scroll_axis: None,
            on_pointer_pan_zoom_update: None,
            on_pointer_pan_zoom_claim: None,
            on_smart_zoom_claim: None,
            told_gestures: PointerGestures::ALL,
            behavior: HitTestBehavior::DeferToChild,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("has_recognizers", &!self.recognizers.is_empty())
            .field("on_pointer_down", &self.on_pointer_down.is_some())
            .field("on_pointer_up", &self.on_pointer_up.is_some())
            .field("on_pointer_move", &self.on_pointer_move.is_some())
            .field("on_pointer_hover", &self.on_pointer_hover.is_some())
            .field("on_pointer_cancel", &self.on_pointer_cancel.is_some())
            .field("on_pointer_signal", &self.on_pointer_signal.is_some())
            .field("on_scroll_claim", &self.on_scroll_claim.is_some())
            .field(
                "on_pointer_pan_zoom_update",
                &self.on_pointer_pan_zoom_update.is_some(),
            )
            .field(
                "on_pointer_pan_zoom_claim",
                &self.on_pointer_pan_zoom_claim.is_some(),
            )
            .field("on_smart_zoom_claim", &self.on_smart_zoom_claim.is_some())
            .field("told_gestures", &self.told_gestures)
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl Listener {
    /// A listener with no callbacks (a transparent pass-through until one is
    /// set), defaulting to [`HitTestBehavior::DeferToChild`].
    #[track_caller]
    pub fn new() -> Self {
        Self::default()
    }

    /// GestureDetector arbitrates native gestures through its claim route.
    pub(crate) fn contact_recognizers(mut self) -> Self {
        self.recognizer_input = RecognizerInput::Contacts;
        self
    }

    /// Attach a recognizer without extending its owner's lifetime.
    ///
    /// The owner retains its `Rc`; delivery follows attachment order, after
    /// this listener's raw observer and outside its event-context write.
    #[must_use]
    pub fn recognizer<R: GestureRecognizer + 'static>(mut self, recognizer: &Rc<R>) -> Self {
        self.recognizers.attach(recognizer);
        self
    }

    /// Replace the recognizer attachments with `set`: for an owner that
    /// keeps its recognizers in a host and attaches them all at once.
    #[must_use]
    pub(crate) fn recognizers(mut self, set: RecognizerSet) -> Self {
        self.recognizers = set;
        self
    }

    /// The raw ends of a contact, as [`on_pointer_up`](Self::on_pointer_up),
    /// [`on_pointer_move`](Self::on_pointer_move) and
    /// [`on_pointer_cancel`](Self::on_pointer_cancel) set them: for an owner
    /// that already holds the callbacks and hands them on every update.
    #[must_use]
    pub(super) fn contact_callbacks(mut self, contact: &ContactCallbacks) -> Self {
        self.on_pointer_up.clone_from(&contact.up);
        self.on_pointer_move.clone_from(&contact.moved);
        self.on_pointer_cancel.clone_from(&contact.cancel);
        self
    }

    /// Call `callback` with each event of a contact: its down, its moves, its up and its cancel.
    #[track_caller]
    pub(crate) fn on_contact<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        let callback = pointer_callback(callback);
        self.on_pointer_down = Some(Rc::clone(&callback));
        self.on_pointer_move = Some(Rc::clone(&callback));
        self.on_pointer_up = Some(Rc::clone(&callback));
        self.on_pointer_cancel = Some(callback);
        self
    }

    /// Admit new contacts only when `admit` accepts their Down event.
    ///
    /// Later events, including Up and Cancel, reach every live attachment
    /// regardless of the current predicate, so reconfiguration cannot strand
    /// an already admitted contact.
    #[must_use]
    pub fn recognizer_when<R: GestureRecognizer + 'static>(
        mut self,
        recognizer: &Rc<R>,
        admit: impl Fn(PointerDispatch<'_>) -> bool + 'static,
    ) -> Self {
        self.recognizers.attach_when(recognizer, admit);
        self
    }

    /// Say why nothing but the gesture can do what it does: drawing by hand, a signature. An audit of the
    /// screen then asks for no other way (`audit.screen`'s `no_alternative`), of this one alone and of nothing
    /// within it. Where another way can be, offer it instead: an action of the element
    /// ([`Semantics::on_increment`](crate::Semantics::on_increment),
    /// [`Semantics::custom_action`](crate::Semantics::custom_action)) or a
    /// [`GestureAlternatives`](crate::GestureAlternatives).
    #[must_use]
    pub fn essential_gestures(mut self, why: &'static str) -> Self {
        // For the reader of the call: held, it would cost every detector its place.
        let _ = why;
        self.told_gestures = PointerGestures::NONE;
        self
    }

    /// Say what else on the screen does what the gestures do: the button that opens the drawer a strip of the edge
    /// is swiped for. An audit takes the word, of this detector alone, and asks for no other way. An action of
    /// the element or of one around it needs no word: the audit finds it by itself.
    #[must_use]
    pub fn gestures_offered_by(mut self, what: &'static str) -> Self {
        // As in `essential_gestures`.
        let _ = what;
        self.told_gestures = PointerGestures::NONE;
        self
    }

    /// Answer an audit as `told` says: a recognizer stays mounted while
    /// its owner passes over what it tells.
    #[must_use]
    pub(crate) fn told_gestures(mut self, told: PointerGestures) -> Self {
        self.told_gestures = told;
        self
    }

    /// Set how the listener participates in hit-testing (default
    /// [`DeferToChild`](HitTestBehavior::DeferToChild)).
    #[must_use]
    pub fn behavior(mut self, behavior: HitTestBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Called when a pointer makes contact within the child's bounds.
    #[must_use]
    #[track_caller]
    pub fn on_pointer_down<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pointer_down = Some(pointer_callback(callback));
        self
    }

    /// Called when a pointer that was in contact lifts.
    #[must_use]
    #[track_caller]
    pub fn on_pointer_up<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pointer_up = Some(pointer_callback(callback));
        self
    }

    /// Called when a pointer moves while in contact.
    #[must_use]
    #[track_caller]
    pub fn on_pointer_move<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pointer_move = Some(pointer_callback(callback));
        self
    }

    /// Called when a pointer moves without active buttons over the listener.
    ///
    /// Hover is modelled as a
    /// [`PointerEvent::Move`] whose current button mask is empty.
    #[must_use]
    #[track_caller]
    pub fn on_pointer_hover<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pointer_hover = Some(pointer_callback(callback));
        self
    }

    /// Called when contact is interrupted (the platform cancels the pointer, or
    /// it leaves the surface) — a gesture must abandon any in-flight tracking.
    #[must_use]
    #[track_caller]
    pub fn on_pointer_cancel<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pointer_cancel = Some(pointer_callback(callback));
        self
    }

    /// Called when a pointer signal occurs over the listener.
    ///
    /// Pointer signals are [`PointerEvent::Scroll`] and
    /// [`PointerEvent::TouchpadHold`] (fingers that came to rest on a
    /// touchpad, whose `Begin` stops a fling, then lifted or started a
    /// gesture).
    ///
    /// This channel *observes*: every listener on the hit path sees the
    /// signal (this fires for the whole path). A widget that should *act* on the tick only when it is the
    /// leaf-most interested party registers with
    /// [`on_scroll_claim`](Self::on_scroll_claim) instead.
    #[must_use]
    #[track_caller]
    pub fn on_pointer_signal<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pointer_signal = Some(pointer_callback(callback));
        self
    }

    /// Register this listener in the arbitrated scroll-signal walk, the
    /// arbitrated counterpart of [`on_pointer_signal`](Self::on_pointer_signal).
    ///
    /// After the whole hit path has observed a scroll signal, the leaf-first
    /// claim walk invokes each registered handler until one returns
    /// [`EventPropagation::Stop`]; later (outer) handlers then never act.
    /// Return `Stop` only when this widget will actually consume the tick
    /// (a scrollable that can still move, a viewer that will zoom) and
    /// [`EventPropagation::Continue`] otherwise, so an inner scrollable at its
    /// extent hands the wheel to the outer one.
    #[must_use]
    pub fn on_scroll_claim(
        mut self,
        callback: impl Fn(&ScrollEvent) -> EventPropagation + 'static,
    ) -> Self {
        self.on_scroll_claim = Some(Rc::new(callback));
        self
    }

    /// Let this listener's scroll claim contend for a touchpad pan along
    /// `axis` while `can_scroll` holds (ADR-0251). Without it, the claim
    /// keeps every scroll packet and a pan beside a recognizer that feeds on
    /// it goes to the recognizer alone.
    #[must_use]
    pub(crate) fn scroll_axis(
        mut self,
        axis: Axis,
        can_scroll: impl Fn() -> bool + 'static,
    ) -> Self {
        self.scroll_axis = Some(ScrollAxis {
            axis,
            can_scroll: Rc::new(can_scroll),
        });
        self
    }

    /// Called when a trackpad pan/zoom update reaches the listener.
    ///
    /// FLUI routing delivers owned [`PointerEvent::PanZoom`] events.
    /// [`PanZoomPhase::Update`] invokes this callback. Start/end callbacks are
    /// intentionally not exposed until the platform layer can provide reliable
    /// gesture-boundary events.
    ///
    /// This channel *observes*: every listener on the hit path sees the tick.
    /// A widget that should *act* on it only when it is the leaf-most
    /// interested party registers with
    /// [`on_pointer_pan_zoom_claim`](Self::on_pointer_pan_zoom_claim)
    /// instead.
    #[must_use]
    #[track_caller]
    pub fn on_pointer_pan_zoom_update<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &PanZoomEvent) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pointer_pan_zoom_update = Some(ref_callback(callback));
        self
    }

    /// Register this listener in the arbitrated trackpad pan-zoom walk.
    ///
    /// The pan-zoom counterpart of
    /// [`on_scroll_claim`](Self::on_scroll_claim). After the whole hit path
    /// has observed a gesture tick, the leaf-first claim walk invokes each
    /// registered handler until one returns [`EventPropagation::Stop`]; later
    /// (outer) handlers then never act. Return `Stop` only when this widget
    /// will actually consume the tick — a viewer that will really zoom — and
    /// [`EventPropagation::Continue`] otherwise, so a viewer pinned at its
    /// scale extent hands the pinch to the one enclosing it.
    ///
    /// This surface is the interim arbitration until a scale recognizer in the
    /// gesture arena lands.
    #[must_use]
    pub fn on_pointer_pan_zoom_claim(
        mut self,
        callback: impl Fn(PanZoomDispatch<'_>) -> EventPropagation + 'static,
    ) -> Self {
        self.on_pointer_pan_zoom_claim = Some(Rc::new(callback));
        self
    }

    /// [`on_pointer_pan_zoom_claim`](Self::on_pointer_pan_zoom_claim) with a handler its owner
    /// already shares.
    #[must_use]
    pub(super) fn shared_pan_zoom_claim(mut self, claim: PanZoomClaimCallback) -> Self {
        self.on_pointer_pan_zoom_claim = Some(claim);
        self
    }

    /// Register this listener in the arbitrated smart zoom walk.
    ///
    /// The platform's smart zoom (a two-finger double-tap on a macOS
    /// trackpad) is offered leaf-first to each registered handler, in this
    /// listener's space, until one returns [`EventPropagation::Stop`]. Return
    /// `Stop` only when this widget will zoom, so an image already at its
    /// limit hands the zoom to the page around it.
    #[must_use]
    pub fn on_smart_zoom_claim(
        mut self,
        callback: impl Fn(SmartZoomDispatch) -> EventPropagation + 'static,
    ) -> Self {
        self.on_smart_zoom_claim = Some(Rc::new(callback));
        self
    }

    /// Set the child whose pointer events are observed.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Merge the per-kind callbacks into the single owner-local handler the
    /// interaction lane invokes ([`ListenerHandler`]).
    fn handler(&self, writer: WriterSource) -> ListenerHandler {
        ListenerHandler {
            // A listener that only feeds recognizers (every gesture detector
            // and control) captures no callback slots.
            callbacks: RawCallbacks::of(self),
            recognizers: self.recognizers.clone(),
            recognizer_input: self.recognizer_input,
            told_gestures: self.told_gestures,
            writer,
        }
    }

    /// The merged handler over the owner's writer source, or `None` when the
    /// context has none (a detached mount).
    fn owner_handler(&self, ctx: &RenderObjectContext<'_>) -> Option<ListenerHandler> {
        let Some(writer) = ctx.writer_source() else {
            tracing::debug!(
                "Listener mounted without an owner graph; pointer events will not be delivered"
            );
            return None;
        };
        Some(self.handler(writer))
    }

    /// Whether this listener takes presses inside a window-move area: a
    /// pointer-down handler or recognizers that join the gesture arena; a
    /// hover-only listener does not. The title bar's question, not a
    /// platform gesture's: a press it observes must reach the application
    /// rather than move the window, while a [`PressProbe`](flui_interaction::pointer::PressProbe)
    /// asks only whether a recognizer would contend for the press
    /// ([`ListenerHandler`]).
    fn claims_presses(&self) -> bool {
        self.on_pointer_down.is_some() || !self.recognizers.is_empty()
    }

    /// Register the merged handler in the active owner lane, returning its
    /// data-only identity for render storage.
    ///
    /// Returns `None` when no owner lane is active (a detached mount): the
    /// listener then participates in hit-testing without pointer delivery.
    fn register(&self, ctx: &RenderObjectContext<'_>) -> Option<PointerTarget> {
        let handler = self.owner_handler(ctx)?;
        match ctx.register_pointer_handler(handler) {
            Ok(target) => {
                self.sync_scroll_contact_feed(ctx, target.clone());
                Some(target)
            }
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "Listener mounted without an active interaction lane; \
                     pointer events will not be delivered"
                );
                None
            }
        }
    }

    /// Register the scroll-claim handler in the active owner lane, returning
    /// its data-only identity for render storage — `None` when no claim
    /// callback is configured or no owner lane is active.
    fn register_scroll_claim(&self, ctx: &RenderObjectContext<'_>) -> Option<ScrollTarget> {
        let claim = self.on_scroll_claim.clone()?;
        match ctx.register_scroll(move |event| claim(event)) {
            Ok(target) => {
                self.sync_scroll_axis(ctx, target.clone());
                Some(target)
            }
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "Listener mounted without an active interaction lane; \
                     scroll signals will not be arbitrated"
                );
                None
            }
        }
    }

    /// Mirror whether this configuration contends for a touchpad pan on the
    /// scroll claim's lane entry.
    fn sync_scroll_axis(&self, ctx: &RenderObjectContext<'_>, target: ScrollTarget) {
        let outcome = match &self.scroll_axis {
            Some(declared) => {
                let can_scroll = Rc::clone(&declared.can_scroll);
                ctx.declare_scroll_target_axis(target, declared.axis, move || can_scroll())
            }
            None => ctx.withdraw_scroll_target_axis(target),
        };
        if let Err(error) = outcome {
            tracing::debug!(?error, "Listener scroll-axis declaration failed");
        }
    }

    /// Mirror whether a touchpad pan feeds this listener's recognizers on its
    /// pointer target.
    fn sync_scroll_contact_feed(&self, ctx: &RenderObjectContext<'_>, target: PointerTarget) {
        let outcome = if self.recognizers.feeds_scroll_contact() {
            ctx.declare_scroll_contact_feed(target)
        } else {
            ctx.withdraw_scroll_contact_feed(target)
        };
        if let Err(error) = outcome {
            tracing::debug!(?error, "Listener scroll-contact feed declaration failed");
        }
    }

    /// Reconcile the scroll-claim registration with this
    /// widget configuration: register, replace, or unregister so the lane
    /// mirrors whether `on_scroll_claim` is set.
    fn sync_scroll_claim(&self, ctx: &RenderObjectContext<'_>, targets: &mut Targets) {
        match (targets.scroll.clone(), &self.on_scroll_claim) {
            (Some(target), Some(claim)) => {
                let claim = claim.clone();
                if let Err(error) = ctx.replace_scroll(target.clone(), move |event| claim(event)) {
                    tracing::warn!(?error, "Listener scroll-claim replacement failed");
                }
                self.sync_scroll_axis(ctx, target);
            }
            (Some(target), None) => {
                if let Err(error) = ctx.unregister_scroll(target) {
                    tracing::debug!(?error, "Listener scroll-claim unregistration failed");
                }
                targets.scroll = None;
            }
            (None, Some(_)) => {
                targets.scroll = self.register_scroll_claim(ctx);
            }
            (None, None) => {}
        }
    }

    /// Register the pan-zoom claim handler in the active owner lane,
    /// returning its data-only identity for render storage — `None` when no
    /// claim callback is configured or no owner lane is active.
    fn register_pan_zoom_claim(&self, ctx: &RenderObjectContext<'_>) -> Option<PanZoomTarget> {
        let claim = self.on_pointer_pan_zoom_claim.clone()?;
        match ctx.register_pan_zoom(move |event| claim(event)) {
            Ok(target) => Some(target),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "Listener mounted without an active interaction lane; \
                     pan-zoom ticks will not be arbitrated"
                );
                None
            }
        }
    }

    /// Reconcile the pan-zoom-claim registration with this
    /// widget configuration, the way
    /// [`sync_scroll_claim`](Self::sync_scroll_claim) does for scroll.
    fn sync_pan_zoom_claim(&self, ctx: &RenderObjectContext<'_>, targets: &mut Targets) {
        match (targets.pan_zoom.clone(), &self.on_pointer_pan_zoom_claim) {
            (Some(target), Some(claim)) => {
                let claim = claim.clone();
                if let Err(error) = ctx.replace_pan_zoom(target, move |event| claim(event)) {
                    tracing::warn!(?error, "Listener pan-zoom-claim replacement failed");
                }
            }
            (Some(target), None) => {
                if let Err(error) = ctx.unregister_pan_zoom(target) {
                    tracing::debug!(?error, "Listener pan-zoom-claim unregistration failed");
                }
                targets.pan_zoom = None;
            }
            (None, Some(_)) => {
                targets.pan_zoom = self.register_pan_zoom_claim(ctx);
            }
            (None, None) => {}
        }
    }

    /// Register the smart zoom claim handler in the active owner lane,
    /// returning its data-only identity for render storage — `None` when no
    /// claim callback is configured or no owner lane is active.
    fn register_smart_zoom_claim(&self, ctx: &RenderObjectContext<'_>) -> Option<SmartZoomTarget> {
        let claim = self.on_smart_zoom_claim.clone()?;
        match ctx.register_smart_zoom(move |event| claim(event)) {
            Ok(target) => Some(target),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "Listener mounted without an active interaction lane; \
                     smart zoom will not be arbitrated"
                );
                None
            }
        }
    }

    /// Reconcile the smart zoom registration with this widget
    /// configuration, the way
    /// [`sync_pan_zoom_claim`](Self::sync_pan_zoom_claim) does for pan-zoom.
    fn sync_smart_zoom_claim(&self, ctx: &RenderObjectContext<'_>, targets: &mut Targets) {
        match (targets.smart_zoom.clone(), &self.on_smart_zoom_claim) {
            (Some(target), Some(claim)) => {
                let claim = claim.clone();
                if let Err(error) = ctx.replace_smart_zoom(target, move |event| claim(event)) {
                    tracing::warn!(?error, "Listener smart-zoom-claim replacement failed");
                }
            }
            (Some(target), None) => {
                if let Err(error) = ctx.unregister_smart_zoom(target) {
                    tracing::debug!(?error, "Listener smart-zoom-claim unregistration failed");
                }
                targets.smart_zoom = None;
            }
            (None, Some(_)) => {
                targets.smart_zoom = self.register_smart_zoom_claim(ctx);
            }
            (None, None) => {}
        }
    }
}

/// Unregisters every target a listener's hit entry carried, when its element unmounts: for any
/// owner of a [`RenderListener`]. An active cached route keeps its strong handler cell through
/// Up or Cancel.
pub(crate) fn release_targets(ctx: &RenderObjectContext<'_>, targets: &Targets) {
    // The lane may hold the last clone of a handler, whose captures then drop here: one that
    // panics leaves no other target registered.
    let mut failure = FirstPanic::new();
    let released = |target, result: Result<(), RenderObjectContextError>| {
        if let Err(error) = result {
            tracing::debug!(?error, target, "Listener target unregistration failed");
        }
    };
    if let Some(target) = targets.pointer.clone() {
        failure.contain(|| released("pointer", ctx.unregister_pointer(target)));
    }
    if let Some(target) = targets.pan_zoom.clone() {
        failure.contain(|| released("pan-zoom", ctx.unregister_pan_zoom(target)));
    }
    if let Some(target) = targets.smart_zoom.clone() {
        failure.contain(|| released("smart zoom", ctx.unregister_smart_zoom(target)));
    }
    if let Some(target) = targets.scroll.clone() {
        failure.contain(|| released("scroll", ctx.unregister_scroll(target)));
    }
    failure.resume();
}

impl ConfiguredView for Listener {
    type Protocol = BoxProtocol;
    type Render = RenderListener;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        shown: Option<&RenderListener>,
    ) -> RenderListener {
        let mut targets = shown.map_or(Targets::NONE, |shown| shown.targets().clone());
        // A rebuild replaces the handler INSIDE the existing cell, so an active cached route
        // observes the new configuration (ADR-0027).
        match targets.pointer.clone() {
            Some(target) => {
                if let Some(handler) = self.owner_handler(ctx)
                    && let Err(error) = ctx.replace_pointer_handler(target.clone(), handler)
                {
                    tracing::warn!(?error, "Listener handler replacement failed");
                }
                self.sync_scroll_contact_feed(ctx, target);
            }
            None => targets.pointer = self.register(ctx),
        }
        self.sync_scroll_claim(ctx, &mut targets);
        self.sync_pan_zoom_claim(ctx, &mut targets);
        self.sync_smart_zoom_claim(ctx, &mut targets);
        RenderListener::new(self.behavior)
            .with_targets(targets)
            .with_claims_presses(self.claims_presses())
    }

    fn unmounted(&self, ctx: &RenderObjectContext<'_>, last: &RenderListener) {
        release_targets(ctx, last.targets());
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Listener, site = site);
