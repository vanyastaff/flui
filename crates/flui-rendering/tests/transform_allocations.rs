//! Process-isolated allocator witness for warm committed transform queries
//! and hit tests.

use std::hint::black_box;

use flui_foundation::geometry::Size;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_objects::{RenderColoredBox, RenderOpacity, RenderPadding};
use flui_rendering::{constraints::BoxConstraints, pipeline::PipelineOwner, testing::SceneHost};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn committed_transform_queries_reuse_ancestry_storage() {
    for depth in [1, 12, 100] {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(RenderPadding::all(1.0)));
        let mut parent = root;
        for _ in 1..depth {
            parent = owner
                .insert_child_render_object(parent, Box::new(RenderPadding::all(1.0)))
                .expect("padding attaches");
        }
        let leaf = owner
            .insert_child_render_object(parent, Box::new(RenderColoredBox::red(40.0, 40.0)))
            .expect("leaf attaches");
        assert_eq!(
            owner.transform_to(leaf, root),
            None,
            "a query cannot invent a committed size"
        );
        owner.set_root_constraints(Some(BoxConstraints::loose(Size::new(1024.0, 1024.0))));
        owner
            .layout_pass()
            .run_layout()
            .expect("deep tree lays out");
        let transform = owner.transform_to(leaf, root).expect("committed ancestry");
        assert_eq!(
            transform.transform_point(3.0, 5.0),
            (3.0 + f64::from(depth), 5.0 + f64::from(depth))
        );
        // Storage serves a query made through any phase's pass, as input
        // queries do between frames; no fresh owner or test-only seam.
        let owner = owner
            .layout_pass()
            .into_compositing()
            .into_paint()
            .into_semantics();
        let before = HeapCounts::now().allocations;
        for _ in 0..32 {
            black_box(owner.transform_to(black_box(leaf), black_box(root)));
            black_box(owner.transform_to(black_box(root), black_box(leaf)));
        }
        let requests = HeapCounts::now().allocations - before;
        assert_eq!(
            requests, 0,
            "warm transform queries allocate at depth {depth}"
        );
    }
}

/// Places child `i` at `(i * 50, 0)`.
#[derive(Debug)]
struct RowFlowDelegate;

impl flui_rendering::delegates::FlowDelegate for RowFlowDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut flui_rendering::delegates::FlowPaintingContext<'_, '_>) {
        for index in 0..context.child_count() {
            context.paint_child(
                index,
                flui_foundation::geometry::Matrix4::translation(index as f64 * 50.0, 0.0, 0.0),
            );
        }
    }

    fn should_relayout(&self, _old: &dyn flui_rendering::delegates::FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old: &dyn flui_rendering::delegates::FlowDelegate) -> bool {
        false
    }
}

/// A pointer moving over a painted tree hit-tests it without allocating: the
/// walk borrows each node's children, a flow reads what it painted, and a
/// result cleared between moves keeps its storage — through a flow, a
/// padding, a transform and a row of boxes.
#[test]
fn warm_hit_tests_reuse_their_result_storage() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::PointerKind;
    use flui_interaction::pointer::HitTestResult;
    use flui_objects::{RenderFlex, RenderFlow, RenderTransform};

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root =
        owner.set_root_render_object(Box::new(RenderFlow::new(std::rc::Rc::new(RowFlowDelegate))));
    owner
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(40.0, 40.0)))
        .expect("first flow child attaches");
    let padding = owner
        .insert_child_render_object(root, Box::new(RenderPadding::all(1.0)))
        .expect("padding attaches");
    let transform = owner
        .insert_child_render_object(
            padding,
            Box::new(
                RenderTransform::scale(2.0, 2.0).with_alignment(flui_painting::Alignment::TOP_LEFT),
            ),
        )
        .expect("transform attaches");
    let row = owner
        .insert_child_render_object(transform, Box::new(RenderFlex::row()))
        .expect("row attaches");
    let mut leaf = None;
    for _ in 0..4 {
        leaf = Some(
            owner
                .insert_child_render_object(row, Box::new(RenderColoredBox::red(10.0, 10.0)))
                .expect("row child attaches"),
        );
    }
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(400.0, 400.0))));
    let mut scene = SceneHost::new();
    let frame = scene.run_frame(&mut owner);
    frame.expect("the tree paints");

    // The last row box, scaled 2x from the padding's corner at (51, 1).
    let position = Offset::new(51.0 + 2.0 * 35.0, 1.0 + 2.0 * 5.0);
    let mut result = HitTestResult::new();
    assert!(owner.hit_test(position, PointerKind::Mouse, &mut result));
    assert_eq!(
        result.path().first().map(|entry| entry.target),
        leaf,
        "the position is over the last row box"
    );

    let before = HeapCounts::now().allocations;
    for _ in 0..32 {
        black_box(HitTestResult::new());
        result.clear();
        black_box(owner.hit_test(black_box(position), PointerKind::Mouse, &mut result));
    }
    let requests = HeapCounts::now().allocations - before;
    assert_eq!(requests, 0, "warm hit tests allocate");
}

/// Removing a subtree reuses the id lists and the node buffer the last removal
/// grew: an item scrolled off a list, removed frame after frame, asks the heap
/// for nothing once its first removal has sized them.
#[test]
fn a_warm_subtree_removal_allocates_nothing() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.set_root_render_object(Box::new(RenderPadding::all(1.0)));
    let mut removals = Vec::new();
    for _ in 0..3 {
        let item = owner
            .insert_child_render_object(root, Box::new(RenderPadding::all(2.0)))
            .expect("item attaches");
        let mut parent = item;
        for _ in 0..6 {
            parent = owner
                .insert_child_render_object(parent, Box::new(RenderPadding::all(1.0)))
                .expect("padding attaches");
        }
        owner
            .insert_child_render_object(parent, Box::new(RenderColoredBox::red(4.0, 4.0)))
            .expect("leaf attaches");

        let before = HeapCounts::now().allocations;
        let removed = owner.remove_render_object(black_box(item));
        removals.push((removed, HeapCounts::now().allocations - before));
    }
    assert!(
        removals.iter().all(|&(removed, _)| removed == 8),
        "{removals:?}"
    );
    assert_eq!(
        removals.last().map(|&(_, allocations)| allocations),
        Some(0),
        "a warm removal allocated: {removals:?}"
    );
}

/// Checking live leader watches on an applied scene reuses its scratch buffer and adds no heap
/// allocation to those of an identical scene with no watches: neither where the frame changes
/// nothing over their leaders, nor where it changes an effect over them and each is read again
/// to stand where it did.
#[test]
fn a_warm_leader_watch_check_allocates_nothing() {
    use flui_layer::LayerLink;
    use flui_objects::{RenderFlex, RenderLeaderLayer, RenderSizedBox};
    use flui_rendering::pipeline::PipelineCell;
    use flui_rendering::testing::{box_node, tree, update_render_object};
    use flui_scheduler::{OwnerFrame, UpdateScheduler};

    // What four warm frames that fade the box labelled `faded` ask of the heap, and how many
    // leaders they read.
    let measure = |watch_count: usize, faded: &str| -> (u64, u64) {
        let link = LayerLink::new();
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(RenderFlex::row())
                .child(
                    box_node(RenderOpacity::new(0.5))
                        .label("over the leader")
                        .child(
                            box_node(RenderLeaderLayer::new(link))
                                .child(box_node(RenderSizedBox::fixed(10.0, 10.0))),
                        ),
                )
                .child(
                    box_node(RenderOpacity::new(0.5))
                        .label("beside it")
                        .child(box_node(RenderColoredBox::red(10.0, 10.0))),
                ),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));

        let faded = registry.get(faded).expect("labelled");
        let cell = PipelineCell::new(owner);
        let mut host = SceneHost::new();
        let scheduler = UpdateScheduler::new();
        let frame = OwnerFrame::try_new(&scheduler).expect("owner frame");
        let _watches: Vec<_> = (0..watch_count)
            .map(|_| cell.watch_leader(link, frame.post_frame_handle()))
            .collect();
        let mut fade = |alpha: f64| {
            cell.with_mut(|owner| {
                update_render_object::<RenderOpacity>(owner, faded, |op| op.set_opacity(alpha));
            });
            host.run_cell_frame(&cell).expect("the frame runs");
        };

        // Warm up layout, paint, scene spares, and the watch pass scratch buffer.
        for alpha in [0.5, 0.4, 0.6, 0.3] {
            fade(alpha);
        }
        let read = || cell.with(|owner| owner.probes().leaders_read);
        let (read_before, before) = (read(), HeapCounts::now().allocations);
        for alpha in [0.25, 0.75, 0.25, 0.75] {
            fade(alpha);
        }
        (HeapCounts::now().allocations - before, read() - read_before)
    };

    for (faded, reads) in [("beside it", 0), ("over the leader", 4 * 16)] {
        let (without_watches, _) = measure(0, faded);
        assert_eq!(
            measure(16, faded),
            (without_watches, reads),
            "allocations and leaders read of four frames that fade the box {faded}, with 16 watches"
        );
    }
}

/// The first frame after a watch ended lets go of what was kept to tell where its leader
/// stands, with no watch made since.
#[test]
fn a_frame_lets_go_of_the_leaders_nobody_watches() {
    use flui_layer::LayerLink;
    use flui_objects::{RenderFlex, RenderLeaderLayer, RenderRepaintBoundary, RenderSizedBox};
    use flui_rendering::pipeline::PipelineCell;
    use flui_rendering::testing::{box_node, tree, update_render_object};
    use flui_scheduler::{OwnerFrame, UpdateScheduler};

    const LEADERS: usize = 32;
    let links: Vec<LayerLink> = (0..LEADERS).map(|_| LayerLink::new()).collect();
    // The bytes a frame that fades a box beside the leaders leaves on the heap.
    let frame_after = |own_boundaries: bool, watches_end: bool| {
        let leader = |&link| {
            let leader = box_node(RenderLeaderLayer::new(link))
                .child(box_node(RenderSizedBox::fixed(1.0, 10.0)));
            if own_boundaries {
                box_node(RenderRepaintBoundary::new()).child(leader)
            } else {
                leader
            }
        };
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(RenderFlex::row())
                .children(links.iter().map(leader))
                .child(
                    box_node(RenderOpacity::new(0.5))
                        .label("fade")
                        .child(box_node(RenderColoredBox::red(10.0, 10.0))),
                ),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
        let fade = registry.get("fade").expect("labelled");
        let cell = PipelineCell::new(owner);
        let mut host = SceneHost::new();
        let scheduler = UpdateScheduler::new();
        let frame = OwnerFrame::try_new(&scheduler).expect("owner frame");
        let watches: Vec<_> = (links.iter())
            .map(|&link| cell.watch_leader(link, frame.post_frame_handle()))
            .collect();
        for alpha in [0.5, 0.4, 0.6, 0.3] {
            cell.with_mut(|owner| {
                update_render_object::<RenderOpacity>(owner, fade, |op| op.set_opacity(alpha));
            });
            host.run_cell_frame(&cell).expect("the frame runs");
        }
        let held = (!watches_end).then_some(watches);
        cell.with_mut(|owner| {
            update_render_object::<RenderOpacity>(owner, fade, |op| op.set_opacity(0.7));
        });
        let (heap, frame) = HeapCounts::during(|| host.run_cell_frame(&cell));
        frame.expect("the frame runs");
        drop(held);
        heap.live_bytes.cast_signed()
    };
    // What the watches held themselves is as large in both trees. A leader in a boundary of its
    // own keeps a node beside, which is what tells where it stands.
    let freed = |own| frame_after(own, false) - frame_after(own, true);
    let (together, apart) = (freed(false), freed(true));
    assert!(
        apart - together >= 64 * LEADERS as i64,
        "a frame after {LEADERS} watches ended frees {apart} bytes where each leader has a \
         boundary of its own, and {together} where they share the root's"
    );
}

/// Watches that end before a frame is painted leave nothing held: a row built and dropped while
/// a list flings past it watches a leader no scene ever had.
#[test]
fn watches_ended_before_a_frame_hold_nothing() {
    use flui_rendering::pipeline::PipelineCell;
    use flui_scheduler::{OwnerFrame, UpdateScheduler};

    let cell = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let watch_and_end = |count: usize| {
        for _ in 0..count {
            drop(cell.watch_leader(flui_layer::LayerLink::new(), frame.post_frame_handle()));
        }
    };
    watch_and_end(8);
    let (heap, ()) = HeapCounts::during(|| watch_and_end(1_000));
    assert_eq!(heap.live_bytes, 0, "{heap:?}");
}
