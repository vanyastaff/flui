//! `SliverPersistentHeader` render views + element — the element half of the
//! persistent-header build-during-layout seam.
//!
//! # What this wires together
//!
//! - `flui_objects::sliver::sliver_persistent_header`: all four render objects
//!   of the pinned × floating matrix, whose shared `PersistentHeaderCore`
//!   publishes `(shrink_offset, overlaps_content)` into a shared
//!   [`HeaderShrinkCell`] on every layout pass — inside its own change gate, so
//!   an unchanged pair raises nothing.
//! - `owner/layout_builder.rs`: the payload-blind build-during-layout registry
//!   and `BuildOwner::service_layout_builders`, whose entry doc names this
//!   header as its second consumer.
//! - This module: the element that mints the cell, installs it on the render
//!   object its first build creates, registers `RenderId -> (ElementId, cell)`,
//!   and, between layout passes, rebuilds its child by handing the *published*
//!   shrink state to a [`SliverPersistentHeaderDelegate`].
//!
//! # Same-frame settling
//!
//! Identical to [`LayoutBuilder`](super::layout_builder::LayoutBuilder)'s
//! fixpoint, with shrink state in place of box constraints:
//!
//! ```text
//! run_layout      → PersistentHeaderCore publishes (shrink, overlaps),
//!                   raises needs_build iff the pair changed
//! service_*       → this element rebuilds; delegate.build(shrink, overlaps)
//!                   produces the child; reconcile mounts it; cell.commit()
//! run_layout      → the fresh child is laid out at the new extent
//! service_*       → pair republished == committed ⇒ clean ⇒ converges
//! ```
//!
//! # The first build has no shrink state, and does not invent any
//!
//! Before the first layout pass nothing has published — the shrink offset
//! depends on a scroll offset that does not exist yet. The element builds **no
//! child** for that one pass rather than guessing `0.0`: the render object
//! sizes from its extents alone, publishes, and the fixpoint builds the real
//! child in the same frame. Same rule, same reason, as `LayoutBuilder`'s
//! constraints (ADR-0017).
//!
//! # Public surface
//!
//! [`SliverPersistentHeaderDelegate`] and the four concrete views are public:
//! `flui-widgets`' `SliverPersistentHeader` facade composes over them, picking
//! the view type from its `pinned`/`floating` flags so that flipping a flag is
//! a view-type change the reconciler answers by replacement — never an
//! in-place update against a render object of the wrong variant.
//!
//! The servicing *timing* is a between-passes fixpoint rather than an
//! inside-layout child update, because FLUI's layout walk holds
//! `&mut RenderTree` (ADR-0017's rejected alternatives).

use std::{marker::PhantomData, rc::Rc};

use flui_animation::AnimationController;
use flui_objects::{
    FloatingHeaderSnapConfiguration, HeaderShrinkCell, OverScrollHeaderStretchConfiguration,
    RenderSliverFloatingPersistentHeader, RenderSliverFloatingPinnedPersistentHeader,
    RenderSliverPinnedPersistentHeader, RenderSliverScrollingPersistentHeader, SnapCommand,
};
use flui_rendering::protocol::SliverProtocol;

use super::{
    Variable,
    behavior::{ElementBehavior, RenderBehavior, make_build_ctx},
    build_recovery::{build_or_recover, should_build_with_trace, single_child_views},
    generic::ElementCore,
    typed_element::Element,
};
use crate::{
    BoxedView, ElementOwner,
    context::BuildContext,
    view::{RenderView, View},
};

// ============================================================================
// DELEGATE
// ============================================================================

/// Configuration and child factory for a persistent header.
///
/// The header's *box* is owned by the render layer (extent interpolation,
/// pinning, floating, paint clamping); the delegate owns what the header
/// **contains** at a given collapse state. `build` runs between layout passes
/// with the shrink state the render object actually published — never a
/// guessed or stale pair.
///
/// # `should_rebuild` contract
///
/// When a rebuilt widget carries a *different* delegate instance, the new
/// delegate is asked whether the swap is observable. Return `true` whenever
/// the new delegate could produce different content **or different
/// `min_extent`/`max_extent`** — the extents are pushed to the render object
/// on the same update path, so answering `false` freezes both the child and
/// the geometry.
pub trait SliverPersistentHeaderDelegate {
    /// Build the header's content for the given collapse state.
    ///
    /// `shrink_offset` grows from `0.0` (fully expanded) toward
    /// [`max_extent`](Self::max_extent) as the header scrolls away;
    /// `overlaps_content` is `true` while the header overlaps the sliver
    /// after it (the pinned-and-scrolled-under state a shadow usually keys
    /// on).
    fn build(
        &self,
        ctx: &dyn BuildContext,
        shrink_offset: f64,
        overlaps_content: bool,
    ) -> BoxedView;

    /// The extent the header collapses to.
    fn min_extent(&self) -> f64;

    /// The extent the header expands to.
    fn max_extent(&self) -> f64;

    /// The over-scroll stretch behavior for this header, if any.
    ///
    /// `Some` makes the header stretch beyond [`max_extent`](Self::max_extent)
    /// when the scroll view over-scrolls at the start, and runs the
    /// configuration's `on_stretch_trigger` during the layout whose stretch
    /// crosses its offset. Read on every widget update (same path as the
    /// extents), so swapping a delegate
    /// can turn stretching on or off — subject to the same
    /// [`should_rebuild`](Self::should_rebuild) obligation.
    fn stretch_configuration(&self) -> Option<OverScrollHeaderStretchConfiguration> {
        None
    }

    /// The snap behavior for a FLOATING header, if any.
    ///
    /// `Some` gives the floating variants a snap animation (expand or
    /// collapse to the nearest edge when a scroll gesture ends) once a
    /// controller is injected by the widget layer. Ignored by the
    /// non-floating variants. Read on every widget
    /// update, same as [`Self::stretch_configuration`].
    fn snap_configuration(&self) -> Option<FloatingHeaderSnapConfiguration> {
        None
    }

    /// Whether replacing `old` with `self` is observable. See the trait doc
    /// for the obligation this carries.
    fn should_rebuild(
        &self,
        old: &dyn SliverPersistentHeaderDelegate, // the old delegate is inherently type-erased on the view (see SharedHeaderDelegate); a generic parameter here would make the trait non-object-safe and the view un-erasable
    ) -> bool {
        let _ = old;
        true
    }
}

/// The shared delegate handle carried by every persistent-header view.
///
/// `Rc` (not a generic parameter) for the same reason as
/// `LayoutWidgetBuilder`: the view stays cheaply cloneable and object-safe as
/// a `dyn View`, and the delegate stays UI-owner-local under ADR-0027.
pub type SharedHeaderDelegate = Rc<dyn SliverPersistentHeaderDelegate>; // same erasure and ownership shape as LayoutWidgetBuilder — the view must stay cheaply cloneable and object-safe as a dyn View, and the delegate stays UI-owner-local under ADR-0027

// ============================================================================
// RENDER-OBJECT ABSTRACTION (one behavior, four variants)
// ============================================================================

/// The slice of the four persistent-header render objects this element needs:
/// construction from extents, cell installation, and extent refresh.
///
/// Sealed by location — implemented here for exactly the four variants; the
/// pinned/floating *behavior* differences live entirely in the render layer.
pub trait PersistentHeaderRenderObject:
    flui_rendering::traits::RenderObject<SliverProtocol> + 'static
{
    /// Construct with the delegate's extents. No cell yet: the element mints
    /// and installs it right after, in the same first build, because only the
    /// element knows the registry entry the cell must also land in.
    fn create(min_extent: f64, max_extent: f64) -> Self;

    /// Install the shared mailbox this render object publishes shrink state
    /// into on every layout pass.
    fn install_shrink_cell(&mut self, cell: Rc<HeaderShrinkCell>);

    /// Refresh both extents from a rebuilt delegate.
    fn update_extents(
        &mut self,
        min_extent: f64,
        max_extent: f64,
    ) -> flui_rendering::RenderUpdateImpact;

    /// Refresh the over-scroll stretch behavior from a rebuilt delegate.
    fn update_stretch(
        &mut self,
        stretch: Option<OverScrollHeaderStretchConfiguration>,
    ) -> flui_rendering::RenderUpdateImpact;

    /// Install the snap controller and configuration.
    ///
    /// Meaningful only for the floating variants; the others ignore it —
    /// snapping is the floating reveal's settling behavior, and a pinned or
    /// scrolling header has nothing to settle.
    fn install_snap(
        &mut self,
        controller: Option<AnimationController>,
        configuration: Option<FloatingHeaderSnapConfiguration>,
    );

    /// Deliver the widget layer's current snap command, if any. Floating
    /// variants apply it epoch-idempotently (`apply_snap_command` on the
    /// floating render objects) and return `LAYOUT` when a settle is owed to
    /// the next layout pass; the others ignore it, same rationale as
    /// [`Self::install_snap`].
    fn deliver_snap(&mut self, command: Option<SnapCommand>) -> flui_rendering::RenderUpdateImpact;
}

/// Emit the [`PersistentHeaderRenderObject`] implementation for one header
/// variant.
///
/// All four variants construct from extents, adopt the delegate's extents and
/// stretch configuration, and install the shrink cell the same way; only the
/// floating pair also receives snap state. `create` takes the optional
/// controller the floating constructors require, so it is spelled out per
/// variant here.
macro_rules! persistent_header_render_object {
    ($header:ty, snap, $create:expr) => {
        impl PersistentHeaderRenderObject for $header {
            fn create(min_extent: f64, max_extent: f64) -> Self {
                $create(min_extent, max_extent)
            }

            fn install_shrink_cell(&mut self, cell: Rc<HeaderShrinkCell>) {
                self.set_shrink_cell(cell);
            }

            fn update_extents(
                &mut self,
                min_extent: f64,
                max_extent: f64,
            ) -> flui_rendering::RenderUpdateImpact {
                self.set_min_extent(min_extent) | self.set_max_extent(max_extent)
            }

            fn update_stretch(
                &mut self,
                stretch: Option<OverScrollHeaderStretchConfiguration>,
            ) -> flui_rendering::RenderUpdateImpact {
                self.set_stretch_configuration(stretch)
            }

            fn install_snap(
                &mut self,
                controller: Option<AnimationController>,
                configuration: Option<FloatingHeaderSnapConfiguration>,
            ) {
                self.set_snap_controller(controller);
                self.set_snap_configuration(configuration);
            }

            fn deliver_snap(
                &mut self,
                command: Option<SnapCommand>,
            ) -> flui_rendering::RenderUpdateImpact {
                command.map_or(flui_rendering::RenderUpdateImpact::NONE, |command| {
                    self.apply_snap_command(command)
                })
            }
        }
    };
    ($header:ty, plain, $create:expr) => {
        impl PersistentHeaderRenderObject for $header {
            fn create(min_extent: f64, max_extent: f64) -> Self {
                $create(min_extent, max_extent)
            }

            fn install_shrink_cell(&mut self, cell: Rc<HeaderShrinkCell>) {
                self.set_shrink_cell(cell);
            }

            fn update_extents(
                &mut self,
                min_extent: f64,
                max_extent: f64,
            ) -> flui_rendering::RenderUpdateImpact {
                self.set_min_extent(min_extent) | self.set_max_extent(max_extent)
            }

            fn update_stretch(
                &mut self,
                stretch: Option<OverScrollHeaderStretchConfiguration>,
            ) -> flui_rendering::RenderUpdateImpact {
                self.set_stretch_configuration(stretch)
            }

            // Not floating: nothing to settle, so `snapConfiguration` is
            // ignored.
            fn install_snap(
                &mut self,
                _controller: Option<AnimationController>,
                _configuration: Option<FloatingHeaderSnapConfiguration>,
            ) {
            }

            fn deliver_snap(
                &mut self,
                _command: Option<SnapCommand>,
            ) -> flui_rendering::RenderUpdateImpact {
                flui_rendering::RenderUpdateImpact::NONE
            }
        }
    };
}

persistent_header_render_object!(RenderSliverScrollingPersistentHeader, plain, Self::new);
persistent_header_render_object!(RenderSliverPinnedPersistentHeader, plain, Self::new);
persistent_header_render_object!(
    RenderSliverFloatingPersistentHeader,
    snap,
    |min_extent, max_extent| Self::new(min_extent, max_extent, None)
);
persistent_header_render_object!(
    RenderSliverFloatingPinnedPersistentHeader,
    snap,
    |min_extent, max_extent| Self::new(min_extent, max_extent, None)
);

// ============================================================================
// VIEW (generic over the four variants)
// ============================================================================

/// One persistent-header view, parameterised by which render variant carries
/// it.
///
/// Not used directly by applications — `flui-widgets`' `SliverPersistentHeader`
/// facade picks the concrete alias from its `pinned`/`floating` flags. The
/// aliases are distinct *types*, so flipping a flag reconciles as
/// teardown-and-replace: an in-place update could never migrate a pinned
/// render object into a floating one.
pub struct PersistentHeaderView<R> {
    delegate: SharedHeaderDelegate,
    /// The widget layer's already-built, registry-driven snap controller
    /// (the controller lifecycle lives where the ambient registry does).
    /// `None` for non-floating variants and for floating headers whose
    /// delegate declares no snap.
    snap_controller: Option<AnimationController>,
    /// The widget layer's current snap command, redelivered on every update
    /// and applied epoch-idempotently by the floating render objects.
    snap_command: Option<SnapCommand>,
    _variant: PhantomData<fn() -> R>,
}

/// The scrolling (neither pinned nor floating) variant.
pub type ScrollingPersistentHeaderView =
    PersistentHeaderView<RenderSliverScrollingPersistentHeader>;
/// The pinned variant.
pub type PinnedPersistentHeaderView = PersistentHeaderView<RenderSliverPinnedPersistentHeader>;
/// The floating variant.
pub type FloatingPersistentHeaderView = PersistentHeaderView<RenderSliverFloatingPersistentHeader>;
/// The floating + pinned variant.
pub type FloatingPinnedPersistentHeaderView =
    PersistentHeaderView<RenderSliverFloatingPinnedPersistentHeader>;

impl<R> PersistentHeaderView<R> {
    /// Wrap a delegate in this variant.
    #[must_use]
    pub fn new(delegate: SharedHeaderDelegate) -> Self {
        Self {
            delegate,
            snap_controller: None,
            snap_command: None,
            _variant: PhantomData,
        }
    }

    /// Attach the widget layer's snap controller. See the field doc.
    #[must_use]
    pub fn snap_controller(mut self, controller: Option<AnimationController>) -> Self {
        self.snap_controller = controller;
        self
    }

    /// Attach the widget layer's current snap command. See the field doc.
    #[must_use]
    pub fn snap_command(mut self, command: Option<SnapCommand>) -> Self {
        self.snap_command = command;
        self
    }
}

impl<R> Clone for PersistentHeaderView<R> {
    fn clone(&self) -> Self {
        Self {
            delegate: Rc::clone(&self.delegate),
            snap_controller: self.snap_controller.clone(),
            snap_command: self.snap_command,
            _variant: PhantomData,
        }
    }
}

impl<R> std::fmt::Debug for PersistentHeaderView<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistentHeaderView")
            .field("min_extent", &self.delegate.min_extent())
            .field("max_extent", &self.delegate.max_extent())
            .finish_non_exhaustive()
    }
}

impl<R: PersistentHeaderRenderObject> RenderView for PersistentHeaderView<R> {
    type Protocol = SliverProtocol;
    type RenderObject = R;

    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        let mut render_object = R::create(self.delegate.min_extent(), self.delegate.max_extent());
        // Impact is irrelevant on a freshly created object — it has never
        // been laid out, so there is nothing to invalidate yet.
        let _ = render_object.update_stretch(self.delegate.stretch_configuration());
        render_object.install_snap(
            self.snap_controller.clone(),
            self.delegate.snap_configuration(),
        );
        let _ = render_object.deliver_snap(self.snap_command);
        render_object
    }

    /// Refresh the extents; the child is rebuilt by `build_into_views`, and
    /// the cell survives rebuilds untouched (same invariant as
    /// `LayoutBuilder`).
    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.install_snap(
            self.snap_controller.clone(),
            self.delegate.snap_configuration(),
        );
        render_object.deliver_snap(self.snap_command)
            | render_object.update_extents(self.delegate.min_extent(), self.delegate.max_extent())
            | render_object.update_stretch(self.delegate.stretch_configuration())
    }

    /// The child is produced by `build_into_views` from the published shrink
    /// state, not carried on the view. Same invariant as `LayoutBuilder`.
    fn has_children(&self) -> bool {
        false
    }

    fn visit_child_views(&self, _visitor: &mut dyn FnMut(&BoxedView)) {}
}

impl<R: PersistentHeaderRenderObject> View for PersistentHeaderView<R> {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        // Custom behavior (not the generic `RenderBehavior`) so the first build
        // mints, installs and registers the shrink cell and every build reads
        // the published shrink state.
        crate::element::ElementKind::RenderVariable(Box::new(PersistentHeaderElement::new(
            self,
            PersistentHeaderBehavior::new(),
        )))
    }

    /// Skip when the delegate is the same instance, or when a distinct
    /// delegate declares the swap unobservable — `should_rebuild`'s contract
    /// obliges it to answer `true` if content *or extents* could differ, so
    /// skipping on `false` also safely skips the extent refresh.
    fn should_skip_rebuild(&self, previous: &Self) -> bool {
        // A fresh snap command must reach `update_render_object` even when
        // the delegate is unchanged — skipping here would drop it.
        if self.snap_command != previous.snap_command {
            return false;
        }
        Rc::ptr_eq(&self.delegate, &previous.delegate)
            || !self.delegate.should_rebuild(previous.delegate.as_ref())
    }

    fn uncompared(&self) -> Option<&'static str> {
        None
    }
}

impl<R: PersistentHeaderRenderObject> crate::element::RenderElementBase
    for PersistentHeaderElement<R>
{
}

/// The concrete element type for one persistent-header variant.
pub(crate) type PersistentHeaderElement<R> =
    Element<PersistentHeaderView<R>, Variable, PersistentHeaderBehavior<R>>;

// ============================================================================
// BEHAVIOR
// ============================================================================

/// Element behavior for [`PersistentHeaderView`].
///
/// Wraps the generic [`RenderBehavior`] for render-object creation / disposal
/// and adds the seam: cell mint + install + registry lifecycle, and a
/// `build_into_views` that reads the published shrink state.
pub(crate) struct PersistentHeaderBehavior<R: PersistentHeaderRenderObject> {
    /// Handles render-object creation, attachment, and removal.
    inner: RenderBehavior<PersistentHeaderView<R>>,
    /// The mailbox shared with the render object. `None` until the first build
    /// mints it and installs it on the render object it created.
    cell: Option<Rc<HeaderShrinkCell>>,
}

impl<R: PersistentHeaderRenderObject> std::fmt::Debug for PersistentHeaderBehavior<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistentHeaderBehavior")
            .field("render_id", &self.inner.render_id)
            .field("published", &self.cell.as_ref().and_then(|c| c.shrink()))
            .finish_non_exhaustive()
    }
}

impl<R: PersistentHeaderRenderObject> PersistentHeaderBehavior<R> {
    pub(crate) fn new() -> Self {
        Self {
            inner: RenderBehavior::new(),
            cell: None,
        }
    }
}

impl<R: PersistentHeaderRenderObject> PersistentHeaderBehavior<R> {
    /// Create the render object, then mint the cell, install it, and register
    /// it under the render id.
    fn create(
        &mut self,
        core: &mut ElementCore<PersistentHeaderView<R>, Variable>,
        owner: &mut ElementOwner<'_>,
    ) {
        // Step 1: the inner behavior creates and inserts the render object.
        self.inner.create(core, owner);

        let Some(render_id) = self.inner.render_id else {
            tracing::warn!(
                "PersistentHeaderBehavior::create: no render object was created \
                 (no PipelineOwner?); the shrink seam is inert for this element"
            );
            return;
        };

        // Step 2: mint the mailbox and install it on the render object. The
        // element mints (unlike `RenderLayoutBuilder`, whose constructor owns
        // its cell) because the same `Rc` must also land in the registry
        // below; one mailbox, two holders, minted where both are in reach.
        let cell = Rc::new(HeaderShrinkCell::new());
        let installed = core.pipeline_owner().is_some_and(|pipeline| {
            pipeline.with_mut(|owner| {
                owner
                    .update_render_object::<R>(render_id, |render_object| {
                        render_object.install_shrink_cell(Rc::clone(&cell));
                        flui_rendering::RenderUpdateImpact::NONE
                    })
                    .is_some()
            })
        });

        if !installed {
            tracing::warn!(
                ?render_id,
                "PersistentHeaderBehavior::create: could not install the shrink cell \
                 on the render object"
            );
            return;
        }

        // Step 3: register. `self_id` is stamped by `ElementTree::insert`,
        // before any build.
        let Some(self_id) = core.self_id() else {
            tracing::warn!(
                ?render_id,
                "PersistentHeaderBehavior::create: no self_id stamped; cannot register"
            );
            return;
        };

        self.cell = Some(Rc::clone(&cell));
        owner.register_layout_builder(render_id, self_id, cell);
    }
}

impl<R: PersistentHeaderRenderObject> ElementBehavior<PersistentHeaderView<R>, Variable>
    for PersistentHeaderBehavior<R>
{
    fn debug_kind(&self) -> &'static str {
        "PersistentHeaderElement"
    }

    fn render_id(&self) -> Option<flui_foundation::RenderId> {
        self.inner.render_id
    }

    /// Build the child from the shrink state the render object published.
    ///
    /// Runs inside `BuildOwner::service_layout_builders`' `build_scope`, i.e.
    /// *between* layout passes, with no pipeline lock and no arena borrow
    /// held.
    fn build_into_views(
        &mut self,
        core: &mut ElementCore<PersistentHeaderView<R>, Variable>,
        owner: &mut ElementOwner<'_>,
    ) -> crate::view::ChildViews {
        if !should_build_with_trace(core.state(), "PersistentHeaderBehavior") {
            return crate::view::ChildViews::none();
        }
        if self.inner.render_id.is_none() {
            self.create(core, owner);
        }

        // No layout pass has run yet, so no shrink state exists. Build no
        // child rather than guessing `0.0`: the render object sizes from its
        // extents alone for this single pass, publishes, and the fixpoint
        // rebuilds us with the real pair before the frame paints.
        let Some(shrink) = self.cell.as_ref().and_then(|cell| cell.shrink()) else {
            tracing::debug!(
                "PersistentHeaderBehavior: no shrink state published yet — deferring the \
                 child to this frame's next fixpoint pass"
            );
            core.clear_dirty();
            return crate::view::ChildViews::none();
        };

        let ctx_choice = make_build_ctx(core.state(), owner);
        let ctx = ctx_choice.as_ctx();
        let view = core.view();
        let child_view = build_or_recover(
            core.building(),
            owner,
            "PersistentHeaderElement",
            &mut || {
                view.delegate
                    .build(ctx, shrink.shrink_offset, shrink.overlaps_content)
            },
        );
        single_child_views(core.state(), child_view, "PersistentHeaderBehavior")
    }

    /// Unregister before the render object is disposed.
    ///
    /// `service_layout_builders` also prunes entries whose element or render
    /// node has vanished, but that is a safety net for reconcile races, not
    /// the cleanup path.
    fn on_unmount(
        &mut self,
        core: &mut ElementCore<PersistentHeaderView<R>, Variable>,
        owner: &mut ElementOwner<'_>,
    ) {
        if let Some(render_id) = self.inner.render_id {
            owner.unregister_layout_builder(render_id);
        }
        self.cell = None;
        self.inner.on_unmount(core, owner);
    }

    fn on_update(
        &mut self,
        core: &ElementCore<PersistentHeaderView<R>, Variable>,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        // This behavior builds its child itself and never reaches
        // `RenderBehavior::build_into_views`, which pushes a swapped view's
        // configuration for every other render element: push it here. Its
        // `update_render_object` reads no inherited data, so the tree-less
        // context of an update loses nothing.
        self.inner.push_config(core, owner);
    }
}
