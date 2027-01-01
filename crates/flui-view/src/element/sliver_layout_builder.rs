//! The `SliverLayoutBuilder` view and its element, the sliver twin of
//! [`LayoutBuilder`](super::LayoutBuilder).
//!
//! # What this wires together
//!
//! - `owner/layout_builder.rs`: `BuildOwner::service_layout_builders` and the
//!   bounded layout↔build fixpoint, shared with `LayoutBuilder` and the
//!   persistent headers: the registry holds any `BuildDuringLayoutCell`.
//! - `flui_objects::RenderSliverLayoutBuilder`: the render half, which
//!   publishes its `SliverConstraints` into a shared [`SliverConstraintsCell`]
//!   on every layout pass and takes its child's geometry.
//! - This module: the element that owns the cell, registers
//!   `RenderId -> (ElementId, cell)` at its first build, and, between layout
//!   passes, rebuilds its child by handing what was published to the user
//!   builder.
//!
//! The element is the box element's twin rather than a generic over protocol,
//! constraints, cell and render object: the box element hard-codes all four,
//! and the behaviour both need (the registry, the fixpoint, delivery of a
//! rebuild requested during layout) lives in the owner, held once for both.
//!
//! # The first build has no constraints, and does not invent any
//!
//! Before the first layout pass nothing has been published, so the element
//! builds no child; `RenderSliverLayoutBuilder` reports zero geometry for that
//! one pass, publishes, and the fixpoint's next iteration builds the child in
//! the same frame.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_objects::{
    RenderSliverLayoutBuilder, RenderSliverToBoxAdapter, SliverBuildInput, SliverConstraintsCell,
    SliverLayoutDimensions,
};
use flui_rendering::{constraints::SliverConstraints, protocol::SliverProtocol};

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
    view::{IntoView, RenderView, View, ViewExt},
};

// ============================================================================
// VIEW CONFIG
// ============================================================================

/// An erased builder closure that builds a sliver from an `I`.
type BuildFrom<I> = Rc<dyn Fn(&dyn BuildContext, I) -> BoxedView>;

/// The erased builder closure of a [`SliverLayoutBuilder`], by what it is
/// built from.
#[derive(Clone)]
enum SliverWidgetBuilder {
    /// Built from the dimensions; rebuilt when they change.
    Dimensions(BuildFrom<SliverLayoutDimensions>),
    /// Built from the whole constraints; rebuilt when they change.
    Constraints(BuildFrom<SliverConstraints>),
}

impl SliverWidgetBuilder {
    fn input(&self) -> SliverBuildInput {
        match self {
            Self::Dimensions(_) => SliverBuildInput::Dimensions,
            Self::Constraints(_) => SliverBuildInput::Constraints,
        }
    }

    fn build(&self, ctx: &dyn BuildContext, constraints: SliverConstraints) -> BoxedView {
        match self {
            Self::Dimensions(builder) => builder(ctx, SliverLayoutDimensions::of(&constraints)),
            Self::Constraints(builder) => builder(ctx, constraints),
        }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Dimensions(a), Self::Dimensions(b)) => Rc::ptr_eq(a, b),
            (Self::Constraints(a), Self::Constraints(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// A sliver whose child sliver is built from the layout information its
/// viewport gives it.
///
/// The builder runs during layout with the real incoming information, and its
/// sliver is laid out with the same constraints and painted in the same
/// frame. The builder's geometry is its child's.
///
/// Two constructors say what the builder is built from, and so what rebuilds
/// it:
///
/// - [`new`](Self::new) hands it [`SliverLayoutDimensions`] (the cross-axis
///   extent, the viewport's main-axis extent, the axis and growth
///   directions), which change only when the viewport is resized or turned:
///   a scroll does not rebuild it.
/// - [`of_constraints`](Self::of_constraints) hands it the whole
///   [`SliverConstraints`], which carry the scroll offset and change on every
///   scroll step: it rebuilds on each one.
///
/// Either form also rebuilds when the widget is rebuilt with a new builder or
/// a dependency the builder read changes. A rebuild requested while a layout
/// pass runs is delivered before the frame paints or in the next frame.
/// A builder that panics is replaced by the error view, laid out in a box
/// adapter sliver.
///
/// Before its first build the builder lays out once with no child and zero
/// geometry, and the viewport publishes that pass's dimensions: a scroll
/// offset set before the first frame
/// (`ScrollController::with_initial_scroll_offset`) is clamped to 0 and
/// stays there. `docs/gaps.md` tracks it under "A layout builder in a scroll
/// view loses the scroll offset set before the first frame".
///
/// ```
/// use flui_view::BoxedView;
/// use flui_view::element::SliverLayoutBuilder;
///
/// /// `grid` where the viewport is wider than 600 logical pixels, else `list`;
/// /// both are slivers.
/// fn adaptive(grid: BoxedView, list: BoxedView) -> SliverLayoutBuilder {
///     SliverLayoutBuilder::new(move |_ctx, dimensions| {
///         if dimensions.cross_axis_extent > 600.0 {
///             grid.clone()
///         } else {
///             list.clone()
///         }
///     })
/// }
/// ```
#[derive(Clone)]
pub struct SliverLayoutBuilder {
    builder: SliverWidgetBuilder,
    site: CreationSite,
}

impl SliverLayoutBuilder {
    /// Build a sliver from the dimensions the viewport gives it; a scroll does
    /// not rebuild it.
    #[track_caller]
    pub fn new<F, R>(builder: F) -> Self
    where
        F: Fn(&dyn BuildContext, SliverLayoutDimensions) -> R + 'static,
        R: IntoView,
    {
        Self {
            builder: SliverWidgetBuilder::Dimensions(Rc::new(move |ctx, dimensions| {
                builder(ctx, dimensions).into_view().boxed()
            })),
            site: CreationSite::here(),
        }
    }

    /// Build a sliver from its whole constraints. They carry the scroll
    /// offset, so the builder runs again on every scroll step; prefer
    /// [`new`](Self::new) unless the sliver depends on the offset.
    #[track_caller]
    pub fn of_constraints<F, R>(builder: F) -> Self
    where
        F: Fn(&dyn BuildContext, SliverConstraints) -> R + 'static,
        R: IntoView,
    {
        Self {
            builder: SliverWidgetBuilder::Constraints(Rc::new(move |ctx, constraints| {
                builder(ctx, constraints).into_view().boxed()
            })),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for SliverLayoutBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverLayoutBuilder")
            .field("input", &self.builder.input())
            .finish_non_exhaustive()
    }
}

// ============================================================================
// RenderView impl
// ============================================================================

impl RenderView for SliverLayoutBuilder {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverLayoutBuilder;

    /// Mints the render object and the cell it publishes into. The build that
    /// creates it reads the cell back out of the render object, so a view
    /// rebuilt by its parent never orphans the cell the registry holds.
    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSliverLayoutBuilder::new(Rc::new(SliverConstraintsCell::new(self.builder.input())))
    }

    /// A widget rebuilt with the other constructor changes what the cell
    /// compares. The element's rebuild with the new builder waits for this
    /// frame's layout to publish, so no layout is requested.
    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.cell().set_input(self.builder.input());
        flui_rendering::RenderUpdateImpact::NONE
    }

    /// The child is produced by `build_into_views` from the published
    /// constraints, not carried on the view.
    fn has_children(&self) -> bool {
        false
    }

    fn visit_child_views(&self, _visitor: &mut dyn FnMut(&BoxedView)) {}
}

impl View for SliverLayoutBuilder {
    fn create_element(self: Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::RenderVariable(Box::new(SliverLayoutBuilderElement::new(
            self,
            SliverLayoutBuilderBehavior::new(),
        )))
    }

    fn should_skip_rebuild(&self, previous: &Self) -> bool {
        self.builder.same(&previous.builder)
    }

    fn uncompared(&self) -> Option<&'static str> {
        None
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// The sliver a panicking builder's error view is mounted in: the error view
/// is a box, and a [`SliverLayoutBuilder`] lays its child out as a sliver.
#[derive(Clone)]
struct SliverErrorAdapter {
    child: BoxedView,
}

impl RenderView for SliverErrorAdapter {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverToBoxAdapter;

    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSliverToBoxAdapter::new()
    }

    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl View for SliverErrorAdapter {
    fn create_element(self: Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }
}

/// Routes the custom behavior into `ElementKind::RenderVariable`, which the
/// `RenderBehavior` blanket impl does not cover.
impl crate::element::RenderElementBase for SliverLayoutBuilderElement {}

/// The concrete element type for [`SliverLayoutBuilder`].
pub(crate) type SliverLayoutBuilderElement =
    Element<SliverLayoutBuilder, Variable, SliverLayoutBuilderBehavior>;

// ============================================================================
// BEHAVIOR
// ============================================================================

/// Element behavior for [`SliverLayoutBuilder`]: the generic
/// [`RenderBehavior`] for the render object's lifecycle, plus the registry
/// entry and a `build_into_views` that reads the published constraints.
pub(crate) struct SliverLayoutBuilderBehavior {
    inner: RenderBehavior<SliverLayoutBuilder>,
    /// The cell shared with the render object; `None` until the first build
    /// reads it back out of the render object it created.
    cell: Option<Rc<SliverConstraintsCell>>,
}

impl std::fmt::Debug for SliverLayoutBuilderBehavior {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverLayoutBuilderBehavior")
            .field("render_id", &self.inner.render_id)
            .field(
                "published",
                &self.cell.as_ref().and_then(|cell| cell.dimensions()),
            )
            .finish_non_exhaustive()
    }
}

impl SliverLayoutBuilderBehavior {
    pub(crate) fn new() -> Self {
        Self {
            inner: RenderBehavior::new(),
            cell: None,
        }
    }
}

impl SliverLayoutBuilderBehavior {
    /// Create the render object, then register its cell under its `RenderId`.
    fn create(
        &mut self,
        core: &mut ElementCore<SliverLayoutBuilder, Variable>,
        owner: &mut ElementOwner<'_>,
    ) {
        self.inner.create(core, owner);

        let Some(render_id) = self.inner.render_id else {
            tracing::warn!(
                "SliverLayoutBuilderBehavior::create: no render object was created \
                 (no PipelineOwner?); the layout-builder seam is inert for this element"
            );
            return;
        };

        let cell = core.pipeline_owner().and_then(|pipeline| {
            pipeline.with(|owner| {
                owner
                    .render_object::<RenderSliverLayoutBuilder>(render_id)
                    .map(|render_object| Rc::clone(render_object.cell()))
            })
        });

        let Some(cell) = cell else {
            tracing::warn!(
                ?render_id,
                "SliverLayoutBuilderBehavior::create: could not read the constraints cell \
                 back from the render object"
            );
            return;
        };

        // `self_id` is stamped by `ElementTree::insert`, before any build.
        let Some(self_id) = core.self_id() else {
            tracing::warn!(
                ?render_id,
                "SliverLayoutBuilderBehavior::create: no self_id stamped; cannot register"
            );
            return;
        };

        self.cell = Some(Rc::clone(&cell));
        owner.register_layout_builder(render_id, self_id, cell);
    }
}

impl ElementBehavior<SliverLayoutBuilder, Variable> for SliverLayoutBuilderBehavior {
    fn debug_kind(&self) -> &'static str {
        "SliverLayoutBuilderElement"
    }

    fn render_id(&self) -> Option<flui_foundation::RenderId> {
        self.inner.render_id
    }

    /// Build the child from the constraints the render object published.
    ///
    /// Runs inside `BuildOwner::service_layout_builders`' `build_scope`, between
    /// layout passes, with no pipeline lock and no arena borrow held. A frame's
    /// build defers this element, which is its own layout-builder scope, to that
    /// pass even when the widget itself was rebuilt, so the builder reads the
    /// constraints this frame's layout published.
    fn build_into_views(
        &mut self,
        core: &mut ElementCore<SliverLayoutBuilder, Variable>,
        owner: &mut ElementOwner<'_>,
    ) -> crate::view::ChildViews {
        if !should_build_with_trace(core.state(), "SliverLayoutBuilderBehavior") {
            return crate::view::ChildViews::none();
        }
        if self.inner.render_id.is_none() {
            self.create(core, owner);
        }

        let Some(constraints) = self.cell.as_ref().and_then(|cell| cell.constraints()) else {
            tracing::debug!(
                "SliverLayoutBuilderBehavior: no constraints published yet; deferring the \
                 child to this frame's next fixpoint pass"
            );
            core.clear_dirty();
            return crate::view::ChildViews::none();
        };

        let ctx_choice = make_build_ctx(core.state(), owner);
        let ctx = ctx_choice.as_ctx();
        let view = core.view();
        let built = Cell::new(false);
        let child_view = build_or_recover(
            core.building(),
            owner,
            "SliverLayoutBuilderElement",
            &mut || {
                let child = view.builder.build(ctx, constraints);
                built.set(true);
                child
            },
        );
        // A panicking builder is replaced by a box error view, which this
        // sliver cannot lay out: it goes in as the child of a box adapter.
        let child_view = if built.get() {
            child_view
        } else {
            SliverErrorAdapter { child: child_view }.boxed()
        };
        single_child_views(core.state(), child_view, "SliverLayoutBuilderBehavior")
    }

    /// Unregister before the render object is disposed; the registry's pruning
    /// of vanished entries is a safety net, not the cleanup path.
    fn on_unmount(
        &mut self,
        core: &mut ElementCore<SliverLayoutBuilder, Variable>,
        owner: &mut ElementOwner<'_>,
    ) {
        if let Some(render_id) = self.inner.render_id {
            owner.unregister_layout_builder(render_id);
        }
        self.cell = None;
        self.inner.on_unmount(core, owner);
    }

    /// This behavior builds its child itself and never reaches
    /// `RenderBehavior::build_into_views`, which pushes a swapped view's
    /// configuration for every other render element, so it pushes it here.
    fn on_update(
        &mut self,
        core: &ElementCore<SliverLayoutBuilder, Variable>,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        self.inner.push_config(core, owner);
    }
}
