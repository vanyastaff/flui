//! A `LeaderWatch` hears its leader's geometry change after the frame that
//! painted it, and only then: a steady layout delivers nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::{Listenable, TextDirection};
use flui_layer::LayerLink;
use flui_objects::{
    AnchoredText, RenderFlex, RenderLeaderLayer, RenderParagraph, RenderSizedBox, RenderTransform,
    TextLeader,
};
use flui_painting::typography::TextSpan;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    constraints::BoxConstraints,
    pipeline::{LeaderWatch, PipelineCell, PipelineOwner},
    testing::{SceneHost, TreeNode, box_node, tree, update_render_object},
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
        Self::with_leader(height, |leader| leader)
    }

    /// The scene with the leader held by what `around` puts around it.
    fn with_leader(height: f64, around: impl FnOnce(TreeNode) -> TreeNode) -> Self {
        let link = LayerLink::new();
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderFlex::row()))
                .child(box_node(RenderSizedBox::fixed(0.0, 10.0)).label("lead"))
                .child(around(
                    box_node(Mounted::new(RenderLeaderLayer::new(link)))
                        .child(box_node(RenderSizedBox::fixed(10.0, height)).label("sized")),
                )),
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
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            changed: reading,
/// +            changed: { let live = self.live.borrow(); live.of_link.values().flatten().filter_map(Weak::upgrade).collect() },
/// ```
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

/// A leader in a text is read with its ends and boxes, and a frame that draws it in other boxes
/// inside the same rectangle is heard; one that repaints the text is not.
///
/// Red-check: compare the watched leaders' geometry alone (the second text is not heard).
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        if same_reading(previous, geometry) && *self.parts.borrow() == parts {
/// +        if same_reading(previous, geometry) {
/// ```
#[test]
fn a_watch_hears_other_boxes_in_the_same_rectangle() {
    let link = LayerLink::new();
    let text = |words: &str| {
        let mut text = RenderParagraph::new(TextSpan::new(words), TextDirection::Ltr);
        let _ = text.set_leaders(&[TextLeader::new(link, AnchoredText::Range(0..words.len()))]);
        text
    };
    let first = "mmmmmm\na\nmm";
    let scene = Scene::with_leader(10.0, |_| box_node(text(first)).label("sized"));
    let watch = scene.watch(link);
    let (heard, _listening) = counted(&watch);
    let frame = || {
        scene.paint();
        scene.complete();
    };
    let edit = |change: &dyn Fn(&mut RenderParagraph) -> flui_rendering::RenderUpdateImpact| {
        scene.cell.with_mut(|owner| {
            update_render_object::<RenderParagraph>(owner, scene.sized, change);
        });
    };
    frame();
    let boxes = |watch: &LeaderWatch| {
        let parts = watch.parts().expect("a place in a text has its ends");
        parts.fragments.to_vec()
    };
    let (place, before) = (watch.geometry(), boxes(&watch));
    assert_eq!((heard.get(), before.len()), (1, 3));

    edit(&|text| text.set_selection(Some(0..2)));
    frame();
    assert_eq!(heard.get(), 1, "a repaint moves no box");

    edit(&|text| text.set_text(TextSpan::new("mmmmmm\naa\nm")));
    frame();
    assert_eq!(watch.geometry(), place, "premise: the same rectangle");
    assert_ne!(boxes(&watch), before);
    assert_eq!(heard.get(), 2, "other boxes");
}

/// A frame run on the owner itself, as a harness does, is heard as one of its cell is.
#[test]
fn a_frame_run_without_the_cell_is_heard() {
    let scene = Scene::new(20.0);
    let watch = scene.watch(scene.link);
    let (heard, _listening) = counted(&watch);
    scene.cell.with_mut(|owner| {
        scene
            .host
            .borrow_mut()
            .run_frame(owner)
            .expect("the frame runs");
    });
    scene.complete();
    assert_eq!((heard.get(), height(&watch)), (1, Some(20.0)));
}

/// A link no leader publishes under reads `None` and delivers nothing.
///
/// Red-check: report a watch's last value as a change on every paint.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
///  match (a, b) {
/// -    (None, None) => true,
/// +    (None, None) => false,
/// ```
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
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        if self.queued.replace(true) {
/// +        if false {
/// ```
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
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// +        std::mem::forget(Rc::clone(&entry));
///  LeaderWatch(entry)
/// ```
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
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -                entry.queued.set(false);
///  entry.notifier.notify_listeners();
/// +                entry.queued.set(false);
/// ```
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
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            geometry: Cell::new(geometry),
/// +            geometry: Cell::new(None),
/// ```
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
/// Red-check: compare the size alone (the move is not heard).
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            a.size == b.size
/// +            a.size == b.size || a.size == b.size
/// ```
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
/// the applied scene (the drop finds the pipeline borrowed).
/// ```diff
/// src/pipeline/owner/cell.rs
/// -        if let Some(applied) = self.with_mut(|owner| owner.scene_applied(scene)) {
/// -            applied.announce();
/// -            self.with_mut(PipelineOwner::tell_unheard_tracks);
/// -        }
/// +        self.with_mut(|owner| {
/// +            if let Some(applied) = owner.scene_applied(scene) {
/// +                applied.announce();
/// +                owner.tell_unheard_tracks();
/// +            }
/// +        });
/// ```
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
            box_node(Mounted::new(RenderAnnotatedRegion::new(Arc::new(
                DropProbe,
            ))))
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
            update_render_object::<Mounted<RenderAnnotatedRegion>>(owner, region, |region| {
                region.update(&mut RenderAnnotatedRegion::new(Arc::new(DropProbe)))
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
/// up; the annotation drops with the next patch the scene applies or releases,
/// or when one opens, with the pipeline free.
///
/// Red-check: drop the unapplied patch's records inside the paint pass (the
/// drop finds the pipeline borrowed).
/// ```diff
/// src/pipeline/owner/paint/records.rs
/// -            writer.discard(refreshed.into_content());
/// +            drop(refreshed.into_content());
/// ```
#[test]
fn an_unapplied_patch_drops_outside_the_pipeline_borrow() {
    use flui_objects::{RenderAnnotatedRegion, RenderRepaintBoundary};
    use std::sync::Arc;

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    // Under a boundary of its own, so its content is a record the patch keeps.
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderAnnotatedRegion::new(Arc::new(
                DropProbe,
            ))))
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
            update_render_object::<Mounted<RenderAnnotatedRegion>>(owner, region, |region| {
                region.update(&mut RenderAnnotatedRegion::new(Arc::new(DropProbe)))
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
        box_node(Mounted::new(RenderOffstage::new(false)))
            .label("gate")
            .child(
                box_node(Mounted::new(RenderLeaderLayer::new(link)))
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
        update_render_object::<Mounted<RenderOffstage>>(owner, gate, |gate| {
            gate.update(&mut RenderOffstage::new(true))
        });
    });
    host.run_cell_frame(&cell).expect("frame 2 (offstage)");
    cell.with_mut(|owner| {
        update_render_object::<Mounted<RenderOffstage>>(owner, gate, |gate| {
            gate.update(&mut RenderOffstage::new(false))
        });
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
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -                && rects(a.clip, b.clip)
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -                    (Some(a), Some(b)) => a.m.iter().zip(b.m.iter()).all(|(x, y)| close(*x, *y)),
/// +                    (Some(_), Some(_)) => true,
/// ```
#[test]
fn a_leader_watch_reports_a_change_of_its_clip_and_transform() {
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_objects::{RectClip, RenderAlign, RenderClipRect, RenderColoredBox, RenderTransform};
    use flui_painting::Alignment;
    use flui_painting::paint::Clip;

    let link = LayerLink::new();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, registry) = tree::mount(
        &mut owner,
        box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(
            box_node(Mounted::new(RenderClipRect::of(
                RectClip(Some(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0))),
                Clip::HardEdge,
            )))
            .label("clip")
            .child(
                box_node(Mounted::new(RenderTransform::identity()))
                    .label("turn")
                    .child(
                        box_node(Mounted::new(RenderLeaderLayer::new(link)))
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
        update_render_object::<Mounted<RenderClipRect>>(owner, clip, |clip| {
            clip.update(&mut RenderClipRect::of(
                RectClip(Some(Rect::from_ltrb(0.0, 0.0, 40.0, 30.0))),
                Clip::HardEdge,
            ))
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
        update_render_object::<Mounted<RenderTransform>>(owner, turn, |turn| {
            turn.update(&mut RenderTransform::new(rotation))
        });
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
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            Some(clip) => window.intersect(&clip),
/// +            Some(_) => Some(window),
/// ```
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
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(width, height)),
        )))
    }

    let leader = |link: LayerLink| {
        box_node(Mounted::new(RenderLeaderLayer::new(link)))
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
            |leader| {
                box_node(Mounted::new(RenderPadding::new(EdgeInsets::only_left(
                    20.0,
                ))))
                .child(leader)
            },
            ClipAgreement::Same,
        ),
        (
            "a clip cuts it",
            |leader| {
                box_node(Mounted::new(RenderPadding::new(EdgeInsets::only_left(
                    20.0,
                ))))
                .child(
                    box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge)))
                        .child(sized(50.0, 30.0).child(leader)),
                )
            },
            ClipAgreement::Same,
        ),
        (
            "two nested clips",
            |leader| {
                box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge))).child(
                    sized(70.0, 70.0).child(
                        box_node(Mounted::new(RenderPadding::new(EdgeInsets::only_left(
                            30.0,
                        ))))
                        .child(
                            box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge)))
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
                box_node(Mounted::new(RenderTransform::new(
                    Matrix4::translation(100.0, 20.0, 0.0) * Matrix4::rotation_z(0.5),
                )))
                .child(
                    box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge)))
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
                box_node(Mounted::new(RenderRepaintBoundary)).child(
                    box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT)))
                        .child(build(leader(link))),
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

/// A leader moved to offsets whose device pixels at a ratio that is not a
/// power of two do not divide back to the logical value exactly is not heard
/// when only the ratio changes: a reading apart from the one held by rounding
/// alone is the same reading, and the watch keeps the value it holds.
///
/// Red-check: compare readings bit for bit (a ratio of 1.1 moves the
/// logical transform and clip by a unit in the last place).
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -const ROUNDING: f64 = 1e-9;
/// +const ROUNDING: f64 = 0.0;
/// ```
#[test]
fn a_stationary_leader_is_not_heard_at_a_new_scale_factor() {
    for shift in [7.0, 13.7, 33.3, 101.9] {
        let scene = Scene::new(10.3);
        scene.shift(shift);
        let watch = scene.watch(scene.link);
        let (count, _listening) = counted(&watch);
        scene.paint();
        scene.complete();
        assert_eq!(count.get(), 1, "at {shift}: the first frame");
        let held = watch.geometry();
        for scale in [1.1, 1.3, 2.625, 1.7, 1.0] {
            scene.set_scale(scale);
            scene.paint();
            scene.complete();
            assert_eq!(
                count.get(),
                1,
                "at {shift}: a ratio of {scale} alone is not a change"
            );
            assert_eq!(watch.geometry(), held, "at {shift}: the value held stays");
        }
        scene.shift(shift + 1.0);
        scene.set_scale(1.1);
        scene.paint();
        scene.complete();
        assert_eq!(count.get(), 2, "at {shift}: a move at a new ratio is heard");
    }
}

/// The geometry a watch reads for the leader `build` wraps, in a window of
/// `window` logical pixels at `dpr` device pixels each.
fn geometry_in(
    window: Size,
    dpr: f64,
    build: impl FnOnce(flui_rendering::testing::TreeNode) -> flui_rendering::testing::TreeNode,
) -> Option<flui_rendering::pipeline::LeaderGeometry> {
    use flui_objects::{RenderAlign, RenderColoredBox};
    use flui_painting::Alignment;

    let link = LayerLink::new();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root, _registry) = tree::mount(
        &mut owner,
        box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(build(
            box_node(Mounted::new(RenderLeaderLayer::new(link)))
                .child(box_node(RenderColoredBox::red(80.0, 60.0))),
        )),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(window)));
    owner.set_device_pixel_ratio(
        flui_foundation::geometry::DevicePixelRatio::try_new(dpr).expect("valid scale"),
    );
    let cell = PipelineCell::new(owner);
    let mut host = SceneHost::new();
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("no live owner frame");
    let watch = cell.watch_leader(link, frame.post_frame_handle());
    host.run_cell_frame(&cell).expect("the frame runs");
    watch.geometry()
}

/// The window cuts the leader's clip: with no clip on the chain the clip is
/// the window, 300 by 200; a clip around a leader 80 by 60 at (250, 150)
/// is cut to the window's corner (250, 150) to (300, 200), at every ratio;
/// a clip that only touches the window's left edge leaves `Rect::ZERO`.
///
/// Red-check: leave the window out of the clip, or swap its width and
/// height (the window reads 200 by 300).
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            Some(clip) => window.intersect(&clip),
/// +            Some(clip) => Some(clip),
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        let window = Rect::from_origin_size(Point::ZERO, window);
/// +        let window = Rect::from_origin_size(Point::ZERO, Size::new(window.height, window.width));
/// ```
#[test]
fn a_watch_cuts_its_leaders_clip_by_the_window() {
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_objects::{RectClip, RenderClipRect, RenderTransform};
    use flui_painting::paint::Clip;

    let close = |a: Rect, b: Rect| {
        (a.left() - b.left()).abs() < 1e-9
            && (a.top() - b.top()).abs() < 1e-9
            && (a.right() - b.right()).abs() < 1e-9
            && (a.bottom() - b.bottom()).abs() < 1e-9
    };
    for dpr in [1.0, 1.1, 2.0] {
        let unclipped = geometry_in(Size::new(300.0, 200.0), dpr, |leader| {
            box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
                250.0, 150.0, 0.0,
            ))))
            .child(leader)
        })
        .expect("the leader is painted");
        assert_eq!(
            unclipped.clip,
            Rect::from_ltrb(0.0, 0.0, 300.0, 200.0),
            "at {dpr}: no clip leaves the window"
        );

        let cut = geometry_in(Size::new(300.0, 200.0), dpr, |leader| {
            box_node(Mounted::new(RenderTransform::new(Matrix4::translation(
                250.0, 150.0, 0.0,
            ))))
            .child(box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge))).child(leader))
        })
        .expect("the leader is painted");
        let expected = Rect::from_ltrb(250.0, 150.0, 300.0, 200.0);
        assert!(
            close(cut.clip, expected),
            "at {dpr}: the window cuts the clip to {expected:?}, read {:?}",
            cut.clip
        );

        let touching = geometry_in(Size::new(300.0, 200.0), dpr, |leader| {
            box_node(Mounted::new(RenderClipRect::of(
                RectClip(Some(Rect::from_ltrb(-300.0, 0.0, 0.0, 200.0))),
                Clip::HardEdge,
            )))
            .child(leader)
        })
        .expect("the leader is painted");
        assert_eq!(
            touching.clip,
            Rect::ZERO,
            "at {dpr}: a clip that only touches the window leaves nothing"
        );
    }
}

/// A clip a perspective puts partly behind the eye has no rect in the window:
/// the leader under it reads no transform and the clip `Rect::ZERO`, never
/// the window as if it were unclipped. The same clip in front of the eye is
/// read.
///
/// Red-check: read a leader with no place as one under no clip (the clip reads the window).
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        clip: placed.map_or(Rect::ZERO, |(_, clip)| clip),
/// +        clip: placed.map_or(Rect::from_origin_size(Point::ZERO, window), |(_, clip)| clip),
/// ```
#[test]
fn a_clip_behind_the_eye_gives_the_leader_no_place() {
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_objects::{RectClip, RenderClipRect, RenderTransform};
    use flui_painting::paint::Clip;

    // w = 1 + x / 100: at or behind the eye left of x = -100.
    let mut perspective = Matrix4::IDENTITY;
    perspective.m[3] = 0.01;
    let behind = geometry_in(Size::new(300.0, 200.0), 1.0, |leader| {
        box_node(Mounted::new(RenderTransform::new(perspective))).child(
            box_node(Mounted::new(RenderClipRect::of(
                RectClip(Some(Rect::from_ltrb(-200.0, 0.0, 100.0, 100.0))),
                Clip::HardEdge,
            )))
            .child(leader),
        )
    })
    .expect("the leader is painted");
    assert_eq!(behind.transform, None);
    assert_eq!(behind.clip, Rect::ZERO);

    let in_front = geometry_in(Size::new(300.0, 200.0), 1.0, |leader| {
        box_node(Mounted::new(RenderTransform::new(perspective))).child(
            box_node(Mounted::new(RenderClipRect::of(
                RectClip(Some(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0))),
                Clip::HardEdge,
            )))
            .child(leader),
        )
    })
    .expect("the leader is painted");
    assert!(in_front.transform.is_some());
    assert!(
        in_front.clip.width() > 0.0 && in_front.clip.height() > 0.0,
        "{:?}",
        in_front.clip
    );
}

/// A leader 80 by 60 under a perspective, a clip and a transform of its own,
/// each labelled so a test can change it, in a window 400 by 300, with a
/// watch on it and the count of deliveries it heard.
struct Watched {
    cell: PipelineCell,
    host: SceneHost,
    _scheduler: UpdateScheduler,
    frame: OwnerFrame,
    clip: flui_foundation::RenderId,
    shift: flui_foundation::RenderId,
    watch: LeaderWatch,
    heard: Rc<Cell<usize>>,
    _listening: flui_foundation::Subscription,
}

impl Watched {
    fn new(
        perspective: flui_foundation::geometry::Matrix4,
        clip: flui_foundation::geometry::Rect,
        shift: flui_foundation::geometry::Matrix4,
    ) -> Self {
        use flui_objects::{
            RectClip, RenderAlign, RenderClipRect, RenderColoredBox, RenderTransform,
        };
        use flui_painting::Alignment;
        use flui_painting::paint::Clip;

        let link = LayerLink::new();
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(
                box_node(Mounted::new(RenderTransform::new(perspective))).child(
                    box_node(Mounted::new(RenderClipRect::of(
                        RectClip(Some(clip)),
                        Clip::HardEdge,
                    )))
                    .label("clip")
                    .child(
                        box_node(Mounted::new(RenderTransform::new(shift)))
                            .label("shift")
                            .child(
                                box_node(Mounted::new(RenderLeaderLayer::new(link)))
                                    .child(box_node(RenderColoredBox::red(80.0, 60.0))),
                            ),
                    ),
                ),
            ),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(400.0, 300.0))));
        let scheduler = UpdateScheduler::new();
        let frame = OwnerFrame::try_new(&scheduler).expect("no live owner frame");
        let cell = PipelineCell::new(owner);
        let watch = cell.watch_leader(link, frame.post_frame_handle());
        let (heard, listening) = counted(&watch);
        let mut watched = Self {
            cell,
            host: SceneHost::new(),
            _scheduler: scheduler,
            frame,
            clip: registry.get("clip").expect("labelled"),
            shift: registry.get("shift").expect("labelled"),
            watch,
            heard,
            _listening: listening,
        };
        watched.frame();
        watched
    }

    /// Paints what is dirty and completes the frame, which delivers.
    fn frame(&mut self) {
        self.host
            .run_cell_frame(&self.cell)
            .expect("the frame runs");
        self.frame
            .drive_frame(Instant::now(), || {}, || {})
            .expect("live owner frame");
    }

    /// Paints the same scene again.
    fn steady(&mut self) {
        self.cell
            .with_mut(|owner| owner.mark_needs_paint(owner.root_id().expect("root")));
        self.frame();
    }

    fn set_shift(&mut self, shift: flui_foundation::geometry::Matrix4) {
        let id = self.shift;
        self.cell.with_mut(|owner| {
            update_render_object::<Mounted<RenderTransform>>(owner, id, |transform| {
                transform.update(&mut RenderTransform::new(shift))
            });
        });
        self.frame();
    }

    fn set_clip(&mut self, clip: flui_foundation::geometry::Rect) {
        use flui_objects::{RectClip, RenderClipRect};
        use flui_painting::paint::Clip;

        let id = self.clip;
        self.cell.with_mut(|owner| {
            update_render_object::<Mounted<RenderClipRect>>(owner, id, |shape| {
                shape.update(&mut RenderClipRect::of(
                    RectClip(Some(clip)),
                    Clip::HardEdge,
                ))
            });
        });
        self.frame();
    }

    fn set_scale(&mut self, dpr: f64) {
        let ratio = flui_foundation::geometry::DevicePixelRatio::try_new(dpr).expect("a ratio");
        self.cell
            .with_mut(|owner| owner.set_device_pixel_ratio(ratio));
        self.frame();
    }

    fn geometry(&self) -> flui_rendering::pipeline::LeaderGeometry {
        self.watch.geometry().expect("the leader is painted")
    }
}

/// A clip that covers the window and a leader at its top-left corner.
fn open_clip() -> flui_foundation::geometry::Rect {
    flui_foundation::geometry::Rect::from_ltrb(0.0, 0.0, 400.0, 300.0)
}

/// A leader moved by at most a billionth of a pixel near the origin, or a
/// billionth of its place far from it, is not heard; a move past that is,
/// and so is a drift that passes it in steps under it, since the watch
/// compares with the value it holds. Each pair of places stands on the
/// bound a mutation of the tolerance moves: exactly a billionth from zero,
/// a pixel's worth of tolerance at half a pixel, and a pair a billionth of
/// the larger place apart but more than a billionth of the smaller.
///
/// Red-check: compare with `<`, scale the tolerance by the smaller place or
/// by none below a pixel, or replace the value held at each reading.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        |x: f64, y: f64| x == y || (x - y).abs() <= ROUNDING * x.abs().max(y.abs()).max(1.0);
/// +        |x: f64, y: f64| x == y || (x - y).abs() < ROUNDING * x.abs().max(y.abs()).max(1.0);
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        |x: f64, y: f64| x == y || (x - y).abs() <= ROUNDING * x.abs().max(y.abs()).max(1.0);
/// +        |x: f64, y: f64| x == y || (x - y).abs() <= ROUNDING * x.abs().min(y.abs()).max(1.0);
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        |x: f64, y: f64| x == y || (x - y).abs() <= ROUNDING * x.abs().max(y.abs()).max(1.0);
/// +        |x: f64, y: f64| x == y || (x - y).abs() <= ROUNDING * x.abs().max(y.abs());
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
///  if same_reading(previous, geometry) && *self.parts.borrow() == parts {
/// +            self.geometry.set(geometry);
/// ```
#[test]
fn a_watch_hears_a_move_past_rounding_and_not_one_within_it() {
    use flui_foundation::geometry::Matrix4;

    let mut watched = Watched::new(
        Matrix4::IDENTITY,
        open_clip(),
        Matrix4::translation(0.0, 0.0, 0.0),
    );
    assert_eq!(watched.heard.get(), 1, "the first frame");
    assert_eq!(
        watched.watch.absence_epoch(),
        0,
        "a new watch has seen no absence"
    );
    // (x, heard): each place the leader moves to, and whether that frame is
    // heard against the value held.
    let steps: [(f64, bool); 9] = [
        (1e-9, false),
        (2e-9, true),
        (2.6e-9, false),
        (3.2e-9, true),
        (0.5, true),
        (0.5 + 1.2e-9, true),
        (100.025_999_899_974, true),
        (100.026, false),
        (100.026, false),
    ];
    for (x, heard) in steps {
        let before = watched.heard.get();
        let held = watched.geometry();
        watched.set_shift(Matrix4::translation(x, 0.0, 0.0));
        assert_eq!(
            watched.heard.get(),
            before + usize::from(heard),
            "a move to {x:e} from {:?}",
            held.origin
        );
        if !heard {
            assert_eq!(watched.geometry(), held, "at {x:e} the value held stays");
        }
    }
}

/// A clip that moves one edge alone, the leader staying, is heard for each
/// edge.
///
/// Red-check: leave one edge out of the clip's comparison.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            close(a.left(), b.left())
/// +            true
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            && close(a.top(), b.top())
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            && close(a.right(), b.right())
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            && close(a.bottom(), b.bottom())
/// ```
#[test]
fn a_watch_hears_each_edge_of_its_clip_alone() {
    use flui_foundation::geometry::{Matrix4, Rect};

    let mut watched = Watched::new(
        Matrix4::IDENTITY,
        Rect::from_ltrb(10.0, 10.0, 150.0, 150.0),
        Matrix4::translation(20.0, 20.0, 0.0),
    );
    for (edge, clip) in [
        ("left", Rect::from_ltrb(15.0, 10.0, 150.0, 150.0)),
        ("top", Rect::from_ltrb(15.0, 15.0, 150.0, 150.0)),
        ("right", Rect::from_ltrb(15.0, 15.0, 140.0, 150.0)),
        ("bottom", Rect::from_ltrb(15.0, 15.0, 140.0, 140.0)),
    ] {
        let before = watched.heard.get();
        let held = watched.geometry();
        watched.set_clip(clip);
        let now = watched.geometry();
        assert_eq!(
            (now.size, now.origin, now.transform),
            (held.size, held.origin, held.transform),
            "premise: the {edge} edge moved alone"
        );
        assert_eq!(now.clip, clip, "the clip read");
        assert_eq!(
            watched.heard.get(),
            before + 1,
            "the {edge} edge alone is heard"
        );
    }
}

/// A stationary leader under a clip whose edges do not divide back exactly
/// at a ratio that is not a power of two is not heard when only the ratio
/// changes: the clip read is the one held to rounding.
///
/// Red-check: compare the clip bit for bit.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -                && rects(a.clip, b.clip)
/// +                && a.clip == b.clip
/// ```
#[test]
fn a_stationary_clip_is_not_heard_at_a_new_scale_factor() {
    use flui_foundation::geometry::{Matrix4, Rect};

    let mut watched = Watched::new(
        Matrix4::IDENTITY,
        Rect::from_ltrb(3.3, 7.7, 101.9, 133.7),
        Matrix4::translation(13.7, 33.3, 0.0),
    );
    let held = watched.geometry();
    for scale in [1.1, 1.3, 2.625, 1.7, 0.3, 1.0] {
        watched.set_scale(scale);
        assert_eq!(
            watched.heard.get(),
            1,
            "a ratio of {scale} alone is not a change"
        );
        assert_eq!(watched.geometry(), held, "at {scale}: the value held stays");
    }
}

/// A clip that leaves a sliver under a pixel is that sliver, along either
/// axis; one that only touches the window's top edge leaves `Rect::ZERO`.
///
/// Red-check: drop a clip under a pixel, or keep one of no height.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        .filter(|clip| clip.width() > 0.0 && clip.height() > 0.0)
/// +        .filter(|clip| clip.width() >= 1.0 && clip.height() >= 1.0)
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -        .filter(|clip| clip.width() > 0.0 && clip.height() > 0.0)
/// +        .filter(|clip| clip.width() > 0.0)
/// ```
#[test]
fn a_watch_keeps_a_sliver_of_clip_and_drops_one_of_no_area() {
    use flui_foundation::geometry::{Matrix4, Rect};

    for (case, clip, expected) in [
        (
            "half a pixel wide",
            Rect::from_ltrb(10.0, 10.0, 10.5, 50.0),
            Rect::from_ltrb(10.0, 10.0, 10.5, 50.0),
        ),
        (
            "half a pixel tall",
            Rect::from_ltrb(10.0, 10.0, 50.0, 10.5),
            Rect::from_ltrb(10.0, 10.0, 50.0, 10.5),
        ),
        (
            "touching the window's top",
            Rect::from_ltrb(0.0, -300.0, 400.0, 0.0),
            Rect::ZERO,
        ),
    ] {
        let watched = Watched::new(Matrix4::IDENTITY, clip, Matrix4::IDENTITY);
        assert_eq!(watched.geometry().clip, expected, "{case}");
    }
}

/// A leader whose corner a perspective puts behind the eye has no origin; a
/// steady frame then is not heard, nor one at a new scale factor, which reads
/// the leader again. Under a clip partly behind the eye it has no transform;
/// neither frame is heard then, while a move of its
/// corner along either axis is, and so is its corner leaving for behind the
/// eye. A clip that leaves nothing and then has no rect at all is heard,
/// its corner and clip unchanged.
///
/// Red-check: count an absent origin or transform as unlike another absent
/// one, or leave out the origin or one of its coordinates when there is no
/// transform.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
///  && match (a.origin, b.origin) {
/// -                    (None, None) => true,
/// +                    (None, None) => false,
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
///  && match (a.transform, b.transform) {
/// -                    (None, None) => true,
/// +                    (None, None) => false,
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -                    (Some(a), Some(b)) => close(a.x, b.x) && close(a.y, b.y),
/// +                    (Some(a), Some(b)) => close(a.x, b.x),
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -                    (Some(a), Some(b)) => close(a.x, b.x) && close(a.y, b.y),
/// +                    (Some(a), Some(b)) => close(a.y, b.y),
/// ```
#[test]
fn a_watch_compares_an_absent_origin_or_transform() {
    use flui_foundation::geometry::{Matrix4, Rect};

    let mut behind = Matrix4::IDENTITY;
    // w = x / 100 - 1: the corner (0, 0) is behind the eye, the clip right
    // of x = 100 in front of it.
    behind.m[3] = 0.01;
    behind.m[15] = -1.0;
    let mut watched = Watched::new(
        behind,
        Rect::from_ltrb(150.0, 0.0, 300.0, 100.0),
        Matrix4::IDENTITY,
    );
    let geometry = watched.geometry();
    assert!(
        geometry.origin.is_none() && geometry.transform.is_some(),
        "premise: no origin, a transform: {geometry:?}"
    );
    watched.steady();
    watched.set_scale(1.3);
    assert_eq!(watched.heard.get(), 1, "no origin twice is not a change");

    // w = 1 + x / 100: the clip reaches behind the eye left of x = -100.
    let mut perspective = Matrix4::IDENTITY;
    perspective.m[3] = 0.01;
    let mut watched = Watched::new(
        perspective,
        Rect::from_ltrb(-200.0, 0.0, 100.0, 100.0),
        Matrix4::IDENTITY,
    );
    assert_eq!(watched.geometry().transform, None, "premise: no transform");
    watched.steady();
    watched.set_scale(1.3);
    assert_eq!(watched.heard.get(), 1, "no transform twice is not a change");
    for (case, shift) in [
        ("along x", Matrix4::translation(10.0, 0.0, 0.0)),
        ("along y", Matrix4::translation(10.0, 10.0, 0.0)),
        ("behind the eye", Matrix4::translation(-150.0, 10.0, 0.0)),
    ] {
        let before = watched.heard.get();
        let held = watched.geometry();
        watched.set_shift(shift);
        let now = watched.geometry();
        assert_eq!(
            (now.size, now.transform, now.clip),
            (held.size, None, Rect::ZERO),
            "premise: {case} moves the corner alone"
        );
        assert_eq!(
            watched.heard.get(),
            before + 1,
            "a corner moved {case} is heard"
        );
    }
    assert_eq!(watched.geometry().origin, None, "premise: behind the eye");

    let mut watched = Watched::new(
        perspective,
        Rect::from_ltrb(0.0, 500.0, 50.0, 600.0),
        Matrix4::IDENTITY,
    );
    let held = watched.geometry();
    assert!(
        held.transform.is_some() && held.clip == Rect::ZERO,
        "premise: a transform and a clip below the window: {held:?}"
    );
    watched.set_clip(Rect::from_ltrb(-200.0, 500.0, 50.0, 600.0));
    let now = watched.geometry();
    assert_eq!(
        (now.size, now.origin, now.transform, now.clip),
        (held.size, held.origin, None, Rect::ZERO),
        "premise: only the transform went"
    );
    assert_eq!(watched.heard.get(), 2, "a transform gone is heard");
}

/// At a ratio under one a leader whose corner is finite in device pixels can
/// stand past the largest finite logical value: a transform whose `w` is
/// 1e-307 puts the corner at 20 / 1e-307 logical pixels, past `f64::MAX`,
/// and at half that in device pixels at a ratio of one half. Its origin is
/// absent, along either axis, rather than published infinite.
///
/// Red-check: check one coordinate of the origin, or none.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            .filter(|origin| origin.x.is_finite() && origin.y.is_finite()),
/// +            .filter(|origin| origin.x.is_finite()),
/// ```
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            .filter(|origin| origin.x.is_finite() && origin.y.is_finite()),
/// +            .filter(|origin| origin.y.is_finite()),
/// ```
#[test]
fn a_corner_past_the_finite_in_logical_pixels_has_no_origin() {
    use flui_foundation::geometry::Matrix4;
    use flui_objects::RenderTransform;

    for (axis, entry) in [("x", 12), ("y", 13)] {
        let mut far = Matrix4::IDENTITY;
        far.m[15] = 1e-307;
        far.m[entry] = 20.0;
        let geometry = geometry_in(Size::new(200.0, 200.0), 0.5, |leader| {
            box_node(Mounted::new(RenderTransform::new(far))).child(leader)
        })
        .expect("the leader is painted");
        assert_eq!(geometry.origin, None, "past the finite along {axis}");
    }
}

/// Leaders in a row, each under a transform of its own, beside a square under one that spins:
/// each in a repaint boundary, or all in one. With the frame the watches deliver in.
struct RowOfLeaders {
    cell: PipelineCell,
    host: SceneHost,
    scheduler: UpdateScheduler,
    frame: OwnerFrame,
    links: Vec<LayerLink>,
    /// The transform over each leader, and the spinner's.
    turns: Vec<flui_foundation::RenderId>,
    spinner: flui_foundation::RenderId,
}

impl RowOfLeaders {
    fn of(count: usize, in_boundaries: bool) -> Self {
        use flui_objects::{RenderColoredBox, RenderRepaintBoundary, RenderTransform};

        let links: Vec<LayerLink> = (0..count).map(|_| LayerLink::new()).collect();
        let turning = |child| {
            let turn = box_node(Mounted::new(RenderTransform::identity())).child(child);
            if in_boundaries {
                box_node(Mounted::new(RenderRepaintBoundary)).child(turn)
            } else {
                turn
            }
        };
        let square = || box_node(RenderColoredBox::red(2.0, 2.0));
        let leader =
            |&link| turning(box_node(Mounted::new(RenderLeaderLayer::new(link))).child(square()));
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, _) = tree::mount(
            &mut owner,
            box_node(Mounted::new(RenderFlex::row()))
                .children(links.iter().map(leader))
                .child(turning(square())),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
        let tree = owner.render_tree();
        let turn_in = |&at: &flui_foundation::RenderId| {
            if in_boundaries {
                tree.children(at)[0]
            } else {
                at
            }
        };
        let mut turns: Vec<_> = tree.children(root).iter().map(turn_in).collect();
        let spinner = turns.pop().expect("the spinner is the last of the row");
        let scheduler = UpdateScheduler::new();
        Self {
            cell: PipelineCell::new(owner),
            host: SceneHost::new(),
            frame: OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame"),
            scheduler,
            turns,
            spinner,
            links,
        }
    }

    fn turn(&self, node: flui_foundation::RenderId, x: f64) {
        self.cell.with_mut(|owner| {
            update_render_object::<Mounted<RenderTransform>>(owner, node, |turn| {
                turn.update(&mut RenderTransform::new(
                    flui_foundation::geometry::Matrix4::translation(x, 0.0, 0.0),
                ))
            });
        });
    }

    /// Runs a frame and its post-frame lane, and answers how many leaders it read.
    fn leaders_read(&mut self) -> u64 {
        let read = |cell: &PipelineCell| cell.with(|owner| owner.probes().leaders_read);
        let before = read(&self.cell);
        self.host
            .run_cell_frame(&self.cell)
            .expect("the frame runs");
        self.frame
            .drive_frame(Instant::now(), || {}, || {})
            .expect("live owner frame");
        read(&self.cell) - before
    }
}

/// A frame reads the leaders it moved, whatever the number watched: none where another
/// boundary spins, one where one leader turns, and none again once its last watch is dropped. At
/// another device pixel ratio and in another window it reads them all.
#[test]
fn a_frame_reads_the_leaders_it_moved_and_no_other() {
    for (count, in_boundaries) in [(10_u32, true), (40, true), (40, false)] {
        let mut row = RowOfLeaders::of(count as usize, in_boundaries);
        let lane = row.frame.post_frame_handle();
        let watch = |link: &LayerLink| row.cell.watch_leader(*link, lane.clone());
        let mut watches: Vec<LeaderWatch> = row.links.iter().map(watch).collect();
        assert_eq!(row.leaders_read(), u64::from(count), "the first frame");
        for step in 1..5 {
            row.turn(row.spinner, f64::from(step));
            assert_eq!(row.leaders_read(), 0, "{count} leaders beside a spinner");
        }
        row.turn(row.turns[3], 5.0);
        assert_eq!(row.leaders_read(), 1, "one of {count} leaders turned");
        let origin = watches[3].geometry().and_then(|geometry| geometry.origin);
        assert_eq!(origin.map(|origin| origin.x), Some(11.0));

        let copy = watches[3].clone();
        drop(watches.remove(3));
        row.turn(row.turns[3], 6.0);
        assert_eq!(row.leaders_read(), 1, "a clone still watches it");
        drop(copy);
        row.turn(row.turns[3], 7.0);
        assert_eq!(row.leaders_read(), 0, "nobody watches it");

        row.cell.with_mut(|owner| {
            let ratio = flui_foundation::geometry::DevicePixelRatio::try_new(2.0);
            owner.set_device_pixel_ratio(ratio.expect("a valid ratio"));
        });
        assert_eq!(row.leaders_read(), u64::from(count) - 1, "at another ratio");

        // The leaders stand where they did; what the window shows of them does not.
        row.cell.with_mut(|owner| {
            let window = BoxConstraints::tight(Size::new(300.0, 200.0));
            owner.set_root_constraints(Some(window));
        });
        assert_eq!(
            row.leaders_read(),
            u64::from(count) - 1,
            "in another window"
        );
        let clip = watches[0].geometry().map(|geometry| geometry.clip.width());
        assert_eq!(clip, Some(300.0));
        assert!(!row.scheduler.is_frame_scheduled());
    }
}

/// Watches of one frame are heard in the order they were made, not the order their leaders
/// stand in the scene.
#[test]
fn watches_are_heard_in_the_order_they_were_made() {
    let mut row = RowOfLeaders::of(8, true);
    let order = [5, 0, 7, 2, 6, 1, 3, 4];
    let heard = Rc::new(RefCell::new(Vec::new()));
    let watches: Vec<_> = order
        .iter()
        .map(|&at| {
            let lane = row.frame.post_frame_handle();
            let watch = row.cell.watch_leader(row.links[at], lane);
            let heard = Rc::clone(&heard);
            let listening = watch.listen(Rc::new(move || heard.borrow_mut().push(at)));
            (watch, listening)
        })
        .collect();
    row.leaders_read();
    assert_eq!(heard.take(), order);
    for at in 0..8 {
        row.turn(row.turns[at], 3.0);
    }
    assert_eq!(row.leaders_read(), 8);
    assert_eq!(heard.take(), order);
    drop(watches);
}

thread_local! {
    /// What [`RunsOnEvent`] runs, once: a subscriber is `Send`, and a pipeline is not.
    static ON_EVENT: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
}

/// A subscriber that runs [`ON_EVENT`] at the first event.
struct RunsOnEvent;

impl tracing::Subscriber for RunsOnEvent {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && *metadata.level() <= tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        if let Some(run) = ON_EVENT.take() {
            run();
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The code a change of a leader runs finds the pipeline free and at the version just applied: a
/// watch it makes starts from the leader's new place. Here it is a subscriber's, told that the
/// first watch's lane is closed.
///
/// Fails against a check that queues its deliveries under the pipeline's borrow, before it holds the
/// version: the watch starts from the place before, and nothing corrects it while the window rests.
#[test]
fn a_watch_made_as_a_change_is_told_starts_from_the_new_scene() {
    let mut row = RowOfLeaders::of(1, true);
    row.leaders_read();
    let _closed = row.cell.watch_leader(row.links[0], closed_lane());
    row.turn(row.turns[0], 7.0);

    let made = Rc::new(RefCell::new(None));
    ON_EVENT.set(Some(Box::new({
        let (cell, made) = (row.cell.clone(), Rc::clone(&made));
        let (link, lane) = (row.links[0], row.frame.post_frame_handle());
        move || {
            assert!(
                !cell.with(PipelineOwner::scene_staged),
                "the pipeline is free"
            );
            *made.borrow_mut() = Some(cell.watch_leader(link, lane));
        }
    })));
    // A second dispatcher keeps the callsites' interest from being cached against another
    // thread's empty default.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    tracing::subscriber::with_default(RunsOnEvent, || {
        tracing::callsite::rebuild_interest_cache();
        row.leaders_read();
    });
    tracing::callsite::rebuild_interest_cache();
    let made = made.take().expect("the subscriber was told");
    let origin = made.geometry().and_then(|geometry| geometry.origin);
    assert_eq!(origin.map(|origin| origin.x), Some(7.0));
}

/// The post-frame lane of a scheduler that is gone.
fn closed_lane() -> flui_scheduler::PostFrameHandle {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    frame.post_frame_handle()
}

/// A panic while the watches of a frame are told of a change takes it from none of them: here a
/// subscriber's, told that the first watch's lane is closed. Each other has its delivery in that
/// frame, and no later one reads the leaders again.
#[test]
fn a_panic_while_watches_are_told_of_a_change_loses_none() {
    use crate::subscriber_panics::PanicsOnEventWith;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let mut row = RowOfLeaders::of(3, true);
    let _first = row.cell.watch_leader(row.links[0], closed_lane());
    let heard = Rc::new(Cell::new(0));
    let watches: Vec<_> = row.links[1..]
        .iter()
        .map(|&link| {
            let watch = row.cell.watch_leader(link, row.frame.post_frame_handle());
            let heard = Rc::clone(&heard);
            let listening = watch.listen(Rc::new(move || heard.set(heard.get() + 1)));
            (watch, listening)
        })
        .collect();
    assert_eq!(row.leaders_read(), 3, "the first frame");
    assert_eq!(heard.take(), 2);

    for &turn in &row.turns {
        row.turn(turn, 3.0);
    }
    // A second dispatcher keeps the callsites' interest from being cached against another
    // thread's empty default.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let unwound = tracing::subscriber::with_default(PanicsOnEventWith("link"), || {
        tracing::callsite::rebuild_interest_cache();
        catch_unwind(AssertUnwindSafe(|| row.host.run_cell_frame(&row.cell)))
    });
    tracing::callsite::rebuild_interest_cache();
    assert!(unwound.is_err(), "the subscriber's panic continues");

    row.turn(row.spinner, 1.0);
    assert_eq!(row.leaders_read(), 0, "the version is held");
    assert_eq!(heard.take(), 2);
    for (at, (watch, _)) in watches.iter().enumerate() {
        let origin = watch.geometry().and_then(|geometry| geometry.origin);
        assert_eq!(origin.map(|origin| origin.x), Some(2.0 * at as f64 + 5.0));
    }
}

/// A leader on a popup's page past the window's edge is heard whole, at its place: a watch that
/// measures what is shown counts it as shown.
///
/// Red-check: cut the clip of a leader on a popup to the window.
/// ```diff
/// src/pipeline/owner/leader_watch.rs
/// -            Some(clip) if placement.on_popup => Some(clip),
/// ```
#[test]
fn a_leader_on_a_popup_past_the_window_is_heard_whole() {
    let popup = flui_foundation::IdMint::new().next().expect("an id");
    let scene = Scene::with_leader(20.0, |leader| {
        box_node(Mounted::new(flui_objects::RenderPopup::new(popup))).child(leader)
    });
    let watch = scene.watch(scene.link);
    scene.shift(300.0);
    scene.paint();
    let heard = watch.geometry().expect("the leader is painted");
    let page = flui_foundation::geometry::Rect::from_xywh(300.0, 0.0, 10.0, 20.0);
    assert_eq!(heard.origin, Some(page.origin()));
    assert_eq!(heard.clip, page);
}
