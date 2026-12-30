//! Interaction widgets — modify how a subtree participates in hit-testing and
//! visibility without changing its appearance. Each is a thin
//! [`RenderView`](flui_view::prelude::RenderView) over a `flui-objects` proxy.

mod absorb_pointer;
pub(crate) mod actions;
mod animated_cross_fade;
mod companion;
mod draggable;
mod drop_target;
mod first_click;
pub(crate) mod focus;
mod focus_host;
pub(crate) mod focus_reveal;
mod focus_ring;
mod focus_traversal_group;
mod gesture_alternatives;
mod gesture_detector;
mod held_menu;
pub(crate) mod hidden_scope;
mod hit_slop;
mod key_label;
mod listener;
mod menu_entry;
mod metadata;
mod mouse_region;
#[doc(hidden)]
pub mod node;
mod offstage;
mod operation;
mod over_popups;
pub(crate) mod page_actions;
mod pan_claim_region;
mod press;
mod press_feedback;
mod raw_button;
pub(crate) mod raw_gesture_detector;
pub(crate) mod recognizer_attachment;
mod shortcuts;
#[doc(hidden)]
pub mod slot_focus;
mod system_gesture_exclusion;
mod tap_region;
pub(crate) mod told_gestures;
mod transformation_controller;
mod visibility;
mod visibility_gate;
mod window_chrome;

pub use absorb_pointer::AbsorbPointer;
pub use actions::{
    Action, ActionOutcome, Actions, ActivateIntent, ActivateLinkIntent, ActivationPressIntent,
    BackIntent, ButtonActivateIntent, CallbackAction, CopySelectionTextIntent,
    DirectionalFocusAction, DirectionalFocusIntent, DismissIntent, Intent, NextFocusAction,
    NextFocusIntent, PasteTextIntent, PreviousFocusAction, PreviousFocusIntent,
    SelectAllTextIntent, ShowContextMenuIntent, TextHistoryIntent,
};
pub use animated_cross_fade::{AnimatedCrossFade, AnimatedCrossFadeState, CrossFadeState};
pub use companion::{CompanionGap, CompanionLink, CompanionRegistration};
pub(crate) use draggable::FeedbackFrame;
pub use draggable::{DragAnchor, DragCommands, Draggable, DraggableState};
pub use drop_target::{DropCommands, DropHover, DropTarget, DropTargetState};
pub use first_click::FirstClick;
pub use focus::{ExcludeFocus, Focus, FocusChangeHandler, FocusScope, FocusScopeState, FocusState};
pub(crate) use focus_host::focus_as_asked;
pub use focus_ring::{DefaultFocusRingStyle, FocusRing};
pub use focus_traversal_group::{FocusTraversalGroup, FocusTraversalGroupState};
pub use gesture_alternatives::{
    Alternative, AlternativeKind, CommandAppearance, CommandHandle, CompanionSpec,
    ControlPlacement, ControlSpec, GestureAlternatives, GestureAlternativesError,
    GestureAlternativesState, GestureCommand, MenuCause, MenuItem, MenuPresenter, MenuRequest,
    MenuSpec,
};
pub use gesture_detector::{
    DragSlot, ForcePressSlot, GestureDetector, GestureDetectorState, TransformSlot,
};
pub use hit_slop::{ContentShape, HitSlop};
pub use listener::Listener;
pub use menu_entry::MenuEntry;
pub(crate) use menu_entry::{LineShows, Menu, MenuLine, UnboundKeys, begins_with, menu_items};
pub use metadata::Metadata;
pub use mouse_region::MouseRegion;
pub use offstage::Offstage;
pub(crate) use operation::Asker;
pub use pan_claim_region::PanClaimRegion;
pub use press::{BoundPress, Press};
pub use press_feedback::{PressFeedback, PressFeedbackMode};
pub use raw_button::RawButton;
pub use raw_gesture_detector::{
    ContactAdmission, GestureRecognizerFactory, RawGestureDetector, RawGestureDetectorState,
    RecognizerContext,
};
pub use shortcuts::{
    CallbackShortcuts, DefaultFocusTraversal, DefaultFocusTraversalState, ShortcutCallback,
    Shortcuts, ShortcutsState, SingleActivator,
};
pub(crate) use shortcuts::{latin_of_code, offer_text_chord};
pub use system_gesture_exclusion::SystemGestureExclusion;
pub use tap_region::{TapRegion, TapRegionScope, TapRegionState};
pub use transformation_controller::TransformationController;
pub use visibility::Visibility;
pub use visibility_gate::VisibilityGate;
pub use window_chrome::{
    WindowCaptionButton, WindowChromeState, WindowMovePassThrough, WindowResizeArea, WindowTitleBar,
};
