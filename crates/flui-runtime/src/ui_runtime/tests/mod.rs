use std::sync::atomic::{AtomicBool, AtomicUsize};

use flui_view::prelude::*;
use flui_widgets::SizedBox;

use super::*;
use crate::testing::ScriptedSink;
use flui_scheduler::__runtime::DriveFrame as _;

static_assertions::assert_not_impl_any!(UiRuntime: Send, Sync);

fn counting_wake() -> (Arc<dyn Fn() + Send + Sync>, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let count_in_wake = Arc::clone(&count);
    (
        Arc::new(move || {
            count_in_wake.fetch_add(1, Ordering::Relaxed);
        }),
        count,
    )
}

/// A headless window as a runner hands it to a UI runtime: the window and the
/// accessibility bridge its backend fixed, read once (what `flui-app`'s
/// `runner::presentation_window` does), so the headless backend's bridge is
/// wired exactly as a production window's would be.
fn test_window() -> crate::presentation::PresentationWindow {
    let host = flui_native::headless_platform()
        .open_window(
            flui_platform::WindowOptions::default(),
            flui_testing::window_handler::RecordingWindowHandler::new(),
        )
        .expect("headless platform should create a test window");
    let accessibility = host.accessibility();
    crate::presentation::PresentationWindow::new(host, accessibility)
}

pub(super) fn new_runtime(wake: Arc<dyn Fn() + Send + Sync>) -> Result<UiRuntime, UiRuntimeError> {
    new_runtime_on(wake, flui_scheduler::ClockSource::Platform)
}

pub(super) fn new_runtime_on(
    wake: Arc<dyn Fn() + Send + Sync>,
    clock: flui_scheduler::ClockSource,
) -> Result<UiRuntime, UiRuntimeError> {
    UiRuntime::try_new(
        test_window(),
        1.0,
        crate::runtime_services::RuntimeHostServices::new(
            wake,
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            clock,
        ),
    )
}

fn new_runtime_with_capacity(
    capacity: usize,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<UiRuntime, UiRuntimeError> {
    UiRuntime::with_capacity(
        capacity,
        test_window(),
        1.0,
        crate::runtime_services::RuntimeHostServices::new(
            wake,
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
}

#[test]
fn full_inbox_retries_outstanding_wake_debt_before_rejecting() {
    let fail_next_wake = Arc::new(AtomicBool::new(true));
    let fail_next_wake_in_callback = Arc::clone(&fail_next_wake);
    let wake_count = Arc::new(AtomicUsize::new(0));
    let wake_count_in_callback = Arc::clone(&wake_count);
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        wake_count_in_callback.fetch_add(1, Ordering::Relaxed);
        assert!(
            !fail_next_wake_in_callback.swap(false, Ordering::Relaxed),
            "initial command wake probe"
        );
    });
    let runtime = new_runtime_with_capacity(1, wake).expect("runtime with one command slot");
    let sender = runtime.command_sender();

    let first = flui_foundation::panic::catch(|| sender.send_assistive_focus(None));
    assert!(
        first.is_err(),
        "the accepted command's first wake must fail"
    );

    let overflow = sender
        .send_assistive_focus(None)
        .expect_err("the accepted command still fills the inbox");
    assert!(matches!(
        overflow,
        CommandSendError::ChannelFull { capacity: 1, .. }
    ));
    assert_eq!(
        wake_count.load(Ordering::Relaxed),
        2,
        "the full path must retry the first command's wake debt"
    );

    assert_eq!(runtime.drain_commands().invoked, 1);
    assert_eq!(
        wake_count.load(Ordering::Relaxed),
        2,
        "successful debt delivery is acknowledged exactly once"
    );
}

// ========================================================================
// Runtime coexistence — UI runtimes in one process share no global state.
// No process-global graph sits behind `UiRuntime`: these tests prove what
// that buys (several runtimes coexist and drop independently) rather than
// asserting the absence of code.
// ========================================================================

fn coexistence_constraints() -> BoxConstraints {
    BoxConstraints::tight(Size::new(200.0, 200.0))
}

/// Runtime A on the test's own thread, UI runtime B constructed, driven, and
/// dropped entirely on a SECOND thread — proving there is no shared
/// mutable state to race on, not merely that construction succeeds.
/// `UiRuntime` stays `!Send` throughout: `ui_runtime_b` never crosses the
/// thread boundary, only its `Send + Sync` wake counter and plain
/// `UiRuntimeId` do, via the join return value.
///
/// A barrier released BEFORE either side's frame work only proves both
/// threads STARTED around the same time — the OS scheduler is free to
/// run one side's whole `draw_frame` to completion before the other
/// even resumes, so the frame TRANSACTIONS themselves might never
/// actually overlap. The rendezvous below fixes that by sitting INSIDE
/// each UI runtime's own `drive_frame` pipeline closure — which
/// `OwnerFrame::drive_frame` guarantees runs during
/// `SchedulerPhase::Frame` (see
/// `the_production_frame_polls_the_ui_runtimes_async_driver_once_before_the_pipeline`)
/// — so neither closure can proceed past the rendezvous until BOTH
/// UI runtimes are provably mid-transaction at the same instant.
/// `std::sync::Barrier` has no timeout, so a regression that stops one
/// side from ever reaching its frame closure would hang the test
/// forever instead of failing it; `rendezvous_or_timeout` below fails
/// loudly on a bounded deadline instead of deadlocking.
#[test]
fn two_ui_runtimes_two_threads_no_shared_state() {
    let parties_arrived = std::sync::atomic::AtomicUsize::new(0);
    let rendezvous_or_timeout = |label: &'static str| {
        parties_arrived.fetch_add(1, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while parties_arrived.load(Ordering::SeqCst) < 2 {
            assert!(
                std::time::Instant::now() < deadline,
                "{label}: rendezvous timed out -- the other ui_runtime's frame \
                 transaction never became concurrently mid-flight"
            );
            std::thread::yield_now();
        }
    };

    let (wake_a, wakes_a) = counting_wake();
    let ui_runtime_a = new_runtime(wake_a).expect("ui_runtime A claims cleanly on this thread");
    let sender_a = ui_runtime_a.command_sender();

    let (wakes_b, ui_runtime_b_id) = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let (wake_b, wakes_b) = counting_wake();
            let ui_runtime_b = new_runtime(wake_b)
                .expect("ui_runtime B claims cleanly on its OWN thread, concurrently with A");
            let sender_b = ui_runtime_b.command_sender();

            sender_b.request_redraw();
            let _ = ui_runtime_b.drain_commands();
            ui_runtime_b
                .owner_frame()
                .drive_frame(
                    flui_scheduler::Instant::now(),
                    || {},
                    || {
                        // Mid-frame rendezvous: cannot return
                        // until ui_runtime A's own closure below has ALSO
                        // reached this point.
                        rendezvous_or_timeout("ui_runtime B");
                        let _ = ui_runtime_b.draw_frame(coexistence_constraints());
                    },
                )
                .expect("runtime B frame");
            (wakes_b.load(Ordering::Relaxed), ui_runtime_b.id())
        });

        sender_a.request_redraw();
        let _ = ui_runtime_a.drain_commands();
        ui_runtime_a
            .owner_frame()
            .drive_frame(
                flui_scheduler::Instant::now(),
                || {},
                || {
                    rendezvous_or_timeout("ui_runtime A");
                    let _ = ui_runtime_a.draw_frame(coexistence_constraints());
                },
            )
            .expect("runtime A frame");

        handle.join().expect("ui_runtime B's thread did not panic")
    });

    assert_eq!(
        wakes_a.load(Ordering::Relaxed),
        1,
        "ui_runtime A's wake counter reflects only its own request"
    );
    assert_eq!(
        wakes_b, 1,
        "ui_runtime B's wake counter reflects only its own request, made on its own thread"
    );
    assert_ne!(ui_runtime_a.id(), ui_runtime_b_id);
}

/// Across two coexisting UI runtimes, dropping UI runtime A must leave UI runtime B's
/// wake counter and inbox completely untouched, and A's own senders must
/// turn `CommandSendError::OwnerGone` rather than silently reaching B.
#[test]
fn dropping_ui_runtime_a_cannot_wake_ui_runtime_b() {
    // Runtime A's own wake counter has nothing left to assert once A is
    // dropped below (its `wake` closure can never fire again); only
    // ui_runtime B's counter is the interesting observable here.
    let (wake_a, _wakes_a) = counting_wake();
    let (wake_b, wakes_b) = counting_wake();
    let ui_runtime_a = new_runtime(wake_a).expect("ui_runtime A");
    let ui_runtime_b = new_runtime(wake_b).expect("ui_runtime B, alongside ui_runtime A");

    let sender_a = ui_runtime_a.command_sender();
    let ui_runtime_b_id_before = ui_runtime_b.id();

    drop(ui_runtime_a);

    assert!(
        matches!(
            sender_a.send_assistive_focus(None),
            Err(CommandSendError::OwnerGone { .. })
        ),
        "a sender into the dropped ui_runtime A must turn OwnerGone"
    );
    assert_eq!(
        wakes_b.load(Ordering::Relaxed),
        0,
        "dropping ui_runtime A must not wake ui_runtime B"
    );
    assert_eq!(
        ui_runtime_b.id(),
        ui_runtime_b_id_before,
        "ui_runtime B is unaffected by ui_runtime A's drop"
    );

    // ui_runtime B's own inbox still drains normally — dropping a SIBLING
    // ui_runtime leaves it fully live, not merely non-crashed.
    let sender_b = ui_runtime_b.command_sender();
    sender_b
        .send_assistive_focus(None)
        .expect("ui_runtime B's inbox has room");
    let report = ui_runtime_b.drain_commands();
    assert_eq!(report.invoked, 1);
    assert_eq!(report.dropped_stale, 0);

    assert_eq!(
        wakes_b.load(Ordering::Relaxed),
        1,
        "only ui_runtime B's own command may wake ui_runtime B"
    );
    assert_eq!(
        ui_runtime_b.gestures().active_pointer_count(),
        0,
        "...nor its gesture arena"
    );
}

// ========================================================================
// `AgentWindow`: an agent's wire read of, and actions on, a
// presentation's committed semantics tree through the owner inbox
// (ADR-0095 §3).
// ========================================================================
mod conversation_leases;
mod lease_table;
mod leased;
pub(crate) use leased::LeasedWindow;
mod agent_act_read;
mod agent_audit;
mod agent_emulation;
mod agent_environment;
mod agent_events;
mod agent_inspect;
mod agent_layout;
mod agent_locate;
mod agent_perf;
mod agent_semantics;
mod agent_stability;
mod agent_time_line;
mod agent_wait;
// The door of an accessibility action tells the tap regions of an activation (ADR-0424 §6).
mod tap_region_activation;

// ========================================================================
// Frame pipeline, first-frame deferral, and AnimationRegistry: `draw_frame_entered`'s
// internal ordering (registry tick before build, the async-driver mid-frame
// slot, the pipeline-failure retry path) and the first-frame deferral gate.
mod frame_pipeline_and_registry;

// ========================================================================
// `UiRuntime::pump`, the frame transaction (ADR-0083 §1): its phases, their
// order, and the frame clock it publishes; and `pump_background`.
// ========================================================================
mod arena_settlement;
mod pump_transaction;

// ========================================================================
// Presentation-owned text input: end-to-end against a headless
// `FakeTextInput`, including ui_runtime-routed
// IME dispatch through `handle_input_entered`.
// ========================================================================
mod external_textures;
mod overlay_style;
mod presentation_text_input;

// ========================================================================
// Presentation forest — isolation suite (ADR-0043 §1)
//
// Production can install multiple presentations, while attaching widget
// content to a secondary remains a test-only seam: a shared UI runtime has
// one sink and one constraints set per frame transaction. These tests exercise the composite
// `GlobalKey` registry and hot-reload fan-out against a genuine N=2
// forest.
// ========================================================================
mod presentation_forest_isolation;

// ========================================================================
// Addressed input/keyboard routing — every
// input/IME delivery lands on exactly the stamped presentation, except
// keyboard, which routes through FocusCoordinator's active presentation
// instead (ADR-0043 §4).
// ========================================================================
mod addressed_input_routing;
// An embedded surface hit-tests the subtree it shows (ADR-0207 §5).
mod embedded_surface_input;
// A popup shows its page from the frame that commits it (ADR-0536 §6).
mod popup_input;

// ========================================================================
// Per-presentation redraw wake — a redraw request that
// dirties one presentation's own pipeline must poke ITS OWN native
// window only, never a sibling's.
// ========================================================================
mod redraw_wake_routing;

// ========================================================================
// Async-task disposition audit (ADR-0043 §5) — a dropped presentation's
// in-flight AsyncDriver task must not reach a live sibling
// ========================================================================
mod async_completion_isolation;

// ========================================================================
// Closing one presentation must be structurally invisible to a
// surviving sibling (ADR-0043's end-state invariant)
// ========================================================================
mod closing_one_presentation_is_invisible_to_siblings;

// ========================================================================
// A handle outliving its UI runtime refuses, typed, and holds nothing of it.
// ========================================================================
mod stale_handles;

/// This module's own red-exploits: the segment gate's poll-decision
/// equivalence table, the close-mid-animation probe, and the
/// zero-produce (demand-driven idle) invariant. Distinct from
/// `frame_pipeline_and_registry` (which pins the deferral/registry
/// behavior) — these are the clock-level guarantees of the
/// segment gate.
// ========================================================================
// Presentation-frame transaction boundary (ADR-0048):
// a frame failure — a structured pipeline error or a panic that escaped
// every inner recovery layer — is contained to the one presentation
// whose frame it was. Siblings keep framing, the process survives, the
// last presented frame is retained (no zero/blank scene is submitted in
// its place), and the failure surfaces through the typed
// `FrameFailureReport` route instead of a silent skip.
// ========================================================================
mod frame_failure_containment;

mod frame_clock_segment_gate;

// ========================================================================
// A GlobalKey read inside a presentation's own frame returns instead of
// re-entering that presentation's frame lock.
// ========================================================================
mod global_key_lookup_during_frame;

// ========================================================================
// Cross-thread signal writes run against the graph that minted the slot,
// in whichever presentation owns it (ADR-0085 §1).
// ========================================================================
#[cfg(feature = "hot-reload")]
mod hot_reload_recovery;
mod signal_write_routing;

// ========================================================================
// Each ui_runtime owns one `TextContext` over the app's `FontCollection`
// (ADR-0416 §3): built at construction, dropped with the ui_runtime, none per
// presentation.
// ========================================================================
mod render_owners;
mod text_context;

// ========================================================================
// The debug overlay is a node of its own: a clip over one chunk of the
// readout, recorded anew each painted frame.
// ========================================================================
mod performance_overlay;

// ========================================================================
// The build banner a development tool reports is a node of its own after
// the readout's, and a press on it is never the application's.
// ========================================================================
mod build_overlay;

// ========================================================================
// The frame overlays a development tool chooses reach the window it
// addressed and ask for a frame.
// ========================================================================
mod debug_overlays;

// ========================================================================
// A face registered on the app's collection re-lays out every ui_runtime's text
// at its next frame (ADR-0416 §2).
// ========================================================================
mod font_registration;

// ========================================================================
// A value the runtime refuses or retires is destroyed under containment, so a
// destructor that panics cannot replace the failure being reported.
// ========================================================================
mod discarded_values;
mod tracing_probes;

mod withdrawal_failure_order;

mod close_settlement;

mod input_recording;
