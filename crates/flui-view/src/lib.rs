//! # FLUI View
//!
//! Flutter-inspired View and Element system for FLUI.
//!
//! This crate implements the View layer of FLUI's three-tree architecture:
//!
//! ```text
//! View (immutable config) → Element (mutable lifecycle) → RenderObject (layout/paint)
//! ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
//! This crate!
//! ```
//!
//! ## Architecture
//!
//! ### Views (Immutable)
//!
//! Views are declarative UI descriptions. They are:
//! - **Short-lived**: Created each build cycle, used for diffing, then dropped
//! - **Immutable**: Never mutated after creation
//! - **Composable**: Build trees of nested Views
//!
//! ### Elements (Mutable)
//!
//! Elements are the retained tree nodes that manage View lifecycle:
//! - **Long-lived**: Persist across builds
//! - **Mutable**: Hold state and manage children
//! - **Lifecycle**: Handle mount, build, update, unmount
//!
//! ## View Types
//!
//! - [`StatelessView`] - Views without internal state
//! - [`StatefulView`] - Views with persistent mutable state
//! - [`InheritedView`] - Views that provide data to descendants
//! - [`RenderView`] - Views that create RenderObjects
//! - [`ConfiguredView`] - Views that say what their render object is configured with
//! - [`ProxyView`] - Single-child wrapper Views
//! - [`ParentDataView`] - Views that configure parent data on RenderObjects
//!
//! ## Example
//!
//! ```rust
//! use flui_view::prelude::*;
//! use flui_view::{BoxedView, BuildContext, IntoView, LifecycleContext, ViewExt, ViewState};
//! # #[derive(Clone, flui_view::StatelessView)]
//! # struct Text(String);
//! # impl Text { fn new(text: impl Into<String>) -> Self { Self(text.into()) } }
//! # impl flui_view::StatelessView for Text {
//! #     fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
//! #         flui_view::ErrorView::new(self.0.clone())
//! #     }
//! # }
//!
//! #[derive(Clone, StatefulView)]
//! struct Counter {
//!     initial: i32,
//! }
//!
//! struct CounterState {
//!     count: i32,
//! }
//!
//! impl StatefulView for Counter {
//!     type State = CounterState;
//!
//!     fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
//!         CounterState { count: self.initial }
//!     }
//! }
//!
//! impl ViewState<Counter> for CounterState {
//!     fn build(&self, _view: &Counter, _ctx: &dyn BuildContext) -> impl IntoView {
//!         Text::new(format!("Count: {}", self.count)).boxed()
//!     }
//! }
//!
//! let counter: BoxedView = Counter { initial: 0 }.boxed();
//! ```

#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
    )
)]
// Lint levels come from `[workspace.lints]`. Every public
// item is documented; keep it that way.
#![deny(missing_docs)]
#![expect(
    clippy::module_inception,
    reason = "a one-type family module named after its type (`element/element.rs`, `view/view.rs`) is the catalog's house style"
)]

// ============================================================================
// Modules
// ============================================================================

// Derive expansions use the same absolute owner path in library and integration targets.
#[allow(
    unused_extern_crates,
    reason = "derive expansions resolve the owner by its absolute crate name"
)]
extern crate self as flui_view;

// Open modules: namespaces whose items are named through the module and
// nowhere else. Closed modules are private; the items of theirs that other
// crates name are re-exported at the root below, and the ones only the
// composition roots name are re-exported from `__runtime`.
pub mod background;
mod binding;
mod child;
mod context;
pub mod dev_agent;
pub mod dev_reload;
pub mod element;
pub mod environment;
pub mod handler;
mod inspect;
mod key;
pub mod navigation;
mod owner;
pub mod persist;
mod reactive;
#[cfg(any(flui_dev_reload, feature = "testing"))]
pub mod reload;
mod seq;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tree;
mod view;

// ============================================================================
// Re-exports
// ============================================================================

#[cfg(test)]
mod table_test;
// Runtime seam for flui-runtime, flui-testing and flui-app (ADR-0081 §4)
#[doc(hidden)]
pub mod __runtime;
/// The paths this crate's exported macros and the view derives expand to. No semver promise:
/// only their expansions name it.
#[doc(hidden)]
pub mod __private {
    pub use flui_foundation::CreationSite;
}
// Lifecycle notifications
mod lifecycle;
mod observation;
mod window_handle;
pub use lifecycle::{
    HostNoticeSubscription, LifecycleClosed, LifecycleHandle, LifecycleSubscription,
};
pub use window_handle::{
    FullscreenHold, OrientationHold, PopupPlace, ScreenHold, ShowPopupError, WindowClosed,
    WindowHandle, WindowMenuBar, WindowNativeView, WindowPopup, WindowSubscription,
};
// Opening windows beyond the first, owned by the code that opens them
mod windows;
pub use windows::{NewWindow, OpenChanged, OpenError, OpenState, OpenWindow, Windows};
// Holding a presentation's close while work finishes
mod close_guard;
pub use close_guard::{CloseChanged, CloseGuard, CloseHold, CloseReason, PendingClose, StaleClose};
// The host's registry of published document bytes and the owner-notify
// channel; reached through `__runtime`
mod flush_registry;
mod haptics_mode;
pub use haptics_mode::HapticsMode;
mod owner_notify;
// The application lifecycle a `LifecycleHandle` reports
pub use binding::AppLifecycleState;
// Child helpers
pub use child::{Child, Children};
// Context
pub use context::{BuildContext, BuildContextExt, LifecycleContext, LifecycleContextExt};
// Notification system
pub use element::notification::{
    DragEndNotification, DragStartNotification, FocusNotification, KeepAliveNotification,
    LayoutChangedNotification, Notification, SizeChangedNotification,
};
// Values a view or a state publishes to its subtree
pub use element::provided::{Provided, ProvidedValue};
// Keys
pub use key::{GlobalKey, KeyLookup, ObjectKey, ValueKey};
// An element's owner, and the handles a state keeps
pub use owner::{
    ElementOwner, KeepAliveHandle, KeepAliveLease, RebuildHandle, RebuildReason, UnmountHook,
};
pub use reactive::{
    EventContext, EventContextError, EventError, EventOutcome, Field, FieldWriteExt, Model,
    ModelSender, ModelWriteExt, Reactive, ReadScope, ReadSignal, Signal, SignalError, SignalSender,
    SignalSlot, SignalWriteExt, Tracked, WriteTarget, Writer, WriterSource, callback, callback_ref,
    callback_with,
};
// Heterogeneous children
pub use seq::ViewSeq;
// The keyed reconciler's trace stream
pub use tree::{RECONCILE_TARGET, ReconcileEvent, ReconcileEventKind};
#[doc(hidden)]
pub use view::equal as __equal;
pub use view::{
    AnimatedView, BoxedView, ChildViews, ConfiguredView, ElementBase, ElementDepth, ErrorView,
    ErrorViewBuilder, FieldMask, FieldOf, FieldSet, Fields, FrameworkError, InheritedView,
    IntoView, Memo, Observable, ParentDataConfig, ParentDataView, ProxyView, RenderObjectContext,
    RenderObjectContextError, RenderUpdate, RenderView, RenderViewState, StatefulRenderView,
    StatefulView, StatelessView, View, ViewExt, ViewState, ViewValue,
};

// ============================================================================
// Prelude
// ============================================================================

/// The forms a widget author writes with: the view and state traits and their
/// derives, the build and lifecycle contexts, signals and event callbacks,
/// children, keys, rebuild handles, notifications and the environment scopes a
/// tree is wrapped in.
///
/// ```rust,ignore
/// use flui_view::prelude::*;
/// ```
pub mod prelude {
    // The view traits with their derives, which share the traits' names.
    pub use crate::{Observable, StatefulView, StatelessView, ViewValue};

    pub use crate::{BuildContext, BuildContextExt, LifecycleContext, LifecycleContextExt};
    // Signal writes (`set`/`update`/`set_if_changed`). Reads need no import:
    // `Signal::get` is inherent and takes the context as a `ReadScope`, so
    // `ReadScope` is not in the prelude. `ctx.scope()` still resolves on any
    // `BuildContext` without it (a supertrait's methods do); the scope it
    // returns is opaque, so that reaches nothing but a signal read.
    pub use crate::{FieldWriteExt, ModelWriteExt, SignalWriteExt};
    // The write capability an event callback receives, the handle it writes,
    // the source a widget opens it from, the outcome a callback reports, and
    // the helpers that fix a `let`-bound callback's signature (ADR-0086).
    pub use crate::{
        AnimatedView, AppLifecycleState, BoxedView, Child, Children, ConfiguredView, GlobalKey,
        InheritedView, IntoView, LayoutChangedNotification, Memo, Notification, ObjectKey,
        ParentDataConfig, ParentDataView, ProxyView, RebuildHandle, RebuildReason,
        RenderObjectContext, RenderObjectContextError, RenderView, ValueKey, View, ViewExt,
        ViewState,
        environment::{GestureArenaScope, GesturePolicy, MediaQuery, MediaQueryData, VsyncScope},
    };
    pub use crate::{
        EventContext, EventContextError, EventError, EventOutcome, Signal, WriterSource, callback,
        callback_ref, callback_with,
    };
}

pub(crate) use flui_foundation::panic::drop_contained;

/// Without `reload` the derives' and macros' `adopt_element` writes nothing.
#[cfg(not(any(flui_dev_reload, feature = "testing")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __adopt_element {
    ($element:ty) => {};
}

/// Without `reload` the derives and macros write no adopter entry.
#[cfg(not(any(flui_dev_reload, feature = "testing")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __adopter_entry {
    ($view:ty, $element:ty) => {};
}
