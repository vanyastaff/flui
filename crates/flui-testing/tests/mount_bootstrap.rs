//! The mount frame and the frame after it, through the UI runtime's own
//! `UiRuntime::pump`.
//!
//! A tree mounted under a headless host is laid out and painted by the same
//! frame transaction every later frame runs (ADR-0083 §4): the runtime's
//! `RenderView` roots the render tree at the window's size, the caller's root
//! receives its tight size, and a frame with no work submits nothing.
//!
//! The root render element is the legal bare mount: a render element with no
//! element-tree parent, which `render_custody` adopts without a render parent
//! and without reporting an orphan.

use flui_foundation::geometry::Size;
use flui_objects::RenderConstrainedBox;
use flui_rendering::PipelineOwner;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::frame::RenderGeometry;
use flui_testing::log_capture::capture;
use flui_testing::scenario::{Headless, Tester, UnobservedWindow, WindowSpec};
use flui_widgets::SizedBox;

/// The render object at the root of the window's tree and its size.
fn render_root(t: &mut Tester<Headless<UnobservedWindow>>) -> RenderGeometry {
    t.platform().pipeline_owner().with(|owner: &PipelineOwner| {
        let root = owner.root_id();
        let root = root.expect("the mount frame installs a render root");
        RenderGeometry::of(owner, root)
    })
}

#[test]
fn the_mount_frame_installs_the_render_root_at_the_window_size_and_paints() {
    let (mut t, log) =
        capture(|| Tester::mount_unobserved(SizedBox::new(40.0, 25.0), WindowSpec::new(200, 200)));

    assert_eq!(
        log.count_containing("orphan the render object"),
        0,
        "the root render element is a legal bare mount: {log}",
    );
    let root = render_root(&mut t);
    let app = t.frame().only::<Mounted<RenderConstrainedBox>>();
    let app = app.expect("the caller's root is mounted");
    assert_ne!(
        root.render, app.render,
        "the runtime's RenderView roots the render tree, above the caller's root",
    );
    let window = Some(Size::new(200.0, 200.0));
    assert_eq!(
        root.size, window,
        "the mount frame lays the RenderView out at the window's size",
    );
    assert_eq!(
        app.size, window,
        "the caller's root receives the view's tight size on the mount frame",
    );
    assert!(
        t.frame().layer_tree().is_some(),
        "a tree with real geometry submits a frame on its mount",
    );
    t.finish();
}

#[test]
fn a_frame_with_no_work_submits_nothing_and_keeps_the_committed_geometry() {
    let mut t = Tester::mount_unobserved(SizedBox::new(10.0, 10.0), WindowSpec::new(50, 50));
    let mounted = render_root(&mut t);

    t.pump();
    assert_eq!(
        t.frame().report().pipeline.frames_produced,
        0,
        "the runtime submits no frame when nothing needs layout or paint",
    );
    let idle = render_root(&mut t);
    assert_eq!(
        idle.render, mounted.render,
        "the next frame is an ordinary pump: no second mount, no re-rooting",
    );
    assert_eq!(
        idle.size,
        Some(Size::new(50.0, 50.0)),
        "the committed geometry survives a frame with no work",
    );

    t.platform().hot_reload();
    t.pump();
    assert_eq!(
        t.frame().report().pipeline.frames_produced,
        1,
        "a frame with paint work submits again",
    );
    assert_eq!(
        render_root(&mut t).render,
        mounted.render,
        "over the same root"
    );
    t.finish();
}
