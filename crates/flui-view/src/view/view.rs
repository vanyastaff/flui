//! Base View trait - immutable UI configuration.
//!
//! Views are the declarative description of UI. They are:
//! - **Immutable**: Created fresh each build cycle
//! - **Short-lived**: Exist only for diffing, then dropped
//! - **Composable**: Build trees of nested Views

use std::any::{Any, TypeId};

use flui_foundation::panic::FirstPanic;
use flui_rendering::lazy::LazySlot;

use crate::seq::TuplePlace;

/// An element's depth in the element tree (root = 0), as stamped by
/// [`ElementTree`](crate::tree::ElementTree).
///
/// Only `flui-view` can construct one, so [`ElementBase::set_depth`] is
/// implementable anywhere but callable only by the tree: an element's
/// [`ElementBase::depth`] cannot drift from its node's
/// [`ElementNode::depth`](crate::tree::ElementNode::depth).
/// `trybuild_ui::ui_tests` pins private minting and raw-integer stamping
/// diagnostics alongside a caller that forwards an existing opaque depth.
///
/// `tests/ui/element_depth_minting_is_private.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
///
/// `tests/ui/element_depth_rejects_raw_stamping.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElementDepth(usize);

impl ElementDepth {
    /// Wrap a depth; the tree is the only caller.
    #[inline]
    pub(crate) const fn new(depth: usize) -> Self {
        Self(depth)
    }

    /// The depth as a plain count of ancestors.
    #[inline]
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Base trait for all Views.
///
/// A View is an immutable configuration for a piece of UI. Views are created
/// during the build phase and compared against previous Views to determine
/// what needs to change. Unlike Elements, Views are short-lived and recreated
/// each build cycle.
///
/// # Type Parameter
///
/// Each View type has an associated `Element` type that manages its lifecycle.
/// This association is determined at compile time, avoiding runtime type
/// checks.
///
/// # Destruction
///
/// The view of a removed element is destroyed after the frame that removed it, and one that
/// other elements share later still. A value it holds whose release has to be on time belongs in
/// the state, which drops with the removal, or in `did_unmount_render_object` (ADR-0541).
///
/// # Downcasting
///
/// `Any` is a supertrait, so a `&dyn View` upcasts to `&dyn Any` and
/// downcasts from there (`let any: &dyn Any = view;`, then
/// `any.downcast_ref::<V>()`); an `Rc<dyn View>` or `Box<dyn View>` upcasts the
/// same way to `Rc<dyn Any>` or `Box<dyn Any>`. Upcast the trait object
/// itself: `type_id()` called on a `&&dyn View` or a `&BoxedView` names the
/// reference or the wrapper, not the view inside.
///
/// # Example
///
/// ```rust
/// use flui_view::{BuildContext, IntoView, StatelessView};
/// # #[derive(Clone, flui_view::StatelessView)]
/// # struct Text(String);
/// # impl Text { fn new(text: impl Into<String>) -> Self { Self(text.into()) } }
/// # impl flui_view::StatelessView for Text {
/// #     fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
/// #         flui_view::ErrorView::new(self.0.clone())
/// #     }
/// # }
///
/// #[derive(Clone, StatelessView)]
/// struct Greeting {
///     name: String,
/// }
///
/// impl StatelessView for Greeting {
///     fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
///         Text::new(format!("Hello, {}!", self.name))
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a FLUI view",
    label = "not a `View`",
    note = "a view is normally declared with `#[derive(Clone, StatelessView)]` plus `impl StatelessView for {Self}` (or the `StatefulView` / `InheritedView` equivalents), which generates this impl",
    note = "implement `View` by hand only for a render-object-backed view"
)]
pub trait View: Any + 'static {
    /// Create a new Element for this View.
    ///
    /// Called once when this View first appears in the tree.
    /// The Element manages the View's lifecycle and holds any mutable state.
    ///
    /// # Returns
    ///
    /// A boxed Element that will manage this View's lifecycle.
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind;

    /// Adopt the element an earlier image of the application built for this view type
    /// (ADR-0394 §2). The derives and the `impl_*_view!` macros write it beside
    /// [`Self::create_element`] as [`crate::reload::adopt`] of the element they mount; the
    /// default hands the element back as [`Adoption::NotThis`](crate::reload::Adoption::NotThis).
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    fn adopt_element(&self, element: crate::element::ElementKind) -> crate::reload::Adoption {
        crate::reload::Adoption::NotThis(element)
    }

    /// An address inside the code monomorphized for this view type, in the image that compiled
    /// it (ADR-0394 §2): whether the view adopts into the current image is whether that image's
    /// code this is.
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    fn code_address(&self) -> crate::dev_reload::CodeAddress {
        crate::dev_reload::CodeAddress::of::<Self>()
    }

    /// Get the type ID of this View for runtime type checking.
    ///
    /// Used by the framework to determine if two Views are of the same type.
    fn view_type_id(&self) -> TypeId {
        TypeId::of::<Self>()
    }

    /// Check if this View can update an existing Element.
    ///
    /// Returns `true` if the Element created by `old` can be updated with
    /// `self`. Two Views can update each other only when they share the
    /// same concrete type **and** the same `Key` — where "same `Key`"
    /// means both Views are keyless, or both carry keys that compare
    /// equal via [`ViewKey::key_eq`](flui_foundation::ViewKey::key_eq).
    ///
    /// The key check is what makes keyed child reconciliation work: a
    /// keyed widget moved to a new slot must NOT be absorbed by whatever
    /// same-type sibling happens to land in its old position. It also
    /// means a `UniqueKey` never matches (each instance is distinct), so
    /// it always forces a fresh element.
    ///
    /// # Arguments
    ///
    /// * `old` - The previous View that created the Element
    ///
    /// # Returns
    ///
    /// `true` if the Element can be updated, `false` if it must be replaced.
    fn can_update(&self, old: &dyn View) -> bool {
        if self.view_type_id() != old.view_type_id() {
            return false;
        }
        match (self.key(), old.key()) {
            // Both keyless — same-type is enough.
            (None, None) => true,
            // Both keyed — must compare equal.
            (Some(new_key), Some(old_key)) => new_key.key_eq(old_key),
            // One keyed, one keyless — never updatable.
            _ => false,
        }
    }

    /// Typed memoization short-circuit.
    ///
    /// Returns `true` if a same-type, same-position rebuild can be **skipped**
    /// because `self` is interchangeable with `prev` — i.e. both views would
    /// produce identical output if built.
    ///
    /// # Default
    ///
    /// `false`: the offered view is taken and built. Skipping a rebuild whose
    /// output would have differed shows stale content, so a view type skips
    /// only where it states that two of its values are interchangeable.
    ///
    /// # Opting in
    ///
    /// A view type that derives `StatelessView` or `StatefulView` gets this
    /// method from the derive: the type's own `PartialEq` where it has one
    /// (ADR-0412), and else its fields compared one by one, each through
    /// [`crate::ViewValue`] (ADR-0448). A field nothing
    /// can compare (a callback, a shared cell, a child view) takes the
    /// rebuild. That comparison has to see everything `build` reads. A
    /// `PartialEq` that leaves a field out, or a field that is a cell the
    /// view shares (`Rc<RefCell<_>>`, `Rc<Cell<_>>`), compares equal over a
    /// change and the view is not built again: such a type is marked
    /// `#[view(always_rebuild)]`, which keeps this default, or reads the value
    /// through a signal. A view that implements `View` by hand overrides the
    /// method, and [`crate::Memo<V>`] wraps a `PartialEq` view whose type the
    /// caller does not own. `View` itself carries no `PartialEq` bound (the
    /// Druid trap).
    ///
    /// An element that skips still takes the equal view it was offered, so a
    /// later build of its own reads the latest one.
    ///
    /// # Opposite polarity to `can_update`
    ///
    /// [`View::can_update`] is the *type + key matchability* gate:
    /// can this element be *reused at all*? `should_skip_rebuild` is a
    /// *content equality* short-circuit: given that the element **is**
    /// being reused, can the rebuild be skipped? Do **not** merge them —
    /// they answer different questions and operate at different points in
    /// the dispatch pipeline.
    ///
    /// # Object-safety
    ///
    /// The `where Self: Sized` bound excludes this method from the `dyn View`
    /// vtable, keeping `View` object-safe.
    fn should_skip_rebuild(&self, prev: &Self) -> bool
    where
        Self: Sized,
    {
        let _ = prev;
        false
    }

    /// What keeps a view of this type from being compared with the one its element holds, so
    /// that [`should_skip_rebuild`](Self::should_skip_rebuild) never skips. A measurement of the
    /// builds names it beside the view.
    ///
    /// `None` for a view that compares, and otherwise one of:
    ///
    /// - the name of the first field whose type is no [`ViewValue`](crate::ViewValue);
    /// - `enum` for an enum without `PartialEq`;
    /// - `always_rebuild` for a type that declines by that attribute;
    /// - `hand_written` for a view that implements `View` by hand, by default: one that
    ///   overrides `should_skip_rebuild` overrides this too.
    ///
    /// `#[derive(StatelessView)]` and `#[derive(StatefulView)]` write it. It is `None` for every
    /// view in a build of the program that keeps no
    /// [creation sites](flui_foundation::CreationSite::KEPT).
    fn uncompared(&self) -> Option<&'static str> {
        flui_foundation::CreationSite::KEPT.then_some("hand_written")
    }

    /// The key this view is matched by, if it has one: a parent keeps the element of a keyed
    /// child across a reorder, and a `GlobalKey` finds its element anywhere in the tree.
    ///
    /// `None` by default. A view type that holds its key in a field marks the field
    /// `#[view(key)]` in its derive, which implements this method
    /// ([`AsViewKey`](flui_foundation::AsViewKey) lists the field types).
    fn key(&self) -> Option<&dyn flui_foundation::ViewKey> {
        None
    }

    /// Where this view was created: the caller of the `#[track_caller]` constructor that made
    /// it. The element copies it at mount, and the inspector, errors and traces show it as
    /// `file:line:col`.
    ///
    /// Unknown by default and for a view built by struct literal. A view type with a
    /// [`CreationSite`](flui_foundation::CreationSite) field marks it `#[view(site)]` in its
    /// derive, which implements this method.
    fn creation_site(&self) -> flui_foundation::CreationSite {
        flui_foundation::CreationSite::unknown()
    }

    /// Where the type of this view is written: the line of its derive or of its
    /// `impl_…_view!`, which implement this method. It leads to the code of a view that has no
    /// [`creation_site`](Self::creation_site), such as an application's own view built by struct
    /// literal; the inspector shows it as `file:line:col`.
    ///
    /// Unknown by default, and in a build that keeps no sites
    /// ([`CreationSite::KEPT`](flui_foundation::CreationSite::KEPT)).
    fn declared_at(&self) -> flui_foundation::CreationSite {
        flui_foundation::CreationSite::unknown()
    }

    /// Writes this view's configuration for inspection (ADR-0242): what the element tree's
    /// snapshot keeps as the node's fields, apart from the element's own facts. Writes nothing by
    /// default.
    ///
    /// It runs while the snapshot holds the element tree, as `build` runs inside the binding's
    /// build scope, so it describes `self`. A reach back into the binding fails rather than
    /// waits: a nested snapshot answers `SnapshotError::Busy`, `with_element_tree_mut` panics,
    /// and a panic here is recorded on this node as
    /// [`INSPECT_FAILED`](flui_foundation::inspect::INSPECT_FAILED) while the walk goes on.
    ///
    /// A view that derives [`Inspect`](flui_foundation::inspect::Inspect) forwards to it:
    ///
    /// ```ignore
    /// fn inspect(&self, out: &mut Fields<'_>) {
    ///     Inspect::inspect(self, out);
    /// }
    /// ```
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let _ = out;
    }
}

/// The child views one build of an element produced, in order.
///
/// Every child is held as a [`BoxedView`](crate::BoxedView), shared with
/// whoever else holds it: the reconciler mounts or updates an element with
/// that very allocation, so no view is copied on the way to its element
/// (ADR-0245), and a child the parent hands back unchanged keeps its identity.
/// Most elements build exactly one child, and [`ChildViews::one`] holds it
/// without a list of its own; [`ChildViews::none`] holds nothing, and a `Vec`
/// of `BoxedView`s converts for an element with several.
pub struct ChildViews(ChildViewsRepr);

enum ChildViewsRepr {
    One(crate::BoxedView),
    Many(Vec<crate::BoxedView>),
}

impl ChildViews {
    /// No child view: a leaf, or a build that did not run.
    #[must_use]
    pub const fn none() -> Self {
        Self(ChildViewsRepr::Many(Vec::new()))
    }

    /// Exactly one child view, taken by value: a [`BoxedView`](crate::BoxedView)
    /// is held as it is, shared; any other view is erased into one.
    #[must_use]
    pub fn one<V: View>(view: V) -> Self {
        Self::from(crate::BoxedView::new(view))
    }

    /// Exactly one child view, `view` shared with its holder.
    #[must_use]
    pub(crate) fn shared(view: &crate::BoxedView) -> Self {
        Self::from(view.clone())
    }

    /// Appends `view`, shared with its holder, taking `scratch` once a second
    /// child arrives and sizing at least `expected`.
    pub(crate) fn push_shared_with_scratch(
        &mut self,
        view: &crate::BoxedView,
        scratch: &mut Vec<crate::BoxedView>,
        expected: usize,
    ) {
        let view = view.clone();
        let held = std::mem::replace(&mut self.0, ChildViewsRepr::Many(Vec::new()));
        self.0 = match held {
            ChildViewsRepr::Many(views) if views.is_empty() => ChildViewsRepr::One(view),
            ChildViewsRepr::Many(mut views) => {
                views.push(view);
                ChildViewsRepr::Many(views)
            }
            ChildViewsRepr::One(first) => {
                let mut views = std::mem::take(scratch);
                views.clear();
                // Eight slots fit common multi-child containers on first mount
                // without a second allocation; a rebuild uses the previous slot count.
                let min_cap = expected.max(8);
                if views.capacity() < min_cap {
                    views.reserve(min_cap);
                }
                views.push(first);
                views.push(view);
                ChildViewsRepr::Many(views)
            }
        };
    }

    /// Clears and returns an internal multi-child vector to `scratch` after a
    /// reconcile has finished reading the views.
    pub(crate) fn recycle_into(self, scratch: &mut Vec<crate::BoxedView>) {
        const KEPT_CAPACITY: usize = 4_096;
        if let ChildViewsRepr::Many(mut views) = self.0
            && views.capacity() > scratch.capacity()
        {
            views.clear();
            views.shrink_to(KEPT_CAPACITY);
            *scratch = views;
        }
    }

    /// How many child views are held.
    #[must_use]
    pub fn len(&self) -> usize {
        match &self.0 {
            ChildViewsRepr::One(_) => 1,
            ChildViewsRepr::Many(views) => views.len(),
        }
    }

    /// Whether no child view is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The child view at `index`, if there is one.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&crate::BoxedView> {
        match &self.0 {
            ChildViewsRepr::One(view) => (index == 0).then_some(view),
            ChildViewsRepr::Many(views) => views.get(index),
        }
    }
}

impl From<Vec<crate::BoxedView>> for ChildViews {
    fn from(views: Vec<crate::BoxedView>) -> Self {
        Self(ChildViewsRepr::Many(views))
    }
}

impl From<crate::BoxedView> for ChildViews {
    fn from(view: crate::BoxedView) -> Self {
        // The only child a component builds is told from no sibling: the place it had in the
        // tuple it came from must not keep it from updating the element here. A render view of
        // many children that has one now keeps its place, for the siblings of the next build.
        Self(ChildViewsRepr::One(view.at_place(TuplePlace::NONE)))
    }
}

impl From<crate::Child> for ChildViews {
    fn from(child: crate::Child) -> Self {
        child.into_inner().map_or_else(Self::none, Self::from)
    }
}

impl std::fmt::Debug for ChildViews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChildViews")
            .field("len", &self.len())
            .finish()
    }
}

/// Base trait for Elements that can be boxed.
///
/// This is the object-safe version of Element for dynamic dispatch.
/// Specific Element types (StatelessElement, StatefulElement, etc.)
/// implement the full Element trait.
pub trait ElementBase: Any + 'static {
    // ========================================================================
    // Identity
    // ========================================================================

    /// Get the TypeId of the View that created this Element.
    fn view_type_id(&self) -> TypeId;

    /// An address inside the code that implements this element (ADR-0394 §2): the image that
    /// monomorphized it, which a loader tells from the development dylib and from the other
    /// images it mapped.
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    fn code_address(&self) -> crate::dev_reload::CodeAddress {
        crate::dev_reload::CodeAddress::of::<Self>()
    }

    /// The [`core::any::type_name`] of the View that created this Element, which names the
    /// element in inspection. The default names the element's own type.
    fn view_type_name(&self) -> &'static str {
        core::any::type_name::<Self>()
    }

    /// The element's kind as inspection and logs name it: `StatelessElement`,
    /// `RenderObjectElement`.
    fn debug_kind(&self) -> &'static str {
        "Element"
    }

    /// Where the view this element was mounted for was created, copied at mount. Unknown for an
    /// element that was never mounted, or whose view records no site.
    fn creation_site(&self) -> flui_foundation::CreationSite {
        flui_foundation::CreationSite::unknown()
    }

    /// Where the held view's type is written ([`View::declared_at`]).
    fn declared_at(&self) -> flui_foundation::CreationSite {
        flui_foundation::CreationSite::unknown()
    }

    /// Writes the held view's [`View::inspect`] fields.
    fn inspect_view(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let _ = out;
    }

    /// What keeps the views of this element from being compared ([`View::uncompared`]).
    fn uncompared(&self) -> Option<&'static str> {
        None
    }

    /// The `ViewKey` carried by the View this element currently holds,
    /// or `None` if that View is keyless.
    ///
    /// The keyed reconciler indexes old children by its
    /// [`flui_foundation::ViewKey::key_hash`] and decides a hash hit with
    /// [`flui_foundation::ViewKey::key_eq`], so distinct keys that share a
    /// hash never match: an element answers the key itself, not its hash.
    ///
    /// The default impl returns `None`; the unified `Element<V, A, B>`
    /// overrides it to forward to `core.view().key()`. The borrow is
    /// alive for as long as the immutable borrow on the element holds —
    /// callers use it synchronously inside the reconciler dispatch and
    /// must not extend it across mutating calls on the element.
    ///
    /// `View::can_update` calls the parallel typed surface on `&dyn View`.
    fn current_key(&self) -> Option<&dyn flui_foundation::ViewKey> {
        None
    }

    /// Get the depth in the element tree (root = 0).
    ///
    /// The value last passed to [`Self::set_depth`].
    fn depth(&self) -> usize;

    /// Record this element's depth in the element tree (root = 0).
    ///
    /// Called by [`crate::tree::ElementTree`] only — [`ElementDepth`] has no
    /// public constructor — before `mount`, and again whenever a GlobalKey
    /// retake or a reparent moves the subtree. There is no default, so every
    /// element that reports a depth also stores the one the tree hands it.
    fn set_depth(&mut self, depth: ElementDepth);

    /// Inform this element of its own `ElementId` in the surrounding
    /// `ElementTree`.
    ///
    /// Default impl is a no-op. The unified `Element<V, A, B>`
    /// overrides this to forward to `ElementCore::set_self_id`, so
    /// `BuildOwner::build_scope` can stamp the rebuilding parent's real
    /// id onto every emitted [`ReconcileEvent`](crate::tree::ReconcileEvent)
    /// when it feeds `build_into_views` output to the slab reconciler.
    ///
    /// Called by [`crate::tree::ElementTree::insert`] +
    /// [`crate::tree::ElementTree::mount_root_with_pipeline_owner`]
    /// immediately after slab insertion, BEFORE the element's
    /// `mount` call.
    fn set_self_id(&mut self, _id: flui_foundation::ElementId) {
        // Default: ignore. Only the unified `Element<V, A, B>`
        // overrides this; hand-rolled element impls (test fixtures,
        // future custom elements) opt in by overriding.
    }

    /// Get the slot position in parent's child list.
    fn slot(&self) -> usize {
        0
    }

    // ========================================================================
    // Lifecycle State
    // ========================================================================

    /// Get the current lifecycle state.
    fn lifecycle(&self) -> crate::element::Lifecycle;

    /// Check if this Element is currently mounted.
    fn mounted(&self) -> bool {
        matches!(
            self.lifecycle(),
            crate::element::Lifecycle::Active | crate::element::Lifecycle::Inactive
        )
    }

    // ========================================================================
    // Lifecycle Methods
    // ========================================================================

    /// Mount this Element into the tree.
    ///
    /// Called when the Element is first inserted. Sets up parent relationship
    /// and initializes state.
    ///
    /// # Arguments
    ///
    /// * `parent` - Parent `ElementId`, or `None` for the root element.
    /// * `slot` - Slot/depth position assigned by the parent.
    /// * `owner` - Split-borrow handle into [`BuildOwner`](crate::owner::BuildOwner)
    ///   (see [`ElementOwner`](crate::ElementOwner)). Implementations
    ///   may use it to register `GlobalKey`s, schedule rebuilds, or
    ///   thread it into recursive child `mount` calls.
    fn mount(
        &mut self,
        parent: Option<flui_foundation::ElementId>,
        slot: usize,
        owner: &mut crate::ElementOwner<'_>,
    );

    /// Unmount this Element (permanently removed).
    ///
    /// Called when the Element is removed from the tree permanently.
    /// Resources should be released. The split-borrow `owner` handle
    /// is provided so implementations may unregister `GlobalKey`s and
    /// recurse into child unmounts.
    fn unmount(&mut self, owner: &mut crate::ElementOwner<'_>);

    /// Drops the state of this element and the values its `provide` published, and
    /// keeps its view, which is what an inherited element publishes.
    ///
    /// Called once, after [`unmount`](Self::unmount), the unmount hooks and the observation of
    /// the removal, when the element has left the tree and no ID resolves to it. The state goes
    /// here and not with the element because authors release through `Drop` as well as through
    /// `dispose`. It outlives the hooks because it holds the tokens that keep them registered.
    ///
    /// Each value is retired by `failure`, which holds the first panic of a destructor.
    ///
    /// The default does nothing: such an element owns no state.
    #[expect(
        unused_variables,
        reason = "the default body ignores its argument; its name documents the signature an override receives"
    )]
    fn drop_state(&mut self, failure: &mut FirstPanic) {}

    /// Activate this Element (re-inserted into tree).
    ///
    /// Called when a previously deactivated Element is reinserted. The
    /// split-borrow `owner` handle lets an implementation attribute and
    /// record a hook panic at the element that actually raised it. A
    /// `GlobalKey` retake then uses the same handle to carry that fact through
    /// its immediate catch without recording the unwind a second time.
    fn activate(&mut self, owner: &mut crate::ElementOwner<'_>);

    /// Deactivate this Element (temporarily removed from tree).
    ///
    /// Called when the Element is removed but may be reinserted. State is
    /// preserved. The split-borrow `owner` handle lets a contained
    /// `deactivate` panic (see `StatefulBehavior::on_deactivate`) report a
    /// `RecoveredPanic` without skipping the lifecycle flip that must still
    /// run after this call returns.
    fn deactivate(&mut self, owner: &mut crate::ElementOwner<'_>);

    /// Remembers that this element's deactivation ended a lookup of a
    /// publishing element (ADR-0549 §1). The default forgets it: an element
    /// without an `ElementCore` has no `did_change_dependencies` to run.
    #[doc(hidden)]
    fn note_lookups_ended(&mut self) {}

    /// Whether this element's last deactivation ended a lookup, which the
    /// answer forgets: its activation then runs `did_change_dependencies`
    /// before its next build.
    #[doc(hidden)]
    fn take_lookups_ended(&mut self) -> bool {
        false
    }

    // ========================================================================
    // Update & Rebuild
    // ========================================================================

    /// Update this Element with a new View of the same type.
    ///
    /// Called when the parent rebuilds and provides a new View
    /// configuration. The Element should update its internal state to
    /// match the new View.
    ///
    /// The split-borrow `owner` handle is provided so implementations
    /// may schedule rebuilds for descendants whose `InheritedView`
    /// dependencies changed.
    fn update(&mut self, new_view: &dyn View, owner: &mut crate::ElementOwner<'_>);

    /// Mark this Element as needing a rebuild.
    ///
    /// The Element will be rebuilt in the next build phase.
    fn mark_needs_build(&mut self);

    /// Returns `true` if this element has been marked dirty and needs a
    /// rebuild before the next frame.
    ///
    /// The default implementation returns `false`; the unified
    /// `Element<V, A, B>` overrides it to forward to
    /// `ElementCore::is_dirty`. Hand-rolled element impls (test
    /// fixtures, future custom elements) may override as needed.
    fn is_dirty(&self) -> bool {
        false
    }

    /// Returns `true` while this element is mounted and has not been built
    /// once: it owns no render object and no child yet.
    ///
    /// The default implementation returns `false`, as
    /// [`is_dirty`](Self::is_dirty)'s does.
    fn awaits_first_build(&self) -> bool {
        false
    }

    /// Run this element's build half and return its OWNED child view(s).
    ///
    /// The build seam is cut so that
    /// `build_into_views` runs the behavior's `build()` and returns the
    /// owned child views WITHOUT touching any child storage: the element
    /// holds none. [`BuildOwner::build_scope`](crate::owner::BuildOwner) turns
    /// them into elements of the slab-resident
    /// [`ElementTree`](crate::tree::ElementTree) with a fresh `&mut tree`
    /// borrow: it mounts them where the element has no children yet, and
    /// matches them against its children (`reconcile_children_by_id`)
    /// otherwise. No `&mut element` is ever live across a `&mut tree` child
    /// mutation.
    ///
    /// Return contract by behavior:
    /// - Stateless / Stateful → `ChildViews::one(child_view)`.
    /// - Proxy / Inherited → `ChildViews::one` of the proxied child.
    /// - Leaf / a render element with no view-children → `ChildViews::none()`.
    /// - RenderObject → the child view(s) the render element owns; the
    ///   RenderObject-attach side-effects stay inside `build_into_views`
    ///   (they touch the pipeline owner / render tree, not the element
    ///   slab, so they cannot double-borrow the element arena).
    ///
    /// The split-borrow `owner` handle is threaded through so the build
    /// half can still register `GlobalKey`s or schedule downstream
    /// rebuilds without re-borrowing the [`BuildOwner`](crate::owner::BuildOwner).
    fn build_into_views(&mut self, owner: &mut crate::ElementOwner<'_>) -> crate::view::ChildViews;

    // ========================================================================
    // Dependency Notifications
    // ========================================================================

    /// Notify this element that an inherited dependency it observes has
    /// changed.
    ///
    /// Called by `BuildOwner::build_scope` immediately before
    /// `perform_build` when the element's id is present in the
    /// owner's `pending_dependency_changes` set (populated by
    /// `InheritedBehavior::on_view_updated` when `update_should_notify`
    /// returns true). The unified `Element<V, A, B>` impl routes this
    /// through the behavior so `StatefulBehavior` can fire the typed
    /// `ViewState::did_change_dependencies` hook on the dependent's
    /// state BEFORE its build runs.
    ///
    /// Default implementation is a no-op — non-stateful behaviors
    /// (Stateless, Proxy, Inherited, Render) have no typed `ViewState`
    /// to notify; the scheduled rebuild handles their reaction.
    /// `StatefulBehavior` and `AnimatedBehavior` override the
    /// behavior-side hook to forward to the state.
    ///
    /// `owner` carries the split-borrow build handle so the typed hook can
    /// resolve the same live tree-backed `BuildContext` the rebuild uses.
    #[expect(
        unused_variables,
        reason = "the default body ignores its arguments; their names document the signature an override receives"
    )]
    fn notify_dependency_change(&mut self, owner: &mut crate::ElementOwner<'_>) {}

    // ========================================================================
    // Slot Management
    // ========================================================================

    /// Update the slot position of this Element.
    ///
    /// Called when the Element's position in the parent's child list changes.
    fn update_slot(&mut self, _new_slot: usize) {
        // Default: no-op. Subclasses can override.
    }

    // ========================================================================
    // Child Management
    // ========================================================================

    // Elements do not own a child graph: the slab-resident
    // [`ElementTree`](crate::tree::ElementTree) is the single element
    // graph, and a node's children are its
    // [`ElementNode::child_ids`](crate::tree::ElementNode) list. All
    // child traversal goes through `tree.get(id).child_ids()`, where both
    // the id and a `&ElementTree` are in scope.

    /// Deactivate a child Element.
    ///
    /// Removes the child from the tree but preserves its state.
    fn deactivate_child(&mut self, _child: flui_foundation::ElementId) {
        // Default: no-op. Subclasses should implement.
    }

    // ========================================================================
    // Debug
    // ========================================================================

    /// Get a debug description of this Element.
    fn debug_description(&self) -> String {
        format!(
            "Element(type={:?}, lifecycle={:?}, depth={})",
            self.view_type_id(),
            self.lifecycle(),
            self.depth()
        )
    }

    // ========================================================================
    // Pipeline Owner Propagation (for RenderTree integration)
    // ========================================================================

    /// Set the [`PipelineCell`](flui_rendering::pipeline::PipelineCell) for
    /// this element.
    ///
    /// Called by parent elements to propagate the pipeline handle down the
    /// tree. RenderObjectElements use this to insert their RenderObjects
    /// into the RenderTree.
    ///
    /// Default implementation does nothing - only RenderObjectElements need
    /// this.
    fn set_pipeline_owner(&mut self, _owner: flui_rendering::pipeline::PipelineCell) {
        // Default: no-op
    }

    /// Hand out this element's [`PipelineCell`](flui_rendering::pipeline::PipelineCell)
    /// (a cheap `Rc` clone) so the slab `insert` path can propagate it to a
    /// freshly-inserted child BEFORE the child mounts.
    ///
    /// Children are slab-resident, so
    /// [`ElementTree::insert`](crate::tree::ElementTree) reads this from
    /// the parent and threads it into the child's `set_pipeline_owner`
    /// before `mount`: the child's first build creates its render object
    /// only when a `PipelineOwner` is in scope.
    ///
    /// Default returns `None`; the unified `Element<V, A, B>` overrides it
    /// to hand out its `ElementCore`'s owner.
    fn pipeline_owner(&self) -> Option<flui_rendering::pipeline::PipelineCell> {
        None
    }

    /// The position of `child`, a direct child of this element, when the
    /// element hosts lazy children and `child` is a resident. Default `None`.
    ///
    /// A lazy host answers from the one record of its children, which it
    /// writes while it serves its render object's demand: a question asked
    /// from inside that service is a bug, and panics.
    fn lazy_slot_of(&self, child: flui_foundation::ElementId) -> Option<LazySlot> {
        let _ = child;
        None
    }

    /// Whether this element hosts lazy children: it builds and evicts them on
    /// its render object's demand, and lists none of them among its children.
    ///
    /// The discriminator for "which element is *the* lazy child": that is the
    /// direct child of the nearest element answering `true` here.
    /// Default `false`.
    fn hosts_lazy_children(&self) -> bool {
        false
    }

    // ========================================================================
    // Inherited-element protocol
    // ========================================================================

    /// What this element publishes to its subtree, or `None` when it publishes
    /// nothing. [`BuildContext::depend_on_inherited`](crate::BuildContext::depend_on_inherited)
    /// reads a value through it.
    fn as_inherited(&self) -> Option<&dyn crate::element::InheritedElementAccess> {
        None
    }

    /// Whether the set of types this element publishes to its subtree changed
    /// since the last call (ADR-0322 §5). The tree then re-derives the
    /// inherited scope of the element's node and of its subtree.
    fn take_provided_scope_stale(&mut self) -> bool {
        false
    }

    // ========================================================================
    // Ancestor-finder protocol
    // ========================================================================

    /// Borrow the View configuration this element holds as `&dyn Any`.
    ///
    /// Returns `None` by the default impl; the unified `Element<V, A, B>`
    /// overrides it to hand out `&ElementCore::view` as `&dyn Any` so
    /// [`BuildContext::find_ancestor_view`](crate::BuildContext::find_ancestor_view) can downcast at the dispatch
    /// boundary without naming `V` at the trait surface.
    ///
    /// The reference is borrowed for the lifetime of the immutable
    /// borrow on this element — the caller's typed-callback wrapper
    /// runs synchronously while the tree-read-lock is held, never
    /// extending the borrow into the rest of `build()`.
    fn view_as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    /// Borrow this element's persistent `ViewState` as `&dyn Any` if
    /// this is a `StatefulElement<V>`.
    ///
    /// Returns `None` for every behavior other than `StatefulBehavior<V>`
    /// (which yields `Some(&self.behavior.state)`). Used by
    /// [`BuildContext::find_ancestor_state`](crate::BuildContext::find_ancestor_state) and
    /// [`BuildContext::find_root_ancestor_state`](crate::BuildContext::find_root_ancestor_state) to surface
    /// the typed `ViewState` without leaking `V` into the object-safe
    /// trait surface.
    ///
    /// The runtime-type check is `TypeId::of::<S>()` keyed off `V::State`.
    fn state_as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    // ========================================================================
    // RenderObject-finder protocol
    // ========================================================================

    /// Borrow this element's `RenderId` if it is a `RenderElement<V>`
    /// (a `Element<V, Variable, RenderBehavior<V>>`) whose first build
    /// already created its `RenderObject`.
    ///
    /// Returns `None` for every behavior other than `RenderBehavior<V>`
    /// AND for `RenderElement`s that have not yet been built with a
    /// `PipelineOwner` (in which case `RenderBehavior::render_id` is
    /// still `None`). Used by [`BuildContext::find_render_object`](crate::BuildContext::find_render_object)
    /// to surface the nearest ancestor's `RenderId` without
    /// extending a `&self` borrow: `RenderId` is `Copy`, so the
    /// non-callback signature is sound.
    ///
    /// The lookup is a strict-ancestor walk reading
    /// `RenderBehavior::render_id` at the dispatch boundary.
    fn render_id(&self) -> Option<flui_foundation::RenderId> {
        None
    }

    /// The parent-data configuration this element contributes to its child's
    /// render node, if any.
    ///
    /// Returns `Some` only for a `ParentDataElement` (a `ParentDataView` such
    /// as `Flexible` / `Expanded` / `Positioned`); every other behavior returns
    /// the default `None`. The [`ElementTree`](crate::tree::ElementTree)
    /// insert/update seam walks ancestors of a freshly-attached render child,
    /// collects each `Some` between the child and the nearest ancestor render
    /// object, and writes them onto that child's render node (nearest wins).
    fn parent_data_config(&self) -> Option<Box<dyn flui_rendering::parent_data::ParentData>> {
        None
    }

    /// Apply this element's parent-data configuration to an existing value.
    ///
    /// This object-safe framework hook preserves layout-owned fields when a
    /// [`ParentDataView`](crate::ParentDataView) updates configuration owned by
    /// the view. Ordinary elements keep the default `NONE`; parent-data
    /// elements downcast to their associated parent-data type and panic with a
    /// composition diagnostic if render storage contains the wrong type.
    /// Implementors of custom element families should not report an impact
    /// unless they also mutate the supplied value.
    /// The element-tree caller ends the child render-node borrow before it
    /// applies the returned impact to the render parent.
    ///
    /// ```
    /// use std::rc::Rc;
    ///
    /// use flui_rendering::{RenderUpdateImpact, parent_data::BoxParentData};
    /// use flui_view::{ElementBase, ErrorView, View};
    ///
    /// let element = Rc::new(ErrorView::new("ordinary element")).create_element();
    /// let mut parent_data = BoxParentData::default();
    /// assert_eq!(
    ///     element.apply_parent_data_config(&mut parent_data),
    ///     RenderUpdateImpact::NONE,
    /// );
    /// ```
    fn apply_parent_data_config(
        &self,
        _parent_data: &mut dyn flui_rendering::parent_data::ParentData,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }

    /// Move the parent data this element wrote on its render child `child` behind the vtable of
    /// this element's image (ADR-0394 §2), once the element itself was adopted into it. `true`
    /// for an element that writes none; `false` when the child's parent data is not this
    /// element's type with its size and alignment here, which leaves it as it was.
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    #[doc(hidden)]
    fn rebox_child_parent_data(
        &self,
        _pipeline: &mut flui_rendering::pipeline::PipelineOwner,
        _child: flui_foundation::RenderId,
    ) -> bool {
        true
    }

    /// The layout of the parent data this element writes on its render children, as this
    /// element's image lays it out: `None` for an element that writes none. `adopt` compares
    /// the answer of the element's own image with the adopting image's (ADR-0394 §2, §3 guard 3).
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    #[doc(hidden)]
    fn parent_data_layout(&self) -> Option<std::alloc::Layout> {
        None
    }

    /// [`TypeId`] of the parent-data storage this element contributes, if any.
    ///
    /// Default `None`. `ParentDataElement`s override. Used by
    /// `ElementTree::apply_ancestor_parent_data` to validate the provider
    /// against the nearest render parent's expected child parent-data type.
    fn parent_data_type_id(&self) -> Option<TypeId> {
        None
    }

    /// Short diagnostic name of a contributing `ParentDataView` (`"Expanded"`).
    fn parent_data_debug_type_name(&self) -> Option<&'static str> {
        None
    }

    /// Description of legal ancestors for a contributing `ParentDataView`.
    fn parent_data_typical_ancestor_description(&self) -> Option<&'static str> {
        None
    }

    /// Fully-qualified name of the contributed parent-data storage type.
    fn parent_data_storage_type_name(&self) -> Option<&'static str> {
        None
    }

    // ========================================================================
    // Notification handler protocol
    // ========================================================================

    /// Object-safe notification handler invoked by
    /// [`BuildContext::dispatch_notification`](crate::BuildContext::dispatch_notification) during ancestor bubble walks.
    ///
    /// `type_id` is `TypeId::of::<N>()` for the static notification type
    /// `N` captured at the dispatch call-site. `notification` is the
    /// notification value coerced to `&dyn Any` so this method can stay
    /// object-safe (single `dyn` boundary at
    /// dispatch — not `dyn`-everywhere). Implementations must:
    ///
    /// 1. Check `type_id` against the static `TypeId::of::<N>()` of the
    ///    notification type they care about — skip if mismatch.
    /// 2. Cast `notification` via `<dyn Any>::downcast_ref::<N>()`.
    /// 3. Invoke their typed handler (e.g. the typed
    ///    [`NotifiableElement<N>`](crate::element::NotifiableElement)
    ///    wrapper) and return its `bool`.
    ///
    /// Default returns `false` so non-listener elements are skipped
    /// cleanly during the bubble walk. The unified `Element<V, A, B>`
    /// overrides this to delegate through the behavior, which in turn
    /// keeps the default unless the user opts in.
    ///
    /// Returning `true` cancels the bubble; `false` lets it continue to
    /// the next ancestor.
    fn on_notification(&self, type_id: std::any::TypeId, notification: &dyn std::any::Any) -> bool {
        let _ = (type_id, notification);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Basic compile-time checks
    fn _assert_view_is_object_safe(_: &dyn View) {}
    fn _assert_element_base_is_object_safe(_: &dyn ElementBase) {}

    // `View::key()` accepts any flui_foundation::ViewKey impl
    // (GlobalKey, ValueKey, UniqueKey, ObjectKey) without an `as` cast.
    // Compile-time check that `&ValueKey<i32>` and `&UniqueKey`
    // (foundation ViewKey impls) coerce to
    // `Option<&dyn flui_foundation::ViewKey>` - the exact return type of
    // `View::key()`. This mirrors what a `View::key()` body does without
    // requiring a full View impl.
    fn _assert_view_key_accepts_concrete_impls() {
        use flui_foundation::{UniqueKey, ValueKey};

        // ValueKey<T> where T: Clone + Hash + Eq + Send + Sync + Debug
        static VALUE_KEY: ValueKey<i32> = ValueKey::new(42);
        let _: Option<&dyn flui_foundation::ViewKey> = Some(&VALUE_KEY);

        // UniqueKey
        let unique = UniqueKey::new();
        let _: Option<&dyn flui_foundation::ViewKey> = Some(&unique);

        // None branch (default View::key() impl)
        let _: Option<&dyn flui_foundation::ViewKey> = None;
    }
}
