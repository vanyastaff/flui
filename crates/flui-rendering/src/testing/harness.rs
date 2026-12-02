//! The symmetric render-object test harness.
//!
//! [`RenderTester`] is a small config (a [`TreeNode`] spec plus root
//! constraints) that builds a real [`PipelineOwner`] and drives it to one
//! of three depths, chosen by symmetric verbs that mirror the pipeline's own
//! methods:
//!
//! - [`run_mount`](RenderTester::run_mount) -> [`LayoutRun`]: the tree
//!   mounted and not laid out, for what a render object describes before its
//!   first layout; [`relayout`](LayoutRun::relayout) lays it out;
//! - [`run_layout`](RenderTester::run_layout) -> [`LayoutRun`]: stops at the
//!   `Layout` phase, for inspecting committed geometry/offsets without a
//!   full frame (Box and Sliver alike);
//! - [`run_frame`](RenderTester::run_frame) -> [`FrameRun`]: a full frame
//!   (layout -> compositing -> paint -> semantics), adding layer-tree structure, picture
//!   bounds, dirty-state checks, and multi-frame helpers ([`pump`](FrameRun::pump),
//!   [`pump_frames`](FrameRun::pump_frames), [`advance_layout`](FrameRun::advance_layout),
//!   [`advance_paint`](FrameRun::advance_paint), [`simulate`](FrameRun::simulate)).
//!
//! Both run results implement [`Probe`], so Box and Sliver are inspected
//! through the identical surface. They are two types because only a full
//! frame has a layer tree: a layout run that answered layer-tree queries
//! would answer them about a frame that never painted.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Rect, Size};
use flui_layer::LayerTree;

use crate::{
    constraints::BoxConstraints,
    error::RenderError,
    pipeline::PipelineOwner,
    testing::{
        inspect::{self, Probe},
        report::FrameReport,
        tree::{self, RenderLabelRegistry, TreeNode},
    },
};

/// Default root constraints when a test does not specify any: a loose
/// `0..=800 x 0..=600` box, large enough that most trees lay out at their
/// natural size.
fn default_constraints() -> BoxConstraints {
    BoxConstraints::new(0.0, 800.0, 0.0, 600.0)
}

/// Marks `id` for repaint: compositing bits (layer structure may change when
/// paint effects like opacity cross the fully-opaque threshold) then paint.
fn mark_needs_paint(owner: &mut PipelineOwner, id: RenderId) {
    owner.mark_needs_compositing_bits_update(id);
    owner.mark_needs_paint(id);
}

/// Lays out `owner` and recomputes its compositing bits, the phases a run
/// takes before it paints.
fn lay_out_and_composite(owner: &mut PipelineOwner) {
    let mut layout = owner.layout_pass();
    layout
        .run_layout()
        .expect("run_layout must succeed for a well-formed test tree");
    layout.into_compositing().run_compositing();
}

/// Paints `owner`, already laid out and composited, into `writer`.
fn paint(owner: &mut PipelineOwner, writer: &mut flui_layer::SceneWriter<'_>) {
    owner
        .layout_pass()
        .into_compositing()
        .into_paint()
        .run_paint(writer)
        .expect("run_paint must succeed for a well-formed test tree");
}

/// Assembles the semantics of `owner`, already painted.
fn assemble_semantics(owner: &mut PipelineOwner) {
    owner
        .layout_pass()
        .into_compositing()
        .into_paint()
        .into_semantics()
        .run_semantics()
        .expect("run_semantics must succeed for a well-formed test tree");
}

/// Downcasts the render object at `id` to `T` and runs `edit`, returning
/// whatever `edit` returns.
///
/// Dispatches on the node's Box/Sliver protocol; `T` must match the concrete
/// type stored at `id`.
///
/// Panics if the id is stale or is not a `T`.
pub fn edit_render_object<T: 'static, R>(
    owner: &mut PipelineOwner,
    id: RenderId,
    edit: impl FnOnce(&mut T) -> R,
) -> R {
    let mut output = None;
    let found = owner.update_render_object::<T>(id, |render_object| {
        output = Some(edit(render_object));
        crate::RenderUpdateImpact::NONE
    });
    assert!(
        found.is_some(),
        "render id must be live and hold the requested render object type"
    );
    output.expect("BUG: update_render_object ran the edit when it found the object")
}

/// Downcasts the render object at `id` to `T`, runs `update`, and applies the
/// [`RenderUpdateImpact`](crate::RenderUpdateImpact) it reports — the same
/// setter-then-apply seam a widget rebuild drives
/// ([`PipelineOwner::update_render_object`], which this unwraps).
///
/// Dispatches on the node's Box/Sliver protocol; `T` must match the concrete
/// type stored at `id`.
///
/// Panics if the id is stale or is not a `T`.
pub fn update_render_object<T: 'static>(
    owner: &mut PipelineOwner,
    id: RenderId,
    update: impl FnOnce(&mut T) -> crate::RenderUpdateImpact,
) {
    let found = owner.update_render_object::<T>(id, update);
    assert!(
        found.is_some(),
        "render id must be live and hold the requested render object type"
    );
}

/// A configured-but-not-yet-run render-object test.
///
/// Build it with [`mount`](RenderTester::mount), optionally set the root
/// constraints, then pick a run depth.
pub struct RenderTester {
    spec: TreeNode,
    constraints: Option<BoxConstraints>,
    semantics_enabled: bool,
}

impl std::fmt::Debug for RenderTester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderTester")
            .field("spec", &self.spec)
            .field("constraints", &self.constraints)
            .field("semantics_enabled", &self.semantics_enabled)
            .finish()
    }
}

impl RenderTester {
    /// Configures a test from a [`TreeNode`] spec (the root must be a Box
    /// node — see [`crate::testing::tree::mount`]).
    #[must_use]
    pub fn mount(spec: TreeNode) -> Self {
        Self {
            spec,
            constraints: None,
            semantics_enabled: false,
        }
    }

    /// Sets the root constraints applied on the first layout pass.
    #[must_use]
    pub fn with_constraints(mut self, constraints: BoxConstraints) -> Self {
        self.constraints = Some(constraints);
        self
    }

    /// Sets tight root constraints forcing the root to exactly `size`.
    #[must_use]
    pub fn with_size(mut self, size: Size) -> Self {
        self.constraints = Some(BoxConstraints::tight(size));
        self
    }

    /// Enables semantics on the built [`PipelineOwner`] before any phase
    /// runs (lazily creates a `SemanticsOwner`, see flui-semantics ARCHITECTURE.md, semantics assembly).
    ///
    /// Without this, `run_semantics` (and therefore [`Self::run_to_semantics`]
    /// / [`Self::run_frame`]'s semantics phase) is a no-op — semantics stays
    /// disabled by default so every other harness test is unaffected.
    #[must_use]
    pub fn with_semantics_enabled(mut self) -> Self {
        self.semantics_enabled = true;
        self
    }

    /// Builds the owner, mounts the spec, and seeds the root + constraints.
    fn build(self) -> (PipelineOwner, RenderId, RenderLabelRegistry) {
        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        let (root_id, registry) = tree::mount(&mut owner, self.spec);
        owner.set_root_id(Some(root_id));
        owner.set_root_constraints(Some(self.constraints.unwrap_or_else(default_constraints)));
        if self.semantics_enabled {
            owner.set_semantics_enabled(true);
        }
        (owner, root_id, registry)
    }

    /// Mounts the tree and lays out nothing: the [`LayoutRun`] holds every render object as its
    /// view configured it, and its [`relayout`](LayoutRun::relayout) runs the first layout.
    #[must_use]
    pub fn run_mount(self) -> LayoutRun {
        let (owner, root_id, registry) = self.build();
        LayoutRun {
            owner,
            root_id,
            registry,
        }
    }

    /// Drives the tree through layout only, returning a [`LayoutRun`].
    #[must_use]
    pub fn run_layout(self) -> LayoutRun {
        let (mut owner, root_id, registry) = self.build();
        owner
            .layout_pass()
            .run_layout()
            .expect("run_layout must succeed for a well-formed test tree");
        LayoutRun {
            owner,
            root_id,
            registry,
        }
    }

    /// Drives the tree through a full frame, returning a [`FrameRun`].
    #[must_use]
    pub fn run_frame(self) -> FrameRun {
        let (mut owner, root_id, registry) = self.build();
        let mut scene = super::SceneHost::new();
        let result = scene.run_frame(&mut owner);
        let layer_tree = result.expect("run_frame must succeed for a well-formed test tree");
        FrameRun {
            owner,
            root_id,
            registry,
            layer_tree,
            scene,
        }
    }

    /// Drives the tree through layout only, returning `Err` on any
    /// [`RenderError`] (e.g. a panicking [`perform_layout_raw`]) instead of
    /// panicking the test process.
    ///
    /// [`perform_layout_raw`]: crate::protocol::RenderObject::perform_layout_raw
    pub fn try_run_layout(self) -> Result<LayoutRun, RenderError> {
        let (mut owner, root_id, registry) = self.build();
        owner.layout_pass().run_layout()?;
        Ok(LayoutRun {
            owner,
            root_id,
            registry,
        })
    }

    /// Drives the tree through a full frame, returning `Err` on any
    /// [`RenderError`] (e.g. a panicking [`paint_raw`]) instead of panicking
    /// the test process.
    ///
    /// [`paint_raw`]: crate::protocol::RenderObject::paint_raw
    pub fn try_run_frame(self) -> Result<FrameRun, RenderError> {
        let (mut owner, root_id, registry) = self.build();
        let mut scene = super::SceneHost::new();
        let result = scene.run_frame(&mut owner);
        let layer_tree = result.map_err(flui_foundation::TreeError::into_error)?;
        Ok(FrameRun {
            owner,
            root_id,
            registry,
            layer_tree,
            scene,
        })
    }
}
/// The result of a [`RenderTester::run_layout`]: a pipeline parked in the
/// `Layout` phase with committed geometry/offsets ready to inspect; or of a
/// [`RenderTester::run_mount`], whose tree is not laid out yet.
#[derive(Debug)]
pub struct LayoutRun {
    owner: PipelineOwner,
    root_id: RenderId,
    registry: RenderLabelRegistry,
}

impl LayoutRun {
    /// The root node's id.
    #[must_use]
    pub fn root(&self) -> RenderId {
        self.root_id
    }

    /// The underlying pipeline owner (escape hatch for advanced inspection).
    #[must_use]
    pub fn owner(&self) -> &PipelineOwner {
        &self.owner
    }

    /// Mutable access to the underlying pipeline owner.
    pub fn owner_mut(&mut self) -> &mut PipelineOwner {
        &mut self.owner
    }

    /// Downcasts the render object at `id` to `T`, runs `edit`, and marks the
    /// node layout-dirty. Pair with [`relayout`](LayoutRun::relayout) to re-run
    /// layout and observe the new geometry — the layout-only analog of
    /// [`FrameRun::update`] + [`FrameRun::pump`].
    ///
    /// Works for Box and Sliver nodes; `T` must match the concrete type at `id`.
    ///
    /// Panics if the id is stale or is not a `T`.
    pub fn update<T: 'static>(&mut self, id: RenderId, edit: impl FnOnce(&mut T)) {
        edit_render_object(&mut self.owner, id, edit);
        self.owner.mark_needs_layout(id);
    }

    /// Downcasts the render object at `id` to `T`, runs `edit`, and marks the
    /// node paint-dirty (opacity, color, transform, … — no layout pass).
    ///
    /// Pair with a full [`FrameRun`] if the change must be painted; layout-only
    /// runs do not execute the paint phase.
    ///
    /// Panics if the id is stale or is not a `T`.
    pub fn update_paint<T: 'static>(&mut self, id: RenderId, edit: impl FnOnce(&mut T)) {
        edit_render_object(&mut self.owner, id, edit);
        mark_needs_paint(&mut self.owner, id);
    }

    /// Marks `id` paint-dirty without mutating its render object.
    pub fn mark_needs_paint(&mut self, id: RenderId) {
        mark_needs_paint(&mut self.owner, id);
    }

    /// Re-runs the layout phase, committing fresh geometry/offsets for any
    /// nodes marked dirty since the previous pass.
    pub fn relayout(&mut self) {
        self.owner
            .layout_pass()
            .run_layout()
            .expect("relayout must succeed for a well-formed test tree");
    }
}

impl Probe for LayoutRun {
    fn pipeline(&self) -> &PipelineOwner {
        &self.owner
    }

    fn registry(&self) -> &RenderLabelRegistry {
        &self.registry
    }
}

/// The result of a [`RenderTester::run_frame`]: a pipeline returned to
/// `Idle` plus the layer tree the frame produced.
#[derive(Debug)]
pub struct FrameRun {
    owner: PipelineOwner,
    root_id: RenderId,
    registry: RenderLabelRegistry,
    layer_tree: Option<LayerTree>,
    /// The scene the frames are applied to.
    scene: super::SceneHost,
}

impl FrameRun {
    /// The root node's id.
    #[must_use]
    pub fn root(&self) -> RenderId {
        self.root_id
    }

    /// Whether the most recent frame produced a layer tree.
    #[must_use]
    pub fn painted(&self) -> bool {
        self.layer_tree.is_some()
    }

    /// Whether the pipeline has no dirty nodes left after the frame.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        !self.owner.has_dirty_nodes()
    }

    /// The layer tree from the most recent frame, if any.
    #[must_use]
    pub fn layer_tree(&self) -> Option<&LayerTree> {
        self.layer_tree.as_ref()
    }

    /// The composited layer kinds in pre-order (empty if nothing painted).
    #[must_use]
    pub fn structure(&self) -> Vec<&'static str> {
        self.layer_tree
            .as_ref()
            .map_or_default(inspect::layer_structure)
    }

    /// The bounds of the first picture layer, if any.
    #[must_use]
    pub fn picture_bounds(&self) -> Option<Rect> {
        self.layer_tree
            .as_ref()
            .and_then(inspect::first_picture_bounds)
    }

    /// A [`FrameReport`] snapshot of the most recent frame.
    #[must_use]
    pub fn report(&self) -> FrameReport {
        FrameReport {
            painted: self.painted(),
            structure: self
                .layer_tree
                .as_ref()
                .map_or_default(inspect::layer_structure_with_depth),
            picture_bounds: self.picture_bounds(),
            dirty: self.owner.has_dirty_nodes(),
        }
    }

    /// Runs another frame (after mutating the tree via
    /// [`owner_mut`](FrameRun::owner_mut)) and returns its report.
    ///
    /// A frame with no dirty work produces no layer tree, mirroring the
    /// production idle-frame behavior.
    pub fn pump(&mut self) -> FrameReport {
        self.try_pump()
            .expect("pump frame must succeed for a well-formed test tree")
    }

    /// [`pump`](FrameRun::pump) that returns the frame's [`RenderError`]
    /// instead of panicking. The owner stays in this run either way, so the
    /// next frame starts from the failed one. A failed frame painted nothing:
    /// afterwards every reader of this run ([`paint`](FrameRun::paint),
    /// [`painted`](FrameRun::painted), [`layer_tree`](FrameRun::layer_tree),
    /// [`report`](FrameRun::report)) reads an empty frame, never the one
    /// before it.
    pub fn try_pump(&mut self) -> Result<FrameReport, RenderError> {
        self.layer_tree = None;
        self.layer_tree = self
            .scene
            .run_frame(&mut self.owner)
            .map_err(flui_foundation::TreeError::into_error)?;
        Ok(self.report())
    }

    /// Runs `count` consecutive frames with no mutations between them.
    ///
    /// Returns one [`FrameReport`] per frame. Idle frames (no dirty work)
    /// produce `painted: false`, mirroring production.
    pub fn pump_frames(&mut self, count: usize) -> Vec<FrameReport> {
        (0..count).map(|_| self.pump()).collect()
    }

    /// Runs `count` idle frames and panics if any frame paints or leaves the
    /// pipeline dirty — the strict helper for "skip N settled frames" checks.
    pub fn pump_idle_frames(&mut self, count: usize) {
        for (i, report) in self.pump_frames(count).into_iter().enumerate() {
            assert!(
                !report.painted,
                "idle frame {i} must not paint (no dirty work)",
            );
            assert!(
                !report.dirty,
                "idle frame {i} must leave the pipeline clean",
            );
        }
    }

    /// Layout mutation plus one frame — shorthand for
    /// [`update`](FrameRun::update) + [`pump`](FrameRun::pump).
    pub fn advance_layout<T: 'static>(
        &mut self,
        id: RenderId,
        edit: impl FnOnce(&mut T),
    ) -> FrameReport {
        self.update(id, edit);
        self.pump()
    }

    /// Paint-only mutation plus one frame — shorthand for
    /// [`update_paint`](FrameRun::update_paint) + [`pump`](FrameRun::pump).
    pub fn advance_paint<T: 'static>(
        &mut self,
        id: RenderId,
        edit: impl FnOnce(&mut T),
    ) -> FrameReport {
        self.update_paint(id, edit);
        self.pump()
    }

    /// Simulates a multi-frame animation on deterministic simulated time.
    ///
    /// For each `t` in `ticks`, calls `on_tick(t, self)` so the caller can
    /// advance a controller and mutate the tree (`update`, `update_paint`, …),
    /// then pumps exactly one frame. Returns one report per tick.
    ///
    /// ```
    /// # use flui_rendering::testing::{RenderTester, Probe, box_node};
    /// # use flui_rendering::{BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox};
    /// # use flui_foundation::Leaf;
    /// # use flui_foundation::geometry::Size;
    /// # #[derive(Debug, Default)]
    /// # struct FixedBox(f64);
    /// # impl flui_foundation::inspect::Inspect for FixedBox {
    /// #     fn kind(&self) -> &'static str { "FixedBox" }
    /// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    /// # }
    /// # impl RenderBox for FixedBox {
    /// #     type Arity = Leaf;
    /// #     type ParentData = BoxParentData;
    /// #     fn perform_layout(&mut self, _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>) -> flui_rendering::RenderResult<Size> {
    /// #         Ok(Size::new((self.0), (self.0)))
    /// #     }
    /// #     fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
    /// # }
    /// let mut run = RenderTester::mount(box_node(FixedBox(40.0)).label("root"))
    ///     .run_frame();
    /// let root = run.id("root");
    /// run.simulate([0.0, 0.5, 1.0], |t, run| {
    ///     let side = 40.0 + 20.0 * t as f64;
    ///     run.update::<FixedBox>(root, |b| b.0 = side);
    /// });
    /// assert_eq!(
    ///     run.box_geometry(root),
    ///     Size::new(60.0, 60.0),
    /// );
    /// ```
    pub fn simulate<I, F>(&mut self, ticks: I, mut on_tick: F) -> Vec<FrameReport>
    where
        I: IntoIterator<Item = f64>,
        F: FnMut(f64, &mut Self),
    {
        let mut reports = Vec::new();
        for t in ticks {
            on_tick(t, self);
            reports.push(self.pump());
        }
        reports
    }

    /// What the most recent frame painted; empty when it painted nothing.
    #[must_use]
    pub fn paint(&self) -> super::FramePaint<'_> {
        super::FramePaint::of(self.layer_tree.as_ref())
    }

    /// Every draw command of the most recent frame, in paint order, each placed in the root's
    /// space; empty when the frame painted nothing.
    #[must_use]
    pub fn draw_list(&self) -> super::DrawList {
        self.draws(|_| true)
    }

    /// The draw commands `at` and every render object below it painted in the most recent
    /// frame, in paint order. A painter that draws outside its own bounds is read whole, and a
    /// sibling's drawing is left out, even where it overlaps.
    #[must_use]
    pub fn draw_commands(&self, at: RenderId) -> super::DrawList {
        let painters = super::frame::subtree(&self.owner, at);
        self.draws(|painter| painters.contains(&painter))
    }

    /// The commands of the most recent frame whose painter `selects`: none after a frame that
    /// painted nothing, whatever an earlier frame left in the scene.
    fn draws(&self, selects: impl Fn(RenderId) -> bool) -> super::DrawList {
        super::DrawList::of_scene(
            self.layer_tree.as_ref().map(|_| self.scene.version()),
            selects,
        )
    }

    /// The underlying pipeline owner (escape hatch for advanced inspection).
    #[must_use]
    pub fn owner(&self) -> &PipelineOwner {
        &self.owner
    }

    /// Mutable access to the underlying pipeline owner — mutate the tree
    /// here between [`pump`](FrameRun::pump) calls.
    pub fn owner_mut(&mut self) -> &mut PipelineOwner {
        &mut self.owner
    }

    /// Downcasts the render object at `id` to `T`, runs `edit`, and marks the
    /// node layout-dirty — the multi-frame mutate-then-[`pump`](FrameRun::pump)
    /// flow in one call.
    ///
    /// Works for Box and Sliver nodes; `T` must match the concrete type at `id`.
    ///
    /// Panics if the id is stale or is not a `T`.
    ///
    /// ```
    /// # use flui_rendering::testing::{RenderTester, Probe, box_node};
    /// # use flui_rendering::{BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox};
    /// # use flui_foundation::Leaf;
    /// # use flui_foundation::geometry::Size;
    /// # #[derive(Debug, Default)]
    /// # struct FixedBox(f64);
    /// # impl flui_foundation::inspect::Inspect for FixedBox {
    /// #     fn kind(&self) -> &'static str { "FixedBox" }
    /// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    /// # }
    /// # impl RenderBox for FixedBox {
    /// #     type Arity = Leaf;
    /// #     type ParentData = BoxParentData;
    /// #     fn perform_layout(&mut self, _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>) -> flui_rendering::RenderResult<Size> {
    /// #         Ok(Size::new((self.0), (self.0)))
    /// #     }
    /// #     fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
    /// # }
    /// let mut run = RenderTester::mount(box_node(FixedBox(40.0)).label("root"))
    ///     .run_frame();
    /// let root = run.root();
    /// run.update::<FixedBox>(root, |b| b.0 = 60.0);
    /// run.pump();
    /// assert_eq!(
    ///     run.box_geometry(root),
    ///     Size::new(60.0, 60.0),
    /// );
    /// ```
    pub fn update<T: 'static>(&mut self, id: RenderId, edit: impl FnOnce(&mut T)) {
        edit_render_object(&mut self.owner, id, edit);
        self.owner.mark_needs_layout(id);
    }

    /// Downcasts the render object at `id` to `T`, runs `edit`, and marks the
    /// node paint-dirty. Pair with [`pump`](FrameRun::pump).
    ///
    /// Panics if the id is stale or is not a `T`.
    pub fn update_paint<T: 'static>(&mut self, id: RenderId, edit: impl FnOnce(&mut T)) {
        edit_render_object(&mut self.owner, id, edit);
        mark_needs_paint(&mut self.owner, id);
    }

    /// Marks `id` paint-dirty without mutating its render object.
    pub fn mark_needs_paint(&mut self, id: RenderId) {
        mark_needs_paint(&mut self.owner, id);
    }

    /// Drive a SECOND frame over the same tree.
    ///
    /// The single-frame runs answer "what does this tree render"; this answers
    /// "what changes when it renders again", which is the only way to observe
    /// anything that goes stale — a child a later layout pass stops laying
    /// out, a cached value a second pass should invalidate. A one-frame test
    /// of such a property passes whether or not the property holds, because
    /// there is no previous pass for the second to contradict.
    pub fn run_frame_again(self) -> Self {
        let Self {
            mut owner,
            root_id,
            registry,
            mut scene,
            ..
        } = self;
        let result = scene.run_frame(&mut owner);
        let layer_tree = result.expect("run_frame must succeed for a well-formed test tree");
        Self {
            owner,
            root_id,
            registry,
            layer_tree,
            scene,
        }
    }

    /// Serializes the most recent frame's layer tree to a stable indented
    /// text form, or returns `"<no layer tree>"` when nothing was painted.
    ///
    /// Use with `insta::assert_snapshot!` to pin the layer structure over
    /// time. The format is stable across runs (2-decimal floats,
    /// insertion-order children, no hash iteration).
    #[must_use]
    pub fn snapshot(&self) -> String {
        super::snapshot::snapshot_tree(self.layer_tree.as_ref())
    }

    /// Serializes the subtree at the layer boundary for `node`, or returns
    /// `"<no layer tree>"` when nothing was painted.
    ///
    /// Falls back to the full tree until a `RenderId → LayerId` mapping is
    /// available; see [`super::snapshot::snapshot_subtree`] for details.
    #[must_use]
    pub fn snapshot_of(&self, node: RenderId) -> String {
        super::snapshot::snapshot_subtree(self.layer_tree.as_ref(), node)
    }

    /// Returns every [`DrawCommandSummary`] reachable from the most recent
    /// frame's layer tree in pre-order, or an empty `Vec` when nothing was
    /// painted.
    ///
    /// [`DrawCommandSummary`]: super::snapshot::DrawCommandSummary
    #[must_use]
    pub fn display_commands(&self) -> Vec<super::snapshot::DrawCommandSummary> {
        super::snapshot::commands_of(self.layer_tree.as_ref())
    }

    /// Panics unless at least one painted command satisfies `pred`.
    ///
    /// The panic message includes the full snapshot so it is immediately clear
    /// what was actually painted. The assertion never passes silently when
    /// `pred` never matches.
    pub fn assert_paints_any(&self, pred: impl Fn(&super::snapshot::DrawCommandSummary) -> bool) {
        super::snapshot::assert_any(self.layer_tree.as_ref(), pred);
    }
}

impl Probe for FrameRun {
    fn pipeline(&self) -> &PipelineOwner {
        &self.owner
    }

    fn registry(&self) -> &RenderLabelRegistry {
        &self.registry
    }
}

// ============================================================================
// Phase-tagged intermediate run handles (Task 5)
// ============================================================================

impl RenderTester {
    /// Drives the tree through layout → compositing → paint, then stops,
    /// returning a [`PaintRun`] parked in the `PaintPhase`.
    ///
    /// Use this when a test needs only the painted [`LayerTree`] and does not
    /// require a full round-trip back to `Idle`. The snapshot and predicate
    /// helpers on [`PaintRun`] are identical to those on [`FrameRun`], so
    /// tests can be promoted to `run_frame` without changing their assertions.
    ///
    /// `LayoutRun` deliberately has no `snapshot` method — that method lives
    /// exclusively on paint-phase handles. The compile-time proof:
    ///
    /// ```compile_fail
    /// # use flui_rendering::testing::{box_node, RenderTester};
    /// # use flui_rendering::{BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox};
    /// # use flui_foundation::Leaf;
    /// # use flui_foundation::geometry::Size;
    /// # #[derive(Debug, Default)]
    /// # struct FixedBox;
    /// # impl flui_foundation::inspect::Inspect for FixedBox {
    /// #     fn kind(&self) -> &'static str { "FixedBox" }
    /// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    /// # }
    /// # impl RenderBox for FixedBox {
    /// #     type Arity = Leaf;
    /// #     type ParentData = BoxParentData;
    /// #     fn perform_layout(&mut self, _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>) -> flui_rendering::RenderResult<Size> { Ok(Size::ZERO) }
    /// #     fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
    /// # }
    /// let run = RenderTester::mount(box_node(FixedBox)).run_layout();
    /// let _ = run.snapshot();
    /// ```
    ///
    /// Advancing the same object to paint makes its snapshot available:
    ///
    /// ```
    /// # use flui_rendering::testing::{box_node, RenderTester};
    /// # use flui_rendering::{BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox};
    /// # use flui_foundation::Leaf;
    /// # use flui_foundation::geometry::Size;
    /// # #[derive(Debug, Default)]
    /// # struct FixedBox;
    /// # impl flui_foundation::inspect::Inspect for FixedBox {
    /// #     fn kind(&self) -> &'static str { "FixedBox" }
    /// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    /// # }
    /// # impl RenderBox for FixedBox {
    /// #     type Arity = Leaf;
    /// #     type ParentData = BoxParentData;
    /// #     fn perform_layout(&mut self, _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>) -> flui_rendering::RenderResult<Size> { Ok(Size::ZERO) }
    /// #     fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
    /// # }
    /// let run = RenderTester::mount(box_node(FixedBox)).run_to_paint();
    /// let _ = run.snapshot();
    /// ```
    #[must_use]
    pub fn run_to_paint(self) -> PaintRun {
        let (mut owner, root_id, registry) = self.build();
        lay_out_and_composite(&mut owner);
        let mut scene = super::SceneHost::new();
        let ((), layer_tree) = scene.drive(&mut owner, |owner, writer| {
            paint(owner, writer);
        });
        PaintRun {
            owner,
            root_id,
            registry,
            layer_tree,
        }
    }

    /// Drives the tree through layout → compositing, then stops, returning a
    /// [`CompositingRun`] parked in the `Compositing` phase.
    ///
    /// The compositing pass updates each node's compositing-bits flags but
    /// produces no layer tree. Use [`run_to_paint`](Self::run_to_paint) or
    /// [`run_frame`](Self::run_frame) when you need the painted output.
    #[must_use]
    pub fn run_to_compositing(self) -> CompositingRun {
        let (mut owner, root_id, registry) = self.build();
        lay_out_and_composite(&mut owner);
        CompositingRun {
            owner,
            root_id,
            registry,
        }
    }

    /// Drives the tree through all four phases (layout → compositing → paint →
    /// semantics), then stops, returning a [`SemanticsRun`] parked in the
    /// `Semantics` phase.
    ///
    /// The semantics pass builds a `SemanticsOwner` only when the caller has
    /// installed one and enabled semantics on the pipeline. Raw owner access
    /// via [`Probe::pipeline`] is the inspection surface.
    #[must_use]
    pub fn run_to_semantics(self) -> SemanticsRun {
        let (mut owner, root_id, registry) = self.build();
        lay_out_and_composite(&mut owner);
        let _ = super::SceneHost::new().drive(&mut owner, |owner, writer| {
            paint(owner, writer);
        });
        assemble_semantics(&mut owner);
        SemanticsRun {
            owner,
            root_id,
            registry,
        }
    }
}

// ============================================================================
// PaintRun
// ============================================================================

/// The result of [`RenderTester::run_to_paint`]: a pipeline parked in the
/// `PaintPhase` with the painted [`LayerTree`] ready for snapshot assertions.
///
/// Snapshot and predicate helpers delegate to the shared free functions in
/// [`super::snapshot`], keeping the implementation DRY with [`FrameRun`].
///
/// The compile-time proof that `LayoutRun` has no `snapshot` method lives on
/// [`RenderTester::run_to_paint`].
#[derive(Debug)]
pub struct PaintRun {
    owner: PipelineOwner,
    root_id: RenderId,
    registry: RenderLabelRegistry,
    /// The frame node's tree, flattened from the scene the paint pass was
    /// applied to.
    layer_tree: Option<LayerTree>,
}

impl PaintRun {
    /// The root node's id.
    #[must_use]
    pub fn root(&self) -> RenderId {
        self.root_id
    }

    /// The layer tree produced by the paint pass, if anything was painted.
    ///
    /// Returns `None` only when no root is set or the root has no paint work —
    /// the common case for a well-formed test tree is `Some`.
    #[must_use]
    pub fn layer_tree(&self) -> Option<&LayerTree> {
        self.layer_tree.as_ref()
    }

    /// Serializes the painted layer tree to a stable indented text form, or
    /// returns `"<no layer tree>"` when nothing was painted.
    ///
    /// Use with `insta::assert_snapshot!` to pin layer structure over time.
    #[must_use]
    pub fn snapshot(&self) -> String {
        super::snapshot::snapshot_tree(self.layer_tree.as_ref())
    }

    /// Serializes the subtree at the layer boundary for `node`.
    ///
    /// Falls back to the full tree until a `RenderId → LayerId` mapping is
    /// available; see [`super::snapshot::snapshot_subtree`] for details.
    #[must_use]
    pub fn snapshot_of(&self, node: RenderId) -> String {
        super::snapshot::snapshot_subtree(self.layer_tree.as_ref(), node)
    }

    /// Returns every [`DrawCommandSummary`] reachable from the painted layer
    /// tree in pre-order, or an empty `Vec` when nothing was painted.
    ///
    /// [`DrawCommandSummary`]: super::snapshot::DrawCommandSummary
    #[must_use]
    pub fn display_commands(&self) -> Vec<super::snapshot::DrawCommandSummary> {
        super::snapshot::commands_of(self.layer_tree.as_ref())
    }

    /// Panics unless at least one painted command satisfies `pred`.
    ///
    /// The panic message includes the full snapshot so the failure is
    /// self-describing.
    pub fn assert_paints_any(&self, pred: impl Fn(&super::snapshot::DrawCommandSummary) -> bool) {
        super::snapshot::assert_any(self.layer_tree.as_ref(), pred);
    }
}

impl Probe for PaintRun {
    fn pipeline(&self) -> &PipelineOwner {
        &self.owner
    }

    fn registry(&self) -> &RenderLabelRegistry {
        &self.registry
    }
}

// ============================================================================
// CompositingRun
// ============================================================================

/// The result of [`RenderTester::run_to_compositing`]: a pipeline parked in
/// the `Compositing` phase after compositing-bits have been updated but before
/// any paint or layer-tree work.
///
/// No snapshot helpers are provided because the compositing pass produces no
/// layer tree. Use [`run_to_paint`](RenderTester::run_to_paint) or
/// [`run_frame`](RenderTester::run_frame) when you need painted output.
#[derive(Debug)]
pub struct CompositingRun {
    owner: PipelineOwner,
    root_id: RenderId,
    registry: RenderLabelRegistry,
}

impl CompositingRun {
    /// The root node's id.
    #[must_use]
    pub fn root(&self) -> RenderId {
        self.root_id
    }
}

impl Probe for CompositingRun {
    fn pipeline(&self) -> &PipelineOwner {
        &self.owner
    }

    fn registry(&self) -> &RenderLabelRegistry {
        &self.registry
    }
}

// ============================================================================
// SemanticsRun
// ============================================================================

/// The result of [`RenderTester::run_to_semantics`]: a pipeline parked in the
/// `Semantics` phase after all four pipeline phases have executed.
///
/// Semantics inspection goes through raw owner access via [`Probe::pipeline`].
#[derive(Debug)]
pub struct SemanticsRun {
    owner: PipelineOwner,
    root_id: RenderId,
    registry: RenderLabelRegistry,
}

impl SemanticsRun {
    /// Edit the render object at `id` and drive a SECOND pass through layout,
    /// compositing, paint and semantics.
    ///
    /// The single-pass runs answer "what does this tree publish"; this answers
    /// "what changes when it publishes again", which is the only way to observe
    /// anything that goes stale. A child a parent has NEVER laid out is not the
    /// same as one it laid out and then stopped laying out — the placed-
    /// generation gate distinguishes exactly those two, and only the second is
    /// observable across a pair of passes.
    #[must_use]
    pub fn edit_and_run_again<T: 'static>(self, id: RenderId, edit: impl FnOnce(&mut T)) -> Self {
        let Self {
            mut owner,
            root_id,
            registry,
        } = self;
        edit_render_object(&mut owner, id, edit);
        owner.mark_needs_layout(id);
        lay_out_and_composite(&mut owner);
        let _ = super::SceneHost::new().drive(&mut owner, |owner, writer| {
            paint(owner, writer);
        });
        assemble_semantics(&mut owner);
        Self {
            owner,
            root_id,
            registry,
        }
    }

    /// The root node's id.
    #[must_use]
    pub fn root(&self) -> RenderId {
        self.root_id
    }

    /// The assembled semantics owner, if semantics was enabled for this run
    /// (see [`RenderTester::with_semantics_enabled`]).
    ///
    /// `None` when semantics was never enabled — `run_semantics` is then a
    /// no-op and no `SemanticsOwner` was ever lazily created (see flui-semantics ARCHITECTURE.md, semantics assembly).
    #[must_use]
    pub fn semantics_owner(&self) -> Option<&flui_semantics::SemanticsOwner> {
        self.owner.semantics_owner()
    }
}

impl Probe for SemanticsRun {
    fn pipeline(&self) -> &PipelineOwner {
        &self.owner
    }

    fn registry(&self) -> &RenderLabelRegistry {
        &self.registry
    }
}
