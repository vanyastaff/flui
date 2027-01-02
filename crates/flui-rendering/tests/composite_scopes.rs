//! What a paint makes of a group's composite (ADR-0447 §3, §6): which scopes and effects reach the
//! scene as a layer, at what opacity a child in one is presented, and which rows a clip may leave out.
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window that clips its children, over 20 px rows it puts
//! `pitch` apart.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Rect};
use flui_layer::{GroupComposite, Layer, LayerLink};
use flui_objects::{
    RenderFollowerLayer, RenderInputRegion, RenderLeaderLayer, RenderRepaintBoundary,
};
use flui_painting::paint::{BlendMode, Clip};
use flui_rendering::{
    input_regions::InputRegionKind,
    layout::Mounted,
    testing::{TreeNode, box_node},
    traits::{PaintEffects, PaintOpacity},
};

use crate::measured_children::{drawn, restate, stating};
use crate::paint_reach::{Stage, Strips, Window, far, layers_of};

fn in_mode(alpha: f64, mode: BlendMode) -> PaintOpacity {
    PaintOpacity::new(alpha).with_blend(mode)
}

fn stated(group: PaintOpacity) -> PaintEffects {
    PaintEffects::NONE.with_opacity(group)
}

/// The composites of the opacity layers of the next frame, in paint order.
fn composites(stage: &mut Stage) -> Vec<GroupComposite> {
    let tree = stage.tree();
    let composite = |layer: &Layer| match layer {
        Layer::Opacity(layer) => Some(layer.composite()),
        _ => None,
    };
    tree.iter()
        .filter_map(|(_, node)| composite(node.layer()))
        .collect()
}

/// A window over one node that paints its strip in a scope of `group`.
fn scoped(group: PaintOpacity) -> Stage {
    let mut strips = Strips::default();
    let row = drawn(move |ctx| ctx.with_opacity(group, |ctx| ctx.paint_child(0)));
    let root = box_node(Window::new())
        .label("window")
        .child(row.child(strips.next()));
    Stage::of(root, strips)
}

/// A scope is skipped for the identity alone, not for an alpha of 1.
#[test]
fn with_opacity_records_an_isolated_scope() {
    let full = PaintOpacity::new(1.0);
    assert_eq!(composites(&mut scoped(full)), []);
    assert_eq!(
        composites(&mut scoped(full.isolated())),
        [GroupComposite::IDENTITY.isolated()]
    );
}

#[test]
fn with_opacity_records_a_dst_in_scope_at_full_alpha() {
    assert_eq!(
        composites(&mut scoped(in_mode(1.0, BlendMode::DstIn))),
        [GroupComposite::new(1.0, BlendMode::DstIn)]
    );
}

/// A node's own group reaches the layer whole, the mode and the isolation included.
#[test]
fn a_nodes_group_reaches_its_layer_with_its_mode_and_isolation() {
    let group = in_mode(0.5, BlendMode::Multiply).isolated();
    let mut strips = Strips::default();
    let root = stating(stated(group)).label("window").child(strips.next());
    assert_eq!(
        composites(&mut Stage::of(root, strips)),
        [group.composite()]
    );
}

/// Nothing of a child drawn to erase is seen, so it is presented at an opacity of 0, as a scope and as
/// an effect of a node.
#[test]
fn a_child_drawn_in_a_dst_in_scope_is_presented_at_zero() {
    let opacity = |stage: &mut Stage| {
        let _ = stage.tree();
        let presented = stage.owner.presented_nodes(flui_layer::TrackTime::REST);
        presented
            .iter()
            .find(|node| node.id == stage.strips[0])
            .map(|node| node.opacity)
    };
    for (group, seen) in [
        (in_mode(1.0, BlendMode::DstIn), 0.0),
        (in_mode(0.5, BlendMode::DstOut), 0.0),
        (in_mode(0.5, BlendMode::Multiply), 0.5),
    ] {
        assert_eq!(
            opacity(&mut scoped(group)),
            Some(seen),
            "a scope of {group:?}"
        );
        let mut strips = Strips::default();
        let root = stating(stated(group)).label("window").child(strips.next());
        let mut stage = Stage::of(root, strips);
        assert_eq!(opacity(&mut stage), Some(seen), "a node of {group:?}");
    }
}

/// A child its parent paints twice counts once, at its last paint: it is presented once, at the
/// opacity it has there, reports its input region once, after the sibling it lies over, and counts as
/// painted after that sibling.
///
/// Fails against walks that take a step for each paint of a child.
#[test]
fn a_child_painted_twice_reports_its_regions_once() {
    let exclusion = InputRegionKind::SystemGestureExclusion;
    let region = || box_node(Mounted::new(RenderInputRegion::new(exclusion)));
    let mut strips = Strips::default();
    let row = drawn(|ctx| {
        ctx.paint_child(0);
        ctx.paint_child(1);
        ctx.with_opacity(PaintOpacity::new(0.5), |ctx| ctx.paint_child(0));
    })
    .child(region().child(strips.next()))
    .child(region().child(strips.next()));
    let root = box_node(Window::new()).label("window").child(row);
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();

    let [first, second] = stage.strips[..] else {
        panic!("the stage has two strips");
    };
    let presented: Vec<_> = stage
        .owner
        .presented_nodes(flui_layer::TrackTime::REST)
        .iter()
        .filter(|node| stage.strips.contains(&node.id))
        .map(|node| (node.id, node.opacity))
        .collect();
    assert_eq!(presented, [(second, 1.0), (first, 0.5)]);
    assert_eq!(stage.owner.input_regions().len(), 2, "one region a child");
    assert!(stage.owner.painted_before(second, first));
    assert!(!stage.owner.painted_before(first, second));
}

/// Where a row paints its repaint boundary, first to last: how far down, and in a group of which
/// opacity.
type Places = Rc<RefCell<Vec<(f64, f64)>>>;

/// An opacity that says of a place that its group erases what is under it.
const ERASES: f64 = -1.0;

/// A window over one row that paints its first child, a repaint boundary over strip 0, at each of
/// `places` with its second, strip 1 in a group of its own, over them at 40 down; then a leader there, and a follower of it.
fn boundary_at(places: &Places) -> Stage {
    let mut strips = Strips::default();
    let boundary = box_node(Mounted::new(RenderRepaintBoundary)).child(strips.next());
    let faded = stating(stated(PaintOpacity::new(0.5))).label("faded");
    let places = Rc::clone(places);
    let link = LayerLink::new();
    let leader = box_node(Mounted::new(RenderLeaderLayer::new(link)));
    let follower = box_node(Mounted::new(RenderFollowerLayer::new(link)));
    let row = drawn(move |ctx| {
        for &(down, opacity) in &*places.borrow() {
            let group = if opacity == ERASES {
                in_mode(1.0, BlendMode::DstOut)
            } else {
                PaintOpacity::new(opacity)
            };
            ctx.with_opacity(group, |ctx| {
                ctx.paint_child_at(0, Offset::new(0.0, down));
            });
        }
        ctx.paint_child_at(1, Offset::new(0.0, 40.0));
        ctx.paint_child_at(2, Offset::new(0.0, 40.0));
        ctx.paint_child(3);
    });
    let row = row
        .label("row")
        .child(boundary)
        .child(faded.child(strips.next()))
        .child(leader.child(strips.next()))
        .child(follower.child(strips.next()));
    // A boundary of its own, so that a layer update has a content to patch.
    let row = box_node(Mounted::new(RenderRepaintBoundary)).child(row);
    Stage::of(box_node(Window::new()).label("window").child(row), strips)
}

/// A repaint boundary painted at several places of one content stands at the last, or at the last
/// that shows where a later one is in a group at an opacity of 0, as the scene has one node for it:
/// the frame is applied, and a retained one is a fresh one's, which repaints and layer updates after
/// it stay.
///
/// Red-check: let every slot stay in the content.
/// ```diff
/// src/pipeline/owner/paint/composer.rs
/// -        self.builder.remove_slots(gone);
/// +        let _ = gone;
/// ```
///
/// Red-check: leave the boundary where an earlier paint of the pass placed it when the last place is
/// the one of the frame before.
/// ```diff
/// src/pipeline/owner/paint.rs
/// -        let before =
/// -            committed.filter(|record| record.node == node && slot_outcome == SlotOutcome::Once);
/// +        let before = committed.filter(|record| record.node == node);
/// ```
///
/// Red-check: count what a layer update changes from where it stood before the slot went.
/// ```diff
/// src/pipeline/owner/paint/composer.rs
///          for at in (self.effect_slots.iter_mut()).flat_map(|(_, slots)| &mut slots.indices) {
/// -            *at = at.moved_up_past(gone);
/// +            let _ = (&at, gone);
/// ```
///
/// Red-check: look a follower up where it stood before the slot went.
/// ```diff
/// src/pipeline/owner/paint/composer.rs
///          for (_, at, _) in &mut self.followers {
/// -            *at = at.moved_up_past(gone);
/// +            let _ = (&at, gone);
/// ```
///
/// Red-check: take a group that erases for one that shows what is in it.
/// ```diff
/// /crates/flui-layer/src/scene/content.rs
/// -                && opacity.composite().shown_alpha() == 0.0
/// +                && opacity.alpha() == 0.0
/// ```
#[test]
fn a_boundary_painted_twice_stands_at_its_last_place_that_shows() {
    let places = Places::default();
    let mut retained: Option<Stage> = None;
    for (painted, stands) in [
        (vec![(0.0, 1.0), (30.0, 1.0)], 30.0),
        (vec![(0.0, 1.0), (30.0, 1.0)], 30.0),
        (vec![(30.0, 1.0), (0.0, 1.0)], 0.0),
        (vec![(5.0, 1.0)], 5.0),
        (vec![(0.0, 1.0), (30.0, 1.0), (10.0, 1.0)], 10.0),
        (vec![(20.0, 1.0), (30.0, 0.0)], 20.0),
        (vec![(20.0, 1.0), (30.0, 0.0), (10.0, 0.5)], 10.0),
        (vec![(20.0, 0.0), (30.0, 0.0)], 30.0),
        (vec![(20.0, 1.0), (30.0, ERASES)], 20.0),
    ] {
        *places.borrow_mut() = painted.clone();
        let mut fresh = boundary_at(&places);
        let _ = fresh.tree();
        let stage = match &mut retained {
            Some(stage) => {
                let row = stage.labels.get("row").expect("labelled");
                stage.owner.mark_needs_paint(row);
                stage
            }
            None => retained.insert(boundary_at(&places)),
        };
        let _ = stage.tree();
        let strip = Rect::from_ltrb(0.0, stands, 100.0, stands + 20.0);
        assert_eq!(stage.drawn(), fresh.drawn(), "{painted:?}");
        let there = stage.drawn().into_iter().filter(|rect| rect.top() != 40.0);
        assert_eq!(there.collect::<Vec<_>>(), [strip], "{painted:?}");
        let followed = stage.owner.presented_placement(stage.strips[3]);
        let followed = followed.map(|placed| placed.transform.transform_point(0.0, 0.0));
        assert_eq!(followed, Some((0.0, 40.0)), "{painted:?}: the follower");

        for alpha in [0.25, 0.5] {
            let faded = stage.labels.get("faded").expect("labelled");
            restate(stage, faded, stated(PaintOpacity::new(alpha)));
            let before = stage.owner.counters();
            let seen = composites(stage);
            let walked = stage.owner.counters().since(before).nodes_painted;
            assert_eq!(
                walked, 0,
                "{painted:?}: the group's layer is updated where it stands"
            );
            let own = GroupComposite::new(alpha, BlendMode::SrcOver);
            let count = seen.iter().filter(|&&group| group == own).count();
            let scopes = painted.iter().filter(|&&(_, scope)| scope == alpha).count();
            assert_eq!(count, 1 + scopes, "{painted:?}: {seen:?}");
        }
    }
}

/// A first strip in view and `row` far under it.
fn over_a_far_row(row: impl FnOnce(&mut Strips) -> TreeNode) -> Stage {
    let mut strips = Strips::default();
    let root = box_node(far()).label("window").child(strips.next());
    let row = row(&mut strips);
    Stage::of(root.child(row), strips)
}

/// A group whose mode changes the page where the group is empty shows wherever its clip does, however
/// far its ink is: its row stays in the content. One whose mode keeps the page is left out.
#[test]
fn a_child_with_a_destructive_composite_is_never_left_out() {
    for (mode, kept) in [
        (BlendMode::DstIn, 1),
        (BlendMode::Clear, 1),
        (BlendMode::Src, 1),
        (BlendMode::Multiply, 0),
        (BlendMode::DstOut, 0),
    ] {
        for alpha in [1.0, 0.0] {
            let group = in_mode(alpha, mode).isolated();
            if group.composite().is_hidden() {
                continue;
            }
            let mut own = over_a_far_row(|strips| stating(stated(group)).child(strips.next()));
            assert_eq!(layers_of(&own.tree(), "Opacity"), kept, "{mode:?}, {alpha}");
            let mut scope = over_a_far_row(|strips| {
                drawn(move |ctx| ctx.with_opacity(group, |ctx| ctx.paint_child(0)))
                    .child(strips.next())
            });
            assert_eq!(
                layers_of(&scope.tree(), "Opacity"),
                kept,
                "a scope, {mode:?}, {alpha}"
            );
        }
    }
}

/// With nothing in it such a group still erases what is under it.
#[test]
fn an_empty_erasing_group_stays_in_the_content() {
    for (mode, kept) in [(BlendMode::DstIn, 1), (BlendMode::SrcOver, 0)] {
        let group = in_mode(0.5, mode);
        let mut stage = over_a_far_row(|_| stating(stated(group)).child(drawn(|_| {})));
        assert_eq!(layers_of(&stage.tree(), "Opacity"), kept, "{mode:?}");
        let mut stage = over_a_far_row(|_| drawn(move |ctx| ctx.with_opacity(group, |_| {})));
        assert_eq!(
            layers_of(&stage.tree(), "Opacity"),
            kept,
            "a scope, {mode:?}"
        );
    }
}

/// A mode that comes to change the page past the group, or stops, is a paint: the scene after it is a
/// first paint's.
#[test]
fn a_mode_that_starts_reaching_past_its_content_repaints() {
    let mount = |mode: BlendMode| {
        over_a_far_row(|strips| {
            stating(stated(in_mode(0.5, mode)))
                .label("group")
                .child(strips.next())
        })
    };
    let scene = |stage: &mut Stage| (composites(stage), stage.drawn());
    let first = [BlendMode::Multiply, BlendMode::DstIn].map(|mode| scene(&mut mount(mode)));
    assert_eq!(
        [first[0].0.len(), first[1].0.len()],
        [0, 1],
        "premise: the group that erases shows"
    );
    let mut stage = mount(BlendMode::Multiply);
    assert_eq!(scene(&mut stage), first[0]);
    let node = stage.labels.get("group").expect("the group is labelled");
    for (mode, first) in [
        (BlendMode::DstIn, &first[1]),
        (BlendMode::Multiply, &first[0]),
        (BlendMode::DstIn, &first[1]),
    ] {
        restate(&mut stage, node, stated(in_mode(0.5, mode)));
        assert_eq!(&scene(&mut stage), first, "{mode:?}");
    }
}

/// A clip that nothing was drawn in, one around another included, is no layer; one that something was
/// drawn in is.
#[test]
fn an_empty_clip_is_no_layer() {
    let clips = |draws: bool| {
        let mut strips = Strips::default();
        let row = drawn(move |ctx| {
            let cut = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
            ctx.with_clip_rect(cut, Clip::HardEdge, |ctx| {
                ctx.with_clip_rect(cut, Clip::HardEdge, |ctx| {
                    if draws {
                        ctx.paint_child(0);
                    }
                });
            });
        });
        let root = box_node(Window::new())
            .label("window")
            .child(row.child(strips.next()));
        let mut stage = Stage::of(root, strips);
        let tree = stage.tree();
        tree.iter()
            .filter(|(_, node)| matches!(node.layer(), Layer::ClipRect(_)))
            .count()
    };
    assert_eq!(
        (clips(false), clips(true)),
        (1, 3),
        "one of each is the window's"
    );
}
