//! Rows of `RenderTapRegion` and `RenderTapRegionScope`
//! (`crates/flui-objects/src/interaction/tap_region.rs`): the mark each puts on its own hit
//! entry, the points whose paths carry it, what a region lets through to the boxes painted
//! below it, and the id a region publishes while mounted.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Size};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::{
    HitTestBehavior, HitTestResult, TapRegionMember, TapRegionRegistry, TapRegionScopeMark,
};
use flui_interaction::testing::ScriptedTapRegion;
use flui_objects::{
    RenderColoredBox, RenderIgnorePointer, RenderListener, RenderStack, RenderTapRegion,
    RenderTapRegionScope, SubtreeAnchor,
};
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, box_node};

/// The leaf-first path at `(x, y)` with each entry's metadata.
fn path_at(run: &FrameRun, x: f64, y: f64) -> HitTestResult {
    let mut result = HitTestResult::new();
    run.pipeline()
        .hit_test(Offset::new(x, y), PointerKind::Touch, &mut result);
    result
}

/// The region named by the entry of `target` on `path`, if that entry carries one.
fn member_of(path: &HitTestResult, target: RenderId) -> Option<TapRegionMember> {
    path.path()
        .iter()
        .find(|entry| entry.target == target)
        .and_then(|entry| entry.metadata.as_ref())
        .and_then(|mark| mark.downcast_ref::<TapRegionMember>())
        .copied()
}

/// A region over a 100 × 100 box that takes no hit, on top of a box that does: a point in
/// the region puts its entry, marked with its id, on the path, and the box below still
/// takes the hit. A region over a translucent child joins that child's path. A point
/// outside the region's box puts no entry of it on the path. While mounted the region
/// publishes its own id into its anchor.
pub(crate) fn harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below() {
    let registry = TapRegionRegistry::new();
    let region = ScriptedTapRegion::register(&registry);
    let anchor = SubtreeAnchor::new();
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(200.0, 200.0)).label("below"))
            .child(
                box_node(Mounted::new(RenderTapRegion::new(
                    region.id(),
                    anchor.clone(),
                )))
                .label("region")
                .child(
                    box_node(Mounted::new(RenderIgnorePointer::new(true)))
                        .child(box_node(RenderColoredBox::green(100.0, 100.0))),
                ),
            ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();
    let region_id = run.id("region");
    assert_eq!(
        anchor.get(),
        Some(region_id),
        "the mounted region publishes its id"
    );

    let inside = path_at(&run, 20.0, 20.0);
    assert_eq!(
        member_of(&inside, region_id).map(TapRegionMember::id),
        Some(region.id()),
        "a point in the box carries the region's mark although its child takes no hit"
    );
    assert!(
        inside
            .path()
            .iter()
            .any(|entry| entry.target == run.id("below")),
        "the region blocks nothing painted below it"
    );
    let outside = path_at(&run, 150.0, 150.0);
    assert!(
        outside.path().iter().all(|entry| entry.target != region_id),
        "a point outside the region's box puts no entry of it on the path"
    );

    let translucent = RenderTester::mount(
        box_node(Mounted::new(RenderTapRegion::new(
            region.id(),
            SubtreeAnchor::new(),
        )))
        .label("region")
        .child(
            box_node(Mounted::new(RenderListener::new(
                HitTestBehavior::Translucent,
            )))
            .label("listener")
            .child(
                box_node(Mounted::new(RenderIgnorePointer::new(true)))
                    .child(box_node(RenderColoredBox::green(100.0, 100.0))),
            ),
        ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let path = path_at(&translucent, 10.0, 10.0);
    let targets: Vec<RenderId> = path.path().iter().map(|entry| entry.target).collect();
    assert_eq!(
        targets,
        [translucent.id("listener"), translucent.id("region")],
        "the region's entry follows its translucent child's, leaf first"
    );
    assert_eq!(
        member_of(&path, translucent.id("region")).map(TapRegionMember::id),
        Some(region.id())
    );

    let anchor = SubtreeAnchor::new();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let mounted = owner.insert::<BoxProtocol>(Box::new(Mounted::new(RenderTapRegion::new(
        region.id(),
        anchor.clone(),
    ))));
    assert_eq!(anchor.get(), Some(mounted));
    owner.remove_render_object(mounted);
    assert_eq!(anchor.get(), None, "a detached region publishes no id");
}

/// A scope over a box marks its own entry on every path through that box, and puts no
/// entry on a path that misses it.
pub(crate) fn harness_tap_region_scope_marks_its_hit_entry() {
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::red(200.0, 200.0)).label("below"))
            .child(
                box_node(Mounted::new(RenderTapRegionScope::new()))
                    .label("scope")
                    .child(box_node(RenderColoredBox::green(100.0, 100.0)).label("page")),
            ),
    )
    .with_size(Size::new(200.0, 200.0))
    .run_frame();
    let scope = run.id("scope");
    let inside = path_at(&run, 20.0, 20.0);
    let entry = inside
        .path()
        .iter()
        .find(|entry| entry.target == scope)
        .expect("a hit in the scope's child passes the scope");
    assert!(
        entry
            .metadata
            .as_ref()
            .and_then(|mark| mark.downcast_ref::<TapRegionScopeMark>())
            .is_some(),
        "the scope's entry carries its mark"
    );
    let outside = path_at(&run, 150.0, 150.0);
    assert!(outside.path().iter().all(|entry| entry.target != scope));
    assert_eq!(run.hit_first(150.0, 150.0), Some(run.id("below")));
}
