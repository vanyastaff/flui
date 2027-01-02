//! What `RenderListener` and `RenderMouseRegion` answer beyond their child: the room each takes
//! without one, what a region that is not opaque lets through, and the targets a sliver carries.

use flui_foundation::geometry::{Offset, Size};
use flui_interaction::events::{Cursor, CursorIcon, PointerKind};
use flui_interaction::pointer::{
    CursorRequest, HitTestBehavior, HitTestResult, InteractionLane, MouseRegionCallbacks,
};
use flui_objects::{
    RenderColoredBox, RenderListener, RenderMouseRegion, RenderSliverToBoxAdapter, RenderStack,
};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{Mounted, Targets};
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, box_node, sliver_node};

use super::viewport;

#[test]
fn an_area_without_a_child_takes_all_the_room() {
    let constraints = BoxConstraints::new(10.0, 50.0, 5.0, 30.0);
    for area in [
        box_node(Mounted::new(RenderListener::new(HitTestBehavior::Opaque))),
        box_node(Mounted::new(RenderMouseRegion::new())),
    ] {
        let mut run = RenderTester::mount(area)
            .with_constraints(constraints)
            .run_layout();
        let area = run.root();
        assert_eq!(run.box_geometry(area), Size::new(50.0, 30.0));
        assert_eq!(run.dry_layout(area, constraints), Size::new(50.0, 30.0));
    }
}

#[test]
fn a_mouse_region_hides_what_lies_below_it_only_while_opaque() {
    for opaque in [true, false] {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderStack::new()))
                .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("below"))
                .child(
                    box_node(Mounted::new(RenderMouseRegion::new().with_opaque(opaque)))
                        .label("region")
                        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
                ),
        )
        .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
        .run_layout();
        let path = run.hit(10.0, 10.0);
        assert!(path.contains(&run.id("region")), "opaque={opaque}");
        assert_eq!(path.contains(&run.id("below")), !opaque, "opaque={opaque}");
    }
}

#[test]
fn a_sliver_listener_puts_each_of_its_targets_on_its_entry() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let owner = lane.dispatch_handle();
    let registered = "the lane is entered";
    let (pointer, mouse) = lane.enter(|| {
        (
            owner.register_pointer(|_| {}).expect(registered),
            owner
                .register_mouse_region(MouseRegionCallbacks::default())
                .expect(registered),
        )
    });
    let cursor = CursorRequest::Show(Cursor::Icon(CursorIcon::Pointer));
    let targets = Targets::NONE
        .with_pointer(Some(pointer.clone()))
        .with_mouse(Some(mouse.clone()))
        .with_cursor(cursor.clone());
    let run = RenderTester::mount(viewport(
        sliver_node(Mounted::new(
            RenderListener::new(HitTestBehavior::DeferToChild).with_targets(targets),
        ))
        .label("listener")
        .child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .child(box_node(RenderColoredBox::red(100.0, 40.0))),
        ),
    ))
    .with_size(Size::new(100.0, 100.0))
    .run_frame();

    let mut path = HitTestResult::new();
    run.pipeline()
        .hit_test(Offset::new(10.0, 10.0), PointerKind::Mouse, &mut path);
    let listener = run.id("listener");
    let entry = path
        .path()
        .iter()
        .find(|entry| entry.target == listener)
        .expect("the listener is hit where its child is");
    assert_eq!(entry.pointer_target.as_ref(), Some(&pointer));
    let annotation = entry
        .mouse_tracker_annotation()
        .map(|region| &region.target);
    assert_eq!(annotation, Some(&mouse));
    assert_eq!(entry.cursor, cursor);
}
