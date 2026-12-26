//! Panics contained by a per-child lifecycle seam, and the drain that
//! collects them.
//!
//! Every per-child containment seam — `build_or_recover` (a `build()`
//! panic); a fresh mount's `create_element`/`mount` window
//! (`ElementTree::mount_or_substitute`); a `GlobalKey` retake's two
//! windows, `activate_subtree` and the retake's own `update`
//! (`ElementTree::update_or_substitute` and the retake fns in
//! `tree/element_tree/global_key_retake.rs`); the removal-path hooks `dispose`,
//! bounded-retake `activate`, `deactivate`, and `did_unmount_render_object`
//! (`StatefulBehavior`/`RenderBehavior` in `element/behavior.rs`; a direct
//! public activation remains unbounded and unrecorded); and a
//! lazy host's own delegate: the item builder
//! (`lazy_children::build_item_or_report`; the count probes in
//! `sliver_adaptor.rs` stay unreported by design, see `item_exists`'s doc)
//! and the key lookup (`lazy_children::find_key_or_none`), catches
//! a user lifecycle-hook panic and applies that seam's local outcome
//! (substitution, removal cleanup, or declining a lazy move) rather than
//! letting the unwind abort the containing operation. Recovery is not
//! reporting: a panic that only ever
//! reaches `tracing::error!` has nowhere a later consumer can read it back
//! from, act on it, or forward it. [`RecoveredPanic`] is the record a seam
//! pushes instead; [`BuildOwner::take_recovered_panics`](super::BuildOwner::take_recovered_panics)
//! is what drains the queue.
//!
//! # Who pushes, who drains
//!
//! A seam whose local recovery has committed pushes through
//! [`ElementOwner::push_recovered_panic`](super::ElementOwner::push_recovered_panic),
//! which logs and records in one call. Armed behavior-level attribution uses
//! a private staging path with one transaction-neutral trace instead. A
//! staged token is owned by the immediate outer catch and reaches the public
//! queue only after substitute/replacement commits. A factory, create, mount,
//! or replacement unwind drops that token without touching earlier records;
//! after destructive recovery starts, no tree rollback is promised. A host
//! drains after the build segment through
//! `WidgetsBinding::take_recovered_panics`; tests drain directly through
//! [`BuildOwner::take_recovered_panics`](super::BuildOwner::take_recovered_panics).
//! The queue is frame-scoped scratch state by construction: if a host does
//! not drain it, the next `WidgetsBinding::draw_frame` entry discards the
//! stale records with one aggregate warning before new frame work begins.

use std::{
    any::{Any, TypeId},
    fmt,
};

use flui_foundation::{
    CreationSite, ElementId, TreeContext,
    panic::{PanicLocation, is_internal_invariant, payload_text},
};
use flui_rendering::lazy::LazySlot;

use crate::tree::{ChildPlace, ElementTree};
use crate::view::FrameworkError;

/// Which `ViewState`/view lifecycle hook a [`RecoveredPanic`] was caught
/// inside.
///
/// `#[non_exhaustive]`: a frame-failure report maps this into its own
/// finer-grained failure-kind variant, expected to grow alongside the
/// containment seams that get added one at a time.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LifecycleHook {
    /// `StatelessView::build` / `ViewState::build` — the read half of
    /// `ElementBase::build_into_views`.
    Build,
    /// `StatefulView::create_state` and `ViewState::init_state`, run once
    /// during the first build-scope drain,
    /// immediately before the first build.
    InitState,
    /// `ViewState::apply_view`, run right before a build that follows a first
    /// mount, a new view configuration or a dependency change.
    ApplyView,
    /// `ViewState::did_change_dependencies`, run when an ancestor
    /// `InheritedView` this element depends on notifies a change.
    DidChangeDependencies,
    /// A fresh element's `View::create_element`, or the
    /// `RenderView::create_render_object` its first build runs. The
    /// [`FrameworkError`] `details` breadcrumb carries which of the two
    /// actually panicked. `create_state` and `init_state`, which a first build
    /// runs as well, are [`Self::InitState`].
    Mount,
    /// A bounded `GlobalKey` retake's `activate_subtree` call, reactivating
    /// an element that was queued inactive. A direct public activation panic
    /// propagates without producing a recovered-panic record; the shared
    /// behavior-level recorder is armed only by a containing tree seam.
    Activate,
    /// `ViewState::did_update_view` / `RenderView::update_render_object`,
    /// or `AnimatedBehavior::on_view_updated`'s `listenable()` read. That
    /// read happens once, on the new view only: the cached `Arc` from the
    /// last subscribe already stands in for the old view's instance, so
    /// there is no second call to compare against.
    Update,
    /// `ViewState::deactivate`, run when a parent's rebuild drops this
    /// element without unmounting it (it may still be retaken this
    /// frame).
    Deactivate,
    /// `ViewState::dispose`, run when an inactive element is finalized at
    /// end-of-frame with no retake having claimed it.
    Dispose,
    /// `RenderView::did_unmount_render_object`, run while the render
    /// object is still attached, just before it is removed from the
    /// render tree.
    UnmountRenderObject,
    /// A lazy host's key lookup (`find_index_by_key` of a list), a distinct user hook
    /// from the item builder (`Self::Build`): it searches the whole data
    /// source for a key rather than building one item, and a panic there
    /// declines the move (answers `None`, the same outcome a genuine
    /// "not found" produces) instead of substituting a view, since there is
    /// no single position to substitute at.
    LazyKeyLookup,
    /// A `provide` hook (`StatelessView::provide`, `ViewState::provide`) or
    /// the `ProvidedValue::update_should_notify` of a value it published,
    /// run right before the element's build.
    Provide,
}

impl fmt::Display for LifecycleHook {
    /// These strings are the `hook` log-field identifiers
    /// `ElementOwner::push_recovered_panic` emits (`hook = %panic.hook`)
    /// and are stable — a log query or downstream forwarder may match on
    /// them by name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Build => "build",
            Self::InitState => "init_state",
            Self::ApplyView => "apply_view",
            Self::DidChangeDependencies => "did_change_dependencies",
            Self::Mount => "mount",
            Self::Activate => "activate",
            Self::Update => "update",
            Self::Deactivate => "deactivate",
            Self::Dispose => "dispose",
            Self::UnmountRenderObject => "did_unmount_render_object",
            Self::LazyKeyLookup => "find_key",
            Self::Provide => "provide",
        })
    }
}

/// Where a [`RecoveredPanic`] was attributed and, when applicable, which
/// substitute location the containing seam produced.
///
/// The variants distinguish three attribution contexts: an exact element,
/// a window-level substitution, or a lazy delegate call made before an item
/// element existed. They do not by themselves promise that the attributed
/// element survived or describe every cleanup action an outer seam took.
///
/// `#[non_exhaustive]`: containment seams are added one at a time, and a
/// later one may need a shape none of these three cover.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveredAt {
    /// The hook was attributed to this exact element rather than to a
    /// substitute slot. This is location, not a promise that the element
    /// survives recovery: an `Activate` panic is recorded here by the
    /// behavior for accurate descendant attribution, then the retake removes
    /// the failed subtree and mounts a substitute. For removal hooks
    /// (`Deactivate`, `Dispose`, `UnmountRenderObject`), a later drain may
    /// likewise see a post-mortem identity rather than a live handle.
    #[non_exhaustive]
    Element {
        /// The element whose lifecycle hook panicked.
        element: ElementId,
        /// `element`'s parent at the time of the panic, when the seam that
        /// caught it can see one. `None` for behavior-level `InitState`,
        /// `DidChangeDependencies`, and `Activate` attribution, and at the
        /// unmount-side seams (`Deactivate` / `Dispose` /
        /// `UnmountRenderObject`): those hooks know the element through
        /// `ElementCore`, which does not store its own tree parent. A
        /// containing transaction uses the surrounding tree topology to
        /// replace or remove the failed element without changing this
        /// behavior-level attribution.
        parent: Option<ElementId>,
    },
    /// The element at `(parent, slot)` was discarded or removed and
    /// `substitute` now stands in its place.
    #[non_exhaustive]
    Substituted {
        /// The element that panicked, when one existed to discard. `None`
        /// when the panic came from `View::create_element` itself —
        /// nothing had been minted yet for the window to undo.
        element: Option<ElementId>,
        /// The `ErrorView` (or custom recovery view) now mounted at
        /// `(parent, slot)` in `element`'s place. A post-mortem identity
        /// the same way `Element::element` is: a later drain sees the
        /// substitute, not the panic site.
        substitute: ElementId,
        /// The parent `element`/`substitute` is mounted under.
        parent: ElementId,
        /// The slot `element`/`substitute` occupies under `parent`; 0 under a lazy host,
        /// whose child has a position in its stead.
        slot: usize,
        /// The position `element`/`substitute` occupies under a lazy host; `None` under a
        /// parent that lists its children.
        lazy_slot: Option<LazySlot>,
    },
    /// A lazy host's delegate panicked before any element existed for it:
    /// the item builder (`slot: Some`) or the delegate's key lookup
    /// (`slot: None`). The host mounts the substitute itself (builder) or
    /// declines the move (key lookup) — neither path has an `ElementId` of
    /// its own to report.
    #[non_exhaustive]
    LazyDelegate {
        /// The lazy sliver host whose delegate panicked.
        host: ElementId,
        /// The position the panicking item builder was called with, or
        /// `None` for a panic of the key lookup, which has no single position:
        /// it searches the whole data source.
        slot: Option<LazySlot>,
    },
}

impl RecoveredAt {
    /// The panicking element, when one existed at the time of the panic.
    ///
    /// `None` for [`Self::Substituted`] with no stranded element (a
    /// `create_element` panic) and for [`Self::LazyDelegate`] (no element
    /// ever existed to name).
    pub fn element(&self) -> Option<ElementId> {
        match self {
            Self::Element { element, .. } => Some(*element),
            Self::Substituted { element, .. } => *element,
            Self::LazyDelegate { .. } => None,
        }
    }

    /// The parent of the panicking element, when this variant carries one.
    ///
    /// A [`Self::LazyDelegate`] record returns `None`: its `host` identifies
    /// the owner of the delegate, not the host's parent, and must not be
    /// reinterpreted as an element-tree edge.
    pub fn parent(&self) -> Option<ElementId> {
        match self {
            Self::Element { parent, .. } => *parent,
            Self::Substituted { parent, .. } => Some(*parent),
            Self::LazyDelegate { .. } => None,
        }
    }
}

/// One lifecycle-hook panic a per-child containment seam caught and recovered
/// from, recorded so it can be forwarded as a frame-failure report
/// instead of vanishing into `tracing` alone.
///
/// `#[non_exhaustive]`: the UI runtime maps this into a `FrameFailureKind`
/// variant that is expected to grow further fields without this type's
/// existing ones changing shape underneath it.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct RecoveredPanic {
    /// What the panic happened to — which element, and what the seam did
    /// about it. See [`RecoveredAt`].
    pub at: RecoveredAt,
    /// `TypeId` of the `View` that panicked — identifies which view type
    /// failed without pinning a generic parameter onto this type. For
    /// [`RecoveredAt::LazyDelegate`] this is the HOST's `view_type_id`:
    /// a delegate panic has no item view to name (the builder never
    /// returned one; `find_index_by_key` has no view at all), so the host
    /// that owns the delegate is the closest identity available.
    pub view_type_id: TypeId,
    /// Which lifecycle hook was running when the panic happened.
    pub hook: LifecycleHook,
    /// Exact text provenance from the caught panic payload.
    ///
    /// `Some` is present only when the payload itself was a `&'static str`
    /// or `String`. `None` means the payload was non-string; consumers must
    /// not infer payload text from [`Self::error`]'s synthesized diagnostic
    /// fallback.
    pub payload_text: Option<Box<str>>,
    /// Where the panic was raised, when the catch that held the payload
    /// could tell (ADR-0537): `None` in a build without `debug_assertions`,
    /// in a process whose panic hook does not record raises (one that never
    /// called `install_hook`, which vending an agent window does), and where the raise could not
    /// be told apart from another. It is not [`Self::context`]'s site, which
    /// is where the panicked view was created.
    pub panic_location: Option<PanicLocation>,
    /// Display-facing diagnostic for the caught panic. Its `message` may be
    /// the actual string payload or the framework's synthesized non-string
    /// fallback; `details` is the framework breadcrumb describing the hook
    /// context. Consumers that need exact payload provenance use
    /// [`Self::payload_text`].
    pub error: FrameworkError,
    /// Whether the payload text started with `BUG:` — FLUI's own
    /// internal-invariant convention (`docs/PANIC-POLICY.md`). Computed
    /// while constructing the record from the raw payload, before any
    /// consumer has a chance to redact [`Self::payload_text`]: a release
    /// build that redacts the payload must still classify correctly, so
    /// classification cannot depend on the text surviving intact.
    ///
    /// This field **classifies only** — a `BUG:`-prefixed panic inside a
    /// containment window is still contained, exactly like any other; it
    /// never decides whether a panic is routed, only how it reads once
    /// routed.
    pub internal_invariant: bool,
    /// Where in the element tree the panic happened: the panicked element and its ancestors, each
    /// by view kind, and where the panicked view was created.
    ///
    /// The site is recorded by the seam that caught the panic, while the element is still at
    /// hand. The path is read from the live tree, by the seam when it is about to remove the
    /// element and otherwise by `WidgetsBinding::take_recovered_panics`: it starts at the
    /// panicked element when that is still a node, else at the parent the record names, else at
    /// a lazy delegate's host. Empty when none of those is a node any more; a drain straight from
    /// [`BuildOwner::take_recovered_panics`](super::BuildOwner::take_recovered_panics), which has
    /// no tree, leaves the path to the seam.
    pub context: TreeContext,
}

impl RecoveredPanic {
    /// The same record with `site` as where the panicked view was created.
    #[must_use]
    pub(crate) fn with_site(mut self, site: CreationSite) -> Self {
        self.context = TreeContext::new(self.context.path().iter().copied(), site);
        self
    }

    /// Fill the context's path from `tree` when it has none yet, starting at the panicked
    /// element, else at the parent this record names, else at a lazy delegate's host, whichever
    /// is a current node first. A site the seam left unknown is taken from the starting element
    /// when that is the panicked element itself.
    pub(crate) fn locate_in(&mut self, tree: &ElementTree) {
        if !self.context.path().is_empty() {
            return;
        }
        let host = match self.at {
            RecoveredAt::LazyDelegate { host, .. } => Some(host),
            RecoveredAt::Element { .. } | RecoveredAt::Substituted { .. } => None,
        };
        let Some(start) = [self.element(), self.parent(), host]
            .into_iter()
            .flatten()
            .find(|&id| tree.contains(id))
        else {
            return;
        };
        let found = tree.tree_context(start);
        let site = if self.context.site().location().is_none() && Some(start) == self.element() {
            found.site()
        } else {
            self.context.site()
        };
        self.context = TreeContext::new(found.path().iter().copied(), site);
    }

    /// The panicking element, when one existed — see [`RecoveredAt::element`].
    pub fn element(&self) -> Option<ElementId> {
        self.at.element()
    }

    /// The panicking element's parent, when this record's [`RecoveredAt`]
    /// carries one — see [`RecoveredAt::parent`].
    pub fn parent(&self) -> Option<ElementId> {
        self.at.parent()
    }

    /// Build a [`RecoveredPanic`] directly from a caught panic payload,
    /// converting it to a [`FrameworkError`] and classifying it in the same
    /// step. `location` is where the payload's holder says it was raised.
    ///
    /// `context` becomes the `FrameworkError::details` breadcrumb (e.g.
    /// `"disposing StatefulElement"`) — never user data. Use this when the
    /// seam has not already built a `FrameworkError` for another purpose
    /// (e.g. to render the substituted `ErrorView`); a seam that has one
    /// already should call [`Self::with_error`] instead of re-deriving the
    /// message from the payload a second time.
    pub(crate) fn from_payload(
        at: RecoveredAt,
        view_type_id: TypeId,
        hook: LifecycleHook,
        payload: &(dyn Any + Send),
        location: Option<&PanicLocation>,
        context: impl Into<String>,
    ) -> Self {
        let source_payload_text = payload_text(payload);
        let error = FrameworkError::from_payload_text(source_payload_text, context);
        Self::with_payload_text(at, view_type_id, hook, source_payload_text, location, error)
    }

    /// Build a [`RecoveredPanic`] from a panic payload and an
    /// **already-built** [`FrameworkError`] — for a seam that built the
    /// error first for another purpose (typically to render the
    /// substituted `ErrorView` before it knows whether it will push a
    /// record at all) and must not re-derive the message from the payload
    /// a second time. Classifies `payload` the same way
    /// [`Self::from_payload`] does.
    pub(crate) fn with_error(
        at: RecoveredAt,
        view_type_id: TypeId,
        hook: LifecycleHook,
        payload: &(dyn Any + Send),
        location: Option<&PanicLocation>,
        error: FrameworkError,
    ) -> Self {
        Self::with_payload_text(
            at,
            view_type_id,
            hook,
            payload_text(payload),
            location,
            error,
        )
    }

    fn with_payload_text(
        at: RecoveredAt,
        view_type_id: TypeId,
        hook: LifecycleHook,
        source_payload_text: Option<&str>,
        location: Option<&PanicLocation>,
        error: FrameworkError,
    ) -> Self {
        Self {
            at,
            view_type_id,
            hook,
            payload_text: source_payload_text.map(Box::<str>::from),
            panic_location: location.cloned(),
            internal_invariant: source_payload_text.is_some_and(is_internal_invariant),
            error,
            context: TreeContext::default(),
        }
    }
}

/// Owned behavior-attributed diagnostic waiting for its recovery transaction
/// to commit.
///
/// This stays crate-private: dropping it is the rollback for every unwind
/// before substitution commits, while consuming it into the public queue is
/// the success path. Its box keeps the owner-local handoff compact and
/// allocates only on the already-cold panic path. It deliberately has no
/// `Clone` implementation so a transaction cannot publish the same diagnostic
/// twice by accident.
#[derive(Debug)]
pub(crate) struct StagedRecoveredPanic(Box<RecoveredPanic>);

impl StagedRecoveredPanic {
    pub(crate) fn new(panic: RecoveredPanic) -> Self {
        Self(Box::new(panic))
    }

    pub(crate) fn into_recovered(self) -> RecoveredPanic {
        *self.0
    }

    /// Fill the record's path from `tree` while its element is still a node: for a seam about
    /// to remove that element, after which the drain could not find it.
    pub(crate) fn locate_in(&mut self, tree: &ElementTree) {
        if self
            .0
            .element()
            .is_some_and(|element| tree.contains(element))
        {
            self.0.locate_in(tree);
        }
    }

    /// Record that the rebuild drain replaced the failed element with `substitute` at
    /// `place` under `parent`. A panic of a render view's own hook (`create_render_object`,
    /// `update_render_object`), run as its element builds, is `Substituted`, as the mount and
    /// update windows report one; any other hook keeps its behavior-level attribution.
    pub(crate) fn substituted_by(
        &mut self,
        substitute: ElementId,
        parent: ElementId,
        place: ChildPlace,
    ) {
        if !matches!(self.0.hook, LifecycleHook::Mount | LifecycleHook::Update) {
            return;
        }
        if let RecoveredAt::Element { element, .. } = self.0.at {
            self.0.at = RecoveredAt::Substituted {
                element: Some(element),
                substitute,
                parent,
                slot: place.tree_slot(),
                lazy_slot: place.lazy_slot(),
            };
        }
    }
}

/// Owner-local state for the one literal lifecycle window currently running.
#[derive(Debug, Default)]
pub(crate) enum LifecyclePanicHandoff {
    /// No bounded lifecycle window is active.
    #[default]
    Disarmed,
    /// A bounded window is active but no behavior-level panic was staged.
    Armed,
    /// The behavior caught and attributed a panic; the immediate outer catch
    /// must take ownership of this token.
    Staged(StagedRecoveredPanic),
}

impl LifecyclePanicHandoff {
    pub(crate) fn into_staged(self) -> Option<StagedRecoveredPanic> {
        match self {
            Self::Staged(staged) => Some(staged),
            Self::Disarmed | Self::Armed => None,
        }
    }

    pub(crate) fn is_disarmed(&self) -> bool {
        matches!(self, Self::Disarmed)
    }
}
