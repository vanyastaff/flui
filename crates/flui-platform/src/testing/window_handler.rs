//! A [`WindowHandler`] for tests: it records every call it receives, in
//! order, and answers with what the test told it to.
//!
//! A window is opened with its handler (ADR-0254 §4), before the test holds
//! the window, so what a method does is set on the handler afterwards
//! ([`RecordingWindowHandler::react_to_input`] and its siblings): a reaction
//! may capture the window to re-enter it. Every call is recorded before its
//! reaction runs, so a reaction that panics is still on the record.
//!
//! ```
//! use flui_platform::testing::{HandlerCall, RecordingWindowHandler};
//! use flui_platform::{CloseDecision, WindowHandler};
//!
//! let handler = RecordingWindowHandler::new();
//! handler.react_to_close_request(|| CloseDecision::KeepOpen);
//! assert_eq!(handler.close_requested(), CloseDecision::KeepOpen);
//! handler.state_changed();
//! assert_eq!(
//!     handler.calls(),
//!     [HandlerCall::CloseRequested, HandlerCall::StateChanged]
//! );
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::{NativeViewId, PopupId, PressId};

use crate::menu::{MenuBarEvent, MenuEntryId};
use crate::native_view::NativeViewEvent;
use crate::popup::{PopupEvent, PopupSurfaceChange};
use crate::transfer::drag::OsDragRequest;
use crate::{
    BackGestureEvent, CloseDecision, DispatchEventResult, FrameRequest, FrameRequestOutcome,
    PlatformInput, SurfaceChange, WindowHandler,
};

/// One call a [`RecordingWindowHandler`] received.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum HandlerCall {
    /// [`WindowHandler::input`], with the event.
    Input(PlatformInput),
    /// [`WindowHandler::popup_input`], with the popup and the event.
    PopupInput(PopupId, PlatformInput),
    /// [`WindowHandler::state_changed`].
    StateChanged,
    /// [`WindowHandler::frame_requested`], with the request.
    FrameRequested(FrameRequest),
    /// [`WindowHandler::close_requested`].
    CloseRequested,
    /// [`WindowHandler::closed`].
    Closed,
    /// [`WindowHandler::surface_changed`], with the change.
    SurfaceChanged(SurfaceChange),
    /// [`WindowHandler::popup`], with the popup and what became of it.
    Popup(PopupId, PopupEvent),
    /// [`WindowHandler::native_view`], with the view and what became of it.
    NativeView(NativeViewId, NativeViewEvent),
    /// [`WindowHandler::popup_surface_changed`], with the popup and the change.
    PopupSurfaceChanged(PopupId, PopupSurfaceChange),
    /// [`WindowHandler::menu_bar`], with what the user did there.
    MenuBar(MenuBarEvent),
    /// [`WindowHandler::is_menu_entry_enabled`], with the entry asked about.
    MenuEntryAsked(MenuEntryId),
    /// [`WindowHandler::lift`], with the press the platform lifts.
    Lift(PressId),
    /// [`WindowHandler::back_requested`].
    BackRequested,
    /// [`WindowHandler::location_requested`], with the target location.
    LocationRequested(String),
    /// [`WindowHandler::back_gesture`], with the gesture event.
    BackGesture(BackGestureEvent),
}

impl HandlerCall {
    /// Whether this is an input other than a capability snapshot or change.
    #[must_use]
    pub fn is_ordinary_input(&self) -> bool {
        matches!(self, Self::Input(input) if !matches!(input, PlatformInput::Capabilities(_)))
    }
}

/// Compares the kind of call and what it carried, an input by its kind only
/// (input has no equality of its own), and the surface of a popup by whether it came or went.
impl PartialEq for HandlerCall {
    fn eq(&self, other: &Self) -> bool {
        let same_kind = |a: &PlatformInput, b: &PlatformInput| {
            std::mem::discriminant(a) == std::mem::discriminant(b)
        };
        // By `self` alone, so that a call added has to say how it compares.
        match self {
            Self::Input(a) => matches!(other, Self::Input(b) if same_kind(a, b)),
            Self::PopupInput(id, a) => {
                matches!(other, Self::PopupInput(of, b) if id == of && same_kind(a, b))
            }
            Self::FrameRequested(a) => matches!(other, Self::FrameRequested(b) if a == b),
            Self::SurfaceChanged(a) => matches!(other, Self::SurfaceChanged(b) if a == b),
            Self::Popup(id, a) => matches!(other, Self::Popup(of, b) if id == of && a == b),
            Self::NativeView(id, a) => {
                matches!(other, Self::NativeView(of, b) if id == of && a == b)
            }
            Self::PopupSurfaceChanged(id, a) => {
                let kind = std::mem::discriminant(a);
                matches!(other, Self::PopupSurfaceChanged(of, b)
                    if id == of && kind == std::mem::discriminant(b))
            }
            Self::MenuBar(a) => matches!(other, Self::MenuBar(b) if a == b),
            Self::MenuEntryAsked(a) => matches!(other, Self::MenuEntryAsked(b) if a == b),
            Self::Lift(a) => matches!(other, Self::Lift(b) if a == b),
            Self::LocationRequested(a) => matches!(other, Self::LocationRequested(b) if a == b),
            Self::BackGesture(a) => matches!(other, Self::BackGesture(b) if a == b),
            Self::StateChanged | Self::CloseRequested | Self::Closed | Self::BackRequested => {
                std::mem::discriminant(self) == std::mem::discriminant(other)
            }
        }
    }
}

type Reaction<A, R> = Rc<dyn Fn(A) -> R>;

#[derive(Default)]
struct Reactions {
    input: Option<Reaction<PlatformInput, DispatchEventResult>>,
    state_changed: Option<Reaction<(), ()>>,
    frame_requested: Option<Reaction<FrameRequest, FrameRequestOutcome>>,
    close_requested: Option<Reaction<(), CloseDecision>>,
    closed: Option<Reaction<(), ()>>,
    surface_changed: Option<Reaction<SurfaceChange, ()>>,
    back_requested: Option<Reaction<(), ()>>,
    location_requested: Option<Reaction<String, ()>>,
    back_gesture: Option<Reaction<BackGestureEvent, ()>>,
    popup_input: Option<Reaction<(PopupId, PlatformInput), DispatchEventResult>>,
    popup: Option<Reaction<(PopupId, PopupEvent), ()>>,
    popup_surface: Option<Reaction<(PopupId, PopupSurfaceChange), ()>>,
    native_view: Option<Reaction<(NativeViewId, NativeViewEvent), ()>>,
    menu_bar: Option<Reaction<MenuBarEvent, ()>>,
    menu_entry: Option<Reaction<MenuEntryId, bool>>,
    lift: Option<Reaction<PressId, Option<OsDragRequest>>>,
}

/// A [`WindowHandler`] that records its calls and answers as told: by
/// default an input is [`DispatchEventResult::default`] (not taken), a close
/// request is [`CloseDecision::Close`], an entry of its menus can not be chosen,
/// and the other methods do nothing.
#[derive(Default)]
pub struct RecordingWindowHandler {
    calls: RefCell<Vec<HandlerCall>>,
    reactions: RefCell<Reactions>,
}

impl std::fmt::Debug for RecordingWindowHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingWindowHandler")
            .field("calls", &self.calls.borrow().len())
            .finish_non_exhaustive()
    }
}

impl RecordingWindowHandler {
    /// A handler with no reactions and no calls yet.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::default()
    }

    /// Every call received so far, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<HandlerCall> {
        self.calls.borrow().clone()
    }

    /// Every call received so far, leaving none on the record.
    pub fn take_calls(&self) -> Vec<HandlerCall> {
        std::mem::take(&mut self.calls.borrow_mut())
    }

    /// The inputs received so far, capability snapshots and changes included.
    #[must_use]
    pub fn inputs(&self) -> Vec<PlatformInput> {
        self.calls
            .borrow()
            .iter()
            .filter_map(|call| match call {
                HandlerCall::Input(input) => Some(input.clone()),
                HandlerCall::PopupInput(_, _)
                | HandlerCall::StateChanged
                | HandlerCall::FrameRequested(_)
                | HandlerCall::CloseRequested
                | HandlerCall::Closed
                | HandlerCall::SurfaceChanged(_)
                | HandlerCall::Popup(_, _)
                | HandlerCall::NativeView(_, _)
                | HandlerCall::PopupSurfaceChanged(_, _)
                | HandlerCall::MenuBar(_)
                | HandlerCall::MenuEntryAsked(_)
                | HandlerCall::Lift(_)
                | HandlerCall::BackRequested
                | HandlerCall::LocationRequested(_)
                | HandlerCall::BackGesture(_) => None,
            })
            .collect()
    }

    /// How many calls equal to `call` were received.
    #[must_use]
    pub fn count(&self, call: &HandlerCall) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|seen| *seen == call)
            .count()
    }

    /// Answer each later lift with the request `reaction` makes. Without one it is `None`.
    pub fn react_to_lift(&self, reaction: impl Fn(PressId) -> Option<OsDragRequest> + 'static) {
        self.reactions.borrow_mut().lift = Some(Rc::new(reaction));
    }

    /// Answer each later input with `reaction`.
    pub fn react_to_input(
        &self,
        reaction: impl Fn(PlatformInput) -> DispatchEventResult + 'static,
    ) {
        self.reactions.borrow_mut().input = Some(Rc::new(reaction));
    }

    /// Answer each later input of a popup with `reaction`.
    pub fn react_to_popup_input(
        &self,
        reaction: impl Fn(PopupId, PlatformInput) -> DispatchEventResult + 'static,
    ) {
        self.reactions.borrow_mut().popup_input =
            Some(Rc::new(move |(id, event)| reaction(id, event)));
    }

    /// Run `reaction` on each later state change.
    pub fn react_to_state_change(&self, reaction: impl Fn() + 'static) {
        self.reactions.borrow_mut().state_changed = Some(Rc::new(move |()| reaction()));
    }

    /// Run `reaction` on each later frame request, answering [`FrameRequestOutcome::Produced`].
    pub fn react_to_frame(&self, reaction: impl Fn(FrameRequest) + 'static) {
        self.reactions.borrow_mut().frame_requested = Some(Rc::new(move |request| {
            reaction(request);
            FrameRequestOutcome::Produced
        }));
    }

    /// Answer each later frame request with `reaction`'s [`FrameRequestOutcome`].
    pub fn react_to_frame_outcome(
        &self,
        reaction: impl Fn(FrameRequest) -> FrameRequestOutcome + 'static,
    ) {
        self.reactions.borrow_mut().frame_requested = Some(Rc::new(reaction));
    }

    /// Answer each later close request with `reaction`.
    pub fn react_to_close_request(&self, reaction: impl Fn() -> CloseDecision + 'static) {
        self.reactions.borrow_mut().close_requested = Some(Rc::new(move |()| reaction()));
    }

    /// Run `reaction` when the window has closed.
    pub fn react_to_close(&self, reaction: impl Fn() + 'static) {
        self.reactions.borrow_mut().closed = Some(Rc::new(move |()| reaction()));
    }

    /// Run `reaction` on each later surface change.
    pub fn react_to_surface_change(&self, reaction: impl Fn(SurfaceChange) + 'static) {
        self.reactions.borrow_mut().surface_changed = Some(Rc::new(reaction));
    }

    /// Run `reaction` on each later system Back request.
    pub fn react_to_back_request(&self, reaction: impl Fn() + 'static) {
        self.reactions.borrow_mut().back_requested = Some(Rc::new(move |()| reaction()));
    }

    /// Run `reaction` on each later platform history location request.
    pub fn react_to_location_request(&self, reaction: impl Fn(String) + 'static) {
        self.reactions.borrow_mut().location_requested = Some(Rc::new(reaction));
    }

    /// Run `reaction` on each later predictive-back gesture event.
    pub fn react_to_back_gesture(&self, reaction: impl Fn(BackGestureEvent) + 'static) {
        self.reactions.borrow_mut().back_gesture = Some(Rc::new(reaction));
    }

    /// Run `reaction` on each later event of the system's menu bar.
    pub fn react_to_menu_bar(&self, reaction: impl Fn(MenuBarEvent) + 'static) {
        self.reactions.borrow_mut().menu_bar = Some(Rc::new(reaction));
    }

    /// Answer each later question about an entry of the window's menus with
    /// `reaction`.
    pub fn react_to_menu_entry(&self, reaction: impl Fn(MenuEntryId) -> bool + 'static) {
        self.reactions.borrow_mut().menu_entry = Some(Rc::new(reaction));
    }

    /// Run `reaction` on each later report of a popup.
    pub fn react_to_popup(&self, reaction: impl Fn(PopupId, PopupEvent) + 'static) {
        self.reactions.borrow_mut().popup = Some(Rc::new(move |(id, event)| reaction(id, event)));
    }

    /// Run `reaction` on each later report of a native view.
    pub fn react_to_native_view(&self, reaction: impl Fn(NativeViewId, NativeViewEvent) + 'static) {
        self.reactions.borrow_mut().native_view =
            Some(Rc::new(move |(id, event)| reaction(id, event)));
    }

    /// Run `reaction` on each later change of the surface of a popup.
    pub fn react_to_popup_surface(&self, reaction: impl Fn(PopupId, PopupSurfaceChange) + 'static) {
        self.reactions.borrow_mut().popup_surface =
            Some(Rc::new(move |(id, change)| reaction(id, change)));
    }

    /// Record `call`, then hand out the reaction `pick` names, for the caller
    /// to run with no borrow held: a reaction may re-enter this handler.
    fn record<A, R>(
        &self,
        call: HandlerCall,
        pick: fn(&Reactions) -> &Option<Reaction<A, R>>,
    ) -> Option<Reaction<A, R>> {
        self.calls.borrow_mut().push(call);
        pick(&self.reactions.borrow()).clone()
    }
}

impl WindowHandler for RecordingWindowHandler {
    fn input(&self, event: PlatformInput) -> DispatchEventResult {
        self.record(HandlerCall::Input(event.clone()), |reactions| {
            &reactions.input
        })
        .map_or_else(DispatchEventResult::default, |reaction| reaction(event))
    }

    fn popup_input(&self, id: PopupId, event: PlatformInput) -> DispatchEventResult {
        self.record(HandlerCall::PopupInput(id, event.clone()), |reactions| {
            &reactions.popup_input
        })
        .map_or_else(DispatchEventResult::default, |reaction| {
            reaction((id, event))
        })
    }

    fn state_changed(&self) {
        if let Some(reaction) = self.record(HandlerCall::StateChanged, |reactions| {
            &reactions.state_changed
        }) {
            reaction(());
        }
    }

    /// A frame runs when the test gave a reaction to run it with; without
    /// one the request is declined.
    fn frame_requested(&self, request: FrameRequest) -> FrameRequestOutcome {
        self.record(HandlerCall::FrameRequested(request), |reactions| {
            &reactions.frame_requested
        })
        .map_or(FrameRequestOutcome::Declined, |reaction| reaction(request))
    }

    fn close_requested(&self) -> CloseDecision {
        self.record(HandlerCall::CloseRequested, |reactions| {
            &reactions.close_requested
        })
        .map_or(CloseDecision::Close, |reaction| reaction(()))
    }

    fn closed(&self) {
        if let Some(reaction) = self.record(HandlerCall::Closed, |reactions| &reactions.closed) {
            reaction(());
        }
    }

    fn surface_changed(&self, change: SurfaceChange) {
        if let Some(reaction) = self.record(HandlerCall::SurfaceChanged(change), |reactions| {
            &reactions.surface_changed
        }) {
            reaction(change);
        }
    }

    fn popup_surface_changed(&self, id: PopupId, change: PopupSurfaceChange) {
        let call = HandlerCall::PopupSurfaceChanged(id, change.clone());
        if let Some(reaction) = self.record(call, |reactions| &reactions.popup_surface) {
            reaction((id, change));
        }
    }

    fn popup(&self, id: PopupId, event: PopupEvent) {
        if let Some(reaction) =
            self.record(HandlerCall::Popup(id, event), |reactions| &reactions.popup)
        {
            reaction((id, event));
        }
    }

    fn native_view(&self, id: NativeViewId, event: NativeViewEvent) {
        let call = HandlerCall::NativeView(id, event.clone());
        if let Some(reaction) = self.record(call, |reactions| &reactions.native_view) {
            reaction((id, event));
        }
    }

    fn menu_bar(&self, event: MenuBarEvent) {
        if let Some(reaction) =
            self.record(HandlerCall::MenuBar(event), |reactions| &reactions.menu_bar)
        {
            reaction(event);
        }
    }

    fn is_menu_entry_enabled(&self, id: MenuEntryId) -> bool {
        let reaction = self.record(HandlerCall::MenuEntryAsked(id), |reactions| {
            &reactions.menu_entry
        });
        reaction.is_some_and(|reaction| reaction(id))
    }

    fn lift(&self, press: PressId) -> Option<OsDragRequest> {
        self.record(HandlerCall::Lift(press), |reactions| &reactions.lift)
            .and_then(|reaction| reaction(press))
    }

    fn back_requested(&self) {
        if let Some(reaction) = self.record(HandlerCall::BackRequested, |reactions| {
            &reactions.back_requested
        }) {
            reaction(());
        }
    }

    fn location_requested(&self, location: String) {
        if let Some(reaction) = self.record(
            HandlerCall::LocationRequested(location.clone()),
            |reactions| &reactions.location_requested,
        ) {
            reaction(location);
        }
    }

    fn back_gesture(&self, event: BackGestureEvent) {
        if let Some(reaction) = self.record(HandlerCall::BackGesture(event), |reactions| {
            &reactions.back_gesture
        }) {
            reaction(event);
        }
    }
}
