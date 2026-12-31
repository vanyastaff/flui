//! Process-isolated allocator witness for warm committed transform queries, reading places, hit tests
//! and repaints.

use std::hint::black_box;

use flui_foundation::geometry::Size;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_objects::{RenderColoredBox, RenderOpacity, RenderPadding, RenderRepaintBoundary};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{constraints::BoxConstraints, pipeline::PipelineOwner, testing::SceneHost};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn committed_transform_queries_reuse_ancestry_storage() {
    for depth in [1, 12, 100] {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(Mounted::new(RenderPadding::all(1.0))));
        let mut parent = root;
        for _ in 1..depth {
            parent = owner
                .insert_child_render_object(parent, Box::new(Mounted::new(RenderPadding::all(1.0))))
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
        let owner = owner.layout_pass().into_paint().into_semantics();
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
        .insert_child_render_object(root, Box::new(Mounted::new(RenderPadding::all(1.0))))
        .expect("padding attaches");
    let transform = owner
        .insert_child_render_object::<BoxProtocol>(
            padding,
            Box::new(Mounted::new(
                RenderTransform::scale(2.0, 2.0).with_alignment(flui_painting::Alignment::TOP_LEFT),
            )),
        )
        .expect("transform attaches");
    let row = owner
        .insert_child_render_object(transform, Box::new(Mounted::new(RenderFlex::row())))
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
    let root = owner.set_root_render_object(Box::new(Mounted::new(RenderPadding::all(1.0))));
    let mut removals = Vec::new();
    for _ in 0..3 {
        let item = owner
            .insert_child_render_object(root, Box::new(Mounted::new(RenderPadding::all(2.0))))
            .expect("item attaches");
        let mut parent = item;
        for _ in 0..6 {
            parent = owner
                .insert_child_render_object(parent, Box::new(Mounted::new(RenderPadding::all(1.0))))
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

/// Puts each child under the one before it, with no storage of its own.
#[derive(Debug)]
struct Stacked;

impl flui_foundation::inspect::Inspect for Stacked {
    fn kind(&self) -> &'static str {
        "Stacked"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for Stacked {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Variable,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        let mut size = Size::ZERO;
        for index in 0..ctx.child_count() {
            let child = ctx.layout_child(index, ctx.constraints().loosen())?;
            ctx.position_child(
                index,
                flui_foundation::geometry::Offset::new(0.0, size.height),
            );
            size = Size::new(size.width.max(child.width), size.height + child.height);
        }
        Ok(ctx.constraints().constrain(size))
    }
}

/// A column of `rows` boxes and a box beside it, laid out once.
struct WideColumn {
    owner: PipelineOwner,
    column: flui_foundation::RenderId,
    beside: flui_foundation::RenderId,
}

impl WideColumn {
    fn new(rows: usize) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(Stacked));
        let mut attach = |parent, object: Box<dyn flui_rendering::traits::RenderObject<_>>| {
            owner
                .insert_child_render_object(parent, object)
                .expect("the parent is in the tree")
        };
        let column = attach(root, Box::new(Stacked));
        for _ in 0..rows {
            attach(column, Box::new(RenderColoredBox::red(4.0, 4.0)));
        }
        let beside = attach(root, Box::new(Mounted::new(RenderPadding::all(1.0))));
        attach(beside, Box::new(RenderColoredBox::red(4.0, 4.0)));
        owner.set_root_constraints(Some(BoxConstraints::loose(Size::new(400.0, 40_000.0))));
        owner.layout_pass().run_layout().expect("the tree lays out");
        Self {
            owner,
            column,
            beside,
        }
    }

    /// What a layout of `node` asks of the heap.
    fn relayout(&mut self, node: flui_foundation::RenderId) -> HeapCounts {
        self.owner.mark_needs_layout(node);
        let (heap, laid_out) = HeapCounts::during(|| self.owner.layout_pass().run_layout().is_ok());
        assert!(laid_out, "the tree lays out");
        heap
    }
}

/// A parent of thousands of children that is laid out frame after frame (a window being resized)
/// takes its child states from the pass before: it asks the heap for what a narrow one does.
#[test]
fn a_warm_layout_of_a_wide_parent_allocates_no_more_than_a_narrow_one() {
    let [narrow, wide] = [2, 5_000].map(|rows| {
        let mut tree = WideColumn::new(rows);
        let column = tree.column;
        for _ in 0..4 {
            tree.relayout(column);
        }
        let heap = tree.relayout(column);
        (heap.allocations, heap.reallocations)
    });
    assert_eq!(wide, narrow);
}

/// The room a wide parent's layout took is given back once layouts go on without it.
#[test]
fn the_room_of_a_wide_layout_goes_once_passes_stop_asking_for_it() {
    let freed = |rows: usize| {
        let mut tree = WideColumn::new(rows);
        let beside = tree.beside;
        (0..16)
            .map(|_| tree.relayout(beside).live_bytes.cast_signed())
            .sum::<i64>()
    };
    let (narrow, wide) = (freed(2), freed(5_000));
    // An id and an offset alone take 24 bytes a child.
    assert!(
        wide <= narrow - 5_000 * 24,
        "sixteen layouts beside a column of 5 000 left {wide} bytes, beside one of 2 {narrow}"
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
            box_node(Mounted::new(RenderFlex::row()))
                .child(
                    box_node(Mounted::new(RenderOpacity::new(0.5)))
                        .label("over the leader")
                        .child(
                            box_node(Mounted::new(RenderLeaderLayer::new(link)))
                                .child(box_node(RenderSizedBox::fixed(10.0, 10.0))),
                        ),
                )
                .child(
                    box_node(Mounted::new(RenderOpacity::new(0.5)))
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
                update_render_object::<Mounted<RenderOpacity>>(owner, faded, |op| {
                    op.update(&mut RenderOpacity::new(alpha))
                });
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
    use flui_objects::{RenderFlex, RenderLeaderLayer, RenderSizedBox};
    use flui_rendering::pipeline::PipelineCell;
    use flui_rendering::testing::{box_node, tree, update_render_object};
    use flui_scheduler::{OwnerFrame, UpdateScheduler};

    const LEADERS: usize = 32;
    let links: Vec<LayerLink> = (0..LEADERS).map(|_| LayerLink::new()).collect();
    // The bytes a frame that fades a box beside the leaders leaves on the heap.
    let frame_after = |own_boundaries: bool, watches_end: bool| {
        let leader = |&link| {
            let leader = box_node(Mounted::new(RenderLeaderLayer::new(link)))
                .child(box_node(RenderSizedBox::fixed(1.0, 10.0)));
            if own_boundaries {
                box_node(Mounted::new(RenderRepaintBoundary)).child(leader)
            } else {
                leader
            }
        };
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderFlex::row()))
                .children(links.iter().map(leader))
                .child(
                    box_node(Mounted::new(RenderOpacity::new(0.5)))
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
                update_render_object::<Mounted<RenderOpacity>>(owner, fade, |op| {
                    op.update(&mut RenderOpacity::new(alpha))
                });
            });
            host.run_cell_frame(&cell).expect("the frame runs");
        }
        let held = (!watches_end).then_some(watches);
        cell.with_mut(|owner| {
            update_render_object::<Mounted<RenderOpacity>>(owner, fade, |op| {
                op.update(&mut RenderOpacity::new(0.7))
            });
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

/// A leaf that strokes `count` lines, each time in one of two colours.
#[derive(Debug)]
struct Lines {
    count: u32,
    red: bool,
    is_boundary: bool,
}

impl flui_foundation::inspect::Inspect for Lines {
    fn kind(&self) -> &'static str {
        "Lines"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for Lines {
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
        Ok(ctx.constraints().constrain(Size::new(10.0, 10.0)))
    }

    fn paint(&self, ctx: &mut flui_rendering::context::PaintContext<'_, flui_foundation::Leaf>) {
        use flui_foundation::geometry::Point;
        use flui_painting::{paint::Paint, styling::Color};

        let color = if self.red { Color::RED } else { Color::BLUE };
        for line in 0..self.count {
            let y = 10.0 * f64::from(line) / f64::from(self.count);
            ctx.canvas().draw_line(
                Point::new(0.0, y),
                Point::new(10.0, y),
                &Paint::stroke(color, 1.0),
            );
        }
    }

    fn is_repaint_boundary(&self) -> bool {
        self.is_boundary
    }
}

/// A column of `Lines` over the scene its frames are applied to.
struct Repainted {
    owner: PipelineOwner,
    scene: SceneHost,
    column: flui_foundation::RenderId,
    leaves: Vec<flui_foundation::RenderId>,
}

impl Repainted {
    fn new(leaves: impl IntoIterator<Item = Lines>) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let column = owner
            .set_root_render_object(Box::new(Mounted::new(flui_objects::RenderFlex::column())));
        let leaves = leaves
            .into_iter()
            .map(|leaf| {
                owner
                    .insert_child_render_object(column, Box::new(leaf))
                    .expect("the leaf attaches")
            })
            .collect();
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(400.0, 4000.0))));
        Self {
            owner,
            scene: SceneHost::new(),
            column,
            leaves,
        }
    }

    /// Repaints `leaves` in the other colour, and shows the frame.
    fn repaint(&mut self, leaves: &[flui_foundation::RenderId]) {
        for &leaf in leaves {
            flui_rendering::testing::update_render_object::<Lines>(
                &mut self.owner,
                leaf,
                |lines| {
                    lines.red = !lines.red;
                    flui_rendering::RenderUpdateImpact::PAINT
                },
            );
        }
        let (painted, _) = self.scene.apply(&mut self.owner, PipelineOwner::run_frame);
        painted.expect("the tree paints");
        self.scene.shown();
    }

    /// What a repaint of every leaf asks of the heap, once warm.
    fn warm_repaint(&mut self) -> u64 {
        let leaves = self.leaves.clone();
        for _ in 0..8 {
            self.repaint(&leaves);
        }
        HeapCounts::during(|| self.repaint(&leaves)).0.allocations
    }
}

/// The runs of a repaint are recorded one after another in the same buffers. A node more in a
/// boundary asks the heap for nothing, and a boundary more for a part of what the scene keeps of
/// several.
#[test]
fn a_warm_repaint_records_every_run_into_the_buffers_of_the_last() {
    for is_boundary in [false, true] {
        let [few, many] = [4, 36].map(|leaves| {
            let lines = |_| Lines {
                count: 6,
                red: false,
                is_boundary,
            };
            Repainted::new((0..leaves).map(lines)).warm_repaint()
        });
        let of_the_scene = if is_boundary { 32 / 4 } else { 0 };
        assert!(
            many <= few + of_the_scene,
            "{few} allocations for 4 leaves and {many} for 36, each a boundary: {is_boundary}"
        );
    }
}

/// A long run stands beside a leaf that changes: it is recorded again on each frame, into the room
/// it took on the ones before.
#[test]
fn a_long_run_that_recurs_keeps_its_room() {
    let [beside_short, beside_long] = [6, 1_000].map(|count| {
        let lines = |count| Lines {
            count,
            red: false,
            is_boundary: false,
        };
        let mut tree = Repainted::new([lines(6), lines(count)]);
        let changed = [tree.leaves[0]];
        for _ in 0..12 {
            tree.repaint(&changed);
        }
        let (heap, ()) = HeapCounts::during(|| tree.repaint(&changed));
        (heap.allocations, heap.reallocations)
    });
    assert_eq!(beside_long, beside_short);
}

/// The room of a very long run goes with the render object that painted it: the frames that
/// follow without it are painted in as much as those before it.
#[test]
fn a_very_long_run_leaves_no_room_behind() {
    let lines = |count| Lines {
        count,
        red: false,
        is_boundary: false,
    };
    let mut tree = Repainted::new([lines(6)]);
    let short = tree.leaves.clone();
    for _ in 0..12 {
        tree.repaint(&short);
    }
    let before = HeapCounts::now().live_bytes;

    let long = (tree.owner)
        .insert_child_render_object(tree.column, Box::new(lines(20_000)))
        .expect("the leaf attaches");
    for _ in 0..2 {
        tree.repaint(&[long]);
    }
    // Its commands are recorded again beside a leaf that changed, and the scene keeps the ones it
    // has: the buffers they were recorded in go on to the next runs.
    for _ in 0..2 {
        tree.repaint(&short);
    }
    let with_it = HeapCounts::now().live_bytes;
    // A line takes more than 64 bytes of the list the scene keeps.
    assert!(
        with_it > before + 20_000 * 64,
        "{with_it} bytes with the long run, {before} before it"
    );

    tree.owner.remove_render_object(long);
    for _ in 0..12 {
        tree.repaint(&short);
    }
    let after = HeapCounts::now().live_bytes;
    assert!(
        after < before + 64 * 1024,
        "{after} bytes after the long run, {before} before it"
    );
}

/// A box that states the effects it is given.
#[derive(Debug)]
struct Stated(flui_rendering::traits::PaintEffects);

impl flui_foundation::inspect::Inspect for Stated {
    fn kind(&self) -> &'static str {
        "Stated"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for Stated {
    type Arity = flui_foundation::Single;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Single,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        let size = ctx.layout_single_child()?;
        ctx.position_single_child_at_origin();
        Ok(size)
    }

    fn paint_effects(&self, _: Size) -> Option<flui_rendering::traits::PaintEffects> {
        Some(self.0.clone())
    }
}

/// A frame that patches a node's four effects at once asks the heap for as much as one that
/// patches its opacity: the walk holds the four beside its frame, and a filter is shared.
#[test]
fn a_patch_of_four_effects_allocates_as_one_effect_does() {
    use flui_foundation::geometry::{Matrix4, Point, Rect};
    use flui_painting::paint::{Clip, FilterLength, ImageFilter};
    use flui_rendering::RenderUpdateImpact;
    use flui_rendering::testing::update_render_object;
    use flui_rendering::traits::{
        PaintClip, PaintEffects, PaintFilter, PaintOpacity, PaintTransform,
    };

    let faded = |at: f64| PaintEffects::NONE.with_opacity(PaintOpacity::new(at));
    // Each step moves all four. The blur stays on one step of its reach.
    let all_four = |at: f64| {
        let clip = Rect::from_origin_size(Point::ZERO, Size::new(100.0 + at, 100.0));
        let blur = ImageFilter::blur(FilterLength::new(4.0 + at));
        faded(at)
            .with_clip(PaintClip::Rect {
                rect: clip,
                behavior: Clip::HardEdge,
            })
            .with_filter(PaintFilter::image(blur))
            .with_transform(PaintTransform::at_rest(Matrix4::scaling(
                1.0 + at,
                1.0,
                1.0,
            )))
    };
    let patched = |effects: &dyn Fn(f64) -> PaintEffects, layers: usize| {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let boundary = owner.set_root_render_object(Box::new(Mounted::new(RenderRepaintBoundary)));
        let node = owner
            .insert_child_render_object(boundary, Box::new(Stated(effects(0.5))))
            .expect("the node attaches");
        owner
            .insert_child_render_object(node, Box::new(RenderColoredBox::red(40.0, 40.0)))
            .expect("the child attaches");
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
        let mut scene = SceneHost::new();
        let mut patch = |at: f64| {
            // The value is built in a setter, before the frame that takes it.
            let next = effects(at);
            update_render_object::<Stated>(&mut owner, node, |node| {
                node.0 = next;
                RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
            });
            let before = owner.counters();
            let (heap, (frame, _)) =
                HeapCounts::during(|| scene.apply(&mut owner, PipelineOwner::run_frame));
            frame.expect("the frame runs");
            scene.shown();
            let done = owner.counters().since(before);
            (heap.allocations, done.nodes_painted, done.layers_produced)
        };
        for at in [0.5, 0.4, 0.6, 0.3, 0.7, 0.2] {
            patch(at);
        }
        let (allocations, painted, updated) = patch(0.25);
        assert_eq!(
            (painted, updated),
            (0, layers as u64),
            "a patch of {layers} layers"
        );
        allocations
    };
    assert_eq!(patched(&all_four, 4), patched(&faded, 1));
}

/// Paints its children where [`RowFlowDelegate`] does, last to first.
#[derive(Debug)]
struct LastToFirst;

impl flui_rendering::delegates::FlowDelegate for LastToFirst {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(constraints.biggest())
    }

    fn paint_children(&self, context: &mut flui_rendering::delegates::FlowPaintingContext<'_, '_>) {
        for index in (0..context.child_count()).rev() {
            context.paint_child(
                index,
                flui_foundation::geometry::Matrix4::translation(index as f64 * 10.0, 0.0, 0.0),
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

/// A repaint of a parent of many children out of their order, each a boundary of its own, writes
/// its order and its boundaries into the room of the lists it replaces: it asks the heap for what
/// one whose lists stay inline does.
#[test]
fn a_warm_repaint_of_many_children_out_of_order_allocates_as_one_of_few_does() {
    let [few, many] = [2, 12].map(|children| {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let flow = owner.set_root_render_object(Box::new(flui_objects::RenderFlow::new(
            std::rc::Rc::new(LastToFirst),
        )));
        for _ in 0..children {
            let boundary: Box<dyn flui_rendering::traits::RenderObject<BoxProtocol>> =
                Box::new(Mounted::new(RenderRepaintBoundary));
            let boundary = owner
                .insert_child_render_object(flow, boundary)
                .expect("the flow is in the tree");
            owner
                .insert_child_render_object(boundary, Box::new(RenderColoredBox::red(4.0, 4.0)))
                .expect("the boundary is in the tree");
        }
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 20.0))));
        let mut scene = SceneHost::new();
        let mut repaint = |owner: &mut PipelineOwner| {
            owner.mark_needs_paint(flow);
            let (frame, _) = scene.apply(owner, PipelineOwner::run_frame);
            frame.expect("the frame paints");
            scene.shown();
        };
        for _ in 0..8 {
            repaint(&mut owner);
        }
        let before = HeapCounts::now().allocations;
        for _ in 0..8 {
            repaint(&mut owner);
        }
        HeapCounts::now().allocations - before
    });
    assert_eq!(many, few);
}

/// Where a node stands in the reading order is one block, whatever its depth, and one more for the
/// way to a node deeper than 32.
#[test]
fn a_reading_place_grows_nothing() {
    for (depth, blocks) in [(1, 1), (12, 1), (32, 1), (100, 2)] {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let mut leaf =
            owner.set_root_render_object(Box::new(Mounted::new(RenderPadding::all(1.0))));
        for _ in 0..depth {
            leaf = owner
                .insert_child_render_object(leaf, Box::new(Mounted::new(RenderPadding::all(1.0))))
                .expect("padding attaches");
        }
        let (spent, place) = HeapCounts::during(|| owner.reading_place(leaf));
        let mut place = place.expect("it hangs from the root");
        assert_eq!(
            (spent.allocations, spent.reallocations),
            (blocks, 0),
            "at depth {depth}"
        );
        let (spent, ()) = HeapCounts::during(|| place.enter_content_before(0, 0));
        assert_eq!(spent.allocations, 0, "into the content at depth {depth}");
    }
}

/// A box that draws over its child has recorded that before the child paints, so a warm repaint
/// of such boxes in each other has as many runs on the way at once as there are boxes, each in a
/// buffer of its own from the frame before.
#[test]
fn a_warm_repaint_of_boxes_that_draw_over_their_child_allocates_nothing() {
    use flui_objects::{DecorationPosition, RenderDecoratedBox};
    use flui_painting::styling::{
        Border, BorderRadius, BorderRadiusExt as _, BorderSide, BorderStyle, BoxDecoration, Color,
    };

    for depth in 1..=4 {
        let framed = || {
            let decoration = BoxDecoration::default()
                .set_border(Some(Border::all(BorderSide::new(
                    Color::RED,
                    1.0,
                    BorderStyle::Solid,
                ))))
                .set_border_radius(Some(BorderRadius::circular(4.0)));
            Box::new(Mounted::new(
                RenderDecoratedBox::new(decoration).with_position(DecorationPosition::Foreground),
            ))
        };
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = owner.set_root_render_object(framed());
        let mut parent = root;
        for _ in 1..depth {
            let inset = owner
                .insert_child_render_object(parent, Box::new(Mounted::new(RenderPadding::all(2.0))))
                .expect("the box is in the tree");
            parent = owner
                .insert_child_render_object::<BoxProtocol>(inset, framed())
                .expect("the padding is in the tree");
        }
        owner
            .insert_child_render_object(parent, Box::new(RenderColoredBox::red(40.0, 40.0)))
            .expect("the innermost box is in the tree");
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(80.0, 80.0))));
        let mut scene = SceneHost::new();
        let mut repaint = |owner: &mut PipelineOwner| {
            owner.mark_needs_paint(root);
            let (frame, _) = scene.apply(owner, PipelineOwner::run_frame);
            frame.expect("the frame paints");
            scene.shown();
        };
        for _ in 0..8 {
            repaint(&mut owner);
        }
        let (spent, ()) = HeapCounts::during(|| repaint(&mut owner));
        assert_eq!(
            (spent.allocations, spent.reallocations),
            (0, 0),
            "{depth} boxes in each other"
        );
    }
}

/// A painter that takes the canvas and draws nothing leaves its room for the next one.
#[test]
fn a_warm_repaint_past_boxes_that_draw_nothing_allocates_nothing() {
    use flui_objects::{DecorationPosition, RenderDecoratedBox};
    use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, Color};

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let bare = || {
        Box::new(Mounted::new(RenderDecoratedBox::new(
            BoxDecoration::default(),
        )))
    };
    let root = owner.set_root_render_object(bare());
    let mut parent = root;
    for _ in 0..8 {
        parent = owner
            .insert_child_render_object::<BoxProtocol>(parent, bare())
            .expect("the box is in the tree");
    }
    let side = BorderSide::new(Color::RED, 1.0, BorderStyle::Solid);
    let framed =
        RenderDecoratedBox::new(BoxDecoration::default().set_border(Some(Border::all(side))))
            .with_position(DecorationPosition::Foreground);
    owner
        .insert_child_render_object::<BoxProtocol>(parent, Box::new(Mounted::new(framed)))
        .expect("the innermost box is in the tree");
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(80.0, 80.0))));
    let mut scene = SceneHost::new();
    let mut repaint = |owner: &mut PipelineOwner| {
        owner.mark_needs_paint(root);
        let (frame, _) = scene.apply(owner, PipelineOwner::run_frame);
        frame.expect("the frame paints");
        scene.shown();
    };
    for _ in 0..8 {
        repaint(&mut owner);
    }
    let (spent, ()) = HeapCounts::during(|| repaint(&mut owner));
    assert_eq!((spent.allocations, spent.reallocations), (0, 0));
}

/// The first repaint after a page is built looks through none of what the page's paint left: every
/// child of it shows. The look asks for room, so a page of many rows would cost more than one of few.
///
/// Red-check: look as soon as there is anything to look through.
/// ```diff
/// src/pipeline/owner/paint/stretches.rs
/// -        self.next_drop = self.next_drop.max(2 * added);
/// +        let _ = added;
/// ```
#[test]
fn the_first_repaint_beside_500_built_rows_costs_the_same_beside_eight_rows() {
    use flui_objects::RenderFlex;

    let first_repaint_beside = |rows: u32| {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(Mounted::new(RenderFlex::column())));
        let mut boundary = || {
            owner
                .insert_child_render_object::<BoxProtocol>(
                    root,
                    Box::new(Mounted::new(RenderRepaintBoundary)),
                )
                .expect("the root is in the tree")
        };
        let (caret, page) = (boundary(), boundary());
        owner
            .insert_child_render_object(caret, Box::new(RenderColoredBox::red(2.0, 10.0)))
            .expect("the boundary is in the tree");
        let column = owner
            .insert_child_render_object::<BoxProtocol>(
                page,
                Box::new(Mounted::new(RenderFlex::column())),
            )
            .expect("the boundary is in the tree");
        for _ in 0..rows {
            owner
                .insert_child_render_object(column, Box::new(RenderColoredBox::red(10.0, 0.01)))
                .expect("the column is in the tree");
        }
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
        let mut scene = SceneHost::new();
        let mut frame = |owner: &mut PipelineOwner| {
            let (frame, _) = scene.apply(owner, PipelineOwner::run_frame);
            frame.expect("the frame paints");
            scene.shown();
        };
        frame(&mut owner);
        owner.mark_needs_paint(caret);
        let (spent, ()) = HeapCounts::during(|| frame(&mut owner));
        (
            spent.allocations,
            spent.reallocations,
            spent.allocated_bytes,
        )
    };
    assert_eq!(first_repaint_beside(500), first_repaint_beside(8));
}

/// A page scrolled from end to end keeps what the paints left of about the rows that show. A row that
/// scrolls out takes what was kept of the boxes inside it along, though they stay in the tree and no
/// walk comes to them.
#[test]
fn a_page_scrolled_through_keeps_no_more_than_a_part_of_it() {
    use flui_objects::{RenderFlex, RenderSingleChildViewport};
    use flui_rendering::constraints::AxisDirection;
    use flui_rendering::view::ScrollPosition;

    const ROWS: u32 = 1_000;
    const BOXES: u32 = 8;
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let window = owner.set_root_render_object(Box::new(RenderSingleChildViewport::new(
        AxisDirection::TopToBottom,
    )));
    let page = owner
        .insert_child_render_object(window, Box::new(Mounted::new(RenderFlex::column())))
        .expect("the window is in the tree");
    for _ in 0..ROWS {
        let row = owner
            .insert_child_render_object::<BoxProtocol>(
                page,
                Box::new(Mounted::new(RenderFlex::row())),
            )
            .expect("the page is in the tree");
        for _ in 0..BOXES {
            owner
                .insert_child_render_object(row, Box::new(RenderColoredBox::red(10.0, 20.0)))
                .expect("the row is in the tree");
        }
    }
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
    let mut scene = SceneHost::new();
    let mut scrolled_to = |row: u32| {
        flui_rendering::testing::update_render_object::<RenderSingleChildViewport>(
            &mut owner,
            window,
            |window| window.set_offset(ScrollPosition::fixed(f64::from(row) * 20.0)),
        );
        let (frame, _) = scene.apply(&mut owner, PipelineOwner::run_frame);
        frame.expect("the frame paints");
        scene.shown();
        HeapCounts::now().live_bytes
    };
    // How far a box reaches is kept by its place in the tree, so the last row takes all that needs.
    scrolled_to(ROWS - 5);
    let mut live = (0..ROWS).step_by(5).map(&mut scrolled_to);
    let after_a_tenth = live.nth(19).expect("the page has 200 screens");
    let after_the_rest = live.last().expect("the page has 200 screens");
    let grown = after_the_rest.saturating_sub(after_a_tenth);
    // The records of 7 200 boxes would take 1.2 MB.
    assert!(grown < 200_000, "{grown} bytes more after 900 more rows");
}
