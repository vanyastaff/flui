//! `PipelineOwner::presented_placement` answers one node by the walk
//! `presented_nodes` makes: the same gates, transform and clip.

use std::rc::Rc;

use flui_animation::ConstantAnimation;
use flui_foundation::geometry::{EdgeInsets, Offset, Point, Rect, Size};
use flui_layer::{MotionTrack, Spring, SpringTrack, TrackTime};
use flui_objects::{
    RenderAnimatedTransform, RenderClipRect, RenderColoredBox, RenderFlex, RenderFollowerLayer,
    RenderLeaderLayer, RenderOffstage, RenderPadding, RenderRepaintBoundary,
    RenderSizedOverflowBox, RenderSliverToBoxAdapter, RenderViewport, Shifting,
};
use flui_painting::paint::Clip;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    constraints::{AxisDirection, BoxConstraints},
    pipeline::PipelineOwner,
    testing::{SceneHost, TreeNode, box_node, sliver_node, tree},
    view::ScrollPosition,
};

fn laid_out_and_painted(root: TreeNode) -> (PipelineOwner, tree::RenderLabelRegistry) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, registry) = tree::mount(&mut owner, root);
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let mut scene = SceneHost::new();
    let result = scene.run_frame(&mut owner);
    result.expect("frame").expect("the frame produces a patch");
    (owner, registry)
}

fn close(a: Rect, b: Rect) -> bool {
    [
        (a.left(), b.left()),
        (a.top(), b.top()),
        (a.right(), b.right()),
        (a.bottom(), b.bottom()),
    ]
    .iter()
    .all(|(x, y)| (x - y).abs() < 1e-9)
}

/// For every node of each scene: a node `presented_nodes` reports has a
/// placement whose transform maps its box onto the reported rectangle and
/// whose clip leaves the reported visible part; a node it does not report
/// (offstage, left out of its parent's paint) has none. The scenes cover a
/// clip cutting an overflowing child, a follower placed against its leader,
/// a follower whose leader is not shown, an offstage subtree and a viewport cutting a sliver scrolled
/// partly out.
///
/// Fails with the placement walk not asking the parent's last paint order
/// (the offstage child gets a placement); the gate and the parent-to-child
/// step are the ones `presented_nodes` applies, so a change to either moves
/// both walks and is held by the presented walk's own tests.
#[test]
fn a_nodes_placement_agrees_with_what_the_presented_walk_reports() {
    let link = flui_layer::LayerLink::new();
    let scenes: [(&str, TreeNode, &[&str]); 5] = [
        (
            "a clip cuts its overflowing child",
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderFlex::row())).child(
                    box_node(Mounted::new(RenderPadding::new(EdgeInsets::only_left(
                        20.0,
                    ))))
                    .child(
                        box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge))).child(
                            box_node(Mounted::new(RenderSizedOverflowBox::centered(50.0, 50.0)))
                                .child(box_node(RenderColoredBox::red(120.0, 120.0)).label("cut")),
                        ),
                    ),
                ),
            ),
            &["cut"],
        ),
        (
            "a follower placed against its leader",
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderFlex::row()))
                    .child(
                        box_node(Mounted::new(RenderLeaderLayer::new(link)))
                            .child(box_node(RenderColoredBox::red(40.0, 40.0))),
                    )
                    .child(
                        box_node(Mounted::new(RenderRepaintBoundary)).child(
                            box_node(Mounted::new(
                                RenderFollowerLayer::new(link).with_offset(Offset::new(30.0, 10.0)),
                            ))
                            .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("follower")),
                        ),
                    ),
            ),
            &["follower"],
        ),
        (
            "a follower whose leader is not shown",
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderFlex::row()))
                    .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("shown"))
                    .child(
                        box_node(Mounted::new(
                            RenderFollowerLayer::new(flui_layer::LayerLink::new())
                                .with_show_when_unlinked(false),
                        ))
                        .child(box_node(RenderColoredBox::red(30.0, 30.0)).label("hidden")),
                    ),
            ),
            &["shown"],
        ),
        (
            "an offstage subtree",
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(Mounted::new(RenderFlex::row()))
                    .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("shown"))
                    .child(
                        box_node(Mounted::new(RenderOffstage::new(true)))
                            .child(box_node(RenderColoredBox::red(30.0, 30.0)).label("hidden")),
                    ),
            ),
            &["shown"],
        ),
        (
            "a viewport cuts a sliver scrolled partly out",
            box_node(Mounted::new(RenderRepaintBoundary)).child(
                box_node(RenderViewport::with_offset(
                    AxisDirection::TopToBottom,
                    AxisDirection::LeftToRight,
                    ScrollPosition::fixed(30.0),
                ))
                .child(
                    sliver_node(RenderSliverToBoxAdapter::new())
                        .child(box_node(RenderColoredBox::red(200.0, 100.0)).label("first")),
                )
                .child(
                    sliver_node(RenderSliverToBoxAdapter::new())
                        .child(box_node(RenderColoredBox::red(200.0, 100.0)).label("second")),
                ),
            ),
            &["first", "second"],
        ),
    ];
    for (case, root, shown) in scenes {
        let (owner, registry) = laid_out_and_painted(root);
        let presented = owner.presented_nodes(flui_layer::TrackTime::REST);
        for label in shown {
            let id = registry.get(label).expect("labelled");
            assert!(
                presented.iter().any(|node| node.id == id),
                "{case}: precondition, {label} is presented"
            );
        }
        for (id, node) in owner.render_tree().iter() {
            let placement = owner.presented_placement(id);
            let Some(reported) = presented.iter().find(|reported| reported.id == id) else {
                assert_eq!(
                    placement, None,
                    "{case}: a node not presented has no placement"
                );
                continue;
            };
            let placement = placement.unwrap_or_else(|| panic!("{case}: {id:?} has a placement"));
            let size = node.laid_out_size().expect("a presented node is laid out");
            let drawn = placement
                .transform
                .transform_rect(&Rect::from_origin_size(Point::ZERO, size));
            assert!(
                close(drawn, reported.rect),
                "{case}: {} drawn at {drawn:?}, reported at {:?}",
                reported.name,
                reported.rect
            );
            let visible = placement
                .clip
                .intersect(&reported.rect)
                .filter(|kept| !kept.is_empty());
            assert_eq!(
                visible.is_some(),
                reported.visible.is_some(),
                "{case}: {} is shown",
                reported.name
            );
            if let (Some(visible), Some(expected)) = (visible, reported.visible) {
                assert!(
                    close(visible, expected),
                    "{case}: {} shows {visible:?}, reported {expected:?}",
                    reported.name
                );
            }
        }
        if let Some(hidden) = registry.get("hidden") {
            assert_eq!(owner.presented_placement(hidden), None, "{case}: hidden");
        }
    }
}

/// The matrix `transform_to` gives from a box under a follower into the root maps the box onto
/// the rectangle it is presented at, which the follower's leader sets and the layout does not:
/// the follower is laid out beside its leader at x = 40 and drawn at the leader's origin moved
/// by its offset, (30, 10).
///
/// Fails if `transform_to` stops at the paint transforms of the path, which place a follower's
/// subtree where it was laid out: a tap aimed by it, a menu anchored by it and a focus rectangle
/// read by it then stand apart from what is drawn and hit.
#[test]
fn a_box_under_a_follower_maps_into_the_root_where_it_is_presented() {
    let link = flui_layer::LayerLink::new();
    let (owner, registry) = laid_out_and_painted(
        box_node(Mounted::new(RenderRepaintBoundary))
            .label("root")
            .child(
                box_node(Mounted::new(RenderFlex::row()))
                    .child(
                        box_node(Mounted::new(RenderLeaderLayer::new(link)))
                            .child(box_node(RenderColoredBox::red(40.0, 40.0))),
                    )
                    .child(
                        box_node(Mounted::new(RenderRepaintBoundary)).child(
                            box_node(Mounted::new(
                                RenderFollowerLayer::new(link).with_offset(Offset::new(30.0, 10.0)),
                            ))
                            .child(box_node(RenderColoredBox::red(20.0, 20.0)).label("follower")),
                        ),
                    ),
            ),
    );
    let root = registry.get("root").expect("labelled");
    let follower = registry.get("follower").expect("labelled");
    let presented = owner
        .presented_nodes(flui_layer::TrackTime::REST)
        .into_iter()
        .find(|node| node.id == follower)
        .expect("the follower's child is presented")
        .rect;
    assert!(
        close(
            presented,
            Rect::from_origin_size(Point::new(30.0, 10.0), Size::new(20.0, 20.0))
        ),
        "precondition: presented against the leader, at {presented:?}"
    );
    let mapped = owner
        .transform_to(follower, root)
        .expect("the root is an ancestor, and the path is laid out")
        .transform_rect(&Rect::from_origin_size(Point::ZERO, Size::new(20.0, 20.0)));
    assert!(
        close(mapped, presented),
        "mapped to {mapped:?}, presented at {presented:?}"
    );
}

/// A node whose transform follows a track is where the track comes to rest, as its child is.
///
/// Fails when the node's own transform leaves the track out: its box stays where the track begins
/// and its child is reported 30 px beside it.
#[test]
fn a_tracked_node_is_presented_where_its_child_is() {
    let start = TrackTime::from_nanos(2_000_000_000);
    let spring = Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring");
    let axis = |to: f64| {
        MotionTrack::from(SpringTrack::try_new(spring, start, 0.0, to, 0.25).expect("an axis"))
    };
    let slid =
        RenderAnimatedTransform::<Shifting>::new(Rc::new(ConstantAnimation::new(Offset::ZERO)))
            .with_track(Some((axis(30.0), axis(0.0))));
    let (owner, labels) = laid_out_and_painted(
        box_node(Mounted::new(slid))
            .label("slid")
            .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
    );
    let nodes = owner.presented_nodes(flui_layer::TrackTime::REST);
    let left = |label: &str| {
        let id = labels.get(label).expect("a labelled node");
        let node = nodes.iter().find(|node| node.id == id);
        node.expect("the window shows it").rect.left()
    };
    assert_eq!((left("slid"), left("child")), (30.0, 30.0));
}
