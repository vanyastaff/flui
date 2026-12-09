//! A clean repaint boundary reuses its previous frame's layers.
//!
//! `run_paint` used to descend the whole tree every pass and rebuild every
//! layer, which `benches/paint.rs` measured: eight dirty boundaries cost the
//! same as one. Now a boundary absent from the paint queue is grafted from
//! `retained_boundaries` instead of repainted.
//!
//! That is sound only because the queue is exact — `run_layout` marks every
//! boundary layout touched and `mark_needs_paint` marks the rest — so the two
//! properties worth pinning are that reuse HAPPENS and that it produces the
//! same tree painting would have.

use flui_foundation::geometry::Size;
use flui_objects::{
    RenderColoredBox, RenderConstrainedBox, RenderFlex, RenderOpacity, RenderRepaintBoundary,
};
use flui_rendering::{
    constraints::BoxConstraints,
    pipeline::PipelineOwner,
    testing::{SceneHost, TreeNode, box_node, inspect::opacity_alphas, tree, update_render_object},
};

/// Root flex row → N boundaries, each wrapping a coloured leaf.
///
/// The root is a `RenderFlex`, not a `RenderColoredBox` (which paints no
/// children, so the walk would stop there) and not a `RenderPadding` (which
/// takes ONE child, so every boundary after the first would be unpainted and
/// the test degenerate).
fn spec(n: usize) -> TreeNode {
    let mut root = box_node(RenderFlex::row());
    for i in 0..n {
        // The opacity is not decoration: it makes each boundary's output a
        // NESTED layer rather than one flat picture. Without it a graft that
        // reparented everything onto the boundary's root would produce an
        // identical fingerprint and the equivalence test would have no teeth.
        let content =
            box_node(RenderOpacity::new(0.5)).child(box_node(RenderColoredBox::red(10.0, 10.0)));
        let mut boundary = box_node(RenderRepaintBoundary::new()).child(content);
        if i == 0 {
            boundary = boundary.label("first");
        }
        root = root.child(boundary);
    }
    root
}

fn mount(n: usize) -> (PipelineOwner, TreeIds) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(&mut owner, spec(n));
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let first = registry.get("first").expect("first boundary is labelled");
    (owner, TreeIds { first })
}

struct TreeIds {
    first: flui_foundation::RenderId,
}

/// Fingerprint of a layer tree: each node's layer KIND and child count, in a
/// deterministic walk.
///
/// Layer ids differ between frames (each frame builds a fresh slab), so the
/// comparison has to be structural. Child counts alone catch a graft that
/// dropped, duplicated or reparented a node — but they are blind to one that
/// preserves the shape while emitting the wrong layer variant, so the kind is
/// part of the fingerprint too. What it still does NOT cover is layer
/// PROPERTIES (an alpha, an offset) or picture contents; tests that care about
/// those assert them directly, and pixel equivalence belongs to the GPU
/// readback suite.
fn fingerprint(t: &flui_layer::LayerTree) -> Vec<(&'static str, usize)> {
    let mut out = Vec::new();
    let mut stack = vec![t.root()];
    while let Some(id) = stack.pop() {
        // Not `unwrap_or(&[])`: the walk only ever visits ids the tree just
        // handed out, so a `None` here means the graft minted a dangling
        // reference — the oracle must fail on that, not treat it as a leaf.
        let children = t
            .children(id)
            .expect("every id in this walk came from the tree itself");
        let kind = t
            .get(id)
            .map_or("<missing>", |node| node.layer().kind_name());
        out.push((kind, children.len()));
        for &child in children.iter().rev() {
            stack.push(child);
        }
    }
    out
}

/// A second frame with one dirty boundary produces the same layer tree a
/// full repaint would.
///
/// The comparison is against a SECOND owner that never retains anything,
/// because it paints its first frame — so any divergence is the graft's, not
/// the scenario's.
pub(crate) fn a_retained_frame_matches_what_a_full_repaint_produces() {
    const N: usize = 8;

    let (mut owner, ids) = mount(N);
    let mut scene = SceneHost::new();
    let result = scene.run_frame(&mut owner);
    result.expect("first frame");

    // Dirty exactly one boundary; the other seven must be reused.
    owner.mark_needs_paint(ids.first);
    let result = scene.run_frame(&mut owner);
    let retained_tree = result
        .expect("second frame")
        .expect("second frame produces a layer tree");
    drop(owner);

    // Reference: a fresh owner painting the same tree from scratch.
    let (mut reference_owner, _) = mount(N);
    let mut reference_scene = SceneHost::new();
    let result = reference_scene.run_frame(&mut reference_owner);
    let full_tree = result
        .expect("reference frame")
        .expect("reference frame produces a layer tree");

    assert_eq!(
        fingerprint(&retained_tree),
        fingerprint(&full_tree),
        "a frame that grafted seven clean boundaries must produce the same \
         layer structure as one that painted all eight"
    );
    assert_eq!(
        retained_tree.len(),
        full_tree.len(),
        "and the same number of layers"
    );
}

/// Reuse actually happens: a clean boundary's content is not repainted.
///
/// The oracle is a leaf that counts its own `paint` calls. `RenderRepaintBoundary`
/// has a `paint_count` field that looks made for this, but nothing in the
/// pipeline ever calls `increment_paint_count` — it is a dead diagnostic, and a
/// test reading it would always see zero.
pub(crate) fn the_content_of_a_clean_boundary_is_not_repainted() {
    use flui_foundation::Leaf;
    use flui_rendering::{
        context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
        parent_data::BoxParentData,
        traits::RenderBox,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// A leaf that records how many times it was painted.
    #[derive(Debug)]
    struct CountingLeaf(Arc<AtomicUsize>);

    impl flui_foundation::inspect::Inspect for CountingLeaf {
        fn kind(&self) -> &'static str {
            "CountingLeaf"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderBox for CountingLeaf {
        type Arity = Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok(ctx.constrain(Size::new(10.0, 10.0)))
        }

        fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }

        fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, BoxParentData>) -> bool {
            false
        }
    }

    let dirty_paints = Arc::new(AtomicUsize::new(0));
    let clean_paints = Arc::new(AtomicUsize::new(0));

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(
        &mut owner,
        box_node(RenderFlex::row())
            .child(
                box_node(RenderRepaintBoundary::new())
                    .label("dirty")
                    .child(box_node(CountingLeaf(Arc::clone(&dirty_paints)))),
            )
            .child(
                box_node(RenderRepaintBoundary::new())
                    .child(box_node(CountingLeaf(Arc::clone(&clean_paints)))),
            ),
    );
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let dirty_id = registry.get("dirty").expect("dirty boundary is labelled");

    let mut scene = SceneHost::new();
    let result = scene.run_frame(&mut owner);
    result.expect("first frame");

    let clean_after_first = clean_paints.load(Ordering::Relaxed);
    let dirty_after_first = dirty_paints.load(Ordering::Relaxed);
    assert!(
        clean_after_first >= 1 && dirty_after_first >= 1,
        "precondition: the first frame paints both leaves; got clean={clean_after_first} \
         dirty={dirty_after_first}"
    );

    // Two more frames, each with only the first boundary dirty.
    for _ in 0..2 {
        owner.mark_needs_paint(dirty_id);
        let result = scene.run_frame(&mut owner);
        result.expect("frame");
    }

    assert_eq!(
        clean_paints.load(Ordering::Relaxed),
        clean_after_first,
        "the clean boundary's content must not repaint — its layers are grafted"
    );
    assert!(
        dirty_paints.load(Ordering::Relaxed) > dirty_after_first,
        "precondition: the dirtied boundary keeps repainting, so the assertion \
         above is about retention and not about paint being skipped wholesale"
    );
}

// ---------------------------------------------------------------------------
// The control for `paint/opacity_tick` (issue #536)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Composited-layer updates: rebuild a node's own layers, replay the rest
// ---------------------------------------------------------------------------

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// A leaf that records how many times it was painted.
///
/// `RenderRepaintBoundary::paint_count` looks made for this, but nothing in
/// the pipeline calls `increment_paint_count` — it is a dead diagnostic, and a
/// test reading it always sees zero.
#[derive(Debug)]
struct PaintCounter(Arc<AtomicUsize>);

impl flui_foundation::inspect::Inspect for PaintCounter {
    fn kind(&self) -> &'static str {
        "PaintCounter"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PaintCounter {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constrain(Size::new(10.0, 10.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, flui_foundation::Leaf>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<
            '_,
            flui_foundation::Leaf,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> bool {
        false
    }
}

/// A leaf whose paint panics while armed: a paint pass that reaches it fails.
#[derive(Debug)]
struct PoisonOnDemand(Arc<AtomicBool>);

impl flui_foundation::inspect::Inspect for PoisonOnDemand {
    fn kind(&self) -> &'static str {
        "PoisonOnDemand"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PoisonOnDemand {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constrain(Size::new(10.0, 10.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, flui_foundation::Leaf>) {
        assert!(
            !self.0.load(Ordering::Relaxed),
            "PoisonOnDemand: armed, poisoning this paint pass on purpose",
        );
    }

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<
            '_,
            flui_foundation::Leaf,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> bool {
        false
    }
}
/// Root row → [boundary → opacity → counting leaf, boundary → counting leaf].
///
/// The opacity sits INSIDE a repaint boundary rather than being one: that is
/// the whole design under test — a node's own effect layers are addressable
/// within the enclosing boundary's retained capture, so nothing has to be
/// promoted to a boundary to get an update-only commit.
///
/// The second branch exists so a later frame can be forced to paint without
/// touching the first, which is the only way to observe what the STORED
/// capture holds.
fn mount_opacity_under_boundary(
    opacity: f64,
) -> (
    PipelineOwner,
    flui_foundation::RenderId,
    flui_foundation::RenderId,
    Arc<AtomicUsize>,
) {
    let painted = Arc::new(AtomicUsize::new(0));
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(
        &mut owner,
        box_node(RenderFlex::row())
            .child(
                box_node(RenderRepaintBoundary::new()).child(
                    box_node(RenderOpacity::new(opacity))
                        .label("opacity")
                        .child(box_node(PaintCounter(Arc::clone(&painted)))),
                ),
            )
            .child(
                box_node(RenderRepaintBoundary::new())
                    .label("sibling")
                    .child(box_node(RenderColoredBox::red(10.0, 10.0))),
            ),
    );
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let opacity_id = registry.get("opacity").expect("opacity is labelled");
    let sibling = registry.get("sibling").expect("sibling is labelled");
    (owner, opacity_id, sibling, painted)
}

/// Applies a new opacity through the same seam a widget rebuild uses:
/// the setter reports an impact, the owner applies it.
fn set_opacity(owner: &mut PipelineOwner, id: flui_foundation::RenderId, value: f64) {
    update_render_object::<RenderOpacity>(owner, id, |o| o.set_opacity(value));
}

/// An alpha change updates the emitted layer without repainting the subtree.
///
/// Both halves are asserted and neither alone is evidence: the paint count
/// alone passes if nothing painted at all, and the alpha alone passes on a
/// full repaint.
pub(crate) fn an_alpha_change_updates_the_layer_without_repainting_the_subtree() {
    let (mut owner, opacity_id, _sibling, painted) = mount_opacity_under_boundary(0.5);
    let mut scene = SceneHost::new();
    let result = scene.run_frame(&mut owner);
    result.expect("first frame");
    let before = painted.load(Ordering::Relaxed);
    assert!(
        before > 0,
        "precondition: the leaf paints on the first frame"
    );

    set_opacity(&mut owner, opacity_id, 0.25);
    let result = scene.run_frame(&mut owner);
    let tree = result
        .expect("second frame")
        .expect("second frame produces a layer tree");
    drop(owner);

    assert_eq!(
        painted.load(Ordering::Relaxed),
        before,
        "the subtree under the opacity must NOT repaint for an alpha-only change",
    );
    assert_eq!(
        opacity_alphas(&tree)
            .iter()
            .map(|a| (a * 100.0).round())
            .collect::<Vec<f64>>(),
        [25.0],
        "and the emitted OpacityLayer must carry the new alpha",
    );
}

/// A real repaint queued alongside an update is not downgraded by a failed pass.
///
/// A boundary can be queued for BOTH: some node's layer property moved, and
/// something it paints changed. The walk clears `needs_paint` as it goes, so
/// after a poisoned pass the retry sees a boundary that no longer needs paint
/// while both queue entries survive — and would reclassify it as update-only,
/// graft the pre-error capture, and patch just the effect layer. The content
/// change that required the repaint would stay stale.
///
/// Note this is a regression the update path can introduce and the paint path
/// alone cannot: without an update queued, the still-queued boundary is in
/// `dirty_set` and refuses the graft outright.
pub(crate) fn a_failed_pass_does_not_downgrade_a_real_repaint_to_an_update() {
    let armed = Arc::new(AtomicBool::new(false));
    let painted = Arc::new(AtomicUsize::new(0));
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(
        &mut owner,
        box_node(RenderFlex::row())
            .child(
                box_node(RenderRepaintBoundary::new()).child(
                    box_node(RenderOpacity::new(0.5))
                        .label("opacity")
                        .child(box_node(PaintCounter(Arc::clone(&painted))).label("content")),
                ),
            )
            .child(box_node(PoisonOnDemand(Arc::clone(&armed))).label("poison")),
    );
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let opacity_id = registry.get("opacity").expect("opacity is labelled");
    let content = registry.get("content").expect("content is labelled");
    let poison = registry.get("poison").expect("poison is labelled");

    let mut scene = SceneHost::new();
    let result = scene.run_frame(&mut owner);
    result.expect("first frame");

    // Both reasons at once: a layer property moved AND painted content changed.
    set_opacity(&mut owner, opacity_id, 0.25);
    owner.mark_needs_paint(content);
    // The poisoning leaf paints in the frame node, which a boundary repainted alone does not
    // reach: it is queued too, so the pass reaches it after the boundary.
    owner.mark_needs_paint(poison);
    armed.store(true, Ordering::Relaxed);
    let result = scene.run_frame(&mut owner);
    assert!(
        result.is_err(),
        "precondition: the armed leaf poisons this pass"
    );
    // Counted AFTER the failure, not before it: the poisoned pass repaints the
    // boundary before reaching the sibling that poisons it, so a count taken
    // before the failure is already incremented and cannot say anything about
    // what the retry did.
    let after_error = painted.load(Ordering::Relaxed);

    armed.store(false, Ordering::Relaxed);
    let result = scene.run_frame(&mut owner);
    result.expect("the retry paints cleanly");
    drop(owner);

    assert!(
        painted.load(Ordering::Relaxed) > after_error,
        "the retry must REPAINT the boundary, not graft it and patch only the layer: \
         the content change that required the repaint would be lost",
    );
}

/// What the frame owes when a subtree is removed after the paint pass staged
/// a patch and before the patch is applied.
#[derive(Clone, Copy, Debug)]
enum OwedBeforeRemoval {
    /// An alpha change under `p`: its content is patched, not repainted.
    LayerUpdate,
    /// `p` is repainted.
    RepaintP,
    /// `inner` is repainted; `p` stays as committed.
    RepaintInner,
    /// Only the root repaints; every boundary stays as committed.
    RootOnly,
    /// A boundary first painted in this pass joins `inner` under `p`.
    NewBoundary,
}

/// `g` holds `p` behind a tight box, so `g` stays clean when `p` changes;
/// `p` holds an opacity over a column with the boundary `inner`. A sibling
/// boundary sits beside `g` under a non-boundary row at the root.
fn mount_nested_under_opacity() -> (PipelineOwner, [flui_foundation::RenderId; 5]) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(
        &mut owner,
        box_node(RenderFlex::row())
            .child(
                box_node(RenderRepaintBoundary::new()).label("g").child(
                    box_node(RenderConstrainedBox::new(BoxConstraints::tight(Size::new(
                        50.0, 50.0,
                    ))))
                    .child(
                        box_node(RenderRepaintBoundary::new()).label("p").child(
                            box_node(RenderOpacity::new(0.5)).label("opacity").child(
                                box_node(RenderFlex::column()).label("column").child(
                                    box_node(RenderRepaintBoundary::new())
                                        .label("inner")
                                        .child(box_node(RenderColoredBox::red(10.0, 10.0))),
                                ),
                            ),
                        ),
                    ),
                ),
            )
            .child(
                box_node(RenderRepaintBoundary::new())
                    .label("sibling")
                    .child(box_node(RenderColoredBox::red(10.0, 10.0))),
            ),
    );
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let ids = ["g", "p", "opacity", "column", "inner"].map(|label| {
        registry
            .get(label)
            .unwrap_or_else(|| panic!("the tree labels `{label}`"))
    });
    (owner, ids)
}

/// A boundary removed between the paint pass and the report of the version
/// it produced (a lazy list evicting a child in a frame's tail) leaves no
/// record and no scene node of its own or of any boundary under it, whatever
/// the pass staged for them: a patched content, a repaint, a boundary first
/// painted in the pass, or nothing.
pub(crate) fn a_boundary_removed_before_its_patch_applies_retires_every_node_under_it() {
    use OwedBeforeRemoval::{LayerUpdate, NewBoundary, RepaintInner, RepaintP, RootOnly};
    // (what the pass owes, whether `g` or only `p` is removed)
    let cases = [
        (LayerUpdate, false),
        (LayerUpdate, true),
        (RepaintP, false),
        (RepaintP, true),
        (RepaintInner, false),
        (RepaintInner, true),
        (RootOnly, false),
        (RootOnly, true),
        (NewBoundary, true),
    ];
    for (owed, remove_g) in cases {
        let (mut owner, [g, p, opacity, column, inner]) = mount_nested_under_opacity();
        let mut scene = SceneHost::new();
        scene.run_frame(&mut owner).expect("first frame");
        let node_of = |owner: &PipelineOwner, id| {
            owner
                .boundary_scene_node(id)
                .expect("a painted boundary has a scene node")
        };
        let mut removed = vec![("p", node_of(&owner, p)), ("inner", node_of(&owner, inner))];
        if remove_g {
            removed.push(("g", node_of(&owner, g)));
        }
        match owed {
            LayerUpdate => set_opacity(&mut owner, opacity, 0.25),
            RepaintP => owner.mark_needs_paint(p),
            RepaintInner => owner.mark_needs_paint(inner),
            RootOnly => {
                let root = owner.root_id().expect("the tree has a root");
                owner.mark_needs_paint(root);
            }
            NewBoundary => {
                let boundary = owner
                    .insert_child_render_object(column, Box::new(RenderRepaintBoundary::new()))
                    .expect("the column takes a child");
                owner
                    .insert_child_render_object(boundary, Box::new(RenderColoredBox::red(5.0, 5.0)))
                    .expect("the new boundary takes a child");
            }
        }
        let target = if remove_g { g } else { p };
        let (painted, _) = scene.drive(&mut owner, |pipeline, writer| {
            let painted = pipeline.run_frame(writer);
            pipeline.remove_render_object(target);
            painted
        });
        painted.expect("the frame before the removal");
        for _ in 0..3 {
            scene.run_frame(&mut owner).expect("a later frame");
        }
        let kept = if remove_g { 1 } else { 2 };
        assert_eq!(
            owner.boundary_record_count(),
            kept,
            "{owed:?}, g removed {remove_g}: only the boundaries left in the tree keep a record"
        );
        for (label, node) in &removed {
            assert!(
                scene.version().node(*node).is_none(),
                "{owed:?}, g removed {remove_g}: the scene still holds the node of removed {label}"
            );
        }
        // A node first published in the window has no id the test can read
        // before the pass: the scene holds as many nodes as it does after
        // the same removal outside the window.
        assert_eq!(
            scene.version().len(),
            nodes_after_removal(remove_g),
            "{owed:?}, g removed {remove_g}: the scene holds a node of the removed subtree"
        );
    }
}

/// How many nodes the scene holds once `g` (or only `p`) is removed between
/// frames and three more frames are shown.
fn nodes_after_removal(remove_g: bool) -> usize {
    let (mut owner, [g, p, ..]) = mount_nested_under_opacity();
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("first frame");
    owner.remove_render_object(if remove_g { g } else { p });
    for _ in 0..4 {
        scene.run_frame(&mut owner).expect("a later frame");
    }
    scene.version().len()
}

/// What a frame with no root finds owed.
#[derive(Clone, Copy, Debug)]
enum OwedWithoutRoot {
    /// A patch a failed frame staged and its host dropped unapplied.
    UnappliedPatch,
    /// A paint mark made after the root was removed, nothing staged.
    QueuedPaint,
    /// A paint mark made while the root names a node no longer in the tree.
    StaleRoot,
}

/// A frame with no root paints nothing of the tree: it forgets the records it
/// could not bring up to date and stages the retirement of the frame and the
/// boundaries they named; applied, that patch leaves the scene's root alone,
/// so the window shows nothing of the root that left. When the root returns, its first frame repaints the tree with the change
/// made while it was gone, and the scene holds the nodes a fresh owner's
/// would.
pub(crate) fn a_frame_without_a_root_forgets_the_scene_it_cannot_paint() {
    use OwedWithoutRoot::{QueuedPaint, StaleRoot, UnappliedPatch};
    for owed in [UnappliedPatch, QueuedPaint, StaleRoot] {
        let (mut owner, [g, p, opacity, column, inner]) = mount_nested_under_opacity();
        let root = owner.root_id().expect("the tree has a root");
        let mut scene = SceneHost::new();
        scene.run_frame(&mut owner).expect("the first frame");
        let mut published = vec![(
            "frame",
            owner
                .scene_frame_node()
                .expect("the first frame publishes a frame node"),
        )];
        for (label, id) in [("g", g), ("p", p), ("inner", inner)] {
            let node = owner
                .boundary_scene_node(id)
                .expect("the first frame publishes each boundary");
            published.push((label, node));
        }
        match owed {
            UnappliedPatch => {
                set_opacity(&mut owner, opacity, 0.25);
                owner.fail_next_semantics_after_paint_for_test(
                    flui_rendering::error::RenderError::contract_violation(
                        "semantics",
                        "fails after paint",
                    ),
                );
                {
                    // The host drops the failed frame's patch without
                    // applying it.
                    let mut writer = scene.owner_mut().writer();
                    owner
                        .run_frame(&mut writer)
                        .expect_err("semantics fails after paint");
                }
                assert!(
                    owner.scene_staged(),
                    "the failed frame's patch stays staged"
                );
                owner.set_root_id(None);
            }
            QueuedPaint => {
                owner.set_root_id(None);
                set_opacity(&mut owner, opacity, 0.25);
            }
            StaleRoot => {
                let stale = owner
                    .insert_child_render_object(column, Box::new(RenderColoredBox::red(5.0, 5.0)))
                    .expect("the column takes a child");
                owner.remove_render_object(stale);
                owner.set_root_id(Some(stale));
                set_opacity(&mut owner, opacity, 0.25);
            }
        }
        let (painted, applied) = scene.apply(&mut owner, |pipeline, writer| {
            let painted = pipeline.run_frame(writer);
            // Read before the host applies what is staged.
            assert_eq!(
                pipeline.scene_frame_node(),
                None,
                "{owed:?}: no frame is left for the scene's root to slot"
            );
            painted
        });
        assert!(
            painted.expect("a frame with no root"),
            "{owed:?}: a frame with no root stages the retirement of the scene it cannot paint"
        );
        assert!(applied, "{owed:?}: the retirement is applied");
        for (label, node) in &published {
            assert!(
                scene.version().node(*node).is_none(),
                "{owed:?}: the scene still holds the {label} of the root that left"
            );
        }
        assert_eq!(
            scene.version().len(),
            1,
            "{owed:?}: only the scene's root is left, slotting nothing"
        );

        owner.set_root_id(Some(root));
        let tree = scene
            .run_frame(&mut owner)
            .expect("the root returns")
            .unwrap_or_else(|| panic!("{owed:?}: the returned root's first frame paints"));
        assert_eq!(
            opacity_alphas(&tree)
                .iter()
                .map(|a| (a * 100.0).round())
                .collect::<Vec<f64>>(),
            [25.0],
            "{owed:?}: the change made while the root was gone is painted"
        );
        for _ in 0..3 {
            scene.run_frame(&mut owner).expect("a later frame");
        }
        assert_eq!(
            scene.version().len(),
            nodes_after_first_frame(),
            "{owed:?}: the scene still holds nodes of the forgotten records"
        );
    }
}

/// Removing the root takes its frame and every boundary under it out of the
/// scene at the next frame: the scene's root slots nothing, and no node of
/// the removed tree stays published.
pub(crate) fn a_removed_root_takes_its_scene_with_it() {
    let (mut owner, _) = mount_nested_under_opacity();
    let root = owner.root_id().expect("the tree has a root");
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("the first frame");
    assert!(scene.version().len() > 2, "the tree publishes boundaries");

    owner.remove_render_object(root);
    scene
        .run_frame(&mut owner)
        .expect("the frame after the removal");
    assert_eq!(owner.scene_frame_node(), None);
    assert_eq!(
        scene.version().len(),
        1,
        "only the scene's root is left, slotting nothing"
    );
    for _ in 0..3 {
        scene.run_frame(&mut owner).expect("a later frame");
    }
    assert_eq!(scene.version().len(), 1, "later frames publish nothing new");
}

/// A pass that dropped the records for a new pixel ratio and then failed
/// staged nothing, so the scene still holds the frame and the boundaries the
/// owner keeps no record of. Removing the root retires them at the next
/// frame, and the frames after it have nothing left to retire.
pub(crate) fn a_removed_root_retires_the_scene_a_failed_pass_left_unrecorded() {
    let armed = Arc::new(AtomicBool::new(false));
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(RenderFlex::row())
            .child(
                box_node(RenderRepaintBoundary::new())
                    .label("boundary")
                    .child(box_node(RenderColoredBox::red(10.0, 10.0))),
            )
            .child(box_node(PoisonOnDemand(Arc::clone(&armed)))),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("the first frame");
    let frame = owner
        .scene_frame_node()
        .expect("the first frame publishes a frame node");
    let boundary = owner
        .boundary_scene_node(registry.get("boundary").expect("the boundary is labelled"))
        .expect("the first frame publishes the boundary");

    owner.set_device_pixel_ratio(
        flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio in range"),
    );
    armed.store(true, Ordering::Relaxed);
    let (failed, applied) = scene.apply(&mut owner, PipelineOwner::run_frame);
    assert!(
        failed.is_err(),
        "precondition: the armed leaf fails the repaint the new ratio owes"
    );
    assert!(!applied, "precondition: the failed pass stages nothing");
    assert_eq!(
        owner.scene_frame_node(),
        None,
        "precondition: the new ratio dropped the frame record"
    );
    assert!(
        scene.version().node(frame).is_some(),
        "precondition: the scene still holds the old frame"
    );

    owner.remove_render_object(root);
    let (painted, applied) = scene.apply(&mut owner, PipelineOwner::run_frame);
    painted.expect("the frame after the removal");
    assert!(
        applied,
        "the frame after the removal retires the scene no record names"
    );
    for (label, node) in [("frame", frame), ("boundary", boundary)] {
        assert!(
            scene.version().node(node).is_none(),
            "the scene still holds the removed root's {label}"
        );
    }
    assert_eq!(
        scene.version().len(),
        1,
        "only the scene's root is left, slotting nothing"
    );
    for _ in 0..3 {
        let (painted, applied) = scene.apply(&mut owner, PipelineOwner::run_frame);
        painted.expect("a later frame");
        assert!(!applied, "a later frame has nothing left to retire");
    }
}

/// How many nodes the scene holds after a fresh owner's first frame.
fn nodes_after_first_frame() -> usize {
    let (mut owner, _) = mount_nested_under_opacity();
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("first frame");
    scene.version().len()
}
