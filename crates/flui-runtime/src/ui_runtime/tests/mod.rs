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
    UiRuntime::try_new(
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

pub(crate) fn full_inbox_retries_outstanding_wake_debt_before_rejecting() {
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

    let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sender.send_assistive_focus(None)
    }));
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
pub(crate) fn two_ui_runtimes_two_threads_no_shared_state() {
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
pub(crate) fn dropping_ui_runtime_a_cannot_wake_ui_runtime_b() {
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
// Frame pipeline, first-frame deferral, and Vsync: `draw_frame_entered`'s
// internal ordering (vsync tick before build, the async-driver mid-frame
// slot, the pipeline-failure retry path) and the first-frame deferral gate.
mod frame_pipeline_and_vsync;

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
/// `frame_pipeline_and_vsync` (which pins the deferral/vsync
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

#[test]
fn wake_debt_and_signal_write_matrix() {
    crate::table_test::run_table(
        "wake_debt_and_signal_write_matrix",
        &[
            ("signal_write_routing::a_write_to_a_secondary_presentations_signal_rebuilds_its_reader", signal_write_routing::a_write_to_a_secondary_presentations_signal_rebuilds_its_reader as fn()),
            ("signal_write_routing::cross_thread_signal_write_opens_the_owner_writer_source", signal_write_routing::cross_thread_signal_write_opens_the_owner_writer_source as fn()),
            ("signal_write_routing::a_panicking_signal_write_destroys_its_envelope", signal_write_routing::a_panicking_signal_write_destroys_its_envelope as fn()),
            ("signal_write_routing::a_field_written_from_a_worker_marks_that_field_alone", signal_write_routing::a_field_written_from_a_worker_marks_that_field_alone as fn()),
            ("signal_write_routing::a_signal_of_one_window_is_not_writable_while_another_window_builds", signal_write_routing::a_signal_of_one_window_is_not_writable_while_another_window_builds as fn()),
            ("signal_write_routing::stale_signal_command_disposal_panic_rearms_its_fifo_tail", signal_write_routing::stale_signal_command_disposal_panic_rearms_its_fifo_tail as fn()),
            ("signal_write_routing::stale_signal_command_disposal_panic_rearms_a_queued_owner_job", signal_write_routing::stale_signal_command_disposal_panic_rearms_a_queued_owner_job as fn()),
            ("signal_write_routing::a_failed_signal_write_rearm_retries_at_the_next_owner_boundary", signal_write_routing::a_failed_signal_write_rearm_retries_at_the_next_owner_boundary as fn()),
            ("signal_write_routing::an_older_overlapping_wake_cannot_clear_newer_failed_delivery_debt", signal_write_routing::an_older_overlapping_wake_cannot_clear_newer_failed_delivery_debt as fn()),
            ("redraw_wake_routing::a_cross_thread_frame_request_reaches_the_ui_runtimes_platform_wake", redraw_wake_routing::a_cross_thread_frame_request_reaches_the_ui_runtimes_platform_wake as fn()),
            ("redraw_wake_routing::frame_waker_wakes_the_ui_runtime_from_a_worker", redraw_wake_routing::frame_waker_wakes_the_ui_runtime_from_a_worker as fn()),
            ("redraw_wake_routing::a_redraw_requested_after_its_segment_survives_the_frame", redraw_wake_routing::a_redraw_requested_after_its_segment_survives_the_frame as fn()),
            ("redraw_wake_routing::a_tail_panic_whose_wake_panics_keeps_its_report_and_backoff", redraw_wake_routing::a_tail_panic_whose_wake_panics_keeps_its_report_and_backoff as fn()),
            ("redraw_wake_routing::a_mark_after_the_pipeline_requests_the_next_frame", redraw_wake_routing::a_mark_after_the_pipeline_requests_the_next_frame as fn()),
            ("redraw_wake_routing::many_frame_requests_before_a_frame_poke_the_window_once", redraw_wake_routing::many_frame_requests_before_a_frame_poke_the_window_once as fn()),
            ("redraw_wake_routing::a_secondary_presentation_is_laid_out_at_its_own_size", redraw_wake_routing::a_secondary_presentation_is_laid_out_at_its_own_size as fn()),
            ("addressed_input_routing::panicking_keyboard_dispatch_keeps_priority_over_a_panicking_wake", addressed_input_routing::panicking_keyboard_dispatch_keeps_priority_over_a_panicking_wake as fn()),
            #[cfg(feature = "hot-reload")]
            ("hot_reload_recovery::failed_reload_wake_rearms_the_accepted_tail", hot_reload_recovery::failed_reload_wake_rearms_the_accepted_tail as fn()),
            #[cfg(feature = "hot-reload")]
            ("hot_reload_recovery::competing_reload_wakes_preserve_the_first_failure_and_retry", hot_reload_recovery::competing_reload_wakes_preserve_the_first_failure_and_retry as fn()),
            #[cfg(feature = "hot-reload")]
            ("hot_reload_recovery::reassemble_failure_keeps_priority_over_a_failed_rearm", hot_reload_recovery::reassemble_failure_keeps_priority_over_a_failed_rearm as fn()),
            #[cfg(feature = "hot-reload")]
            ("hot_reload_recovery::reassemble_failure_rearms_the_accepted_tail", hot_reload_recovery::reassemble_failure_rearms_the_accepted_tail as fn()),
            #[cfg(feature = "hot-reload")]
            ("hot_reload_recovery::a_hot_reload_renews_every_scene_lineage", hot_reload_recovery::a_hot_reload_renews_every_scene_lineage as fn()),
            ("full_inbox_retries_outstanding_wake_debt_before_rejecting", full_inbox_retries_outstanding_wake_debt_before_rejecting as fn()),
        ],
    );
}

#[test]
fn ui_runtime_and_presentation_isolation_matrix() {
    if let Ok(kind) = std::env::var("FLUI_PRESENTATION_CLOSE_CHILD") {
        closing_one_presentation_is_invisible_to_siblings::run_presentation_close_child(&kind);
        return;
    }
    crate::table_test::run_table(
        "ui_runtime_and_presentation_isolation_matrix",
        &[
            ("exhausted_incarnations_never_alias_previous_ui_runtimes", crate::runtime_services::exhausted_incarnations_never_alias_previous_ui_runtimes as fn()),
            ("addressed_input_routing::input_stamped_for_b_never_reaches_as_arena", addressed_input_routing::input_stamped_for_b_never_reaches_as_arena as fn()),
            ("addressed_input_routing::focus_loss_drops_a_held_open_contact_before_it_replays", addressed_input_routing::focus_loss_drops_a_held_open_contact_before_it_replays as fn()),
            ("addressed_input_routing::host_pause_drops_a_held_open_contact_before_it_replays", addressed_input_routing::host_pause_drops_a_held_open_contact_before_it_replays as fn()),
            ("addressed_input_routing::focus_loss_keeps_a_held_complete_tap_for_replay", addressed_input_routing::focus_loss_keeps_a_held_complete_tap_for_replay as fn()),
            ("addressed_input_routing::a_held_embedded_hover_replays_to_its_surface", addressed_input_routing::a_held_embedded_hover_replays_to_its_surface as fn()),
            ("addressed_input_routing::a_leave_of_the_window_drops_its_held_hover", addressed_input_routing::a_leave_of_the_window_drops_its_held_hover as fn()),
            ("embedded_surface_input::a_press_on_an_embedded_surface_hits_the_subtree_it_shows", embedded_surface_input::a_press_on_an_embedded_surface_hits_the_subtree_it_shows as fn()),
            ("embedded_surface_input::a_still_mouse_on_an_embedded_surface_exits_a_region_a_frame_moves_away", embedded_surface_input::a_still_mouse_on_an_embedded_surface_exits_a_region_a_frame_moves_away as fn()),
            ("embedded_surface_input::a_surface_binds_only_a_live_box_of_its_presentations_tree", embedded_surface_input::a_surface_binds_only_a_live_box_of_its_presentations_tree as fn()),
            ("embedded_surface_input::rebinding_or_releasing_a_surface_ends_what_it_had_open", embedded_surface_input::rebinding_or_releasing_a_surface_ends_what_it_had_open as fn()),
            ("embedded_surface_input::a_surface_call_names_a_hosted_presentation_and_a_bound_surface", embedded_surface_input::a_surface_call_names_a_hosted_presentation_and_a_bound_surface as fn()),
            ("embedded_surface_input::ending_a_surfaces_input_asks_for_a_frame_and_raises_a_handler_panic", embedded_surface_input::ending_a_surfaces_input_asks_for_a_frame_and_raises_a_handler_panic as fn()),
            ("embedded_surface_input::input_that_names_nothing_is_refused_before_it_is_held_or_routed", embedded_surface_input::input_that_names_nothing_is_refused_before_it_is_held_or_routed as fn()),
            ("addressed_input_routing::host_pause_cancels_a_routed_contact_with_a_delivered_cancel", addressed_input_routing::host_pause_cancels_a_routed_contact_with_a_delivered_cancel as fn()),
            ("addressed_input_routing::the_back_button_is_a_back_key", addressed_input_routing::the_back_button_is_a_back_key as fn()),
            ("addressed_input_routing::the_back_button_is_held_apart_from_the_back_key", addressed_input_routing::the_back_button_is_held_apart_from_the_back_key as fn()),
            ("addressed_input_routing::a_pointer_press_hides_keyboard_focus", addressed_input_routing::a_pointer_press_hides_keyboard_focus as fn()),
            ("addressed_input_routing::deactivation_forgets_held_keys", addressed_input_routing::deactivation_forgets_held_keys as fn()),
            ("addressed_input_routing::an_unfocused_snapshot_forgets_held_keys", addressed_input_routing::an_unfocused_snapshot_forgets_held_keys as fn()),
            ("addressed_input_routing::a_sibling_gaining_focus_forgets_held_keys", addressed_input_routing::a_sibling_gaining_focus_forgets_held_keys as fn()),
            ("addressed_input_routing::a_sibling_snapshot_forgets_held_keys", addressed_input_routing::a_sibling_snapshot_forgets_held_keys as fn()),
            ("addressed_input_routing::a_panicking_key_cancel_still_moves_window_focus", addressed_input_routing::a_panicking_key_cancel_still_moves_window_focus as fn()),
            ("addressed_input_routing::a_windows_failure_in_a_pass_nested_in_its_own_stays_its_own", addressed_input_routing::a_windows_failure_in_a_pass_nested_in_its_own_stays_its_own as fn()),
            ("addressed_input_routing::a_report_handler_that_changes_a_window_starts_its_own_pass", addressed_input_routing::a_report_handler_that_changes_a_window_starts_its_own_pass as fn()),
            ("async_completion_isolation::async_completion_after_presentation_teardown_fails_closed_no_sibling_reach", async_completion_isolation::async_completion_after_presentation_teardown_fails_closed_no_sibling_reach as fn()),
            ("closing_one_presentation_is_invisible_to_siblings::closing_presentation_a_leaves_sibling_layer_tree_identical", closing_one_presentation_is_invisible_to_siblings::closing_presentation_a_leaves_sibling_layer_tree_identical as fn()),
            ("closing_one_presentation_is_invisible_to_siblings::presentation_close_retirement_failures_preserve_focus_ime_and_siblings", closing_one_presentation_is_invisible_to_siblings::presentation_close_retirement_failures_preserve_focus_ime_and_siblings as fn()),
            ("global_key_lookup_during_frame::state_read_across_presentations_during_a_segment_resolves", global_key_lookup_during_frame::state_read_across_presentations_during_a_segment_resolves as fn()),
            ("presentation_forest_isolation::sibling_presentations_flush_independently", presentation_forest_isolation::sibling_presentations_flush_independently as fn()),
            ("two_ui_runtimes_two_threads_no_shared_state", two_ui_runtimes_two_threads_no_shared_state as fn()),
            ("dropping_ui_runtime_a_cannot_wake_ui_runtime_b", dropping_ui_runtime_a_cannot_wake_ui_runtime_b as fn()),
            ("stale_handles_refuse_after_the_runtime_drops::rebuild_handle", stale_handles::rebuild_handle as fn()),
            ("stale_handles_refuse_after_the_runtime_drops::command_sender", stale_handles::command_sender as fn()),
            ("stale_handles_refuse_after_the_runtime_drops::signal_write", stale_handles::signal_write as fn()),
            ("stale_handles_refuse_after_the_runtime_drops::writer_source", stale_handles::writer_source as fn()),
            ("stale_handles_refuse_after_the_runtime_drops::post_frame_handle", stale_handles::post_frame_handle as fn()),
        ],
    );
}

#[test]
fn frame_pacing_and_pump_matrix() {
    crate::table_test::run_table(
        "frame_pacing_and_pump_matrix",
        &[
            ("frame_clock_segment_gate::starting_an_idle_presentation_animation_requests_its_first_frame", frame_clock_segment_gate::starting_an_idle_presentation_animation_requests_its_first_frame as fn()),
            ("frame_clock_segment_gate::closed_presentation_animation_cannot_wake_a_surviving_window", frame_clock_segment_gate::closed_presentation_animation_cannot_wake_a_surviving_window as fn()),
            ("frame_clock_segment_gate::an_animation_at_the_in_flight_limit_waits_for_the_settlement", frame_clock_segment_gate::an_animation_at_the_in_flight_limit_waits_for_the_settlement as fn()),
            ("frame_clock_segment_gate::agent_playback_drives_independent_windows_and_one_paused_step_frame", frame_clock_segment_gate::agent_playback_drives_independent_windows_and_one_paused_step_frame as fn()),
            ("frame_clock_segment_gate::agent_playback_resumes_a_paused_stepped_run_at_normal_speed", frame_clock_segment_gate::agent_playback_resumes_a_paused_stepped_run_at_normal_speed as fn()),
            ("frame_clock_segment_gate::gated_presentations_hold_samples_then_catch_up_when_visible", frame_clock_segment_gate::gated_presentations_hold_samples_then_catch_up_when_visible as fn()),
            ("checked_geometry_refusal_acknowledges_the_query_and_keeps_safe_admission", super::preferences::checked_geometry_refusal_acknowledges_the_query_and_keeps_safe_admission as fn()),
            ("newer_geometry_publication_survives_query_and_diagnostic_reentry", super::preferences::tests::newer_geometry_publication_survives_query_and_diagnostic_reentry as fn()),
            ("haptics_preference_suppresses_both_tiers", super::preferences::tests::haptics_preference_suppresses_both_tiers as fn()),
            ("frame_aligned_haptics_play_only_with_a_presented_frame", super::preferences::tests::frame_aligned_haptics_play_only_with_a_presented_frame as fn()),
            ("an_older_or_repeated_preference_revision_is_ignored", super::preferences::tests::an_older_or_repeated_preference_revision_is_ignored as fn()),
            ("frame_clock_segment_gate::segment_runs_iff_woken_or_has_pending_work_over_the_full_table", frame_clock_segment_gate::segment_runs_iff_woken_or_has_pending_work_over_the_full_table as fn()),
            ("frame_clock_segment_gate::n_ticks_under_backpressure_wake_the_platform_exactly_once_then_rearm", frame_clock_segment_gate::n_ticks_under_backpressure_wake_the_platform_exactly_once_then_rearm as fn()),
            ("frame_clock_segment_gate::occlude_then_dirty_then_unocclude_wakes_exactly_once_and_produces_exactly_once", frame_clock_segment_gate::occlude_then_dirty_then_unocclude_wakes_exactly_once_and_produces_exactly_once as fn()),
            ("frame_clock_segment_gate::surface_lost_retry_preserves_the_original_input_epoch_for_the_presented_frame", frame_clock_segment_gate::surface_lost_retry_preserves_the_original_input_epoch_for_the_presented_frame as fn()),
            ("frame_pipeline_and_vsync::attach_root_widget_bootstraps_shared_render_tree", frame_pipeline_and_vsync::attach_root_widget_bootstraps_shared_render_tree as fn()),
            ("frame_pipeline_and_vsync::the_pipeline_and_the_vsync_share_the_presentation_ratio", frame_pipeline_and_vsync::the_pipeline_and_the_vsync_share_the_presentation_ratio as fn()),
            ("frame_pipeline_and_vsync::the_production_frame_polls_the_ui_runtimes_async_driver_once_before_the_pipeline", frame_pipeline_and_vsync::the_production_frame_polls_the_ui_runtimes_async_driver_once_before_the_pipeline as fn()),
            ("frame_pipeline_and_vsync::an_invalid_or_backwards_frame_time_holds_the_animation", frame_pipeline_and_vsync::an_invalid_or_backwards_frame_time_holds_the_animation as fn()),
            ("frame_pipeline_and_vsync::surface_lost_keeps_needs_redraw_armed_for_a_retry", frame_pipeline_and_vsync::surface_lost_keeps_needs_redraw_armed_for_a_retry as fn()),
            ("frame_pipeline_and_vsync::an_unmounted_root_asks_for_the_frame_that_empties_its_semantics", frame_pipeline_and_vsync::an_unmounted_root_asks_for_the_frame_that_empties_its_semantics as fn()),
            ("pump_transaction::pump_post_frame_callback_observes_this_frames_committed_layout", pump_transaction::pump_post_frame_callback_observes_this_frames_committed_layout as fn()),
            ("arena_settlement::a_contest_a_build_leaves_is_settled_in_its_turn", arena_settlement::a_contest_a_build_leaves_is_settled_in_its_turn as fn()),
            ("arena_settlement::a_contest_left_outside_a_frame_is_settled_in_a_background_turn", arena_settlement::a_contest_left_outside_a_frame_is_settled_in_a_background_turn as fn()),
            ("pump_transaction::step_during_a_tick_applies_next_frame", pump_transaction::step_during_a_tick_applies_next_frame as fn()),
            ("pump_transaction::a_stopping_realm_ticks_no_presentation", pump_transaction::a_stopping_realm_ticks_no_presentation as fn()),
            ("presentation_text_input::a_text_store_lock_requested_during_a_frame_is_granted_after_the_drive_returns", presentation_text_input::a_text_store_lock_requested_during_a_frame_is_granted_after_the_drive_returns as fn()),
            ("super::pump::rejected_nested_pump_preserves_outer_commits_and_animation_time", super::pump::rejected_nested_pump_preserves_outer_commits_and_animation_time as fn()),
            ("presentation_text_input::a_window_with_a_text_store_host_takes_input_through_it", presentation_text_input::a_window_with_a_text_store_host_takes_input_through_it as fn()),
            ("presentation_text_input::a_grant_deferred_by_a_panicking_frame_runs_without_another_frame", presentation_text_input::a_grant_deferred_by_a_panicking_frame_runs_without_another_frame as fn()),
            ("presentation_text_input::a_failed_anchor_stays_owed_and_asks_for_a_wake", presentation_text_input::a_failed_anchor_stays_owed_and_asks_for_a_wake as fn()),
            ("presentation_text_input::a_pump_whose_owed_anchor_and_frame_both_fail_resumes_the_anchors_failure", presentation_text_input::a_pump_whose_owed_anchor_and_frame_both_fail_resumes_the_anchors_failure as fn()),
            ("presentation_text_input::a_failure_parked_by_a_platform_grant_reaches_the_next_owner_turn", presentation_text_input::a_failure_parked_by_a_platform_grant_reaches_the_next_owner_turn as fn()),
            ("presentation_text_input::a_press_outside_the_field_commits_the_composition_before_its_handlers", presentation_text_input::a_press_outside_the_field_commits_the_composition_before_its_handlers as fn()),
            ("presentation_text_input::a_press_on_a_surface_the_composition_commit_releases_is_refused", presentation_text_input::a_press_on_a_surface_the_composition_commit_releases_is_refused as fn()),
            ("overlay_style::each_style_change_is_delivered_once", overlay_style::each_style_change_is_delivered_once as fn()),
            ("overlay_style::each_bar_hears_its_own_edge", overlay_style::each_bar_hears_its_own_edge as fn()),
            ("external_textures::a_fed_frame_republishes_the_held_version", external_textures::a_fed_frame_republishes_the_held_version as fn()),
            ("external_textures::a_texture_frame_not_taken_is_published_again", external_textures::a_texture_frame_not_taken_is_published_again as fn()),
            ("external_textures::a_refused_submit_keeps_its_damage_owed", external_textures::a_refused_submit_keeps_its_damage_owed as fn()),
            ("external_textures::a_hidden_texture_repaints_nothing", external_textures::a_hidden_texture_repaints_nothing as fn()),
            ("external_textures::a_frame_fed_during_a_submit_is_still_owed", external_textures::a_frame_fed_during_a_submit_is_still_owed as fn()),
            ("external_textures::a_refused_window_costs_no_texture_frame", external_textures::a_refused_window_costs_no_texture_frame as fn()),
            ("external_textures::a_texture_frame_while_a_new_size_waits_owes_nothing", external_textures::a_texture_frame_while_a_new_size_waits_owes_nothing as fn()),
            ("external_textures::a_shown_refused_version_takes_texture_frames_again", external_textures::a_shown_refused_version_takes_texture_frames_again as fn()),
            ("external_textures::unmounting_the_owner_retires_its_texture", external_textures::unmounting_the_owner_retires_its_texture as fn()),
            ("overlay_style::a_refused_frame_announces_nothing", overlay_style::a_refused_frame_announces_nothing as fn()),
            ("overlay_style::a_detached_presentation_resends_its_style", overlay_style::a_detached_presentation_resends_its_style as fn()),
            ("overlay_style::a_queued_frame_announces_the_style_it_was_painted_with", overlay_style::a_queued_frame_announces_the_style_it_was_painted_with as fn()),
            ("overlay_style::a_panicking_chrome_is_retried_on_the_next_frame", overlay_style::a_panicking_chrome_is_retried_on_the_next_frame as fn()),
            ("overlay_style::a_hover_panic_still_delivers_overlay_style_and_animation_wake", overlay_style::a_hover_panic_still_delivers_overlay_style_and_animation_wake as fn()),
        ],
    );
}

#[test]
fn frame_failure_containment_matrix() {
    if let Ok(kind) = std::env::var("FLUI_OPAQUE_FRAME_CHILD") {
        frame_failure_containment::run_opaque_frame_child(&kind);
        return;
    }
    crate::table_test::run_table(
        "frame_failure_containment_matrix",
        &[
            ("frame_failure_containment::competing_opaque_frame_failures_keep_one_report_and_retry", frame_failure_containment::competing_opaque_frame_failures_keep_one_report_and_retry as fn()),
            ("frame_failure_containment::opaque_diagnostics_cannot_suppress_the_frame_handler", frame_failure_containment::opaque_diagnostics_cannot_suppress_the_frame_handler as fn()),
            ("frame_failure_containment::an_opaque_handler_failure_preserves_frame_recovery", frame_failure_containment::an_opaque_handler_failure_preserves_frame_recovery as fn()),
            ("frame_failure_containment::a_segment_opaque_payload_is_dropped_and_the_frame_recovers", frame_failure_containment::a_segment_opaque_payload_is_dropped_and_the_frame_recovers as fn()),
            ("frame_failure_containment::consecutive_failures_count_up_and_reset_on_a_presented_frame", frame_failure_containment::consecutive_failures_count_up_and_reset_on_a_presented_frame as fn()),
            ("frame_failure_containment::a_panicking_handler_during_a_pipeline_report_is_delivered_once_not_re_reported", frame_failure_containment::a_panicking_handler_during_a_pipeline_report_is_delivered_once_not_re_reported as fn()),
            ("frame_failure_containment::a_panicking_semantics_report_schedules_its_retry", frame_failure_containment::a_panicking_semantics_report_schedules_its_retry as fn()),
            ("frame_failure_containment::a_frame_reports_its_semantics_diagnostics", frame_failure_containment::a_frame_reports_its_semantics_diagnostics as fn()),
            ("frame_failure_containment::a_hover_refresh_a_render_object_panicked_in_is_run_again", frame_failure_containment::a_hover_refresh_a_render_object_panicked_in_is_run_again as fn()),
            ("super::frame_failure_phase_tests::every_segment_phase_survives_unwind_and_retries_to_scene", super::frame_failure_phase_tests::every_segment_phase_survives_unwind_and_retries_to_scene as fn()),
            ("super::frame_failure_phase_tests::a_pipeline_frame_that_unwinds_keeps_its_tree_for_the_retry", super::frame_failure_phase_tests::a_pipeline_frame_that_unwinds_keeps_its_tree_for_the_retry as fn()),
            ("super::frame_failure_paint_tests::a_paint_panic_report_keeps_its_text_under_verbatim_only", super::frame_failure_paint_tests::a_paint_panic_report_keeps_its_text_under_verbatim_only as fn()),
            ("super::frame_failure_paint_tests::a_paint_panic_is_reported_when_the_frame_unwinds_after_paint", super::frame_failure_paint_tests::a_paint_panic_is_reported_when_the_frame_unwinds_after_paint as fn()),
            ("super::frame_failure_paint_tests::a_frame_past_the_report_bound_counts_the_rest_on_its_last_report", super::frame_failure_paint_tests::a_frame_past_the_report_bound_counts_the_rest_on_its_last_report as fn()),
            ("super::frame_failure_recovery_tests::real_build_recovery_is_reported_once_in_the_same_attempt", super::frame_failure_recovery_tests::real_build_recovery_is_reported_once_in_the_same_attempt as fn()),
            ("super::frame_failure_recovery_tests::two_real_recoveries_from_one_attempt_are_delivered_in_production_queue_order", super::frame_failure_recovery_tests::two_real_recoveries_from_one_attempt_are_delivered_in_production_queue_order as fn()),
            ("super::frame_failure_recovery_tests::panicking_handler_does_not_escape_or_duplicate_recovery", super::frame_failure_recovery_tests::panicking_handler_does_not_escape_or_duplicate_recovery as fn()),
            ("super::frame_commit_state_tests::errored_frame_is_uncommitted", super::frame_commit_state_tests::errored_frame_is_uncommitted as fn()),
            ("super::frame_commit_state_tests::deferred_painted_frame_waits_for_the_later_present_to_commit", super::frame_commit_state_tests::deferred_painted_frame_waits_for_the_later_present_to_commit as fn()),
            ("super::frame_commit_state_tests::the_withheld_retry_is_bounded_and_then_waits_out_the_backoff", super::frame_commit_state_tests::the_withheld_retry_is_bounded_and_then_waits_out_the_backoff as fn()),
            ("super::frame_commit_state_tests::a_surface_that_keeps_withholding_frames_is_reported_once", super::frame_commit_state_tests::a_surface_that_keeps_withholding_frames_is_reported_once as fn()),
            ("super::frame_commit_state_tests::a_withholding_surface_backs_off_to_the_ceiling_and_starts_over_once_it_shows", super::frame_commit_state_tests::a_withholding_surface_backs_off_to_the_ceiling_and_starts_over_once_it_shows as fn()),
            ("super::frame_commit_state_tests::a_withheld_frame_commits_nothing_and_holds_input_for_the_frame_that_shows_it", super::frame_commit_state_tests::a_withheld_frame_commits_nothing_and_holds_input_for_the_frame_that_shows_it as fn()),
            ("super::frame_commit_state_tests::a_withheld_frame_takes_no_epoch", super::frame_commit_state_tests::a_withheld_frame_takes_no_epoch as fn()),
            ("super::frame_commit_state_tests::every_presentation_takes_the_next_epoch_of_its_runtime", super::frame_commit_state_tests::every_presentation_takes_the_next_epoch_of_its_runtime as fn()),
            ("super::frame_commit_state_tests::a_settlement_commits_the_revision_its_frame_was_painted_from", super::frame_commit_state_tests::a_settlement_commits_the_revision_its_frame_was_painted_from as fn()),
            ("super::frame_commit_state_tests::a_later_settlement_folds_the_frames_it_superseded", super::frame_commit_state_tests::a_later_settlement_folds_the_frames_it_superseded as fn()),
            ("super::frame_commit_state_tests::a_frame_in_flight_bounds_the_owners_sleep", super::frame_commit_state_tests::a_frame_in_flight_bounds_the_owners_sleep as fn()),
            ("super::frame_commit_state_tests::a_settlement_asks_for_work_the_gate_held_back", super::frame_commit_state_tests::a_settlement_asks_for_work_the_gate_held_back as fn()),
            ("super::frame_commit_state_tests::held_input_waits_for_the_settlement_that_commits_the_tree", super::frame_commit_state_tests::held_input_waits_for_the_settlement_that_commits_the_tree as fn()),
        ],
    );
}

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

#[test]
fn discarded_value_containment_matrix() {
    crate::table_test::run_table(
        "discarded_value_containment_matrix",
        &[
            ("discarded_values::a_refused_command_with_a_panicking_destructor_keeps_the_wake_failure", discarded_values::a_refused_command_with_a_panicking_destructor_keeps_the_wake_failure as fn()),
            ("discarded_values::a_signal_write_with_a_panicking_destructor_keeps_its_first_failure", discarded_values::a_signal_write_with_a_panicking_destructor_keeps_its_first_failure as fn()),
            ("discarded_values::a_failed_frame_failure_handler_is_retired_and_reported", discarded_values::a_failed_frame_failure_handler_is_retired_and_reported as fn()),
        ],
    );
}

mod withdrawal_failure_order;

#[test]
fn frame_failure_order_matrix() {
    crate::table_test::run_table(
        "frame_failure_order_matrix",
        &[
            ("withdrawal_failure_order::a_failed_withdrawal_outranks_a_scene_lost_in_the_sink", withdrawal_failure_order::a_failed_withdrawal_outranks_a_scene_lost_in_the_sink as fn()),
            ("withdrawal_failure_order::a_failed_withdrawal_outranks_a_subscriber_failing_after_the_sink_answered", withdrawal_failure_order::a_failed_withdrawal_outranks_a_subscriber_failing_after_the_sink_answered as fn()),
            ("withdrawal_failure_order::dropping_runtime_concludes_pending_os_drop_and_retires_drag_entries", withdrawal_failure_order::dropping_runtime_concludes_pending_os_drop_and_retires_drag_entries as fn()),
        ],
    );
}

mod close_settlement;

#[test]
fn close_settlement_matrix() {
    crate::table_test::run_table(
        "close_settlement_matrix",
        &[
            ("close_settlement::a_recorded_close_is_due_once_after_its_signal", close_settlement::a_recorded_close_is_due_once_after_its_signal as fn()),
            ("close_settlement::a_panicking_close_waker_is_reported_and_loses_neither_close_nor_waiter", close_settlement::a_panicking_close_waker_is_reported_and_loses_neither_close_nor_waiter as fn()),
            ("close_settlement::a_declined_close_is_reported_with_its_presentation_and_reason", close_settlement::a_declined_close_is_reported_with_its_presentation_and_reason as fn()),
        ],
    );
}

mod input_recording;

#[test]
fn input_recording_matrix() {
    crate::table_test::run_table(
        "input_recording_matrix",
        &[
            (
                "input_recording::a_key_returns_its_handled_verdict_and_records_it",
                input_recording::a_key_returns_its_handled_verdict_and_records_it as fn(),
            ),
            (
                "input_recording::a_recorded_dispatch_that_panicked_is_recorded_then_raised",
                input_recording::a_recorded_dispatch_that_panicked_is_recorded_then_raised
                    as fn(),
            ),
            (
                "input_recording::a_held_press_is_recorded_when_the_commit_replays_it",
                input_recording::a_held_press_is_recorded_when_the_commit_replays_it as fn(),
            ),
            (
                "input_recording::an_assistive_focus_move_is_recorded_for_a_hosted_presentation_only",
                input_recording::an_assistive_focus_move_is_recorded_for_a_hosted_presentation_only
                    as fn(),
            ),
            (
                "input_recording::a_parked_recording_read_gets_the_row_the_owner_records_next",
                input_recording::a_parked_recording_read_gets_the_row_the_owner_records_next
                    as fn(),
            ),
            (
                "input_recording::a_parked_recording_read_sees_the_recording_end",
                input_recording::a_parked_recording_read_sees_the_recording_end as fn(),
            ),
            (
                "input_recording::a_recording_read_with_no_row_queued_returns_none_at_its_deadline",
                input_recording::a_recording_read_with_no_row_queued_returns_none_at_its_deadline
                    as fn(),
            ),
        ],
    );
}
