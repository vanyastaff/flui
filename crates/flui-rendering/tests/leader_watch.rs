//! A `LeaderWatch` hears its leader's geometry change after the frame that
//! painted it, and only then: a steady layout delivers nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::Listenable;
use flui_foundation::geometry::Size;
use flui_layer::LayerLink;
use flui_objects::{RenderFlex, RenderLeaderLayer, RenderSizedBox};
use flui_rendering::{
    constraints::BoxConstraints,
    pipeline::{LeaderWatch, PipelineCell, PipelineOwner},
    testing::{SceneHost, box_node, tree, update_render_object},
};
use flui_scheduler::{Instant, OwnerFrame, UpdateScheduler};
// Lower-crate test drives a frame through the composition-root seam
// (ADR-0081 §4) until the raw-owner suites mount under the UI runtime's
// root scopes (ADR-0083 6b).
use flui_scheduler::__runtime::DriveFrame as _;

/// A pipeline painting one leader around a box `height` tall, and the
/// scheduler whose post-frame lane its watches deliver through.
struct Scene {
    cell: PipelineCell,
    host: RefCell<SceneHost>,
    scheduler: UpdateScheduler,
    frame: OwnerFrame,
    sized: flui_foundation::RenderId,
    /// A box before the leader, whose width moves it.
    lead: flui_foundation::RenderId,
    link: LayerLink,
}

impl Scene {
    fn new(height: f64) -> Self {
        let link = LayerLink::new();
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(RenderFlex::row())
                .child(box_node(RenderSizedBox::fixed(0.0, 10.0)).label("lead"))
                .child(
                    box_node(RenderLeaderLayer::new(link))
                        .child(box_node(RenderSizedBox::fixed(10.0, height)).label("sized")),
                ),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
        let scheduler = UpdateScheduler::new();
        let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
        Self {
            cell: PipelineCell::new(owner),
            host: RefCell::new(SceneHost::new()),
            scheduler,
            frame,
            sized: registry.get("sized").expect("labelled"),
            lead: registry.get("lead").expect("labelled"),
            link,
        }
    }

    fn watch(&self, link: LayerLink) -> LeaderWatch {
        self.cell.watch_leader(link, self.frame.post_frame_handle())
    }

    /// Lays out and paints whatever is dirty.
    fn paint(&self) {
        self.host
            .borrow_mut()
            .run_cell_frame(&self.cell)
            .expect("the frame runs");
    }

    /// Completes a frame of the scheduler, which runs its post-frame lane.
    fn complete(&self) {
        let now = Instant::now();
        self.frame
            .drive_frame(now, || {}, || {})
            .expect("live owner frame");
    }

    fn resize(&self, height: f64) {
        self.cell.with_mut(|owner| {
            update_render_object::<RenderSizedBox>(owner, self.sized, |sized| {
                sized.set_size(Some(10.0), Some(height))
            });
        });
    }

    /// Moves the leader `width` along the row, leaving its size.
    fn shift(&self, width: f64) {
        self.cell.with_mut(|owner| {
            update_render_object::<RenderSizedBox>(owner, self.lead, |lead| {
                lead.set_size(Some(width), Some(10.0))
            });
        });
    }

    /// Sets the pipeline's device pixel ratio.
    fn set_scale(&self, dpr: f64) {
        let ratio = flui_foundation::geometry::DevicePixelRatio::try_new(dpr)
            .expect("valid test scale factor");
        self.cell
            .with_mut(|owner| owner.set_device_pixel_ratio(ratio));
    }
}

fn counted(watch: &LeaderWatch) -> (Rc<Cell<usize>>, flui_foundation::Subscription) {
    let count = Rc::new(Cell::new(0));
    let counter = Rc::clone(&count);
    let listening = watch.listen(Rc::new(move || counter.set(counter.get() + 1)));
    (count, listening)
}

fn height(watch: &LeaderWatch) -> Option<f64> {
    watch.geometry().map(|geometry| geometry.size.height)
}

/// The first paint publishes the leader and a resize changes it, each heard
/// once; frames that paint the same geometry deliver nothing and leave no
/// frame scheduled.
///
/// Red-check: queue every watch after each paint (the steady frame notifies).
#[test]
fn a_watch_hears_only_changes() {
    let scene = Scene::new(20.0);
    let watch = scene.watch(scene.link);
    let (heard, _listening) = counted(&watch);

    scene.paint();
    assert_eq!(heard.get(), 0, "listeners wait for the post-frame lane");
    scene.complete();
    assert_eq!((heard.get(), height(&watch)), (1, Some(20.0)));

    for _ in 0..3 {
        scene
            .cell
            .with_mut(|owner| owner.mark_needs_paint(owner.root_id().expect("root")));
        scene.paint();
        scene.complete();
    }
    assert_eq!(heard.get(), 1, "a steady layout delivers nothing");
    assert!(!scene.scheduler.is_frame_scheduled());

    scene.resize(30.0);
    scene.paint();
    scene.complete();
    assert_eq!((heard.get(), height(&watch)), (2, Some(30.0)));
}

/// A link no leader publishes under reads `None` and delivers nothing.
///
/// Red-check: report a watch's last value as a change on every paint.
#[test]
fn a_watch_without_a_leader_reads_none() {
    let scene = Scene::new(20.0);
    let watch = scene.watch(LayerLink::new());
    let (heard, _listening) = counted(&watch);
    for _ in 0..4 {
        scene.paint();
        scene.complete();
    }
    assert_eq!((heard.get(), watch.geometry()), (0, None));
}

/// Changes painted before the lane runs coalesce into one delivery of the
/// newest value.
///
/// Red-check: schedule a delivery for each change (two notifications).
#[test]
fn changes_before_the_lane_runs_deliver_once() {
    let scene = Scene::new(20.0);
    let watch = scene.watch(scene.link);
    let (heard, _listening) = counted(&watch);
    scene.paint();
    scene.resize(40.0);
    scene.paint();
    scene.complete();
    assert_eq!((heard.get(), height(&watch)), (1, Some(40.0)));
}

/// A dropped watch releases its listeners and later frames run as before.
///
/// Red-check: hold watches strongly in the pipeline (the capture stays).
#[test]
fn a_dropped_watch_releases_its_listeners() {
    let scene = Scene::new(20.0);
    let watch = scene.watch(scene.link);
    let capture = Rc::new(());
    let held = Rc::clone(&capture);
    let _listening = watch.listen(Rc::new(move || {
        let _ = &held;
    }));
    let copy = watch.clone();
    drop(watch);
    assert_eq!(Rc::strong_count(&capture), 2, "a clone keeps the watch");
    drop(copy);
    assert_eq!(Rc::strong_count(&capture), 1);
    scene.resize(30.0);
    scene.paint();
    scene.complete();
}

/// A panicking listener leaves the others heard, and the next change is
/// delivered again.
///
/// Red-check: clear the queued flag after the listeners run (the panic
/// leaves it set and the second change is never delivered).
#[test]
fn a_panicking_listener_keeps_the_next_delivery() {
    let scene = Scene::new(20.0);
    let watch = scene.watch(scene.link);
    let _listening = watch.listen(Rc::new(|| panic!("a listener fails")));
    let (heard, _listening) = counted(&watch);

    scene.paint();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scene.complete()));
    assert!(failed.is_err(), "the listener's panic resumes");
    assert_eq!(heard.get(), 1, "the listener after it still ran");

    scene.resize(30.0);
    scene.paint();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scene.complete()));
    assert_eq!((heard.get(), height(&watch)), (2, Some(30.0)));
}

/// A watch made after its leader painted starts from the committed geometry,
/// though no later frame paints.
///
/// Red-check: start every watch at `None` (it stays `None` while the scene
/// holds).
#[test]
fn a_late_watch_starts_from_the_committed_leader() {
    let scene = Scene::new(20.0);
    scene.paint();
    scene.complete();
    let watch = scene.watch(scene.link);
    let (heard, _listening) = counted(&watch);
    scene.paint();
    scene.complete();
    assert_eq!((heard.get(), height(&watch)), (0, Some(20.0)));
}

/// A leader moved without a resize is heard, with where it now stands: a
/// follower placed against the window learns its leader scrolled.
///
/// Red-check: leave the origin out of the compared geometry (the move is
/// not heard).
#[test]
fn a_moved_leader_is_heard() {
    let scene = Scene::new(20.0);
    let watch = scene.watch(scene.link);
    let (heard, _listening) = counted(&watch);
    scene.paint();
    scene.complete();
    let origin = |watch: &LeaderWatch| watch.geometry().and_then(|geometry| geometry.origin);
    assert_eq!(heard.get(), 1);
    assert_eq!(origin(&watch).map(|point| point.x), Some(0.0));

    scene.shift(30.0);
    scene.paint();
    scene.complete();
    assert_eq!(heard.get(), 2, "the move is heard");
    assert_eq!(origin(&watch).map(|point| point.x), Some(30.0));
    assert_eq!(height(&watch), Some(20.0), "the size stays");
}

thread_local! {
    /// The pipeline whose borrow a dropped annotation looks at, and whether
    /// each drop found it free.
    static WATCHED: RefCell<(Option<flui_rendering::pipeline::WeakPipelineCell>, Vec<bool>)> =
        const { RefCell::new((None, Vec::new())) };
}

/// An annotation whose `Drop` records whether the pipeline was free.
#[derive(Debug)]
struct DropProbe;

impl Drop for DropProbe {
    fn drop(&mut self) {
        WATCHED.with(|watched| {
            let mut watched = watched.borrow_mut();
            let free = watched
                .0
                .as_ref()
                .and_then(flui_rendering::pipeline::WeakPipelineCell::upgrade)
                .map(|cell| cell.is_free());
            if let Some(free) = free {
                watched.1.push(free);
            }
        });
    }
}

/// The version a newly applied one replaces drops once the pipeline is free:
/// an annotation it held last runs its `Drop`, user code, with no borrow of
/// the pipeline live. Each row drives the frames another way a test kit
/// offers.
///
/// Red-check: drop the replaced version inside the `with_mut` that reports
/// the applied scene, or apply inside `run_cell_frame`'s checkout (the drop
/// finds the pipeline borrowed).
#[test]
fn a_replaced_version_drops_outside_the_pipeline_borrow() {
    use flui_objects::RenderAnnotatedRegion;
    use std::sync::Arc;

    type Driver = fn(&mut SceneHost, &PipelineCell);
    let drivers: [(&str, Driver); 2] = [
        ("drive_cell", |host, cell| {
            let (painted, _) = host.drive_cell(cell, |writer| cell.run_frame(writer));
            painted.expect("the frame runs");
        }),
        ("run_cell_frame", |host, cell| {
            host.run_cell_frame(cell).expect("the frame runs");
        }),
    ];
    for (name, frame) in drivers {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(RenderAnnotatedRegion::new(Arc::new(DropProbe)))
                .label("region")
                .child(box_node(RenderSizedBox::fixed(10.0, 10.0))),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(50.0, 50.0))));
        let region = registry.get("region").expect("labelled");
        let cell = PipelineCell::new(owner);
        let mut host = SceneHost::new();
        WATCHED.with(|watched| *watched.borrow_mut() = (Some(cell.downgrade()), Vec::new()));

        frame(&mut host, &cell);
        // A renewed scene keeps nothing of the last version, so the version
        // the watches hold is the last holder of the first annotation.
        drop(
            host.owner_mut()
                .renew(flui_layer::ResyncReason::RasterReset),
        );
        cell.with_mut(|owner| {
            update_render_object::<RenderAnnotatedRegion>(owner, region, |region| {
                region.set_value(Arc::new(DropProbe))
            });
        });
        frame(&mut host, &cell);

        let drops = WATCHED.with(|watched| std::mem::take(&mut watched.borrow_mut().1));
        WATCHED.with(|watched| watched.borrow_mut().0 = None);
        assert!(!drops.is_empty(), "{name}: a replaced annotation dropped");
        assert!(
            drops.iter().all(|free| *free),
            "{name}: each annotation dropped with the pipeline free: {drops:?}"
        );
    }
}

/// A patch painted and never reported applied holds the only copy of what it
/// recorded once the annotation it read is replaced. The next paint gives it
/// up; the annotation drops when the next patch opens, with the pipeline
/// free.
///
/// Red-check: drop the unapplied patch's records inside the paint pass (the
/// drop finds the pipeline borrowed).
#[test]
fn an_unapplied_patch_drops_outside_the_pipeline_borrow() {
    use flui_objects::{RenderAnnotatedRegion, RenderRepaintBoundary};
    use std::sync::Arc;

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    // Under a boundary of its own, so its content is a record the patch keeps.
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(RenderRepaintBoundary::new()).child(
            box_node(RenderAnnotatedRegion::new(Arc::new(DropProbe)))
                .label("region")
                .child(box_node(RenderSizedBox::fixed(10.0, 10.0))),
        ),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(50.0, 50.0))));
    let region = registry.get("region").expect("labelled");
    let cell = PipelineCell::new(owner);
    let mut host = SceneHost::new();
    WATCHED.with(|watched| *watched.borrow_mut() = (Some(cell.downgrade()), Vec::new()));
    let replace = || {
        cell.with_mut(|owner| {
            update_render_object::<RenderAnnotatedRegion>(owner, region, |region| {
                region.set_value(Arc::new(DropProbe))
            });
        });
    };

    let (painted, _) = host.drive_cell(&cell, |writer| cell.run_frame(writer));
    painted.expect("the frame runs");
    // Painted and never applied: the patch alone holds this annotation once
    // the region reads another.
    replace();
    cell.run_frame(&mut host.owner_mut().writer())
        .expect("the frame runs");
    replace();
    cell.run_frame(&mut host.owner_mut().writer())
        .expect("the frame runs");
    // Opening the next patch drops what the last painter discarded.
    host.owner_mut().writer();

    let drops = WATCHED.with(|watched| std::mem::take(&mut watched.borrow_mut().1));
    WATCHED.with(|watched| watched.borrow_mut().0 = None);
    assert!(
        !drops.is_empty(),
        "the unapplied patch's annotation dropped"
    );
    assert!(
        drops.iter().all(|free| *free),
        "each annotation dropped with the pipeline free: {drops:?}"
    );
}

/// `LeaderGeometry::origin` is in logical pixels: a scale-factor change alone
/// queues nothing for a stationary leader, while a logical move whose device
/// pixel corner stays unchanged (x = 20 at scale 1 to x = 10 at scale 2)
/// queues a delivery and reports the new logical origin.
#[test]
fn logical_origin_survives_scale_factor_change() {
    use flui_foundation::geometry::Point;

    let scene = Scene::new(10.0);
    scene.shift(20.0);
    let watch = scene.watch(scene.link);
    let (count, _listening) = counted(&watch);

    scene.paint();
    scene.complete();
    assert_eq!(count.get(), 1);
    assert_eq!(
        watch.geometry().and_then(|g| g.origin),
        Some(Point::new(20.0, 0.0)),
        "initial logical origin at scale 1"
    );

    // Scale 1 -> 2 with no logical move: device origin moves 20 -> 40, but
    // logical origin stays 20, so nothing is queued or delivered.
    scene.set_scale(2.0);
    scene.paint();
    scene.complete();
    assert_eq!(
        count.get(),
        1,
        "stationary leader queues no delivery on scale change"
    );
    assert_eq!(
        watch.geometry().and_then(|g| g.origin),
        Some(Point::new(20.0, 0.0)),
        "logical origin stays 20 at scale 2"
    );

    // Reset to scale 1 at x = 20 (still stationary logically).
    scene.set_scale(1.0);
    scene.paint();
    scene.complete();
    assert_eq!(count.get(), 1);

    // Move x = 20 -> 10 while scaling 1 -> 2: device origin stays 20, yet the
    // logical origin changed and must be delivered.
    scene.shift(10.0);
    scene.set_scale(2.0);
    scene.paint();
    scene.complete();
    assert_eq!(
        count.get(),
        2,
        "logical move canceled in device pixels is reported"
    );
    assert_eq!(
        watch.geometry().and_then(|g| g.origin),
        Some(Point::new(10.0, 0.0)),
    );

    // A watch registered after the frame at scale 2 reads the logical origin
    // directly from the committed scene.
    let late = scene.watch(scene.link);
    assert_eq!(
        late.geometry().and_then(|g| g.origin),
        Some(Point::new(10.0, 0.0)),
    );
}

/// Leaving the scene and returning at the same geometry before a deferred
/// post-frame delivery runs advances `absence_epoch`, so listeners can tell an
/// offstage round trip apart from a steady leader.
#[test]
fn absence_epoch_advances_across_deferred_offstage_round_trip() {
    use flui_objects::RenderOffstage;

    let link = LayerLink::new();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(RenderOffstage::new(false)).label("gate").child(
            box_node(RenderLeaderLayer::new(link))
                .child(box_node(RenderSizedBox::fixed(10.0, 20.0))),
        ),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let cell = PipelineCell::new(owner);
    let mut host = SceneHost::new();
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("no live owner frame");
    let gate = registry.get("gate").expect("labelled");
    let watch = cell.watch_leader(link, frame.post_frame_handle());
    let (count, _listening) = counted(&watch);

    host.run_cell_frame(&cell).expect("frame 1");
    frame
        .drive_frame(Instant::now(), || {}, || {})
        .expect("complete 1");
    assert_eq!(count.get(), 1);
    let initial_geometry = watch.geometry();
    let initial_epoch = watch.absence_epoch();
    assert!(initial_geometry.is_some());

    // Leave the scene without draining the post-frame lane (simulating a
    // deferred delivery), then return at the exact same geometry.
    cell.with_mut(|owner| {
        update_render_object::<RenderOffstage>(owner, gate, |g| g.set_offstage(true));
    });
    host.run_cell_frame(&cell).expect("frame 2 (offstage)");
    cell.with_mut(|owner| {
        update_render_object::<RenderOffstage>(owner, gate, |g| g.set_offstage(false));
    });
    host.run_cell_frame(&cell).expect("frame 3 (returned)");

    // Now drain the deferred delivery: geometry matches initial, yet
    // absence_epoch has incremented by 1.
    frame
        .drive_frame(Instant::now(), || {}, || {})
        .expect("complete deferred");
    assert_eq!(count.get(), 2);
    assert_eq!(watch.geometry(), initial_geometry);
    assert_eq!(watch.absence_epoch(), initial_epoch + 1);
}

/// A clip's rect moves while the leader keeps its size and its corner, and
/// then a rotation about the leader's corner turns it while its size, its
/// corner and its clip stay: each frame is heard once, with the new clip and
/// the new transform, and a steady frame after each is not.
///
/// Red-check: leave `clip` or `transform` out of `LeaderGeometry`'s
/// comparison (a frame that changes only it is not heard).
#[test]
fn a_leader_watch_reports_a_change_of_its_clip_and_transform() {
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_objects::{RenderAlign, RenderClipRect, RenderColoredBox, RenderTransform};
    use flui_painting::Alignment;

    let link = LayerLink::new();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(RenderAlign::new(Alignment::TOP_LEFT)).child(
            box_node(
                RenderClipRect::hard_edge()
                    .with_clip_shape(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0)),
            )
            .label("clip")
            .child(
                box_node(RenderTransform::identity()).label("turn").child(
                    box_node(RenderLeaderLayer::new(link))
                        .child(box_node(RenderColoredBox::red(80.0, 60.0))),
                ),
            ),
        ),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    let clip = registry.get("clip").expect("labelled");
    let turn = registry.get("turn").expect("labelled");
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let cell = PipelineCell::new(owner);
    let mut host = SceneHost::new();
    let watch = cell.watch_leader(link, frame.post_frame_handle());
    let (heard, _listening) = counted(&watch);
    let mut frame_of = |cell: &PipelineCell| {
        host.run_cell_frame(cell).expect("the frame runs");
        frame
            .drive_frame(Instant::now(), || {}, || {})
            .expect("live owner frame");
    };

    frame_of(&cell);
    let first = watch.geometry().expect("the leader is painted");
    assert_eq!(heard.get(), 1);
    assert_eq!(first.clip, Rect::from_ltrb(0.0, 0.0, 100.0, 100.0));
    assert_eq!(first.transform, Some(Matrix4::IDENTITY));

    cell.with_mut(|owner| {
        update_render_object::<RenderClipRect>(owner, clip, |clip| {
            clip.set_clip_shape(Some(Rect::from_ltrb(0.0, 0.0, 40.0, 30.0)))
        });
    });
    frame_of(&cell);
    let clipped = watch.geometry().expect("the leader is painted");
    assert_eq!(heard.get(), 2, "a frame that moved only the clip is heard");
    assert_eq!(
        (clipped.size, clipped.origin, clipped.transform),
        (first.size, first.origin, first.transform),
        "premise: the leader kept its size and its place"
    );
    assert_eq!(clipped.clip, Rect::from_ltrb(0.0, 0.0, 40.0, 30.0));
    frame_of(&cell);
    assert_eq!(heard.get(), 2, "a steady frame is not heard");

    let rotation = Matrix4::rotation_z(0.5);
    cell.with_mut(|owner| {
        update_render_object::<RenderTransform>(owner, turn, |turn| turn.set_transform(rotation));
    });
    frame_of(&cell);
    let turned = watch.geometry().expect("the leader is painted");
    assert_eq!(
        heard.get(),
        3,
        "a frame that only turned the leader is heard"
    );
    assert_eq!(
        (turned.size, turned.clip),
        (clipped.size, clipped.clip),
        "premise: the leader kept its size and its clip"
    );
    let corner = turned.origin.expect("a finite chain");
    assert!(
        corner.x.abs() < 1e-9 && corner.y.abs() < 1e-9,
        "premise: the rotation keeps the corner ({corner:?})"
    );
    let transform = turned.transform.expect("a finite chain");
    assert!(
        transform
            .m
            .iter()
            .zip(rotation.m.iter())
            .all(|(a, b)| (a - b).abs() < 1e-9),
        "the watch reports the rotation: {transform:?}"
    );
    frame_of(&cell);
    assert_eq!(heard.get(), 3, "a steady frame is not heard");
}

/// What a watch reports for a leader against what
/// `PipelineOwner::presented_placement` reports for the leader's node: the
/// same transform in every scene, and the same clip in every scene but one.
#[derive(Clone, Copy)]
enum ClipAgreement {
    /// The two clips are equal.
    Same,
    /// The watch reports the clip the scene cuts the leader's pixels with,
    /// and `presented_placement` the narrower approximate paint clip a
    /// viewport gives a child a pinned sliver overlaps.
    PaintClipWider {
        watch: flui_foundation::geometry::Rect,
        presented: flui_foundation::geometry::Rect,
    },
}

/// A watch reports the clip its leader's chain resolves in the scene, the
/// clip that cuts the leader's pixels, at two scale factors. It is the clip
/// `PipelineOwner::presented_placement` reports for the leader's node with no
/// clip, a clip cutting the leader, two nested clips, a clip under a rotation
/// and a viewport scrolled partly past the leader. Under a pinned header the
/// viewport paints with its whole rect while its approximate paint clip
/// leaves out the header's overlap, so the watch reports the whole viewport:
/// a row the header paints over is not clipped away. The transforms agree in
/// every scene.
///
/// Red-check: cut the watch's clip by the presented clip (the pinned row
/// reports `0,40..200,100`), or report no clip on the chain as the window
/// alone (the rows with a clip fail).
#[test]
fn a_watch_reports_its_leaders_paint_clip_which_a_pinned_header_does_not_narrow() {
    use flui_foundation::geometry::{EdgeInsets, Matrix4, Rect};
    use flui_objects::{RenderAlign, RenderConstrainedBox};
    use flui_objects::{
        RenderClipRect, RenderColoredBox, RenderPadding, RenderPinnedHeaderSliver,
        RenderRepaintBoundary, RenderSliverToBoxAdapter, RenderTransform, RenderViewport,
    };
    use flui_painting::Alignment;
    use flui_painting::paint::Clip;
    use flui_rendering::constraints::AxisDirection;
    use flui_rendering::testing::{TreeNode, sliver_node};
    use flui_rendering::view::ScrollPosition;

    fn sized(width: f64, height: f64) -> TreeNode {
        box_node(RenderConstrainedBox::new(BoxConstraints::tight(Size::new(
            width, height,
        ))))
    }

    let leader = |link: LayerLink| {
        box_node(RenderLeaderLayer::new(link))
            .label("leader")
            .child(box_node(RenderColoredBox::red(80.0, 60.0)))
    };
    let close = |a: Rect, b: Rect| {
        [
            (a.left(), b.left()),
            (a.top(), b.top()),
            (a.right(), b.right()),
            (a.bottom(), b.bottom()),
        ]
        .iter()
        .all(|(x, y)| (x - y).abs() < 1e-9)
    };
    type Build = fn(TreeNode) -> TreeNode;
    let scenes: [(&str, Build, ClipAgreement); 6] = [
        (
            "no clip",
            |leader| box_node(RenderPadding::new(EdgeInsets::only_left(20.0))).child(leader),
            ClipAgreement::Same,
        ),
        (
            "a clip cuts it",
            |leader| {
                box_node(RenderPadding::new(EdgeInsets::only_left(20.0))).child(
                    box_node(RenderClipRect::new(Clip::HardEdge))
                        .child(sized(50.0, 30.0).child(leader)),
                )
            },
            ClipAgreement::Same,
        ),
        (
            "two nested clips",
            |leader| {
                box_node(RenderClipRect::new(Clip::HardEdge)).child(
                    sized(70.0, 70.0).child(
                        box_node(RenderPadding::new(EdgeInsets::only_left(30.0))).child(
                            box_node(RenderClipRect::new(Clip::HardEdge))
                                .child(sized(60.0, 40.0).child(leader)),
                        ),
                    ),
                )
            },
            ClipAgreement::Same,
        ),
        (
            "a clip under a rotation",
            |leader| {
                box_node(RenderTransform::new(
                    Matrix4::translation(100.0, 20.0, 0.0) * Matrix4::rotation_z(0.5),
                ))
                .child(
                    box_node(RenderClipRect::new(Clip::HardEdge))
                        .child(sized(50.0, 30.0).child(leader)),
                )
            },
            ClipAgreement::Same,
        ),
        (
            "a viewport scrolled partly past it",
            |leader| {
                sized(200.0, 100.0).child(
                    box_node(RenderViewport::with_offset(
                        AxisDirection::TopToBottom,
                        AxisDirection::LeftToRight,
                        ScrollPosition::fixed(30.0),
                    ))
                    .child(sliver_node(RenderSliverToBoxAdapter::new()).child(leader))
                    .child(
                        sliver_node(RenderSliverToBoxAdapter::new())
                            .child(box_node(RenderColoredBox::red(200.0, 300.0))),
                    ),
                )
            },
            ClipAgreement::Same,
        ),
        (
            "a pinned header overlaps it",
            |leader| {
                sized(200.0, 100.0).child(
                    box_node(RenderViewport::with_offset(
                        AxisDirection::TopToBottom,
                        AxisDirection::LeftToRight,
                        ScrollPosition::fixed(30.0),
                    ))
                    .child(
                        sliver_node(RenderPinnedHeaderSliver::new(
                            flui_objects::HeaderFrameRecord::new(),
                        ))
                        .child(box_node(RenderColoredBox::red(200.0, 40.0))),
                    )
                    .child(sliver_node(RenderSliverToBoxAdapter::new()).child(leader))
                    .child(
                        sliver_node(RenderSliverToBoxAdapter::new())
                            .child(box_node(RenderColoredBox::red(200.0, 300.0))),
                    ),
                )
            },
            ClipAgreement::PaintClipWider {
                watch: Rect::from_ltrb(0.0, 0.0, 200.0, 100.0),
                presented: Rect::from_ltrb(0.0, 40.0, 200.0, 100.0),
            },
        ),
    ];
    for (case, build, agreement) in scenes {
        for dpr in [1.0, 2.0] {
            let link = LayerLink::new();
            let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
            let (root, registry) = tree::mount(
                &mut owner,
                box_node(RenderRepaintBoundary::new()).child(
                    box_node(RenderAlign::new(Alignment::TOP_LEFT)).child(build(leader(link))),
                ),
            );
            owner.set_root_id(Some(root));
            owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
            owner.set_device_pixel_ratio(
                flui_foundation::geometry::DevicePixelRatio::try_new(dpr).expect("valid scale"),
            );
            let leader_id = registry.get("leader").expect("labelled");
            let cell = PipelineCell::new(owner);
            let mut host = SceneHost::new();
            let scheduler = UpdateScheduler::new();
            let frame = OwnerFrame::try_new(&scheduler).expect("no live owner frame");
            let watch = cell.watch_leader(link, frame.post_frame_handle());
            host.run_cell_frame(&cell).expect("the frame runs");
            let geometry = watch.geometry().expect("the leader is painted");
            let presented = cell
                .with_mut(|owner| owner.presented_placement(leader_id))
                .expect("the leader is presented");
            match agreement {
                ClipAgreement::Same => assert!(
                    close(geometry.clip, presented.clip),
                    "{case} at {dpr}: the watch's clip {:?} is the presented clip {:?}",
                    geometry.clip,
                    presented.clip
                ),
                ClipAgreement::PaintClipWider {
                    watch: paint_clip,
                    presented: approximate,
                } => {
                    assert!(
                        close(geometry.clip, paint_clip),
                        "{case} at {dpr}: the watch's clip {:?} is the paint clip {paint_clip:?}",
                        geometry.clip
                    );
                    assert!(
                        close(presented.clip, approximate),
                        "{case} at {dpr}: the presented clip {:?} leaves out the header's \
                         overlap, {approximate:?}",
                        presented.clip
                    );
                }
            }
            let transform = geometry.transform.expect("a finite chain");
            assert!(
                transform
                    .m
                    .iter()
                    .zip(presented.transform.m.iter())
                    .all(|(a, b)| (a - b).abs() < 1e-9),
                "{case} at {dpr}: the watch's transform {transform:?} is the presented one {:?}",
                presented.transform
            );
        }
    }
}
