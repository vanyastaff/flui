//! Gesture, focus, keyboard, hit-test, and text-input capabilities for widgets.
//!
//! Ordinary handlers remain on [`crate::widgets::GestureDetector`]. Use these
//! contracts when naming callback payloads or integrating a recognizer with
//! the presentation's [`crate::view::environment::GestureArenaScope`]. Lifecycle hooks can
//! also retain the focus, hit-test, and text-input handles provided by
//! [`crate::view::LifecycleContext`], using the callback and result types below.
//! Owners and backend adapter construction remain internal to the runtime.
//!
//! Phase payloads name the callback that delivers them:
//!
//! ```rust
//! use flui::interaction::{
//!     GestureArena, TapGestureRecognizer, TapDownDetails, TapUpDetails,
//!     LongPressGestureRecognizer, LongPressMoveUpdateDetails, LongPressEndDetails,
//! };
//!
//! let arena = GestureArena::new();
//! let tap = TapGestureRecognizer::builder(arena.clone())
//!     .on_tap_down(|details: TapDownDetails| { let _ = details.local_position; })
//!     .on_tap(|details: TapUpDetails| { let _ = details.global_position; })
//!     .build();
//! let press = LongPressGestureRecognizer::builder(arena)
//!     .on_long_press_move_update(|details: LongPressMoveUpdateDetails| {
//!         let _ = details.local_offset_from_origin;
//!     })
//!     .on_long_press_end(|details: LongPressEndDetails| { let _ = details.velocity; })
//!     .build();
//! ```
//!
//! A custom member retains its timer registration and publishes timing after
//! committing contact state. The weak update handle can publish cancellation
//! when the arena settles; the registration keeps that authority live until
//! its owner drops it. One registration covers the member's aggregate timer,
//! including when that member participates in several pointer arenas.
//!
//! ```rust
//! use std::{cell::{Cell, RefCell}, num::NonZeroU64, rc::Rc, time::Duration};
//! use flui::interaction::{
//!     GestureArena, GestureArenaMember, GestureDeadlineError,
//!     GestureContest, GestureDeadlineRegistration, GestureDeadlineUpdate, GestureDisposition,
//!     PointerId,
//! };
//!
//! struct TimedMember {
//!     armed: Cell<bool>,
//!     registration: RefCell<Option<GestureDeadlineRegistration>>,
//!     update: RefCell<Option<GestureDeadlineUpdate>>,
//! }
//!
//! impl TimedMember {
//!     fn settle(&self) {
//!         self.armed.set(false);
//!         let update = self.update.borrow().clone();
//!         if let Some(update) = update {
//!             update.publish(None).expect("live timer registration");
//!         }
//!     }
//! }
//!
//! impl GestureArenaMember for TimedMember {
//!     fn accept_gesture(&self, _: GestureContest) { self.settle(); }
//!     fn reject_gesture(&self, _: GestureContest) { self.settle(); }
//! }
//!
//! let arena = GestureArena::new();
//! let pointer = PointerId::new(NonZeroU64::MIN);
//! let member = Rc::new(TimedMember {
//!     armed: Cell::new(false),
//!     registration: RefCell::new(None),
//!     update: RefCell::new(None),
//! });
//! let deadline_member: Rc<dyn GestureArenaMember> = member.clone();
//! let registration: GestureDeadlineRegistration = arena
//!     .register_deadline_member(pointer, &deadline_member)
//!     .expect("one timer authority");
//! let update = registration.update_handle();
//! *member.registration.borrow_mut() = Some(registration);
//! *member.update.borrow_mut() = Some(update.clone());
//! assert!(matches!(
//!     arena.register_deadline_member(pointer, &deadline_member),
//!     Err(GestureDeadlineError::AlreadyRegistered),
//! ));
//!
//! // Explicit refresh requests a new owner query without calling the member here.
//! update.refresh().expect("fresh discovery revision");
//! member.armed.set(true);
//! update.publish(Some(arena.now() + Duration::from_millis(300)))
//!     .expect("committed timing publication");
//! let entry = arena.add(pointer, &member);
//! // Finish pointer-down membership before explicitly claiming the gesture.
//! arena.close(pointer);
//! entry.resolve(GestureDisposition::Accepted);
//! assert!(!member.armed.get());
//!
//! let retired = member.registration.borrow_mut().take();
//! drop(retired);
//! assert!(matches!(update.publish(None), Err(GestureDeadlineError::Retired)));
//! ```
//!
//! This example covers timer ownership and arena-driven cancellation. A
//! deadline-driven recognizer also implements its own deadline query and poll
//! policy through [`GestureArenaMember`]; runtime publication wakes its owner
//! without requiring a separate manual redraw request.
//!
//! The owning layer's internal runtime bridge is not part of this facade:
//!
//! `tests/ui/thread_boundary/facade_interaction_has_no_runtime_bridge.rs` pins the diagnostic (`tests/thread_boundary_ui.rs`).

pub use flui_interaction::events::{
    CursorIcon, PointerButtons, PointerEvent, PointerEventExt, PointerKind,
};
pub use flui_interaction::gesture::DoubleTapDetails;
pub use flui_interaction::gesture::GestureSettingsProvider;
pub use flui_interaction::gesture::MultiTapDetails;
pub use flui_interaction::gesture::{
    ArenaMembership, BeginContactError, CancelOutcome, ContactEnd, ContactId, ContactSnapshot,
    GestureRecognizerState, PrimaryContact, RecognizerSet, cancel_all,
};
pub use flui_interaction::gesture::{
    CompositionBranch, CompositionError, CompositionKind, ContestCancel, GestureBranches,
    GestureComposition, GestureContest, GestureObservation, GestureObserver, MotionRole,
    ObservedComposition, ObservedMember, ObserverHandle, PanClaim, RejectionReason,
    SequencedBranch,
};
pub use flui_interaction::gesture::{
    ForcePressDetails, LongPressCallback, LongPressDetails, LongPressDownCallback,
    LongPressDownDetails, LongPressEndCallback, LongPressEndDetails, LongPressMoveUpdateCallback,
    LongPressMoveUpdateDetails, LongPressSimpleCallback, LongPressStartCallback,
    LongPressStartDetails, TapCallback, TapDetails, TapDownCallback, TapDownDetails, TapUpCallback,
    TapUpDetails, Velocity, VelocityEstimate,
};
pub use flui_interaction::gesture::{
    GestureArena, GestureArenaEntry, GestureArenaMember, GestureDeadlineError,
    GestureDeadlineRegistration, GestureDeadlineUpdate, GestureDisposition, SweepModel,
};
pub use flui_interaction::gesture::{ScaleEndDetails, ScaleStartDetails, ScaleUpdateDetails};
pub use flui_interaction::{
    gesture::{
        DoubleTapGestureRecognizer, DownTake, DragAxis, DragDownDetails, DragEndDetails,
        DragGestureRecognizer, DragStartDetails, DragUpdateDetails, ForcePressGestureRecognizer,
        GestureEndReason, GestureProfiles, GestureRecognizer, GestureSettings,
        GestureSettingsError, LongPressGestureRecognizer, MultiDragAxis, MultiDragEndDetails,
        MultiDragGestureRecognizer, MultiDragHandle, MultiDragUpdateDetails, MultiTapCount,
        MultiTapCountError, MultiTapGestureRecognizer, PointerGestures, ScaleGestureRecognizer,
        TapAndDragGestureRecognizer, TapDragDownDetails, TapDragEndDetails, TapDragStartDetails,
        TapDragUpDetails, TapDragUpdateDetails, TapGestureRecognizer,
    },
    ids::PointerId,
};
pub use flui_platform::input::capabilities::PointerKindSet;
// A drag's rail and a transform's locked components (ADR-0208 §4), which
// `widgets::DragSlot` and `widgets::TransformSlot` take, and the swipe.
pub use flui_interaction::gesture::{AxisLock, TransformLock};
pub use flui_interaction::gesture::{
    PhysicalEdge, SwipeDetails, SwipeGestureRecognizer, SwipeStart,
};

/// Drag-and-drop (ADR-0211): what a `Draggable` carries and a `DropTarget`
/// sees, and the sessions a custom drag source starts through the
/// presentation's [`DragAndDrop`](drag::DragAndDrop).
pub mod drag {
    pub use flui_interaction::drag::{
        AllowedActions, Autoscroll, DragAndDrop, DragError, DragFetch, DragIdentity, DragItem,
        DragObserver, DragOutcome, DragPoint, DragReach, DragRepresentation, DragScope,
        DragSession, DragStart, DragTrigger, DragView, DropReceiver, DropReceiverSlot, LazyPayload,
        MoveOutcome, SpringLoading,
    };
    pub use flui_platform::transfer::data::TransferActions;
}
/// A widget's haptics capability, from `LifecycleContext::haptics`
/// (ADR-0210); unstable, under the `unstable-input` feature.
#[cfg(feature = "unstable-input")]
pub use flui_interaction::haptics::{HapticObserver, HapticsHandle};
// Arena deadlines are points on the event timeline (ADR-0207 §2).
pub use flui_platform::EventTime;
pub use flui_platform::input::pointer::{
    ButtonChange, CancelReason, DeviceId, PanZoomEvent, PanZoomPhase, PanZoomTransform, PenTool,
    PointerButton, PointerMove, PointerPosition, PointerPress, PointerRelease, PointerRole,
    PointerSample, PointerSource, ScrollDelta, ScrollEvent, ScrollInversion, ScrollPhase,
    ScrollPrecision, ScrollUnit,
};

pub use flui_foundation::ReadingPlace;
pub use flui_interaction::events::KeyEvent;
pub use flui_interaction::events::keyboard::{
    Code, Key, KeyPress, KeyState, Location, Modifiers, NamedKey,
};
pub use flui_interaction::focus::{
    EntryTarget, FocusAttachment, FocusCause, FocusChangeCallback, FocusDetachOutcome,
    FocusDirection, FocusManager, FocusNode, FocusNodeChangeCallback, FocusNodeRegistration,
    FocusPosition, FocusRequestOutcome, FocusScopeNode, FocusTraversalOverrides,
    FocusTraversalPolicy, FocusTreeError, GlobalKeyRegistration, GlobalKeyRegistrationError,
    KeyCancelHandler, KeyEventHandler, KeyEventResult, ReadingOrderPolicy, RectOnly, ResolvedStep,
    TraversalDirection, TraversalEdgeBehavior, TraversalEntry,
};
pub use flui_interaction::ids::FocusNodeId;
pub use flui_interaction::pointer::{
    EventPropagation, HitTestEntry, HitTestHandle, HitTestSnapshot, InteractionDispatchError,
    PointerCapture, PointerCaptureError, PointerDispatch, TapContactId, TapOrigin, TapPhase,
    TapRegionEvent, TapRegionGroup, TapSide,
};
pub use flui_interaction::text_input::{
    ClientToken, ClipboardBackend, ClipboardCapability, ClipboardHandle, DetachOutcome,
    PrimaryClaim, PrimaryClaimId, PrimaryClaims, PrimarySelectionBackend,
    PrimarySelectionCapability, PrimarySelectionHandle, SelectionText, TextInputClient,
    TextInputError, TextInputHandle,
};
