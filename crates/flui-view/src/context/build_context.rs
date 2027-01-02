//! BuildContext - the interface Elements provide during build.
//!
//! BuildContext is passed to Views during the build phase, providing
//! access to tree information and dependency injection.
//!
//! `Element` implements `BuildContext` directly.

use std::any::TypeId;

use flui_foundation::ElementId;

/// The seal behind [`BuildContext`]: public-in-private, so no crate outside
/// `flui-view` can name it or implement it.
pub(crate) mod sealed {
    /// Implemented only by `flui-view`'s build contexts.
    pub trait Sealed {}

    /// Proof that a call comes from inside `flui-view`: the field-granular
    /// recording method takes one, and only this crate can construct it, so
    /// the untyped [`FieldSet`](crate::view::FieldSet) entry point is
    /// uncallable from application code (the sealed-method pattern; sealing
    /// the trait alone stops implementations, not calls).
    #[derive(Clone, Copy, Debug)]
    pub struct CrateToken(());

    impl CrateToken {
        pub(crate) const fn new() -> Self {
            Self(())
        }
    }
}

/// Context provided to Views during the build phase.
///
/// `BuildContext` provides Views with:
/// - Element identity and tree position
/// - Dependency injection (InheritedView lookups)
/// - Ancestor lookups (find ancestors by type)
/// - Dirty marking for rebuilds
/// - Signal reads
///
/// Presentation capabilities (rebuild scheduling, post-frame work, focus, text
/// input, keep-alive, the render tree) live on [`LifecycleContext`], which only
/// lifecycle hooks receive.
///
/// # Important Notes
///
/// - Most methods should only be called during build
/// - `depend_on_inherited` registers a dependency (causes rebuild on change)
/// - `get_inherited` does NOT register a dependency (one-time lookup)
/// - Ancestor lookups walk the tree - use sparingly
///
/// # Example
///
/// ```no_run
/// use flui_view::{BuildContext, BuildContextExt, ErrorView, IntoView, StatelessView};
/// # use flui_view::{BoxedView, InheritedView};
/// # #[derive(Clone, PartialEq)]
/// # struct ThemeData { primary_color: u32 }
/// # #[derive(Clone)]
/// # struct MyTheme { data: ThemeData, child: BoxedView }
/// # impl InheritedView for MyTheme {
/// #     type Data = ThemeData;
/// #     fn data(&self) -> &ThemeData { &self.data }
/// #     fn child(&self) -> &BoxedView { &self.child }
/// #     fn update_should_notify(&self, old: &Self) -> bool { self.data != old.data }
/// # }
/// # struct AppConfig { name: String }
/// # #[derive(Clone)]
/// # struct MyView;
///
/// impl StatelessView for MyView {
///     fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
///         // Access inherited data (registers dependency) — `MyTheme` here
///         // is any `InheritedView` ancestor (e.g. `flui_material::Theme`).
///         let theme = ctx.depend_on::<MyTheme, _>(|t| t.data().clone());
///
///         // One-time lookup (no dependency)
///         let config = ctx.get::<AppConfig, _>(|c| c.name.clone());
///
///         // Get element info
///         let depth = ctx.depth();
///
///         // Build child
///         ErrorView::new("Hello")
///     }
/// }
/// ```
///
/// # Sealed
///
/// Only `flui-view` implements this trait (the live drain context). A
/// downstream implementation could forward the
/// untyped [`FieldSet`](crate::view::FieldSet) that
/// [`BuildContextExt::depend_on_field`] passes to
/// [`depend_on_inherited_fields`](Self::depend_on_inherited_fields) to a
/// different provider `TypeId`, registering one data type's field bits against
/// another provider; sealing keeps the typed selector the only way a field
/// dependency is recorded (ADR-0074 §5.5).
///
/// `tests/ui/build_context_is_sealed.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
///
/// Nor can application code call the untyped field-recording method: it takes
/// a token only `flui-view` can construct, so an empty or foreign
/// [`FieldSet`](crate::view::FieldSet) cannot be registered.
///
/// `tests/ui/depend_on_inherited_fields_needs_token.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
pub trait BuildContext: sealed::Sealed + flui_foundation::read_scope::ReadScope {
    // ========================================================================
    // Identity & State
    // ========================================================================

    /// Get the ElementId of the Element providing this context.
    fn element_id(&self) -> ElementId;

    /// Get the depth of this Element in the tree.
    ///
    /// Root Element has depth 0.
    fn depth(&self) -> usize;

    /// Check if this Element is currently mounted in the tree.
    ///
    /// Returns false after `unmount()` has been called.
    fn mounted(&self) -> bool;

    /// Check if we're currently in a build phase.
    ///
    /// Only valid in debug builds.
    fn is_building(&self) -> bool;

    /// The `BuildOwner`'s reactive graph (ADR-0074), for minting the signals
    /// [`BuildContextExt::signal`] creates. Uncallable outside `flui-view`: it
    /// takes a crate-private token, so a context hands out no graph and so no
    /// path to a write (ADR-0086 §2).
    ///
    /// Signal *reads* do not go through this: they take the context itself as
    /// a [`ReadScope`](flui_foundation::read_scope::ReadScope), the supertrait
    /// whose scope subscribes the building element.
    #[doc(hidden)]
    fn graph(&self, token: sealed::CrateToken) -> &crate::reactive::Reactive;

    // ========================================================================
    // Inherited Data (Dependency Injection)
    // ========================================================================

    /// Look up data from an ancestor InheritedView and register a dependency.
    ///
    /// This registers a dependency - when the InheritedView's data changes,
    /// this Element will be rebuilt and `did_change_dependencies()` called.
    ///
    /// # Callback form
    ///
    /// The closure receives a reference to the matched InheritedView as
    /// `&dyn Any` and runs synchronously while the implementation holds
    /// the necessary tree-lock — this preserves the declarative-build
    /// invariant AND avoids extending a
    /// `&self` borrow into the rest of `build()`. The typed wrapper
    /// [`BuildContextExt::depend_on`] handles `TypeId` resolution and
    /// downcast.
    ///
    /// Returns `true` if an ancestor InheritedView of that type was
    /// found and the callback was invoked; `false` otherwise.
    fn depend_on_inherited(
        &self,
        type_id: TypeId,
        callback: &mut dyn FnMut(&dyn std::any::Any),
    ) -> bool;

    /// [`depend_on_inherited`](Self::depend_on_inherited) at **field**
    /// granularity: the lookup is recorded with `fields`, and a later provider
    /// update wakes this element only if a field in them changed
    /// ([`InheritedView::changed_fields`]). With `asked`, the fields it holds
    /// when `callback` returns or unwinds are recorded too, for a read that
    /// names its fields as it goes ([`BuildContextExt::depend_on_fields`]).
    /// `FieldSet::ALL` with no `asked` is exactly `depend_on_inherited`. The
    /// set is untyped here (this method is object-safe), so it is
    /// **uncallable outside `flui-view`**: it takes a crate-private token.
    /// Application code names a field only through its typed `FieldOf`; a
    /// foreign set cannot be registered.
    ///
    /// [`InheritedView::changed_fields`]: crate::InheritedView::changed_fields
    #[doc(hidden)]
    fn depend_on_inherited_fields(
        &self,
        token: sealed::CrateToken,
        type_id: TypeId,
        fields: crate::view::FieldSet,
        asked: Option<&std::cell::Cell<crate::view::FieldSet>>,
        callback: &mut dyn FnMut(&dyn std::any::Any),
    ) -> bool;

    /// Look up data from an ancestor InheritedView WITHOUT registering a
    /// dependency.
    ///
    /// Unlike [`depend_on_inherited`], this does NOT cause rebuilds when
    /// the InheritedView changes. Use this for one-time lookups where
    /// you don't need to track changes.
    ///
    /// Same callback shape as `depend_on_inherited`.
    ///
    /// [`depend_on_inherited`]: BuildContext::depend_on_inherited
    fn get_inherited(&self, type_id: TypeId, callback: &mut dyn FnMut(&dyn std::any::Any)) -> bool;

    // ========================================================================
    // Ancestor Lookups
    // ========================================================================

    /// Get the nearest ancestor Element of a specific type.
    ///
    /// Walks up the tree until an Element with matching view type is found.
    /// This does NOT register a dependency.
    ///
    /// # Performance
    ///
    /// O(n) where n is distance to ancestor. Use sparingly.
    fn find_ancestor_element(&self, type_id: TypeId) -> Option<ElementId>;

    /// Get the nearest ancestor View of a specific type.
    ///
    /// Similar to `find_ancestor_element` but reads the View configuration
    /// itself rather than the `ElementId`.
    ///
    /// # Callback form
    ///
    /// The closure receives a reference to the matched ancestor View as
    /// `&dyn Any` and runs synchronously while the implementation holds
    /// the necessary tree-read-lock — this preserves the
    /// declarative-build invariant AND avoids
    /// extending a `&self` borrow into the rest of `build()`. The typed
    /// wrapper [`BuildContextExt::find_ancestor`] handles `TypeId`
    /// resolution and downcast.
    ///
    /// Returns `true` if an ancestor View of that type was found and the
    /// callback was invoked; `false` otherwise. The callback is invoked
    /// at most once.
    fn find_ancestor_view(
        &self,
        type_id: TypeId,
        callback: &mut dyn FnMut(&dyn std::any::Any),
    ) -> bool;

    /// Get the nearest ancestor `ViewState` of a specific type.
    ///
    /// `type_id` keys off the **State** type (`TypeId::of::<V::State>()`),
    /// not the StatefulView type, since two different StatefulViews may
    /// share a State subtype.
    ///
    /// Same callback shape as [`find_ancestor_view`]: synchronous
    /// callback while the read-lock is held, no borrow extension.
    ///
    /// [`find_ancestor_view`]: BuildContext::find_ancestor_view
    fn find_ancestor_state(
        &self,
        type_id: TypeId,
        callback: &mut dyn FnMut(&dyn std::any::Any),
    ) -> bool;

    /// Get the root-most ancestor `ViewState` of a specific type.
    ///
    /// Unlike [`find_ancestor_state`], walks **all** the way to the
    /// root and yields the **furthest** matching ancestor, not the
    /// nearest. Useful for reaching a top-level navigator/scaffold
    /// state from a deeply nested view.
    ///
    /// Same callback shape and `type_id` semantics as
    /// [`find_ancestor_state`].
    ///
    /// [`find_ancestor_state`]: BuildContext::find_ancestor_state
    fn find_root_ancestor_state(
        &self,
        type_id: TypeId,
        callback: &mut dyn FnMut(&dyn std::any::Any),
    ) -> bool;

    // ========================================================================
    // RenderObject Access
    // ========================================================================

    /// Find the nearest RenderObject.
    ///
    /// If this Element is a RenderElement, returns its RenderObject.
    /// Otherwise, walks down to find the first descendant RenderObject.
    ///
    /// # Returns
    ///
    /// The RenderObject ID if found, None otherwise.
    fn find_render_object(&self) -> Option<flui_foundation::RenderId>;

    // ========================================================================
    // Tree Traversal
    // ========================================================================

    /// Visit ancestor Elements from this Element up to root.
    ///
    /// The visitor returns `true` to continue, `false` to stop.
    fn visit_ancestor_elements(&self, visitor: &mut dyn FnMut(ElementId) -> bool);

    /// Visit child Elements of this Element.
    ///
    /// # Note
    ///
    /// Cannot be called during build - will panic in debug mode.
    fn visit_child_elements(&self, visitor: &mut dyn FnMut(ElementId));

    // ========================================================================
    // Rebuild Control
    // ========================================================================

    /// Mark this Element as needing a rebuild.
    ///
    /// The Element will be rebuilt in the next build phase.
    fn mark_needs_build(&self);

    // ========================================================================
    // Notification Dispatch
    // ========================================================================

    /// Dispatch a notification up the element tree.
    ///
    /// The notification bubbles up from this context until a
    /// NotifiableElement handles it (returns true) or the root is reached.
    ///
    /// # Arguments
    ///
    /// * `notification` - The notification to dispatch
    ///
    /// # Example
    ///
    /// ```no_run
    /// use flui_view::{BuildContext, LayoutChangedNotification};
    ///
    /// // Dispatch from inside a View's build method
    /// fn build(ctx: &dyn BuildContext) {
    ///     ctx.dispatch_notification(&LayoutChangedNotification);
    /// }
    /// ```
    fn dispatch_notification(&self, notification: &dyn crate::element::Notification);
}

/// The context a [`ViewState`](crate::ViewState) lifecycle hook receives:
/// everything [`BuildContext`] offers, plus the **presentation capabilities**.
///
/// A capability is a handle that acts on presentation state outside the
/// build/layout/paint transaction — scheduling a rebuild, queueing post-frame
/// work, attaching an IME client, moving focus, holding a lazy child alive,
/// reaching the render tree. Taken from `build` it would be re-acquired on
/// every rebuild, and firing it there would feed the frame that is still
/// running (an unbounded rebuild loop, or a mutation after `build_scope`).
///
/// So the capabilities are reachable only from
/// [`StatefulView::create_state`](crate::StatefulView::create_state),
/// [`ViewState::init_state`](crate::ViewState::init_state) and
/// [`ViewState::did_change_dependencies`](crate::ViewState::did_change_dependencies),
/// which receive `&dyn LifecycleContext`. `build` receives `&dyn BuildContext`,
/// where these methods do not exist — the rule is a type error, not a review
/// comment (ADR-0078). Acquire the handle in a hook, keep it in the state, and
/// fire it from a callback:
///
/// `tests/ui/build_context_has_no_rebuild_handle.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
///
/// The same acquisition is available from a lifecycle context:
///
/// ```
/// use flui_view::{BuildContext, LifecycleContext};
///
/// fn build_body(ctx: &dyn LifecycleContext) {
///     let _ = ctx.rebuild_handle();
/// }
/// ```
///
/// Sealed like [`BuildContext`]: only `flui-view`'s contexts implement it.
pub trait LifecycleContext: BuildContext {
    /// An owned, `'static` handle that schedules **this** element for rebuild on
    /// the next frame.
    ///
    /// Capture it in `StatefulView::create_state` (or a later lifecycle hook) and
    /// call [`RebuildHandle::schedule`](crate::RebuildHandle::schedule) from a
    /// completion callback on any thread. `schedule()` only writes to
    /// `BuildOwner`'s shared inbox and requests a frame; the rebuild itself runs
    /// on the frame thread inside `build_scope`.
    ///
    /// # Never acquire this during `build`
    ///
    /// Scheduling from `build` is an unbounded rebuild loop, and scheduling from
    /// layout or paint would rebuild the tree mid-frame. Only lifecycle hooks
    /// receive a [`LifecycleContext`], so `build` cannot reach this method.
    fn rebuild_handle(&self) -> crate::RebuildHandle;

    /// An owned, `'static`, `!Send` capability that opens a signal write
    /// (ADR-0086): `source.write(|ctx| count.set(ctx, 1))`.
    ///
    /// Keep it in the state and use it where an event reaches this widget:
    /// wrapping a recognizer callback so the user's closure receives the
    /// `&mut EventContext<'_>`, or inside a callback whose shape carries no `ctx`.
    /// It writes into this element's presentation graph; a signal minted by
    /// another presentation is refused with
    /// [`SignalError::ForeignGraph`](crate::SignalError::ForeignGraph).
    ///
    /// # Never acquire this during `build`
    ///
    /// `build` receives a [`BuildContext`], which has no such method, so a
    /// signal write in `build` has no writer to name:
    ///
    /// `tests/ui/build_context_has_no_writer_source.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
    ///
    /// The same acquisition is available from a lifecycle context:
    ///
    /// ```
    /// use flui_view::{BuildContext, LifecycleContext};
    ///
    /// fn build_body(ctx: &dyn LifecycleContext) {
    ///     let _ = ctx.writer_source();
    /// }
    /// ```
    ///
    /// A build context hands out no graph to make one from:
    ///
    /// `tests/ui/build_context_lends_no_graph.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
    ///
    /// Nor can one be made from a graph: `trybuild_ui::ui_tests` pins the
    /// private-constructor diagnostic alongside a valid lifecycle-context
    /// caller.
    ///
    /// `tests/ui/writer_source_minting_is_private.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
    ///
    /// A widget that invokes a user callback synchronously inside its own
    /// `build` can still open a write there; the run-time guard refuses it
    /// with [`SignalError::WrittenDuringBuild`](crate::SignalError::WrittenDuringBuild).
    fn writer_source(&self) -> crate::WriterSource;

    /// The UI runtime's build phase (ADR-0074 §5.2): building while any
    /// element of the runtime builds.
    ///
    /// A widget that subscribes to a controller binds the controller to this
    /// phase, so a mutator called from `build` is refused with
    /// [`MutatedDuringBuild`](flui_foundation::MutatedDuringBuild) instead of
    /// changing state its listeners can no longer write from.
    fn build_phase(&self) -> flui_foundation::BuildPhase;

    /// The binding's frame-driven async task driver, if a binding
    /// installed one.
    ///
    /// Spawn subscriptions from `create_state` / `init_state` / `did_change_dependencies`
    /// and hold the returned [`flui_scheduler::TaskToken`] in the state — dropping it cancels.
    ///
    /// `None` when the tree is not bound to a binding (a bare `ElementTree` in a
    /// unit test), reported honestly rather than by silently spawning into a
    /// driver nobody polls. Never reach for some OTHER binding's or UI runtime's
    /// `UpdateScheduler` from a widget: each `UiRuntime`, a headless host's
    /// included, owns its own — a task spawned into the wrong one would never run.
    fn async_driver(&self) -> Option<flui_scheduler::AsyncDriver>;

    /// The UI runtime's timer: [`Sleep`](flui_scheduler::Sleep) futures that resolve
    /// on the runtime's clock (the testing kit's virtual clock in a test),
    /// for a task spawned on [`async_driver`](Self::async_driver) to await.
    ///
    /// `None` exactly when [`async_driver`](Self::async_driver) is: a tree
    /// bound to no UI runtime has no clock to sleep on. Acquire it in a
    /// lifecycle hook, like the driver.
    fn timer(&self) -> Option<flui_scheduler::TimerHandle> {
        self.async_driver().map(|driver| driver.timer())
    }

    /// The binding's post-frame capability — schedule work that must observe this
    /// frame's committed layout. The callback receives [`flui_scheduler::FrameTiming`].
    ///
    /// `None` when no binding installed one. Acquire it in a lifecycle hook
    /// (`create_state` / `init_state` / `did_change_dependencies`), never in `build`/layout/paint —
    /// the same rule `rebuild_handle` follows.
    fn post_frame_handle(&self) -> Option<flui_scheduler::PostFrameHandle>;

    /// The binding's IME/text-input attach-detach capability, if a binding
    /// installed one.
    ///
    /// The presentation-owned `flui_interaction::text_input::TextInputOwner` installs a
    /// concrete weak `TextInputHandle` into its build owner during UI runtime
    /// construction. `flui-widgets`, where `EditableText` lives, can therefore
    /// attach and detach its client without naming the application layer or
    /// selecting an ambient "current" presentation.
    ///
    /// `None` when no binding installed one (a bare `ElementTree` in a unit
    /// test). Acquire it in a lifecycle hook (`create_state`, `init_state` or
    /// `did_change_dependencies`), the same rule `post_frame_handle` follows.
    fn text_input_handle(&self) -> Option<flui_interaction::text_input::TextInputHandle>;

    /// A platform capability's handle, erased: the entry point behind
    /// [`LifecycleContextExt::capability`], which is how widgets call it.
    ///
    /// # Errors
    ///
    /// [`NotRegistered`](flui_platform::UnsupportedReason::NotRegistered) on
    /// a bare owner or when the UI runtime has no provider for it; otherwise
    /// what the provider answers.
    #[doc(hidden)]
    fn capability_erased(
        &self,
        capability: std::any::TypeId,
        name: &'static str,
    ) -> Result<Box<dyn std::any::Any>, flui_platform::Unsupported>;

    /// The presentation's announcer: speaks a message through assistive
    /// technology without a visible change (ADR-0204 §4).
    ///
    /// A declarative live region is the primary way to make a change heard;
    /// announce what has no node of its own. The handle is `Send`, so a
    /// completion on another thread can announce. `None` on a bare owner (an
    /// `ElementTree` in a unit test). Acquire it in a lifecycle hook
    /// (`create_state` / `init_state` / `did_change_dependencies`), the same rule
    /// `text_input_handle` follows.
    fn announcer(&self) -> Option<flui_semantics::Announcer>;

    /// Whether this presentation's accessibility adapter says where the
    /// assistive technology's cursor is, so a widget can rely on
    /// `Semantics::on_assistive_focus_within` or fall back to input focus
    /// and hover. `Unreported` on a bare owner. Acquire it in a lifecycle
    /// hook, as `announcer`.
    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport;

    /// The presentation's haptics (ADR-0210 §10): semantic feedback and
    /// patterns, immediate or aligned with the next presented frame.
    ///
    /// Bound to this element's presentation and owner thread. Under a
    /// [`HapticsMode`](crate::HapticsMode) that switched haptics off, the
    /// handle suppresses every request; acquiring it depends on the enclosing
    /// mode, so `did_change_dependencies` runs when the mode changes and is
    /// where to re-acquire it. `None` only on a bare owner (an `ElementTree`
    /// in a unit test). Acquire it in a lifecycle hook (`create_state`, `init_state` or
    /// `did_change_dependencies`), the same rule `text_input_handle` follows.
    fn haptics(&self) -> Option<flui_interaction::haptics::HapticsHandle>;

    /// The presentation's drag-and-drop (ADR-0211): drags that start in its
    /// window, and the transfers its keyboard and assistive technology cut,
    /// copy and paste.
    ///
    /// Bound to this element's presentation and owner thread, and held weakly.
    /// `None` only on a bare owner (an `ElementTree` in a unit test). Acquire it
    /// in a lifecycle hook (`create_state` / `init_state` / `did_change_dependencies`), the same
    /// rule `haptics` follows.
    fn drag_and_drop(&self) -> Option<flui_interaction::drag::DragAndDrop>;

    /// The presentation's external-texture registry: register a texture,
    /// feed it frames from any thread, and draw it with a `Texture` widget.
    ///
    /// Acquire it in `init_state`/`did_change_dependencies`. `None` on a
    /// bare owner with no presentation behind it.
    fn texture_registry(&self) -> Option<flui_layer::TextureRegistry>;

    /// The presentation's close guard: hold the window's close while work
    /// that must not be lost finishes.
    ///
    /// `None` on a bare owner in a unit test, and until a host installs a
    /// guard. Acquire it in a lifecycle hook (`create_state`, `init_state` or
    /// `did_change_dependencies`), the same rule `text_input_handle` follows.
    fn close_guard(&self) -> Option<crate::CloseGuard> {
        None
    }

    /// The URL-owner slot of the presentation this element is mounted in
    /// (ADR-0330 §5), which the outermost `Router` registers into from
    /// `create_state`. `None` on a bare owner. Runtime wiring for the
    /// router, not widget surface.
    #[doc(hidden)]
    fn url_owner(&self) -> Option<crate::__runtime::UrlOwnerSlot> {
        None
    }

    /// The host's flush registry, which a
    /// [`Persisted`](crate::persist::Persisted) document publishes into.
    /// Uncallable outside `flui-view`: it takes a crate-private token, so
    /// the registry is not part of the widget surface.
    #[doc(hidden)]
    fn flush_registry_in_crate(
        &self,
        token: sealed::CrateToken,
    ) -> Option<crate::flush_registry::FlushRegistry> {
        let _ = token;
        None
    }

    /// The UI runtime's fresh-hit-test capability, if a binding installed an
    /// interaction lane.
    ///
    /// Answers "what is under this global position **right now**" — which is
    /// not a question pointer dispatch can answer. Dispatch resolves a
    /// hit-test path once, at `PointerDown`, and replays that cached route for
    /// every later `Move`/`Up`, so a gesture that moves over something new
    /// never learns about it. `DragTarget` discovery is the case that needs
    /// this: the reference re-tests at the pointer's *current* position on
    /// every move, deliberately independent of where the drag went down.
    ///
    /// The snapshot returned is owned and immediately stale — the ids in it
    /// name render objects that a later frame may have moved or dropped.
    /// Dispatch from it synchronously; do not store it.
    ///
    /// `None` when no binding installed an interaction lane (a bare
    /// `ElementTree` in a unit test). Acquire it in a lifecycle hook
    /// (`create_state` / `init_state` / `did_change_dependencies`), never in
    /// `build`/layout/paint. Mid-frame the answer
    /// would describe a tree the asking phase is still mutating.
    fn hit_test_handle(&self) -> Option<flui_interaction::pointer::HitTestHandle>;

    /// Take a keep-alive hold on the lazy sliver child this element lives
    /// inside, so it survives scrolling out of the cache band.
    ///
    /// Always issued, **including when this element is not currently inside a
    /// lazy sliver**. The hold names its holder, not a child; the child is
    /// resolved when eviction asks. So a lease taken outside a list simply
    /// holds nothing, and starts holding if the element is later grafted into
    /// one — which a `GlobalKey` state moved into a list does. Refusing here
    /// instead would make that refusal permanent: `init_state` is the only
    /// guaranteed acquisition point, `activate` and `did_update_view` receive
    /// no context, and acquiring from `build` is forbidden.
    ///
    /// The returned [`KeepAliveLease`](crate::owner::KeepAliveLease) releases
    /// the hold when it drops, so keeping the child alive is exactly "keep the
    /// lease in your `ViewState`". Several descendants may each hold
    /// independently; the child survives while any of them does.
    ///
    /// Acquire it in a lifecycle hook (`create_state`, `init_state` or
    /// `did_change_dependencies`), never inside `build`, `perform_layout` or
    /// `paint` — the same rule `post_frame_handle` and `text_input_handle`
    /// follow. A hold taken during a frame phase would be re-taken on every
    /// rebuild.
    fn keep_alive_lease(&self) -> crate::owner::KeepAliveLease;

    /// A retained capability to take keep-alive holds later.
    ///
    /// [`Self::keep_alive_lease`] takes one hold now, which serves an item
    /// that is keep-worthy from the start. This serves the case it cannot: a
    /// state that becomes keep-worthy *after* `init_state` — an editor that
    /// becomes dirty, a video that starts playing — or one that releases a
    /// hold and later needs another. There is no second lifecycle hook to ask
    /// from, so the capability is acquired once and the holds are taken from
    /// it whenever the answer changes. Same shape, and same reason, as
    /// [`rebuild_handle`](Self::rebuild_handle).
    ///
    /// Acquire it in `create_state` / `init_state` / `did_change_dependencies`, never inside a
    /// frame phase.
    fn keep_alive_handle(&self) -> crate::owner::KeepAliveHandle;

    /// Run `hook` once when this element leaves the tree for good: right
    /// after its state's `dispose`, in the order hooks were registered, at a
    /// removal, a subtree eviction or a tree torn down at exit or session
    /// end. A `GlobalKey` move is not an unmount and runs nothing.
    ///
    /// It is for a value the state opens whose clones may outlive the state,
    /// so the value can drop what only the mounted state may keep (its
    /// listeners, a queued delivery) without the state remembering to do it.
    ///
    /// Each hook runs contained: a panic does not keep the next hook or the
    /// rest of the teardown from running, and is recorded as the element's
    /// `dispose` failure. A hook registered while hooks run is refused (a
    /// debug assertion). Dropping the returned [`UnmountHook`](crate::UnmountHook)
    /// unregisters the hook without running it.
    fn on_unmount(&self, hook: Box<dyn FnOnce()>) -> crate::UnmountHook;

    /// Presentation-local lifecycle observation. Acquire in `init_state` or
    /// `did_change_dependencies`, never in build/layout/paint. Bare owners
    /// without a presentation source return `None`.
    fn lifecycle_handle(&self) -> Option<crate::LifecycleHandle> {
        None
    }

    /// The window this element is presented in: read its state, ask it to
    /// change, observe it (ADR-0237). Acquire it in `init_state` or
    /// `did_change_dependencies`, never in build/layout/paint: commands are
    /// queued for the owner's next turn, and `build` receives a
    /// [`BuildContext`], which has no such method:
    ///
    /// `tests/ui/build_context_has_no_window.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
    ///
    /// The same acquisition is available from a lifecycle context:
    ///
    /// ```
    /// use flui_view::{BuildContext, LifecycleContext};
    ///
    /// fn build_body(ctx: &dyn LifecycleContext) {
    ///     let _ = ctx.window();
    /// }
    /// ```
    ///
    /// `None` for a bare owner, or a presentation that has no window.
    fn window(&self) -> Option<crate::WindowHandle> {
        None
    }

    /// The capability to open windows beyond this one, each in a UI runtime
    /// of its own and owned by the [`OpenWindow`](crate::OpenWindow) its open
    /// returns (ADR-0446). Acquire it in a lifecycle hook (`create_state`,
    /// `init_state` or `did_change_dependencies`) and move it into the
    /// callback that opens a window; `build` receives a [`BuildContext`],
    /// which has no such method.
    ///
    /// `None` for a bare owner, and on a host that opens no second window.
    fn windows(&self) -> Option<crate::Windows> {
        None
    }

    /// This element tree's exact focus manager.
    ///
    /// A build owner always has one focus tree, so this capability is
    /// non-optional. Acquire and retain it from `ViewState::init_state` or
    /// `did_change_dependencies`; use the retained `Rc` from later input or
    /// lifecycle callbacks.
    ///
    /// # Never acquire this during `build`
    ///
    /// Imperative focus changes can synchronously notify listeners and schedule
    /// rebuilds. Acquiring the manager from `build`, layout or paint
    /// makes that side effect part of a frame phase and can create
    /// re-entrant or unbounded frame work.
    fn focus_manager(&self) -> std::rc::Rc<flui_interaction::focus::FocusManager>;

    /// The tap regions of the presentation's gesture binding (ADR-0424 §2).
    ///
    /// A build owner always has one registry, so this capability is non-optional: a
    /// presentation's owner holds its binding's, a detached owner one of its own that no
    /// binding reads. A region registers in it once, from `StatefulView::create_state`, and
    /// holds the registration for its life.
    fn tap_regions(&self) -> std::rc::Rc<flui_interaction::pointer::TapRegionRegistry>;

    /// The render tree this element is mounted in.
    ///
    /// [`find_render_object`](BuildContext::find_render_object) hands out a `RenderId`, and
    /// a `RenderId` alone answers nothing: geometry lives in the
    /// [`PipelineOwner`](flui_rendering::pipeline::PipelineOwner) that owns the
    /// node. Render objects here are arena nodes, not objects a caller can
    /// hold, so this is the reference through which size and transforms
    /// are queried.
    ///
    /// The returned [`PipelineCell`](flui_rendering::pipeline::PipelineCell) is an
    /// owner-local, closure-scoped handle to the whole render tree's owner
    /// (`!Send + !Sync`, shallow-shares the same underlying `PipelineOwner` on
    /// `clone`): `with`/`with_mut` run a closure against it, and `with_mut`
    /// panics if called while any `with`/`with_mut` borrow from the same cell
    /// is already live on the call stack (see `PipelineCell`'s own docs for the
    /// full reentrancy contract).
    ///
    /// # This IS a frame capability
    ///
    /// Acquire it in `ViewState::init_state`/`did_change_dependencies`, store
    /// it, and use it later from a callback — never from `build`/`layout`/
    /// `paint`. The hazard isn't the acquisition itself (a bare handle is inert) —
    /// it's that a `build`/`layout`/`paint` body calling `.with_mut()`
    /// synchronously on it would reenter the pipeline mid-transaction, which
    /// `PipelineCell::with_mut`'s own reentrancy guard turns into an
    /// immediate panic rather than a silent, ill-timed mid-build mutation.
    /// What this method is *for* is the opposite direction: code outside the
    /// tree (a routing observer, a `HeroController`) holding an owned handle
    /// so it can resolve a `RenderId` to geometry from a post-frame callback,
    /// after layout commits — not a synchronous read mid-build.
    ///
    /// `None` before the element is mounted under a pipeline owner.
    fn pipeline_owner(&self) -> Option<flui_rendering::pipeline::PipelineCell>;
}

/// Platform capabilities through the seam (ADR-0152): `ctx.capability::<C>()`.
///
/// A blanket extension of [`LifecycleContext`], so it exists only where a
/// lifecycle hook runs. A build context has no such method:
///
/// `tests/ui/build_context_reaches_no_capability.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
pub trait LifecycleContextExt: LifecycleContext {
    /// The handle of capability `C`, made by this UI runtime's provider for
    /// this widget's presentation.
    ///
    /// Acquire it in `create_state`, `init_state` or `did_change_dependencies` and keep it in
    /// the state; the provider runs on every acquisition, and a handle that
    /// holds an operating-system subscription ends it when its last clone
    /// drops.
    ///
    /// # Errors
    ///
    /// [`Unsupported`](flui_platform::Unsupported) naming `C`:
    /// [`NotRegistered`](flui_platform::UnsupportedReason::NotRegistered)
    /// when nothing provides it, otherwise what the provider answers.
    fn capability<C: flui_platform::capability::Capability>(
        &self,
    ) -> Result<C::Handle, flui_platform::Unsupported> {
        let handle = self.capability_erased(std::any::TypeId::of::<C>(), C::NAME)?;
        let handle: Box<C::Handle> = handle
            .downcast::<C::Handle>()
            .expect("BUG: the registry keys a provider by the capability whose handle it makes");
        Ok(*handle)
    }
}

impl<T: LifecycleContext + ?Sized> LifecycleContextExt for T {}

/// Extension trait for typed InheritedView lookups.
pub trait BuildContextExt: BuildContext {
    /// Create a signal owned by **this element** (ADR-0074): released when the
    /// element unmounts. Call it from `StatefulView::create_state` (or
    /// `init_state`) and hold the `Copy` handle in the state;
    /// read it in `build` with `Signal::get`/`with`.
    ///
    /// # Panics
    ///
    /// If called while this element's `build` is running
    /// (`SignalError::CreatedDuringBuild`): a slot per rebuild is a leak.
    #[must_use]
    fn signal<T: 'static>(&self, value: T) -> crate::reactive::Signal<T> {
        self.graph(sealed::CrateToken::new())
            .signal_owned_by(self.element_id(), value)
    }

    /// Create a model owned by **this element** (ADR-0549 §2): one source whose
    /// fields are its bits, released when the element unmounts. Call it from
    /// `StatefulView::create_state` (or `init_state`) and hold the `Copy`
    /// handle in the state; read a field in `build` with `Field::get`, or
    /// several with `Model::read`.
    ///
    /// # Panics
    ///
    /// As [`signal`](Self::signal).
    #[must_use]
    fn model<M: crate::Observable>(&self, value: M) -> crate::Model<M> {
        self.graph(sealed::CrateToken::new())
            .model_owned_by(self.element_id(), value)
    }

    /// Create a value worked out from signals, model fields and other computed
    /// values, owned by **this element** (ADR-0640). It is worked out when it is
    /// read and again only after one of those it read changed, and its readers
    /// are rebuilt only when the result differs by `PartialEq`. Call it from
    /// `StatefulView::create_state` (or `init_state`) and hold the `Copy`
    /// handle in the state.
    ///
    /// ```rust,ignore
    /// let can_save = ctx.computed(move |s| !name.with(s, String::is_empty) && age.get(s) >= 18);
    /// ```
    ///
    /// The closure reads what the handles it captures hold, through its
    /// argument. It writes nothing, and anything else that changes without a
    /// signal (a cell, the clock) is not noticed.
    ///
    /// # Panics
    ///
    /// As [`signal`](Self::signal).
    #[must_use]
    fn computed<T: PartialEq + 'static>(
        &self,
        compute: impl Fn(&crate::ComputeScope<'_>) -> T + 'static,
    ) -> crate::ReadSignal<T> {
        self.graph(sealed::CrateToken::new())
            .computed_owned_by(self.element_id(), compute)
    }

    /// Create the selection of one key among many, owned by **this element**
    /// (ADR-0640 §4). A row asks `selected.is(ctx, &its_key)` in `build` and a
    /// callback calls `selected.select(ctx, key)`: the rows whose answer did not
    /// change are almost all left alone, however many there are. Call it from
    /// `StatefulView::create_state` (or `init_state`).
    ///
    /// # Panics
    ///
    /// As [`signal`](Self::signal).
    #[must_use]
    fn selected_key<K: std::hash::Hash + Eq + 'static>(
        &self,
        selected: Option<K>,
    ) -> crate::SelectedKey<K> {
        self.graph(sealed::CrateToken::new())
            .selected_key_owned_by(self.element_id(), selected)
    }

    /// [`depend_on`](Self::depend_on) at **field** granularity: `f` receives the
    /// one field `field` names, and the element depends on that field alone:
    /// `field` is one of the `FIELD_*` constants an [`Observable`](crate::Observable) data type
    /// derives. Changing `Theme.text_scale` then no longer rebuilds a
    /// `ThemeData::FIELD_COLOR_SCHEME` reader. No field is read without naming
    /// it: `f` is handed the field and nothing else.
    ///
    /// ```rust,ignore
    /// let size = ctx.depend_on_field::<MediaQuery, _, _>(MediaQueryData::FIELD_SIZE, |size| *size);
    /// ```
    ///
    /// The field is typed by the provider's data (`FieldOf<T::Data, F>`). This
    /// compiles:
    ///
    /// ```no_run
    /// use flui_view::{BoxedView, BuildContext, BuildContextExt, InheritedView, Observable};
    ///
    /// #[derive(Clone, PartialEq, Observable)]
    /// struct SizeData { size: u32 }
    /// #[derive(Clone, PartialEq, Observable)]
    /// struct ThemeData { color: u32 }
    ///
    /// #[derive(Clone)]
    /// struct SizeProvider { data: SizeData, child: BoxedView }
    /// impl InheritedView for SizeProvider {
    ///     type Data = SizeData;
    ///     fn data(&self) -> &SizeData { &self.data }
    ///     fn child(&self) -> &BoxedView { &self.child }
    ///     fn update_should_notify(&self, old: &Self) -> bool { self.data != old.data }
    /// }
    ///
    /// fn read(ctx: &dyn BuildContext) -> Option<u32> {
    ///     ctx.depend_on_field::<SizeProvider, _, _>(SizeData::FIELD_SIZE, |size| *size)
    /// }
    /// ```
    ///
    /// and the same code with a field of another data type does not:
    ///
    /// `tests/ui/depend_on_field_takes_its_own_providers_field.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
    fn depend_on_field<P: crate::InheritedView, F: 'static, R>(
        &self,
        field: &'static crate::view::FieldOf<P::Data, F>,
        f: impl FnOnce(&F) -> R,
    ) -> Option<R> {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0549 §3: the field is typed by the provider's data, which the signature checks"
        )]
        let fields = field.mask().erase();
        depend_on_set::<P, R, _>(self, fields, |provider| f(field.of(provider.data())))
    }

    /// [`depend_on`](Self::depend_on) for a value made of several fields:
    /// the provider is resolved once, and `f` reaches each field through
    /// [`Fields::get`](crate::Fields::get), which notes it. The element depends
    /// on the fields `f` asked for, recorded when `f` returns or unwinds, and on
    /// the lookup itself: a closure that asks for no field is woken by no
    /// field's change and by every change of what the lookup finds.
    ///
    /// ```rust,ignore
    /// let padding = ctx.depend_on_fields::<MediaQuery, _>(|data| {
    ///     *data.get(MediaQueryData::FIELD_VIEW_PADDING) + *data.get(MediaQueryData::FIELD_VIEW_INSETS)
    /// });
    /// ```
    fn depend_on_fields<P: crate::InheritedView, R>(
        &self,
        f: impl FnOnce(&crate::view::Fields<'_, P::Data>) -> R,
    ) -> Option<R> {
        let asked = std::cell::Cell::new(crate::view::FieldSet::NONE);
        let mut result: Option<R> = None;
        let mut once = Some(f);
        self.depend_on_inherited_fields(
            sealed::CrateToken::new(),
            TypeId::of::<P>(),
            crate::view::FieldSet::NONE,
            Some(&asked),
            &mut |any| {
                if let (Some(provider), Some(call)) = (any.downcast_ref::<P>(), once.take()) {
                    result = Some(read_fields(provider.data(), &asked, call));
                }
            },
        );
        result
    }

    /// Look up data from an ancestor InheritedView (with dependency).
    ///
    /// Typed callback wrapper over [`BuildContext::depend_on_inherited`].
    /// The closure receives `&T` (the InheritedView) and returns any
    /// derived value `R` — typically a cloned `Data` field. Registers
    /// a dependency: when the InheritedView's data changes, this
    /// Element rebuilds.
    /// A missed lookup also records dependence on ancestry: reactivation after
    /// reparenting refreshes lifecycle dependencies before the next build.
    ///
    /// Callback form chosen over `Option<&T>` to preserve the
    /// declarative-build invariant and avoid
    /// extending the inherited-data borrow across the rest of
    /// `build()`.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use flui_view::{BuildContext, BuildContextExt};
    /// # use flui_view::{BoxedView, InheritedView};
    /// # #[derive(Clone, PartialEq)]
    /// # struct ThemeData { primary_color: u32 }
    /// # #[derive(Clone)]
    /// # struct MyTheme { data: ThemeData, child: BoxedView }
    /// # impl InheritedView for MyTheme {
    /// #     type Data = ThemeData;
    /// #     fn data(&self) -> &ThemeData { &self.data }
    /// #     fn child(&self) -> &BoxedView { &self.child }
    /// #     fn update_should_notify(&self, old: &Self) -> bool { self.data != old.data }
    /// # }
    /// # fn build(ctx: &dyn BuildContext) {
    /// // Clone the entire data — `MyTheme` here is any `InheritedView`
    /// // ancestor (e.g. `flui_material::Theme`):
    /// let theme: Option<ThemeData> = ctx.depend_on::<MyTheme, _>(|t| t.data().clone());
    /// // Or extract a single field:
    /// let color: Option<u32> = ctx.depend_on::<MyTheme, _>(|t| t.data().primary_color);
    /// # }
    /// ```
    fn depend_on<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        // One path: the whole-provider dependency is the ALL set.
        depend_on_set::<T, R, _>(self, crate::view::FieldSet::ALL, f)
    }

    /// Look up data from an ancestor InheritedView (without dependency).
    ///
    /// Typed callback wrapper over [`BuildContext::get_inherited`]. Does
    /// NOT register a dependency — use for one-time lookups.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use flui_view::{BuildContext, BuildContextExt};
    /// # struct AppConfig { name: String }
    /// # fn build(ctx: &dyn BuildContext) {
    /// let config_name: Option<String> = ctx.get::<AppConfig, _>(|c| c.name.clone());
    /// # }
    /// ```
    fn get<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let mut result: Option<R> = None;
        let mut once = Some(f);
        self.get_inherited(TypeId::of::<T>(), &mut |any| {
            if let (Some(typed), Some(call)) = (any.downcast_ref::<T>(), once.take()) {
                result = Some(call(typed));
            }
        });
        result
    }

    /// Find the nearest ancestor View of type `V` and apply `f` to it.
    ///
    /// Typed callback wrapper over [`BuildContext::find_ancestor_view`].
    /// The closure receives `&V` and returns any derived value `R` —
    /// typically a cloned field. Does NOT register a dependency
    /// (ancestor lookups are read-only walks; only `depend_on` records
    /// dependents).
    ///
    /// Callback form chosen over `Option<&V>` to preserve the
    /// declarative-build invariant and avoid
    /// extending the ancestor-view borrow across the rest of `build()`.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use flui_view::{BuildContext, BuildContextExt};
    /// # struct Scaffold { title: String }
    /// # fn build(ctx: &dyn BuildContext) {
    /// let title: Option<String> =
    ///     ctx.find_ancestor::<Scaffold, _>(|s| s.title.clone());
    /// # }
    /// ```
    fn find_ancestor<V: 'static, R>(&self, f: impl FnOnce(&V) -> R) -> Option<R> {
        let mut result: Option<R> = None;
        let mut once = Some(f);
        self.find_ancestor_view(TypeId::of::<V>(), &mut |any| {
            if let (Some(typed), Some(call)) = (any.downcast_ref::<V>(), once.take()) {
                result = Some(call(typed));
            }
        });
        result
    }

    /// Find the nearest ancestor `ViewState` of type `S` and apply `f`.
    ///
    /// Typed callback wrapper over [`BuildContext::find_ancestor_state`].
    /// `S` is the State type itself (e.g. `MyCounterState`), not the
    /// owning StatefulView; the lookup keys off the State runtime type.
    ///
    /// Same callback contract as [`find_ancestor`]: synchronous run, no
    /// borrow extension. Does NOT register a dependency.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use flui_view::{BuildContext, BuildContextExt};
    /// # struct CounterState { count: i32 }
    /// # fn build(ctx: &dyn BuildContext) {
    /// let count: Option<i32> =
    ///     ctx.find_state::<CounterState, _>(|s| s.count);
    /// # }
    /// ```
    ///
    /// [`find_ancestor`]: BuildContextExt::find_ancestor
    fn find_state<S: 'static, R>(&self, f: impl FnOnce(&S) -> R) -> Option<R> {
        let mut result: Option<R> = None;
        let mut once = Some(f);
        self.find_ancestor_state(TypeId::of::<S>(), &mut |any| {
            if let (Some(typed), Some(call)) = (any.downcast_ref::<S>(), once.take()) {
                result = Some(call(typed));
            }
        });
        result
    }

    /// Find the **root-most** ancestor `ViewState` of type `S` and apply `f`.
    ///
    /// Unlike [`find_state`], walks all the way to the root of the
    /// element tree and invokes the callback on the **furthest**
    /// matching State, not the nearest. Useful for reaching a top-level
    /// navigator/scaffold from a deeply nested view.
    ///
    /// Same callback contract as [`find_state`]: synchronous run, no
    /// borrow extension. Does NOT register a dependency.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use flui_view::{BuildContext, BuildContextExt};
    /// # struct NavigatorState { current_route: String }
    /// # fn build(ctx: &dyn BuildContext) {
    /// let navigator_route: Option<String> =
    ///     ctx.find_root_state::<NavigatorState, _>(|s| s.current_route.clone());
    /// # }
    /// ```
    ///
    /// [`find_state`]: BuildContextExt::find_state
    fn find_root_state<S: 'static, R>(&self, f: impl FnOnce(&S) -> R) -> Option<R> {
        let mut result: Option<R> = None;
        let mut once = Some(f);
        self.find_root_ancestor_state(TypeId::of::<S>(), &mut |any| {
            if let (Some(typed), Some(call)) = (any.downcast_ref::<S>(), once.take()) {
                result = Some(call(typed));
            }
        });
        result
    }
}

/// The one recording path behind [`BuildContextExt::depend_on`] and
/// [`BuildContextExt::depend_on_field`]: look up `T`, record the dependency
/// with `set`, and call `f`. Crate-private on purpose: an untyped set must
/// not reach a provider from application code, or a field of another data
/// type could be registered (the typed `depend_on_field` and
/// `depend_on_fields` are the only public field-granular entries).
fn depend_on_set<T: 'static, R, C: BuildContext + ?Sized>(
    ctx: &C,
    set: crate::view::FieldSet,
    f: impl FnOnce(&T) -> R,
) -> Option<R> {
    let mut result: Option<R> = None;
    let mut once = Some(f);
    ctx.depend_on_inherited_fields(
        sealed::CrateToken::new(),
        TypeId::of::<T>(),
        set,
        None,
        &mut |any| {
            if let (Some(typed), Some(call)) = (any.downcast_ref::<T>(), once.take()) {
                result = Some(call(typed));
            }
        },
    );
    result
}

/// Runs `f` over the fields of `data`, and copies the fields it asked for into `asked` when it
/// returns or unwinds, so a lookup whose closure panicked is recorded with what it read so far
/// (ADR-0549 §4).
pub(crate) fn read_fields<D: 'static, R>(
    data: &D,
    asked: &std::cell::Cell<crate::view::FieldSet>,
    f: impl FnOnce(&crate::view::Fields<'_, D>) -> R,
) -> R {
    struct Note<'a, 'v, D: 'static> {
        fields: &'a crate::view::Fields<'v, D>,
        asked: &'a std::cell::Cell<crate::view::FieldSet>,
    }
    impl<D: 'static> Drop for Note<'_, '_, D> {
        fn drop(&mut self) {
            self.asked.set(self.fields.asked());
        }
    }
    let fields = crate::view::Fields::new(data);
    let _note = Note {
        fields: &fields,
        asked,
    };
    f(&fields)
}

impl<C: BuildContext + ?Sized> BuildContextExt for C {}

#[cfg(test)]
mod tests {
    use super::*;

    // Check that both context traits are object-safe
    fn _assert_object_safe(_: &dyn BuildContext) {}
    fn _assert_lifecycle_object_safe(_: &dyn LifecycleContext) {}
}
