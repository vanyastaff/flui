//! The widget harness runs the product frame transaction: every frame of
//! `lay_out` is the UI runtime's `UiRuntime::pump`, so what a UI runtime provides on
//! screen — the root `MediaQuery`, the text-store commit gate, the owner
//! inbox, contained frame failures, the window's cursor — is what a harness
//! test sees.
//!
//! Each test fails against a harness that drives the pipeline itself instead
//! of pumping the UI runtime.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_interaction::events::CursorIcon;
use flui_interaction::focus::FocusNode;
use flui_painting::styling::Color;
use flui_platform::Cursor;
use flui_platform::text::store::{
    LockGrant, LockOutcome, LockTiming, TextStoreError, TextStoreRead, utf16::Utf16Offset,
};
use flui_rendering::{
    BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox,
};
use flui_scheduler::SchedulerPhase;
use flui_testing::a11y::{A11yTree, Action, ActionRequest, TreeId};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::widgets::{ProbeSignals, SignalProbe, lay_out, loose, tight};
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_view::prelude::*;
use flui_view::{RenderView, View};
use flui_widgets::{
    ColoredBox, EditableText, GestureDetector, MouseRegion, Padding, Row, Semantics, SizedBox,
    Text, TextEditingController,
};

// ---------------------------------------------------------------------------
// The root MediaQuery
// ---------------------------------------------------------------------------

/// Records the `MediaQuery` each of its builds reads.
#[derive(Clone, StatelessView)]
struct MediaQueryReader {
    seen: Rc<RefCell<Vec<Option<MediaQueryData>>>>,
}

impl StatelessView for MediaQueryReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.seen.borrow_mut().push(MediaQuery::maybe_of(ctx));
        SizedBox::new(10.0, 10.0)
    }
}

/// The UI runtime wraps the root in the `MediaQuery` it publishes from its
/// window, so a widget under `lay_out` reads the surface it was laid out in.
///
/// Fails against a harness that mounts no ui_runtime: nothing above the root
/// publishes a `MediaQuery`, and the read is `None`.
#[test]
fn lay_out_publishes_the_ui_runtimes_media_query() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let _laid = lay_out(
        MediaQueryReader {
            seen: Rc::clone(&seen),
        },
        tight(320.0, 240.0),
    );

    let data = seen
        .borrow()
        .last()
        .cloned()
        .expect("the reader built")
        .expect("the ui_runtime publishes a root MediaQuery");
    assert_eq!(data.size, Size::new(320.0, 240.0));
}

// ---------------------------------------------------------------------------
// Frames are text-store transactions
// ---------------------------------------------------------------------------

/// A focused field under the harness is the UI runtime's IME client, and a
/// harness frame is its text-store transaction: a lock asked for inside the
/// frame is refused (sync) or queued (async), and the queued grant runs once
/// the pump returns, with the scheduler back in `Idle`.
///
/// Fails against a harness whose presentation owns no text input (the field
/// attaches nowhere, and there is no active store) or whose frame leaves the
/// commit gate open (the async grant runs inside the callback).
#[test]
fn harness_frames_are_text_store_transactions() {
    let controller = TextEditingController::with_text("abc");
    let focus_node = FocusNode::with_debug_label("transaction field");
    let mut laid = flui_testing::widgets::harness::mount_with_ime(EditableText::new(
        controller,
        Rc::clone(&focus_node),
    ));
    let _ = laid.enter_owner_scope(|| focus_node.request_focus());
    laid.tick();
    let store = laid
        .active_text_store()
        .expect("the focused field is the ui_runtime's active IME client");

    let sync_outcome = Rc::new(RefCell::new(None));
    let async_outcome = Rc::new(RefCell::new(None));
    let granted_in_phase = Rc::new(Cell::new(None));
    let scheduler = laid.scheduler().clone();
    let (sync_slot, async_slot, phase_slot) = (
        Rc::clone(&sync_outcome),
        Rc::clone(&async_outcome),
        Rc::clone(&granted_in_phase),
    );
    laid.post_frame_handle()
        .schedule(move |_timing| {
            *sync_slot.borrow_mut() = Some(store.request_lock(
                LockGrant::read(|_: &dyn TextStoreRead| {}),
                LockTiming::Sync,
            ));
            *async_slot.borrow_mut() = Some(store.request_lock(
                LockGrant::read(move |session: &dyn TextStoreRead| {
                    assert_eq!(session.document_len(), Utf16Offset::new(3));
                    phase_slot.set(Some(scheduler.phase()));
                }),
                LockTiming::Async,
            ));
        })
        .expect("the ui_runtime's post-frame lane is alive");
    // A post-frame callback asks for no frame; the test asks for the one it runs after.
    laid.post_frame_handle()
        .schedule_frame()
        .expect("the ui_runtime's presentation is alive");
    laid.tick();

    assert_eq!(
        *sync_outcome.borrow(),
        Some(Err(TextStoreError::SyncLockUnavailable)),
        "a sync lock inside the frame is refused"
    );
    assert_eq!(
        *async_outcome.borrow(),
        Some(Ok(LockOutcome::Deferred)),
        "an async lock inside the frame is queued"
    );
    assert_eq!(
        granted_in_phase.get(),
        Some(SchedulerPhase::Idle),
        "the queued grant ran at the commit anchor, after the frame"
    );
}

/// A pump that unwinds out of a post-frame callback skips its commit anchor,
/// so the async grant that callback queued stays queued; the next pump runs
/// it at its own anchor, back in `Idle`.
///
/// Fails against a harness whose unwind drops the queued grant (it never
/// runs) or leaves the commit gate open (the grant runs inside the unwinding
/// frame, or the next pump runs it inside its frame).
#[test]
fn a_grant_queued_before_an_unwind_runs_at_the_next_pumps_anchor() {
    let controller = TextEditingController::with_text("abc");
    let focus_node = FocusNode::with_debug_label("unwind field");
    let mut laid = flui_testing::widgets::harness::mount_with_ime(EditableText::new(
        controller,
        Rc::clone(&focus_node),
    ));
    let _ = laid.enter_owner_scope(|| focus_node.request_focus());
    laid.tick();
    let store = laid
        .active_text_store()
        .expect("the focused field is the ui_runtime's active IME client");

    let outcome = Rc::new(RefCell::new(None));
    let granted_in_phase = Rc::new(Cell::new(None));
    let scheduler = laid.scheduler().clone();
    let (outcome_slot, phase_slot) = (Rc::clone(&outcome), Rc::clone(&granted_in_phase));
    laid.post_frame_handle()
        .schedule(move |_timing| {
            *outcome_slot.borrow_mut() = Some(store.request_lock(
                LockGrant::read(move |_: &dyn TextStoreRead| {
                    phase_slot.set(Some(scheduler.phase()));
                }),
                LockTiming::Async,
            ));
            panic!("post-frame callback panicked");
        })
        .expect("the ui_runtime's post-frame lane is alive");
    // A post-frame callback asks for no frame; the test asks for the one it runs after.
    laid.post_frame_handle()
        .schedule_frame()
        .expect("the ui_runtime's presentation is alive");

    let raised = catch_unwind(AssertUnwindSafe(|| laid.tick()))
        .expect_err("the post-frame panic unwinds out of the pump");
    assert_eq!(panic_text(&*raised), "post-frame callback panicked");
    assert_eq!(
        *outcome.borrow(),
        Some(Ok(LockOutcome::Deferred)),
        "the lock was asked for inside the frame"
    );
    assert_eq!(
        granted_in_phase.get(),
        None,
        "the unwound pump skipped its commit anchor"
    );

    laid.tick();

    assert_eq!(
        granted_in_phase.get(),
        Some(SchedulerPhase::Idle),
        "the next pump ran the queued grant at its anchor"
    );
}

// ---------------------------------------------------------------------------
// The owner inbox
// ---------------------------------------------------------------------------

fn labelled(detector: GestureDetector) -> Semantics {
    Semantics::new()
        .container(true)
        .child(detector.child(Text::new("Tap")))
}

fn tap_node(tree: &A11yTree) -> flui_testing::a11y::NodeId {
    tree.find_by_label("Tap")
        .unwrap_or_else(|error| panic!("one node labelled \"Tap\": {error}\n{}", tree.describe()))
        .id()
}

/// An assistive-technology action the platform adapter raises on its own
/// thread travels the UI runtime's owner inbox, and the next harness pump applies
/// it (the pump's apply-commands step), which runs the tap and writes its
/// signal.
///
/// Fails against a harness with no owner inbox: no action listener is
/// registered on any window, so there is nothing to call.
#[test]
fn an_action_sent_off_thread_is_applied_by_the_next_harness_pump() {
    let probe = SignalProbe::new(|ProbeSignals { count, .. }| {
        labelled(GestureDetector::new().on_tap(move |ctx| count.update(ctx, |n| *n += 1)))
    });
    let mut laid = lay_out(probe.view(), tight(100.0, 100.0));
    laid.enable_semantics();
    laid.tick();
    let node = tap_node(&laid.a11y_tree().expect("semantics is on"));
    let listener = laid
        .accessibility_action_listener()
        .expect("the ui_runtime registers an action listener on its window");

    std::thread::spawn(move || {
        listener(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: node,
            data: None,
        });
    })
    .join()
    .expect("the adapter thread ran");
    assert_eq!(probe.value(), Ok(0), "the request waits in the owner inbox");

    laid.tick();

    assert_eq!(probe.value(), Ok(1), "the pump applied the queued action");
}

// ---------------------------------------------------------------------------
// Contained frame failures
// ---------------------------------------------------------------------------

/// A 40 × 24 leaf, the root a failing frame is driven over.
#[derive(Debug)]
struct TripwireBox;

impl flui_foundation::inspect::Inspect for TripwireBox {
    fn kind(&self) -> &'static str {
        "TripwireBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for TripwireBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Size::new(40.0, 24.0))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
}

#[derive(Clone)]
struct Tripwire;

impl RenderView for Tripwire {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = TripwireBox;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> TripwireBox {
        TripwireBox
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut TripwireBox,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for Tripwire {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

/// A mounted tripwire, armed and dirty for paint: the next frame drops in its Scene segment, and
/// so does each retry while the returned flag is set (`LaidOut::fail_frames_while`), since the
/// runtime marks the window for a repaint before each retry.
fn armed_tripwire() -> (flui_testing::widgets::LaidOut, Rc<Cell<bool>>) {
    let armed = Rc::new(Cell::new(false));
    let laid = lay_out(Tripwire, tight(40.0, 24.0));
    laid.fail_frames_while(Rc::clone(&armed));
    armed.set(true);
    laid.reassemble_render_tree();
    (laid, armed)
}

/// A frame failure the UI runtime contains is raised by the harness after the
/// pump, with the UI runtime's report: the phase and what failed.
///
/// Fails against a harness that returns from the pump as if nothing
/// happened: the UI runtime reported the failure and kept going.
#[test]
fn a_frame_failure_under_the_harness_is_contained_reported_and_raised() {
    let (mut laid, _armed) = armed_tripwire();

    let raised = catch_unwind(AssertUnwindSafe(|| laid.tick()))
        .expect_err("the contained frame failure is raised");

    let text = panic_text(&*raised);
    assert!(
        text.contains("frame segment panicked in Scene"),
        "the raised panic carries the ui_runtime's report, got {text:?}"
    );
}

/// After a raised failure the harness keeps framing: once the cause is gone
/// the next pump paints, and the earlier failure is not raised again.
///
/// Fails against a harness that keeps the report and raises it on every
/// later pump.
#[test]
fn the_harness_makes_progress_after_a_contained_failure() {
    let (mut laid, armed) = armed_tripwire();
    let _ = catch_unwind(AssertUnwindSafe(|| laid.tick())).expect_err("the armed frame fails");
    let painted = laid.painted_frame_count();

    armed.set(false);
    // The host wakes for the retry when the dropped frame's backoff ends.
    laid.pump_for(flui_runtime::frame_failure::FAILURE_RETRY_CAP);

    assert!(laid.did_paint_last_frame(), "the retried frame paints");
    assert_eq!(laid.painted_frame_count(), painted + 1);
}

/// When a post-frame callback panics in the same pump after the UI runtime
/// contained a failure, the contained failure is what the harness raises.
///
/// Fails against a harness that lets the later unwind through (the
/// callback's text is raised) or loses the report when the pump unwinds.
#[test]
fn a_contained_frame_failure_stays_authoritative_over_a_later_post_frame_panic() {
    let (mut laid, armed) = armed_tripwire();
    let invocations = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&invocations);
    laid.scheduler()
        .add_post_frame_callback(Box::new(move |_timing| {
            called.fetch_add(1, Ordering::SeqCst);
            panic!("post-frame callback panicked");
        }));

    let raised = catch_unwind(AssertUnwindSafe(|| laid.tick()))
        .expect_err("the frame fails twice and raises once");

    let text = panic_text(&*raised);
    assert!(
        text.contains("frame segment panicked in Scene"),
        "got {text:?}"
    );
    assert!(
        !text.contains("post-frame callback panicked"),
        "got {text:?}"
    );
    assert_eq!(
        invocations.load(Ordering::SeqCst),
        1,
        "the unscoped host callback competes in this same pump"
    );
    let painted = laid.painted_frame_count();
    armed.set(false);
    laid.pump_for(flui_runtime::frame_failure::FAILURE_RETRY_CAP);
    assert!(
        laid.did_paint_last_frame(),
        "repair presents after both failures"
    );
    assert_eq!(laid.painted_frame_count(), painted + 1);
    assert_eq!(invocations.load(Ordering::SeqCst), 1);
}

/// A post-frame panic that unwinds out of a harness pump leaves the harness
/// able to paint: the next frame with a dirty render tree paints it.
///
/// Fails against a harness whose unwind leaves the UI runtime's frame latch or
/// pipeline stuck: the later frame paints nothing.
#[test]
fn the_harness_paints_after_a_post_frame_unwind() {
    let (mut laid, armed) = armed_tripwire();
    armed.set(false);
    laid.post_frame_handle()
        .schedule(|_timing| panic!("post-frame callback panicked"))
        .expect("the ui_runtime's post-frame lane is alive");
    let raised = catch_unwind(AssertUnwindSafe(|| laid.tick()))
        .expect_err("the post-frame panic unwinds out of the pump");
    assert_eq!(panic_text(&*raised), "post-frame callback panicked");
    let painted = laid.painted_frame_count();

    laid.reassemble_render_tree();
    laid.tick();

    assert!(
        laid.did_paint_last_frame(),
        "the frame after the unwind paints"
    );
    assert_eq!(laid.painted_frame_count(), painted + 1);
}

// ---------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------

/// A hovered `MouseRegion`'s cursor reaches the UI runtime's window, through the
/// presentation's mouse tracker: a system icon, an application's image and
/// no cursor at all alike, and the arrow comes back once the pointer leaves
/// the region.
///
/// Fails against a harness with no window: the cursor goes nowhere; and,
/// for the image and the hidden cursor, where a region's request carries
/// only an icon.
#[test]
fn mouse_region_cursor_reaches_the_window_through_the_ui_runtime() {
    let image = flui_platform::CursorImage::try_new(2, 2, (1, 1), vec![255; 16])
        .expect("a 2x2 image with its hotspot inside");
    let cases = [
        ("icon", Cursor::Icon(CursorIcon::Pointer)),
        ("image", Cursor::Image(image)),
        ("hidden", Cursor::Hidden),
    ];
    for (case, asked) in cases {
        // Loose: the region keeps its 40 by 40 at the window's top left.
        let laid = lay_out(
            MouseRegion::new()
                .cursor(asked.clone())
                .child(SizedBox::new(40.0, 40.0)),
            loose(100.0),
        );
        assert_eq!(laid.cursor(), Cursor::Icon(CursorIcon::Default), "{case}");

        laid.dispatch_pointer_hover(20.0, 20.0);
        assert_eq!(laid.cursor(), asked, "{case}: over the region");

        laid.dispatch_pointer_hover(80.0, 80.0);
        assert_eq!(
            laid.cursor(),
            Cursor::Icon(CursorIcon::Default),
            "{case}: off the region"
        );
    }
}

/// A region asking for an image over a window that refuses it gets the arrow,
/// not the cursor of the region the pointer came from, whichever refusal: a
/// window that shows no image (`Unsupported`, as its `cursor_image`
/// capability says) and one whose window system fails to make the cursor
/// (`Platform`). Back over the hand, the hand shows again.
///
/// Fails without the fallback: the window keeps the pointing hand; and, with
/// a fallback for `Unsupported` alone, in the `Platform` case.
#[test]
fn a_refused_image_cursor_shows_the_arrow() {
    let windows = [
        (
            "shows no image",
            HeadlessWindow::new(100, 100).without_cursor_images(),
        ),
        (
            "fails to make one",
            HeadlessWindow::new(100, 100).failing_cursor_images(),
        ),
    ];
    for (case, window) in windows {
        let image = flui_platform::CursorImage::try_new(2, 2, (0, 0), vec![255; 16])
            .expect("a 2x2 image with its hotspot inside");
        let mut host = HeadlessHost::new(window);
        host.attach(&Row::new((
            MouseRegion::new()
                .cursor(CursorIcon::Pointer)
                .child(SizedBox::new(40.0, 40.0)),
            MouseRegion::new()
                .cursor(Cursor::Image(image))
                .child(SizedBox::new(40.0, 40.0)),
        )))
        .expect("the tree attaches");
        let _ = host.pump(std::time::Duration::from_millis(16));
        let hover = |x: f64| {
            let mouse = flui_interaction::ids::PointerId::try_from(1).expect("nonzero pointer id");
            let mut event = flui_interaction::events::make_move_event_for_id(
                mouse,
                // The row centres its 40 by 40 regions across its 100 pixels.
                flui_foundation::geometry::Offset::new(x, 50.0),
                flui_interaction::events::PointerKind::Mouse,
            )
            .expect("a finite position");
            if let flui_interaction::events::PointerEvent::Move(update) = &mut event {
                update.buttons = flui_interaction::events::PointerButtons::NONE;
            }
            host.dispatch(flui_platform::PlatformInput::Pointer(event));
        };

        hover(20.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(CursorIcon::Pointer),
            "{case}"
        );

        hover(60.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(CursorIcon::Default),
            "{case}: the image refused"
        );

        hover(20.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(CursorIcon::Pointer),
            "{case}: back over the hand"
        );
    }
}

#[derive(Clone, StatefulView)]
struct ReplacingRenderRoot {
    mode: Rc<Cell<u8>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

struct ReplacingRenderRootState {
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

impl StatefulView for ReplacingRenderRoot {
    type State = ReplacingRenderRootState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ReplacingRenderRootState {
            rebuild: Rc::clone(&self.rebuild),
        }
    }
}

impl ViewState<ReplacingRenderRoot> for ReplacingRenderRootState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.rebuild.borrow_mut() = Some(ctx.rebuild_handle());
    }

    fn build(&self, view: &ReplacingRenderRoot, _ctx: &dyn BuildContext) -> impl IntoView {
        assert_ne!(view.mode.get(), 1, "induced root build failure");
        if view.mode.get() == 2 {
            Padding::all(5.0).child(SizedBox::new(40.0, 30.0)).boxed()
        } else {
            SizedBox::new(20.0, 10.0).boxed()
        }
    }
}

pub fn logical_render_root_tracks_replacement_and_build_recovery() {
    let mode = Rc::new(Cell::new(0));
    let rebuild = Rc::new(RefCell::new(None));
    let mut laid = lay_out(
        ReplacingRenderRoot {
            mode: Rc::clone(&mode),
            rebuild: Rc::clone(&rebuild),
        },
        loose(100.0),
    );
    let initial = laid.root();
    assert_eq!(laid.size(initial), Size::new(20.0, 10.0));
    for next in [2, 1, 0] {
        mode.set(next);
        rebuild
            .borrow()
            .as_ref()
            .expect("root registered its rebuild handle")
            .schedule(RebuildReason::StateChange);
        laid.tick();
        let root = laid.root();
        assert_eq!(root, laid.current_root());
        match next {
            2 => {
                assert_eq!(root, laid.find_by_render_type("RenderPadding"));
                assert_eq!(laid.size(root), Size::new(50.0, 40.0));
                assert_eq!(laid.try_size(initial), None);
            }
            1 => {
                assert_eq!(root, laid.find_by_render_type("RenderErrorBox"));
                assert!(laid.try_size(root).is_some());
            }
            _ => {
                assert_eq!(laid.find_all_by_render_type("RenderErrorBox"), []);
                assert_eq!(root, laid.find_by_render_type("RenderConstrainedBox"));
                assert_eq!(laid.size(root), Size::new(20.0, 10.0));
            }
        }
    }
}

/// A reused probe follows the new owning UI runtime rather than its released signal.
pub fn a_signal_probe_reads_and_writes_its_current_mount_after_remount() {
    let probe = SignalProbe::new(|ProbeSignals { count, .. }| {
        GestureDetector::new()
            .on_tap(move |ctx| count.update(ctx, |value| *value += 1))
            .child(ColoredBox::new(Color::WHITE))
    });
    let mut first = lay_out(probe.view(), tight(100.0, 100.0));
    first.dispatch_pointer_down(50.0, 50.0);
    first.dispatch_pointer_up(50.0, 50.0);
    first.tick();
    assert_eq!(probe.value(), Ok(1));
    drop(first);
    let mut current = lay_out(probe.view(), tight(100.0, 100.0));
    assert_eq!(probe.value(), Ok(0), "the new mount owns a new live signal");
    current.dispatch_pointer_down(50.0, 50.0);
    current.dispatch_pointer_up(50.0, 50.0);
    current.tick();
    assert_eq!(probe.value(), Ok(1));
}

// ---------------------------------------------------------------------------
// The frame report
// ---------------------------------------------------------------------------

/// A swatch whose colour a shared signal picks, so a test can dirty one
/// element between frames.
#[derive(Clone, StatefulView)]
struct Swatch {
    dark: flui_testing::widgets::SharedSignal<bool>,
}

struct SwatchState {
    dark: flui_view::Signal<bool>,
}

impl StatefulView for Swatch {
    type State = SwatchState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SwatchState {
            dark: self.dark.bind(ctx),
        }
    }
}

impl ViewState<Swatch> for SwatchState {
    fn build(&self, _view: &Swatch, ctx: &dyn BuildContext) -> impl IntoView {
        let shade = if self.dark.get(ctx) { 0 } else { 255 };
        SizedBox::new(40.0, 40.0).child(ColoredBox::new(Color::rgb(shade, shade, shade)))
    }
}

/// `pump_report` counts the frame it drove: a change's frame reports its
/// builds, paint and patch, and the frame after it, with nothing to do,
/// reports none of them rather than the change's builds again.
#[test]
fn a_frame_report_counts_only_the_frame_it_drove() {
    let dark = flui_testing::widgets::SharedSignal::new(false);
    let mut laid = lay_out(Swatch { dark: dark.clone() }, tight(40.0, 40.0));
    let frame = std::time::Duration::from_millis(16);

    dark.set(true);
    let changed = laid.pump_report(frame);
    assert!(changed.build.elements_built >= 1, "{changed:#?}");
    assert_eq!(changed.pipeline.frames_produced, 1, "{changed:#?}");
    assert!(changed.pipeline.nodes_painted >= 1, "{changed:#?}");
    assert_eq!(changed.scene.damage_rects, 1, "{changed:#?}");

    let idle = laid.pump_report(frame);
    assert_eq!(idle.build.elements_built, 0, "{idle:#?}");
    assert_eq!(idle.build.builds_run, 0, "{idle:#?}");
    assert_eq!(idle.pipeline.frames_produced, 0, "{idle:#?}");
    assert_eq!(idle.scene.damage_rects, 0, "{idle:#?}");
}

// ---------------------------------------------------------------------------
// Semantics author errors fail a bare host's frame
// ---------------------------------------------------------------------------

/// A link that declares a checked state, which `link` does not support in
/// WAI-ARIA 1.2: the publication leaves it out and reports an author error.
fn checked_link() -> flui_view::BoxedView {
    Semantics::new()
        .role(flui_semantics::SemanticsRole::Link)
        .toggled(flui_semantics::Toggled::On)
        .label("link")
        .child(SizedBox::new(40.0, 24.0))
        .boxed()
}

/// `HeadlessHost::pump` fails the frame that shows two nodes claiming focus, a finding about the
/// tree and not one node, and passes the frames after it, which show nothing new.
#[test]
fn a_bare_host_frame_fails_on_an_ambiguous_focus_once() {
    use flui_testing::host::{HeadlessHost, HeadlessWindow};

    let focused = |label: &'static str| {
        Semantics::new()
            .container(true)
            .focused(true)
            .label(label)
            .child(SizedBox::new(20.0, 20.0))
            .boxed()
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    host.attach(&flui_widgets::Column::new(vec![focused("one"), focused("two")]).boxed())
        .expect("a fresh host has no root");
    host.enable_semantics();
    let frame = std::time::Duration::from_millis(16);
    let payload = catch_unwind(AssertUnwindSafe(|| host.pump(frame)))
        .expect_err("two nodes that claim focus fail the frame");
    assert!(
        panic_text(&*payload).contains("AmbiguousFocus"),
        "the pump raised something else: {}",
        panic_text(&*payload)
    );
    let _ = host.pump(frame);
}

/// `HeadlessHost::pump` fails a frame whose semantics publication found an
/// author error, in whichever window published it, with no widget harness
/// around the host.
///
/// Fails against a host that leaves the check to the widget harness: the
/// frame publishes the link without its state and the pump returns.
#[test]
fn a_bare_host_frame_fails_on_an_attribute_its_role_does_not_support() {
    use flui_testing::host::{HeadlessHost, HeadlessWindow};

    let mut primary = HeadlessHost::new(HeadlessWindow::new(40, 24));
    primary
        .attach(&checked_link())
        .expect("a fresh host has no root");
    primary.enable_semantics();
    let payload = catch_unwind(AssertUnwindSafe(|| {
        primary.pump(std::time::Duration::from_millis(16))
    }))
    .expect_err("the primary window's author error fails its frame");
    assert!(
        panic_text(&*payload).contains("semantics publication found errors"),
        "the pump raised something else: {}",
        panic_text(&*payload)
    );

    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 24));
    host.attach(&SizedBox::new(40.0, 24.0).boxed())
        .expect("a fresh host has no root");
    let second = host.open_window(HeadlessWindow::new(40, 24));
    host.attach_to(second, &checked_link())
        .expect("a freshly opened window has no root yet");
    host.enable_semantics_on(second);
    let payload = catch_unwind(AssertUnwindSafe(|| {
        host.pump(std::time::Duration::from_millis(16))
    }))
    .expect_err("a secondary window's author error fails the frame");
    assert!(
        panic_text(&*payload).contains("InapplicableAttribute"),
        "the pump raised something else: {}",
        panic_text(&*payload)
    );

    // Both windows at once: one failure names both, and neither window's
    // findings are left to fail a later, clean frame.
    let mut both = HeadlessHost::new(HeadlessWindow::new(40, 24));
    both.attach(&checked_link())
        .expect("a fresh host has no root");
    both.enable_semantics();
    let second = both.open_window(HeadlessWindow::new(40, 24));
    both.attach_to(second, &checked_link())
        .expect("a freshly opened window has no root yet");
    both.enable_semantics_on(second);
    let payload = catch_unwind(AssertUnwindSafe(|| {
        both.pump(std::time::Duration::from_millis(16))
    }))
    .expect_err("both windows' author errors fail the frame");
    let text = panic_text(&*payload);
    assert_eq!(
        text.matches("attribute: Toggled").count(),
        2,
        "one failure reports each window's finding: {text}"
    );
    let _clean = both.pump(std::time::Duration::ZERO);
}
