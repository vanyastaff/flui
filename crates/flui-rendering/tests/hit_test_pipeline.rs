//! Pipeline hit-test walk — the query twin of the fragment paint walk.
//!
//! Pins the bridge that used to be dead end-to-end (`hit_test_raw`
//! blanket returned `false`, the ctx child recursion was a stub, the
//! registry `RenderRoot::hit_test` answered `true` with no entries):
//!
//! 1. hits recurse through real children with leaf-first entries;
//! 2. children are tested at their laid-out `RenderState.offset` —
//!    parents no longer mirror offsets in their own fields
//!    (`hit_test_child_at_layout_offset`, Flex's `Vec<Offset>` is gone);
//! 3. a transform parent hit-tests through the INVERSE of its paint
//!    matrix; child descent records paint offsets on the result
//!    transform stack for gesture dispatch.

use flui_foundation::geometry::Offset;
use flui_objects::{RenderColoredBox, RenderFlex, RenderPadding, RenderTransform};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{
    pipeline::PipelineOwner,
    testing::{SceneHost, inspect},
};

use crate::common::{BoxedRenderObject, laid_out_loose_200x200 as laid_out};

fn hits(
    owner: &flui_rendering::pipeline::PipelineOwner,
    x: f64,
    y: f64,
) -> Vec<flui_foundation::RenderId> {
    inspect::hit_path(owner, x, y)
}

// ============================================================================
// 1. Leaf-first recursion through a positioned child
// ============================================================================

#[test]
pub(crate) fn padding_child_hits_leaf_first_at_laid_out_offset() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let padding_id =
        owner.insert(Box::new(Mounted::new(RenderPadding::all(5.0))) as BoxedRenderObject);
    let child_id = owner
        .insert_child_render_object(padding_id, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child insert");
    let owner = laid_out(owner, padding_id);

    // (20,20) → child-local (15,15) inside the 40×40 box.
    assert_eq!(
        hits(&owner, 20.0, 20.0),
        vec![child_id, padding_id],
        "hit path must be leaf-first: the colored child, then padding",
    );

    // (3,3) → child-local (-2,-2): inside padding's own area but the
    // padding is hit-transparent (it forwards to the child only).
    assert!(
        hits(&owner, 3.0, 3.0).is_empty(),
        "padding's own border area claims no hit",
    );
}

// ============================================================================
// 1b. A walk from a subtree's root, in that root's local coordinates
// ============================================================================

#[test]
pub(crate) fn a_subtree_walk_hits_in_its_roots_local_coordinates() {
    use flui_interaction::{events::PointerKind, pointer::HitTestResult};

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let padding_id =
        owner.insert(Box::new(Mounted::new(RenderPadding::all(30.0))) as BoxedRenderObject);
    let child_id = owner
        .insert_child_render_object(padding_id, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child insert");
    let mut owner = laid_out(owner, padding_id);
    let from = |owner: &PipelineOwner, root, x, y| {
        let mut result = HitTestResult::new();
        let hit = owner.hit_test_from(root, Offset::new(x, y), PointerKind::Mouse, &mut result);
        let path: Vec<_> = result.path().iter().map(|entry| entry.target).collect();
        assert_eq!(
            hit,
            !path.is_empty(),
            "the answer names whether the path holds a hit"
        );
        path
    };

    // (10,10) is inside the child at its own origin, and in the padding's
    // border seen from the tree's root.
    assert_eq!(from(&owner, child_id, 10.0, 10.0), vec![child_id]);
    assert_eq!(
        hits(&owner, 10.0, 10.0),
        Vec::<flui_foundation::RenderId>::new()
    );
    // (50,50) is past the child's 40x40 in its own coordinates, though the
    // tree's root has the child there.
    assert_eq!(
        from(&owner, child_id, 50.0, 50.0),
        Vec::<flui_foundation::RenderId>::new()
    );
    assert_eq!(hits(&owner, 50.0, 50.0), vec![child_id, padding_id]);
    // The walk from the tree's root is `hit_test`.
    assert_eq!(
        from(&owner, padding_id, 50.0, 50.0),
        hits(&owner, 50.0, 50.0)
    );

    // A root no longer in the tree hits nothing.
    owner.remove_render_object(child_id);
    assert_eq!(
        from(&owner, child_id, 10.0, 10.0),
        Vec::<flui_foundation::RenderId>::new()
    );

    // `root`'s own hit-test transform applies: under scale(2,2) about its top
    // left, (70,70) is the leaf's (35,35), though (70,70) is past the leaf's
    // 40x40 untransformed. An expanded area inside the subtree resolves there:
    // (35,45) is 5 px left of the 20x20 leaf at (40,40), within its 10 px slop.
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let outer = owner.insert(
        Box::new(PlacedParent(vec![Offset::new(30.0, 30.0), Offset::ZERO])) as BoxedRenderObject,
    );
    let scaled = owner
        .insert_child_render_object::<BoxProtocol>(
            outer,
            Box::new(Mounted::new(
                RenderTransform::scale(2.0, 2.0).with_alignment(flui_painting::Alignment::TOP_LEFT),
            )),
        )
        .expect("transform insert");
    let scaled_leaf = owner
        .insert_child_render_object(scaled, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("scaled leaf insert");
    let inner = owner
        .insert_child_render_object(outer, Box::new(PlacedParent(vec![Offset::new(40.0, 40.0)])))
        .expect("inner insert");
    let slop = owner
        .insert_child_render_object::<BoxProtocol>(
            inner,
            Box::new(Mounted::new(flui_objects::RenderHitSlop::new(
                flui_foundation::geometry::EdgeInsets::all(10.0),
                0.0,
            ))),
        )
        .expect("slop insert");
    let slop_leaf = owner
        .insert_child_render_object(slop, Box::new(RenderColoredBox::red(20.0, 20.0)))
        .expect("slop leaf insert");
    let owner = laid_out(owner, outer);
    assert_eq!(
        from(&owner, scaled, 70.0, 70.0),
        vec![scaled_leaf, scaled],
        "the root's transform maps the position into its child"
    );
    assert_eq!(
        from(&owner, scaled, 90.0, 90.0),
        Vec::<flui_foundation::RenderId>::new(),
        "(90,90) is the leaf's (45,45), past its 40x40"
    );
    assert_eq!(
        from(&owner, inner, 35.0, 45.0).first(),
        Some(&slop_leaf),
        "the slop inside the subtree takes the position"
    );
    assert_eq!(
        from(&owner, inner, 25.0, 45.0),
        Vec::<flui_foundation::RenderId>::new(),
        "15 px left of the leaf is past its slop"
    );
}

/// A root the window does not show hits nothing from its own walk: one its
/// parent's last layout did not place, and a sliver, whose positions are not
/// a box's local coordinates.
#[test]
pub(crate) fn a_subtree_walk_from_an_unreached_root_hits_nothing() {
    use flui_interaction::{events::PointerKind, pointer::HitTestResult};

    let from = |owner: &PipelineOwner, root, x, y| {
        let mut result = HitTestResult::new();
        let hit = owner.hit_test_from(root, Offset::new(x, y), PointerKind::Mouse, &mut result);
        assert_eq!(hit, !result.path().is_empty());
        result.path().len()
    };

    // Both leaves laid out and placed, then the parent's next layout places
    // only the first.
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.insert(
        Box::new(PlacedParent(vec![Offset::ZERO, Offset::new(50.0, 0.0)])) as BoxedRenderObject,
    );
    let placed = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("first leaf insert");
    let dropped = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("second leaf insert");
    let mut owner = laid_out(owner, parent);
    assert_eq!(from(&owner, dropped, 10.0, 10.0), 1, "a placed leaf hits");
    let _impact = owner
        .update_render_object::<PlacedParent>(parent, |parent| {
            parent.0.truncate(1);
            flui_rendering::RenderUpdateImpact::LAYOUT
        })
        .expect("the parent is a PlacedParent");
    owner.layout_pass().run_layout().expect("layout succeeds");
    assert_eq!(from(&owner, placed, 10.0, 10.0), 1, "the placed leaf hits");
    assert_eq!(
        from(&owner, dropped, 10.0, 10.0),
        0,
        "a leaf the last layout did not place hits nothing"
    );

    // A sliver under a viewport.
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let viewport = owner.insert(Box::new(flui_objects::RenderViewport::with_offset(
        flui_rendering::constraints::AxisDirection::TopToBottom,
        flui_rendering::constraints::AxisDirection::LeftToRight,
        flui_rendering::view::ScrollPosition::fixed(0.0),
    )) as BoxedRenderObject);
    let sliver = owner
        .insert_child_render_object(
            viewport,
            Box::new(flui_objects::RenderSliverToBoxAdapter::new())
                as crate::common::BoxedSliverObject,
        )
        .expect("sliver insert");
    owner
        .insert_child_render_object(sliver, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("adapted box insert");
    let owner = laid_out(owner, viewport);
    assert!(from(&owner, viewport, 10.0, 10.0) > 0, "the viewport hits");
    assert_eq!(
        from(&owner, sliver, 10.0, 10.0),
        0,
        "a sliver root hits nothing"
    );
}

/// A root under a follower the last composite hid hits nothing from its own
/// walk, as the window's walk finds nothing under it; a follower shown (its
/// leader stands, or it shows when unlinked) is walked.
#[test]
pub(crate) fn a_subtree_walk_from_under_a_hidden_follower_hits_nothing() {
    use flui_interaction::{events::PointerKind, pointer::HitTestResult};
    use flui_objects::{RenderFollowerLayer, RenderRepaintBoundary};
    use flui_rendering::testing::{box_node, tree};

    for (shown, hit) in [(true, true), (false, false)] {
        let link = flui_layer::LayerLink::new();
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderFlex::row())).child(
                    box_node(Mounted::new(
                        RenderFollowerLayer::new(link).with_show_when_unlinked(shown),
                    ))
                    .label("follower")
                    .child(
                        box_node(Mounted::new(RenderPadding::all(5.0)))
                            .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("under")),
                    ),
                ),
            ),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(flui_rendering::constraints::BoxConstraints::tight(
            flui_foundation::geometry::Size::new(200.0, 200.0),
        )));
        SceneHost::new()
            .run_frame(&mut owner)
            .expect("frame")
            .expect("the frame produces a patch");
        let under = registry.get("under").expect("labelled");
        let follower = registry.get("follower").expect("labelled");
        let from = |root, x, y| {
            let mut result = HitTestResult::new();
            owner.hit_test_from(root, Offset::new(x, y), PointerKind::Mouse, &mut result);
            result.path().len()
        };
        assert_eq!(
            from(under, 10.0, 10.0) > 0,
            hit,
            "shown {shown}: a leaf under the follower"
        );
        assert_eq!(
            from(follower, 10.0, 10.0) > 0,
            hit,
            "shown {shown}: the follower itself"
        );
    }
}

/// What an ancestor does to the window's walk decides a subtree root's own
/// walk only where the window does not show the subtree: under an `Offstage`
/// ancestor, which places its child but paints it nowhere, the root hits
/// nothing; under `IgnorePointer` or `AbsorbPointer`, which decline the
/// window's walk but leave the subtree drawn, the root's walk still hits.
#[test]
pub(crate) fn a_subtree_walk_hits_nothing_only_where_the_window_does_not_show_it() {
    use flui_interaction::{events::PointerKind, pointer::HitTestResult};
    use flui_objects::{
        RenderAbsorbPointer, RenderIgnorePointer, RenderOffstage, RenderRepaintBoundary,
    };
    use flui_rendering::testing::{TreeNode, box_node, tree};

    fn walks(policy: TreeNode) -> (usize, usize) {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderFlex::row())).child(
                    policy.child(
                        box_node(Mounted::new(RenderPadding::all(5.0)))
                            .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("under")),
                    ),
                ),
            ),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(flui_rendering::constraints::BoxConstraints::tight(
            flui_foundation::geometry::Size::new(200.0, 200.0),
        )));
        SceneHost::new()
            .run_frame(&mut owner)
            .expect("frame")
            .expect("the frame produces a patch");
        let under = registry.get("under").expect("labelled");
        let mut result = HitTestResult::new();
        owner.hit_test_from(
            under,
            Offset::new(10.0, 10.0),
            PointerKind::Mouse,
            &mut result,
        );
        let window = hits(&owner, 15.0, 15.0)
            .into_iter()
            .filter(|&id| id == under)
            .count();
        (window, result.path().len())
    }

    for (name, policy, window, subtree) in [
        (
            "onstage",
            box_node(Mounted::new(RenderOffstage::new(false))),
            1,
            1,
        ),
        (
            "offstage",
            box_node(Mounted::new(RenderOffstage::new(true))),
            0,
            0,
        ),
        (
            "ignoring",
            box_node(Mounted::new(RenderIgnorePointer::new(true))),
            0,
            1,
        ),
        (
            "absorbing",
            box_node(Mounted::new(RenderAbsorbPointer::new(true))),
            0,
            1,
        ),
    ] {
        let (window_hits, subtree_hits) = walks(policy);
        assert_eq!(
            window_hits, window,
            "{name}: the window's walk reaches the leaf"
        );
        assert_eq!(
            subtree_hits > 0,
            subtree > 0,
            "{name}: the walk from the leaf hits"
        );
    }
}

// ============================================================================
// 2. Variadic children hit at RenderState offsets (no parent-side Vec)
// ============================================================================

// ============================================================================
// 3. D8 gate: hit-test under transform walks the inverse paint matrix
// ============================================================================

#[test]
pub(crate) fn transform_child_hits_through_inverse_matrix() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let transform_id =
        owner.insert(Box::new(Mounted::new(RenderTransform::scale(2.0, 2.0))) as BoxedRenderObject);
    let child_id = owner
        .insert_child_render_object(transform_id, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child insert");
    let owner = laid_out(owner, transform_id);

    // Visual (50,50) under scale(2,2) came from child-local (25,25) —
    // inside the 40×40 child.
    assert_eq!(
        hits(&owner, 50.0, 50.0),
        vec![child_id, transform_id],
        "the child must receive the inverse-transformed point",
    );

    // Visual (90,90) → child-local (45,45) — outside the child even
    // though it is inside the SCALED visual bounds; without the
    // inverse the naive point would still hit.
    assert!(
        hits(&owner, 90.0, 90.0).is_empty(),
        "outside the inverse-mapped child bounds → miss",
    );
}

#[test]
pub(crate) fn perspective_transform_unprojects_to_the_child_plane() {
    use flui_foundation::geometry::{Matrix4, Point};

    // A Y rotation with cos=0.6, sin=0.8, followed by w=1+z/10.
    // On the child plane: screen=(0.6*x, y)/(1-0.08*x).
    let transform = Matrix4::from([
        0.6, 0.0, -0.8, -0.08, 0.0, 1.0, 0.0, 0.0, 0.8, 0.0, 0.6, 0.06, 0.0, 0.0, 0.0, 1.0,
    ]);
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent =
        owner.insert(Box::new(Mounted::new(RenderTransform::new(transform))) as BoxedRenderObject);
    let child = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(1.5, 10.0)))
        .expect("child insert");
    let owner = laid_out(owner, parent);

    // Local (2,3) is outside the narrow child; inverse(screen_x,screen_y,0)
    // incorrectly gives x=6/7 and therefore admits it.
    let screen = Point::new(10.0 / 7.0, 25.0 / 7.0);
    let local = owner
        .global_to_local(child, screen, Some(parent))
        .expect("visible plane");
    assert!(
        (local.x - 2.0).abs() < 1e-10 && (local.y - 3.0).abs() < 1e-10,
        "unprojection must recover the actual child-plane point: {local:?}"
    );
    assert!(
        hits(&owner, screen.x, screen.y).is_empty(),
        "the actual point misses the child"
    );
    // Local (1,2) remains hittable.
    assert_eq!(
        hits(&owner, 0.6 / 0.92, 2.0 / 0.92).first().copied(),
        Some(child)
    );
}

#[test]
pub(crate) fn perspective_transform_refuses_hidden_and_degenerate_planes() {
    use flui_foundation::geometry::{Matrix4, Point};

    for (name, transform, screen) in [
        (
            "behind camera",
            Matrix4::from([
                -1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0,
            ]),
            Point::new(2.0, 3.0),
        ),
        (
            "horizon",
            Matrix4::from([
                1.0, 0.0, 0.0, -0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]),
            Point::new(-2.0, 3.0),
        ),
        (
            "near horizon",
            Matrix4::from([
                1.0, 0.0, 0.0, -0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]),
            Point::new(-2.0 + f64::EPSILON, 3.0),
        ),
        (
            "edge-on plane",
            Matrix4::from([
                0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]),
            Point::new(2.0, 3.0),
        ),
    ] {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let parent = owner
            .insert(Box::new(Mounted::new(RenderTransform::new(transform))) as BoxedRenderObject);
        let child = owner
            .insert_child_render_object(parent, Box::new(RenderColoredBox::red(10.0, 10.0)))
            .expect("child insert");
        let owner = laid_out(owner, parent);
        assert_eq!(
            owner.global_to_local(child, screen, Some(parent)),
            None,
            "{name}"
        );
        assert!(
            hits(&owner, screen.x, screen.y).is_empty(),
            "{name} must not hit a child"
        );
    }
}

#[test]
pub(crate) fn plane_unprojection_preserves_admitted_anisotropic_transforms() {
    use flui_foundation::geometry::{Matrix4, Point};
    for z_scale in [1.0, 1e200] {
        let transform = Matrix4::scaling(1e-200, 1.0, z_scale);
        assert!(
            transform.try_inverse().is_some(),
            "checked inversion admits z_scale={z_scale}"
        );
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let parent = owner
            .insert(Box::new(Mounted::new(RenderTransform::new(transform))) as BoxedRenderObject);
        let child = owner
            .insert_child_render_object(parent, Box::new(RenderColoredBox::red(10.0, 10.0)))
            .expect("child insert");
        let owner = laid_out(owner, parent);
        let local = owner
            .global_to_local(child, Point::new(2e-200, 3.0), Some(parent))
            .expect("finite local quotient must remain deliverable");
        assert!((local.x - 2.0).abs() < 1e-10 && (local.y - 3.0).abs() < 1e-10);
        assert_eq!(hits(&owner, 2e-200, 3.0).first().copied(), Some(child));
    }
}

fn tilted_plane_transform() -> flui_foundation::geometry::Matrix4 {
    flui_foundation::geometry::Matrix4::from([
        0.6, 0.0, -0.8, -0.08, 0.0, 1.0, 0.0, 0.0, 0.8, 0.0, 0.6, 0.06, 0.0, 0.0, 0.0, 1.0,
    ])
}

#[test]
pub(crate) fn perspective_container_hits_its_actual_child_plane() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.insert(Box::new(flui_rendering::layout::Mounted::new(
        flui_objects::RenderContainer::new().with_transform(
            flui_rendering::traits::PaintTransform::at_rest(tilted_plane_transform()),
        ),
    )) as BoxedRenderObject);
    let child = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(1.5, 10.0)))
        .expect("child insert");
    let owner = laid_out(owner, parent);
    assert!(
        hits(&owner, 10.0 / 7.0, 25.0 / 7.0).is_empty(),
        "local (2,3) misses the narrow container child"
    );
    assert_eq!(
        hits(&owner, 0.6 / 0.92, 2.0 / 0.92).first().copied(),
        Some(child)
    );
}

#[derive(Debug)]
struct TiltedPlaneFlow;

impl flui_rendering::delegates::FlowDelegate for TiltedPlaneFlow {
    fn size(
        &self,
        constraints: flui_rendering::constraints::BoxConstraints,
    ) -> flui_foundation::geometry::Size {
        constraints.biggest()
    }
    fn constraints_for_child(
        &self,
        _index: usize,
        constraints: flui_rendering::constraints::BoxConstraints,
    ) -> flui_rendering::constraints::BoxConstraints {
        constraints.loosen()
    }
    fn paint_children(&self, context: &mut flui_rendering::delegates::FlowPaintingContext<'_, '_>) {
        context.paint_child(0, tilted_plane_transform());
    }
    fn should_relayout(&self, _old: &dyn flui_rendering::delegates::FlowDelegate) -> bool {
        false
    }
    fn should_repaint(&self, _old: &dyn flui_rendering::delegates::FlowDelegate) -> bool {
        false
    }
}

#[test]
pub(crate) fn perspective_flow_hits_its_actual_child_plane() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.insert(Box::new(flui_objects::RenderFlow::new(std::rc::Rc::new(
        TiltedPlaneFlow,
    ))) as BoxedRenderObject);
    let child = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(1.5, 10.0)))
        .expect("child insert");
    // A flow hit-tests what it painted, so this runs a whole frame.
    owner.set_root_id(Some(parent));
    owner.set_root_constraints(Some(flui_rendering::constraints::BoxConstraints::new(
        0.0, 200.0, 0.0, 200.0,
    )));
    let mut scene = SceneHost::new();
    let frame = scene.run_frame(&mut owner);
    frame.expect("the flow paints");
    assert!(
        inspect::hit_path(&owner, 10.0 / 7.0, 25.0 / 7.0).is_empty(),
        "local (2,3) misses the narrow flow child"
    );
    assert_eq!(
        inspect::hit_path(&owner, 0.6 / 0.92, 2.0 / 0.92)
            .first()
            .copied(),
        Some(child)
    );
}

// ============================================================================
// 4. RenderFlex itself — FlexParentData through the erased driver
// ============================================================================

/// The production walk's parent-data storage is erased; the typed
/// bridge creates FlexParentData slots lazily. Before that, this exact
/// tree PANICKED in from_erased (the walk hardcoded BoxParentData) —
/// Flex/Stack were impossible in production layout.
#[test]
pub(crate) fn flex_lays_out_and_hits_children_at_layout_offsets() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let flex_id = owner.insert(Box::new(Mounted::new(RenderFlex::row())) as BoxedRenderObject);
    let first = owner
        .insert_child_render_object(flex_id, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child 0");
    let second = owner
        .insert_child_render_object(flex_id, Box::new(RenderColoredBox::blue(40.0, 40.0)))
        .expect("child 1");
    let owner = laid_out(owner, flex_id);

    // Layout committed real offsets: the second child sits at x=40.
    let second_offset = owner
        .render_tree()
        .get(second)
        .and_then(|n| n.as_box())
        .map(|e| e.state().offset())
        .expect("child 1 state");
    assert_eq!(
        second_offset,
        Offset::new(40.0, 0.0),
        "row layout must commit the second child's offset to RenderState",
    );

    assert_eq!(
        hits(&owner, 10.0, 10.0).first().copied(),
        Some(first),
        "(10,10) lands in the first flex child",
    );
    assert_eq!(
        hits(&owner, 50.0, 10.0).first().copied(),
        Some(second),
        "(50,10) lands in the second flex child at its laid-out offset",
    );
}

/// The render nodes one mouse hit test at `(x, y)` enters, read from the
/// owner's probes.
fn nodes_visited(owner: &PipelineOwner, x: f64, y: f64) -> u64 {
    let before = owner.probes();
    let mut result = flui_interaction::pointer::HitTestResult::new();
    owner.hit_test(
        Offset::new(x, y),
        flui_interaction::events::PointerKind::Mouse,
        &mut result,
    );
    owner.probes().since(before).hit_test_nodes_visited
}

/// A row of ten 10x10 children, the tenth being `last`, laid out in a
/// 200x200 loose box.
fn row_of_ten(last: BoxedRenderObject) -> PipelineOwner {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let created = owner.probes();
    let row = owner.insert(Box::new(Mounted::new(RenderFlex::row())) as BoxedRenderObject);
    for child in 0..9 {
        owner
            .insert_child_render_object(row, Box::new(RenderColoredBox::red(10.0, 10.0)))
            .unwrap_or_else(|| panic!("child {child} inserted"));
    }
    owner
        .insert_child_render_object(row, last)
        .expect("last child inserted");
    assert_eq!(
        owner.probes().since(created).render_objects_created,
        11,
        "the row and its ten children"
    );
    laid_out(owner, row)
}

/// A 10x10 leaf hit inside its size by the default `hit_test`, which does
/// not declare `HIT_TEST_STAYS_IN_SIZE`.
#[derive(Debug)]
struct UndeclaredBox;

impl flui_foundation::inspect::Inspect for UndeclaredBox {
    fn kind(&self) -> &'static str {
        "UndeclaredBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for UndeclaredBox {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(10.0, 10.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}
}

/// A hit test counts each node it enters. A row whose children all stay in
/// their sizes searches their laid-out rects and enters only the child under
/// the point (ADR-0440): a hit on the last child or the first enters the row
/// and that child, and a point past the children enters the row alone; a
/// sized box as the last child declares too. With one child that does not
/// declare it, the row tests its children from the
/// last painted: a hit on the first enters the row and all ten, and a point
/// past the children enters them all and hits none. Each of the row's
/// insertions counts as one render object created.
///
/// Fails if the walk counts a node it does not enter, misses the children it
/// does, or counts the hit test as a whole rather than per node; if the row
/// enters children its search rules out, or searches when one child has not
/// declared, or a sized box no longer declares; or if an insertion path does
/// not count the node it inserts.
#[test]
pub(crate) fn a_hit_test_counts_the_nodes_it_enters() {
    let owner = row_of_ten(Box::new(RenderColoredBox::red(10.0, 10.0)));
    assert_eq!(
        nodes_visited(&owner, 95.0, 5.0),
        2,
        "the row and its last child"
    );
    assert_eq!(
        nodes_visited(&owner, 5.0, 5.0),
        2,
        "the row and its first child"
    );
    assert_eq!(
        nodes_visited(&owner, 150.0, 5.0),
        1,
        "a miss past the children enters the row alone"
    );

    let owner = row_of_ten(Box::new(flui_objects::RenderSizedBox::fixed(10.0, 10.0)));
    assert_eq!(
        nodes_visited(&owner, 5.0, 5.0),
        2,
        "a sized box declares, so the row still searches"
    );

    let owner = row_of_ten(Box::new(UndeclaredBox));
    assert_eq!(
        nodes_visited(&owner, 95.0, 5.0),
        2,
        "the row and its last child"
    );
    assert_eq!(
        nodes_visited(&owner, 5.0, 5.0),
        11,
        "the row and all ten children"
    );
    assert_eq!(
        nodes_visited(&owner, 150.0, 5.0),
        11,
        "a miss past the children"
    );
}

// ============================================================================
// 5. Sliver subtree hit-testing through a Box host
// ============================================================================

#[derive(Clone, Copy, Debug)]
enum FailedHitScope {
    Offset,
    Transform,
    Nested,
    ChildOffset,
    ChildLayoutOffset,
    ChildOverride,
}

#[derive(Debug)]
struct RecoveringHitParent(FailedHitScope);

impl flui_foundation::inspect::Inspect for RecoveringHitParent {
    fn kind(&self) -> &'static str {
        "RecoveringHitParent"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for RecoveringHitParent {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok({
            let first_offset = if matches!(self.0, FailedHitScope::ChildOverride) {
                Offset::ZERO
            } else {
                Offset::new(20.0, 0.0)
            };
            for (index, offset) in [first_offset, Offset::new(5.0, 0.0)]
                .into_iter()
                .enumerate()
            {
                ctx.layout_child(
                    index,
                    flui_rendering::constraints::BoxConstraints::tight(
                        flui_foundation::geometry::Size::new(40.0, 40.0),
                    ),
                )?;
                ctx.position_child(index, offset);
            }
            ctx.constraints()
                .constrain(flui_foundation::geometry::Size::new(100.0, 100.0))
        })
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn hit_test(
        &self,
        ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        use flui_foundation::geometry::Matrix4;
        let failure = flui_foundation::panic::catch(|| match self.0 {
            FailedHitScope::Offset => ctx.with_offset(Offset::new(100.0, 0.0), |_| {
                panic!("failed offset hit scope")
            }),
            FailedHitScope::Transform => ctx
                .with_transform(Matrix4::scaling(2.0, 3.0, 1.0), |_| {
                    panic!("failed matrix hit scope")
                }),
            FailedHitScope::Nested => ctx.with_offset(Offset::new(100.0, 0.0), |ctx| {
                ctx.with_transform(Matrix4::scaling(2.0, 3.0, 1.0), |_| {
                    panic!("failed nested hit scope")
                });
            }),
            FailedHitScope::ChildOffset => {
                ctx.hit_test_child_at_offset(0, Offset::new(20.0, 0.0));
            }
            FailedHitScope::ChildLayoutOffset => {
                ctx.hit_test_child_at_layout_offset(0);
            }
            FailedHitScope::ChildOverride => {
                let position = *ctx.position();
                ctx.hit_test_child(0, position);
            }
        });
        // A panic in this parent's own scope is the parent's to catch; a
        // child's panic is contained at the child, which is a miss here.
        let child_scope = matches!(
            self.0,
            FailedHitScope::ChildOffset
                | FailedHitScope::ChildLayoutOffset
                | FailedHitScope::ChildOverride
        );
        assert_eq!(
            failure.is_err(),
            !child_scope,
            "{:?}: only the parent's own scope unwinds into the parent",
            self.0
        );
        ctx.hit_test_child_at_layout_offset(1)
    }
}

/// The walk's leaf-first `(target, transform)` path and the panic it resumed
/// once the path was complete, as text.
fn contained_hit_path(
    owner: &PipelineOwner,
    x: f64,
    y: f64,
) -> (
    Vec<(
        flui_foundation::RenderId,
        Option<flui_foundation::geometry::Matrix4>,
    )>,
    Option<String>,
) {
    let mut result = flui_interaction::pointer::HitTestResult::new();
    let walk = flui_foundation::panic::catch(|| {
        owner.hit_test(
            Offset::new(x, y),
            flui_interaction::events::PointerKind::Touch,
            &mut result,
        )
    });
    let path = result
        .path()
        .iter()
        .map(|entry| (entry.target, entry.transform()))
        .collect();
    let panic = walk.err().map(|payload| {
        payload
            .text()
            .expect("fixture panics carry text")
            .to_owned()
    });
    (path, panic)
}

#[derive(Debug)]
struct PanickingHitLeaf;
impl flui_foundation::inspect::Inspect for PanickingHitLeaf {
    fn kind(&self) -> &'static str {
        "PanickingHitLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PanickingHitLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok({
            ctx.constraints()
                .constrain(flui_foundation::geometry::Size::new(40.0, 40.0))
        })
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn hit_test_transform(
        &self,
        _size: flui_foundation::geometry::Size,
        _at: flui_layer::TrackTime,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        Some(flui_foundation::geometry::Matrix4::scaling(2.0, 3.0, 1.0))
    }

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        panic!("descendant hit test failed");
    }
}

fn assert_recovered_hit_coordinates(scope: FailedHitScope) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.insert(Box::new(RecoveringHitParent(scope)) as BoxedRenderObject);
    owner
        .insert_child_render_object(root, Box::new(PanickingHitLeaf))
        .expect("panicking child insert");
    let healthy = owner
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("healthy child insert");
    let owner = laid_out(owner, root);
    let child_panics = matches!(
        scope,
        FailedHitScope::ChildOffset
            | FailedHitScope::ChildLayoutOffset
            | FailedHitScope::ChildOverride
    );
    for _ in 0..2 {
        let (path, panic) = contained_hit_path(&owner, 10.0, 10.0);
        assert_eq!(
            panic.as_deref(),
            child_panics.then_some("descendant hit test failed"),
            "{scope:?}: a child's panic resumes once the path is complete"
        );
        let (_, transform) = path
            .iter()
            .find(|(id, _)| *id == healthy)
            .expect("healthy sibling remains hittable");
        let local =
            inspect::localize_hit_point(transform.expect("hit entry transform"), 10.0, 10.0)
                .expect("invertible healthy transform");
        assert_eq!(
            local,
            Offset::new(5.0, 10.0),
            "caught {scope:?} must not change the healthy child's coordinates"
        );
    }
}

#[test]
pub(crate) fn caught_offset_scope_restores_hit_coordinates() {
    assert_recovered_hit_coordinates(FailedHitScope::Offset);
}
#[test]
pub(crate) fn caught_matrix_scope_restores_hit_coordinates() {
    assert_recovered_hit_coordinates(FailedHitScope::Transform);
}
#[test]
pub(crate) fn caught_nested_scope_restores_hit_coordinates() {
    assert_recovered_hit_coordinates(FailedHitScope::Nested);
}
#[test]
pub(crate) fn caught_child_offset_scope_restores_hit_coordinates() {
    assert_recovered_hit_coordinates(FailedHitScope::ChildOffset);
}
#[test]
pub(crate) fn caught_driver_node_scope_restores_hit_coordinates() {
    assert_recovered_hit_coordinates(FailedHitScope::ChildLayoutOffset);
}

#[test]
pub(crate) fn caught_zero_offset_driver_node_scope_restores_hit_coordinates() {
    assert_recovered_hit_coordinates(FailedHitScope::ChildOverride);
}

/// A parent that lays every child out at the origin and keeps the default
/// `hit_test`.
#[derive(Debug)]
struct DefaultHitParent;
impl flui_foundation::inspect::Inspect for DefaultHitParent {
    fn kind(&self) -> &'static str {
        "DefaultHitParent"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for DefaultHitParent {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        let loose = flui_rendering::constraints::BoxConstraints::loose(ctx.constraints().biggest());
        for index in 0..ctx.child_count() {
            ctx.layout_child(index, loose)?;
            ctx.position_child(index, Offset::ZERO);
        }
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(100.0, 100.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}
}

/// A 40x40 leaf whose hit test panics with its message.
#[derive(Debug)]
struct PanicOnHit(&'static str);
impl flui_foundation::inspect::Inspect for PanicOnHit {
    fn kind(&self) -> &'static str {
        "PanicOnHit"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PanicOnHit {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(40.0, 40.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        panic!("{}", self.0);
    }
}

/// Metadata whose destructor panics.
#[derive(Debug)]
struct PanicsWhenDropped;
impl Drop for PanicsWhenDropped {
    fn drop(&mut self) {
        panic!("hit metadata destructor failed");
    }
}

/// A 40x40 leaf hit inside its size, carrying fresh `PanicsWhenDropped`
/// metadata on its entry, so the entry holds the payload's last reference.
#[derive(Debug)]
struct BombMetadataLeaf;
impl flui_foundation::inspect::Inspect for BombMetadataLeaf {
    fn kind(&self) -> &'static str {
        "BombMetadataLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for BombMetadataLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(40.0, 40.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn targets(&self) -> flui_rendering::layout::Targets {
        flui_rendering::layout::Targets::NONE.with_metadata(Some(
            flui_interaction::pointer::HitMetadata::new(PanicsWhenDropped),
        ))
    }
}

/// A single-child box that hit-tests its child, then panics.
#[derive(Debug)]
struct PanicsAfterChild;
impl flui_foundation::inspect::Inspect for PanicsAfterChild {
    fn kind(&self) -> &'static str {
        "PanicsAfterChild"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PanicsAfterChild {
    type Arity = flui_foundation::Single;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        ctx.layout_child(0, *ctx.constraints())
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn hit_test(
        &self,
        ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        ctx.hit_test_child_at_layout_offset(0);
        panic!("parent hit test failed");
    }
}

/// Containment discards what a failed node's subtree added without running
/// its destructors: a child's entry whose metadata panics on drop is retained,
/// so the ancestor's original panic is the one reported, and the walk still
/// reaches the healthy sibling below.
#[test]
pub(crate) fn a_contained_hit_panic_retains_the_discarded_entries() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.insert(Box::new(DefaultHitParent) as BoxedRenderObject);
    let healthy = owner
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child insert");
    let failing = owner
        .insert_child_render_object(root, Box::new(PanicsAfterChild))
        .expect("child insert");
    owner
        .insert_child_render_object(failing, Box::new(BombMetadataLeaf))
        .expect("grandchild insert");
    let owner = laid_out(owner, root);

    let (path, panic) = contained_hit_path(&owner, 10.0, 10.0);
    assert_eq!(panic.as_deref(), Some("parent hit test failed"));
    assert_eq!(
        path.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![healthy, root]
    );
}

/// A parent that places child `i` at `offsets[i]` and keeps the default
/// `hit_test`.
#[derive(Debug)]
struct PlacedParent(Vec<Offset>);
impl flui_foundation::inspect::Inspect for PlacedParent {
    fn kind(&self) -> &'static str {
        "PlacedParent"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PlacedParent {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        let loose = flui_rendering::constraints::BoxConstraints::loose(ctx.constraints().biggest());
        for (index, offset) in self.0.iter().enumerate().take(ctx.child_count()) {
            ctx.layout_child(index, loose)?;
            ctx.position_child(index, *offset);
        }
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(100.0, 100.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}
}

/// A failed node gives up its say in expanded areas along with its entries:
/// an absorbing child it hit before panicking is no barrier any more, so a
/// neighbour's expanded area still takes a position only that subtree covered.
/// A 20x20 leaf that never takes a hit.
#[derive(Debug)]
struct NeverHit;
impl flui_foundation::inspect::Inspect for NeverHit {
    fn kind(&self) -> &'static str {
        "NeverHit"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for NeverHit {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(20.0, 20.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        false
    }
}

/// An expanded-area re-walk that is rejected discards its path through the
/// walk: an entry whose metadata panics on drop is retained once the walk
/// already holds a failure, so the first render-object panic is the one
/// reported rather than a destructor's.
#[test]
pub(crate) fn a_rejected_slop_rewalk_retains_its_entries_behind_an_earlier_panic() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.insert(Box::new(PlacedParent(vec![
        Offset::ZERO,
        Offset::new(45.0, 0.0),
        Offset::ZERO,
    ])) as BoxedRenderObject);
    let bomb = owner
        .insert_child_render_object(root, Box::new(BombMetadataLeaf))
        .expect("bomb insert");
    let slop = owner
        .insert_child_render_object::<BoxProtocol>(
            root,
            Box::new(Mounted::new(flui_objects::RenderHitSlop::new(
                flui_foundation::geometry::EdgeInsets::all(10.0),
                0.0,
            ))),
        )
        .expect("slop insert");
    owner
        .insert_child_render_object(slop, Box::new(NeverHit))
        .expect("never-hit insert");
    owner
        .insert_child_render_object(root, Box::new(PanicOnHit("first hit test failed")))
        .expect("panicking insert");
    let owner = laid_out(owner, root);

    // Over the bomb and the panicking leaf, inside the slop's area only.
    let mut result = flui_interaction::pointer::HitTestResult::new();
    let walk = flui_foundation::panic::catch(|| {
        owner.hit_test(
            Offset::new(38.0, 10.0),
            flui_interaction::events::PointerKind::Touch,
            &mut result,
        )
    });
    let panic = walk.err().map(|payload| {
        payload
            .text()
            .expect("fixture panics carry text")
            .to_owned()
    });
    let targets: Vec<_> = result.path().iter().map(|entry| entry.target).collect();
    #[expect(
        clippy::mem_forget,
        reason = "the kept path's bomb metadata would panic on drop"
    )]
    std::mem::forget(result);
    assert_eq!(panic.as_deref(), Some("first hit test failed"));
    assert_eq!(targets, vec![bomb, root], "the visual path stands");
}

#[test]
pub(crate) fn a_contained_hit_panic_rolls_back_the_barrier_its_subtree_hit() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.insert(
        Box::new(PlacedParent(vec![Offset::new(50.0, 0.0), Offset::ZERO])) as BoxedRenderObject,
    );
    let slop = owner
        .insert_child_render_object::<BoxProtocol>(
            root,
            Box::new(Mounted::new(flui_objects::RenderHitSlop::new(
                flui_foundation::geometry::EdgeInsets::all(10.0),
                0.0,
            ))),
        )
        .expect("slop insert");
    let target = owner
        .insert_child_render_object(slop, Box::new(RenderColoredBox::red(20.0, 20.0)))
        .expect("target insert");
    let failing = owner
        .insert_child_render_object(root, Box::new(PanicsAfterChild))
        .expect("failing insert");
    let absorb = owner
        .insert_child_render_object::<BoxProtocol>(
            failing,
            Box::new(Mounted::new(flui_objects::RenderAbsorbPointer::new(true))),
        )
        .expect("absorb insert");
    owner
        .insert_child_render_object(absorb, Box::new(RenderColoredBox::red(48.0, 40.0)))
        .expect("absorbed box insert");
    let owner = laid_out(owner, root);

    // Over the absorbing box, inside the slop's area but outside its bounds.
    let (path, panic) = contained_hit_path(&owner, 45.0, 10.0);
    assert_eq!(panic.as_deref(), Some("parent hit test failed"));
    assert_eq!(
        path.first().map(|(id, _)| *id),
        Some(target),
        "the expanded area takes the position the failed subtree no longer covers"
    );
}

/// A parent that keeps the default `hit_test` hands the position to its
/// children, topmost first, and is hit only through one: it neither claims
/// the empty space of its own box nor blocks the children it covers.
#[test]
pub(crate) fn default_parent_hit_test_reaches_its_children() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.insert(Box::new(DefaultHitParent) as BoxedRenderObject);
    let below = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(60.0, 60.0)))
        .expect("child insert");
    let above = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child insert");
    let owner = laid_out(owner, parent);

    assert_eq!(
        hits(&owner, 10.0, 10.0),
        vec![above, parent],
        "topmost child first"
    );
    assert_eq!(
        hits(&owner, 50.0, 50.0),
        vec![below, parent],
        "then the one below"
    );
    assert!(
        hits(&owner, 80.0, 80.0).is_empty(),
        "the parent's own empty space is not a hit"
    );
}

/// A render object whose hit test panics is a miss that blocks nothing
/// below: the walk goes on to its siblings, and once the path is complete
/// the FIRST panic resumes — later ones are retained, not raised.
#[test]
pub(crate) fn a_panicking_hit_test_is_a_miss_and_the_first_panic_resumes_after_the_path() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.insert(Box::new(DefaultHitParent) as BoxedRenderObject);
    let healthy = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("child insert");
    let second = owner
        .insert_child_render_object(parent, Box::new(PanicOnHit("second hit test failed")))
        .expect("child insert");
    let first = owner
        .insert_child_render_object(parent, Box::new(PanicOnHit("first hit test failed")))
        .expect("child insert");
    let owner = laid_out(owner, parent);

    for _ in 0..2 {
        let (path, panic) = contained_hit_path(&owner, 10.0, 10.0);
        let targets: Vec<_> = path.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            targets,
            vec![healthy, parent],
            "the panicking children are misses above the healthy one"
        );
        assert!(!targets.contains(&first) && !targets.contains(&second));
        assert_eq!(panic.as_deref(), Some("first hit test failed"));
    }
}

#[test]
pub(crate) fn nested_tiny_transforms_emit_the_correct_local_hit_point() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let ancestor = owner.insert(Box::new(Mounted::new(
        RenderTransform::scale(1e-4, 1e-4).with_alignment(flui_painting::Alignment::TOP_LEFT),
    )) as BoxedRenderObject);
    let child = owner
        .insert_child_render_object::<BoxProtocol>(
            ancestor,
            Box::new(Mounted::new(
                RenderTransform::scale(1e-9, 1e-9)
                    .with_alignment(flui_painting::Alignment::TOP_LEFT),
            )),
        )
        .expect("nested transform inserted");
    let leaf = owner
        .insert_child_render_object(child, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("leaf inserted");
    let owner = laid_out(owner, ancestor);
    for _ in 0..2 {
        let path = inspect::hit_path_with_transforms(&owner, 5e-13, 5e-13);
        let (_, transform) = path
            .iter()
            .find(|(id, _)| *id == leaf)
            .expect("tiny transformed leaf is hittable");
        let local =
            inspect::localize_hit_point(transform.expect("recorded transform"), 5e-13, 5e-13)
                .expect("computed inverse remains usable");
        assert!(
            (local.dx - 5.0).abs() < 1e-12 && (local.dy - 5.0).abs() < 1e-12,
            "nested transforms must deliver local (5,5), got {local:?}"
        );
    }
}

#[derive(Debug)]
struct RefusalHitParent(Option<flui_foundation::geometry::Matrix4>);
impl flui_foundation::inspect::Inspect for RefusalHitParent {
    fn kind(&self) -> &'static str {
        "RefusalHitParent"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}
impl flui_rendering::traits::RenderBox for RefusalHitParent {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;
    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok({
            for index in 0..2 {
                ctx.layout_child(
                    index,
                    flui_rendering::constraints::BoxConstraints::tight(
                        flui_foundation::geometry::Size::new(40.0, 40.0),
                    ),
                )?;
                ctx.position_child(
                    index,
                    if index == 0 {
                        Offset::ZERO
                    } else {
                        Offset::new(5.0, 0.0)
                    },
                );
            }
            ctx.constraints()
                .constrain(flui_foundation::geometry::Size::new(100.0, 100.0))
        })
    }
    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}
    fn hit_test(
        &self,
        ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        let first = match self.0 {
            Some(matrix) => {
                ctx.with_transform(matrix, |ctx| ctx.hit_test_child_at_layout_offset(0))
            }
            None => ctx.hit_test_child_at_layout_offset(0),
        };
        first || ctx.hit_test_child_at_layout_offset(1)
    }
}

#[derive(Debug)]
struct RefusedHitLeaf {
    transform: Option<flui_foundation::geometry::Matrix4>,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl flui_foundation::inspect::Inspect for RefusedHitLeaf {
    fn kind(&self) -> &'static str {
        "RefusedHitLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}
impl flui_rendering::traits::RenderBox for RefusedHitLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;
    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok({
            ctx.constraints()
                .constrain(flui_foundation::geometry::Size::new(40.0, 40.0))
        })
    }
    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}
    fn hit_test_transform(
        &self,
        _size: flui_foundation::geometry::Size,
        _at: flui_layer::TrackTime,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        self.transform
    }
    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    }
}

fn assert_refused_transform_preserves_sibling(
    matrix: flui_foundation::geometry::Matrix4,
    context: bool,
) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root =
        owner.insert(Box::new(RefusalHitParent(context.then_some(matrix))) as BoxedRenderObject);
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let invalid = owner
        .insert_child_render_object(
            root,
            Box::new(RefusedHitLeaf {
                transform: (!context).then_some(matrix),
                calls: std::sync::Arc::clone(&calls),
            }),
        )
        .expect("refused candidate inserted");
    let healthy = owner
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("healthy sibling inserted");
    let owner = laid_out(owner, root);
    for _ in 0..2 {
        let path = inspect::hit_path_with_transforms(&owner, 10.0, 10.0);
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "inverse refusal must skip the descendant callback"
        );
        assert!(
            !path.iter().any(|(id, _)| *id == invalid),
            "refused subtree cannot publish a hit"
        );
        let (_, transform) = path
            .iter()
            .find(|(id, _)| *id == healthy)
            .expect("refusal cannot block the healthy sibling");
        assert_eq!(
            inspect::localize_hit_point(transform.expect("healthy transform"), 10.0, 10.0),
            Some(Offset::new(5.0, 10.0)),
            "sibling remains in its own coordinate space"
        );
    }
}

#[test]
pub(crate) fn singular_node_transform_refuses_before_hit_and_preserves_sibling() {
    assert_refused_transform_preserves_sibling(
        flui_foundation::geometry::Matrix4::scaling(0.0, 1.0, 1.0),
        false,
    );
}
#[test]
pub(crate) fn nonfinite_node_transform_refuses_before_hit_and_preserves_sibling() {
    assert_refused_transform_preserves_sibling(
        flui_foundation::geometry::Matrix4::scaling(f64::NAN, 1.0, 1.0),
        false,
    );
}
#[test]
pub(crate) fn singular_context_transform_refuses_before_hit_and_preserves_sibling() {
    assert_refused_transform_preserves_sibling(
        flui_foundation::geometry::Matrix4::scaling(0.0, 1.0, 1.0),
        true,
    );
}
#[test]
pub(crate) fn nonfinite_context_transform_refuses_before_hit_and_preserves_sibling() {
    assert_refused_transform_preserves_sibling(
        flui_foundation::geometry::Matrix4::scaling(f64::INFINITY, 1.0, 1.0),
        true,
    );
}

/// The hit revision names what a hit test reads (issue #3589): a frame that
/// changes nothing and a hit test itself leave it, and a repaint, the scene it
/// applies, a layout, a new root and a removed node each move it, so a resting
/// mouse is hit-tested again only after one of them.
///
/// Red-check: leave the slab's writes uncounted, and the removed node
/// keeps the revision; leave the root change uncounted, and the cleared
/// root keeps it; leave the paint pass or the applied scene uncounted, and
/// the repaint before its scene is applied, or the scene, keeps it.
/// ```diff
/// src/storage/tree.rs
///      fn slab_mut(&mut self) -> &mut NodeSlab {
/// -        self.revision += 1;
/// ```
/// ```diff
/// src/pipeline/owner/layout_inputs.rs
/// -            self.hit_records_revision += 1;
/// ```
/// ```diff
/// src/pipeline/owner/paint.rs
/// -            self.hit_records_revision += 1;
/// ```
/// ```diff
/// src/pipeline/owner/paint/records.rs
/// -        self.hit_records_revision += 1;
/// ```
#[test]
pub(crate) fn the_hit_revision_moves_only_with_what_a_hit_test_reads() {
    use flui_foundation::geometry::Size;
    use flui_layer::TrackTime;
    use flui_objects::RenderRepaintBoundary;
    use flui_rendering::constraints::BoxConstraints;
    use flui_rendering::testing::{box_node, tree};

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderPadding::all(5.0)))
                .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("leaf")),
        ),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("frame");
    let revision = |owner: &PipelineOwner| owner.hit_revision(TrackTime::REST);
    let settled = revision(&owner).expect("no track moves in this tree");

    let _ = scene.run_frame(&mut owner).expect("an idle frame");
    assert_eq!(
        revision(&owner),
        Some(settled),
        "a frame that changes nothing"
    );
    let leaf = registry.get("leaf").expect("labelled");
    assert_eq!(hits(&owner, 10.0, 10.0).first(), Some(&leaf));
    assert_eq!(revision(&owner), Some(settled), "a hit test only reads");

    // A repaint moves it once its pass commits, before its scene is applied, and again as the
    // scene is applied: a hit test reads the paint orders, then the records placed with it.
    owner.mark_needs_paint(leaf);
    let (painted, _) = scene.drive(&mut owner, |owner, writer| {
        owner.run_frame(writer).expect("a repaint");
        revision(owner).expect("settled")
    });
    assert_ne!(painted, settled, "a committed paint pass");
    let repainted = revision(&owner).expect("settled");
    assert_ne!(repainted, painted, "the scene a repaint applied");

    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(150.0, 150.0))));
    let _ = scene
        .run_frame(&mut owner)
        .expect("a frame laying out anew");
    let laid_out = revision(&owner).expect("settled");
    assert_ne!(laid_out, repainted, "a layout under new constraints");

    owner.remove_render_object(leaf);
    let removed = revision(&owner).expect("settled");
    assert_ne!(removed, laid_out, "a removed node, before any frame");

    owner.set_root_id(None);
    assert_ne!(revision(&owner), Some(removed), "a cleared root");
}

// ============================================================================
// A node that declares it stays in its size (ADR-0440)
// ============================================================================

/// A 40x40 leaf that declares it is hit only inside its size, then claims
/// every point its `hit_test` is asked about.
#[derive(Debug)]
struct ClaimsEverywhere;

impl flui_foundation::inspect::Inspect for ClaimsEverywhere {
    fn kind(&self) -> &'static str {
        "ClaimsEverywhere"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for ClaimsEverywhere {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(40.0, 40.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn hit_test(
        &self,
        _ctx: &mut flui_rendering::context::BoxHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        true
    }
}

/// A 40x40 leaf that declares it is hit only inside its size and still
/// scales its hit test, which reaches outside the size.
#[derive(Debug)]
struct DeclaresButTransforms;

impl flui_foundation::inspect::Inspect for DeclaresButTransforms {
    fn kind(&self) -> &'static str {
        "DeclaresButTransforms"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for DeclaresButTransforms {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(40.0, 40.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {}

    fn hit_test_transform(
        &self,
        _size: flui_foundation::geometry::Size,
        _at: flui_layer::TrackTime,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        Some(flui_foundation::geometry::Matrix4::scaling(0.5, 0.5, 1.0))
    }
}

/// The walk holds a node that declares `HIT_TEST_STAYS_IN_SIZE` to its size
/// before its `hit_test` is asked: a point outside the size is a miss even
/// when the node's `hit_test` would claim it, and a point inside is a hit. A
/// parent searching its children's rects counts on that.
///
/// Fails if the walk asks a declaring node's `hit_test` about a point
/// outside its size, or rejects one inside it.
#[test]
pub(crate) fn a_node_that_stays_in_its_size_is_not_hit_outside_it() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let leaf = owner.insert(Box::new(ClaimsEverywhere) as BoxedRenderObject);
    let owner = laid_out(owner, leaf);

    assert_eq!(hits(&owner, 10.0, 10.0), vec![leaf], "inside its size");
    for (x, y) in [
        (40.0, 10.0),
        (10.0, 40.0),
        (-0.5, 10.0),
        (10.0, -0.5),
        (100.0, 100.0),
    ] {
        assert!(
            hits(&owner, x, y).is_empty(),
            "({x},{y}) is outside the 40x40 size"
        );
    }
}

/// A node that declares `HIT_TEST_STAYS_IN_SIZE` and has a hit-test
/// transform breaks the declaration, and a debug build says so at the walk.
/// A release build leaves it to the walk's size gate.
///
/// Fails if a debug build lets the contradiction through silently.
#[test]
pub(crate) fn a_declaring_node_with_a_hit_transform_is_a_debug_assertion() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let leaf = owner.insert(Box::new(DeclaresButTransforms) as BoxedRenderObject);
    let owner = laid_out(owner, leaf);

    let (path, panic) = contained_hit_path(&owner, 10.0, 10.0);
    if cfg!(debug_assertions) {
        let message = panic.expect("a debug build asserts against the contradiction");
        assert!(
            message.contains("HIT_TEST_STAYS_IN_SIZE"),
            "unexpected panic: {message}"
        );
        assert!(path.is_empty(), "the failed node is a miss");
    } else {
        assert_eq!(panic, None, "a release build does not assert");
        assert_eq!(path.len(), 1, "the leaf is hit inside its size");
    }
}
