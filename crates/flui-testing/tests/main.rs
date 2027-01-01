//! Single-binary consolidation of flui-testing's root integration tests.
//!
//! Each former standalone test target linked the full dependency stack
//! separately; compiling them as modules of one `flui_testing_it` binary cuts
//! link time and `target/` disk. Source files stay in place (see
//! `autotests = false` + `[[test]]` in `Cargo.toml`).
//!
//! Convention (mirrors `flui-view/tests/main.rs`): tests that WRITE
//! process-global state get their own [[test]] target instead. The modules
//! here each drive their own host or binding (no singletons, no env vars,
//! no statics) — with one bounded exception worth naming, since it is exactly
//! the kind of thing this convention exists to catch.
//!
//! `log_capture` registers two sentinel dispatchers that live for the process.
//! They are process-wide by necessity — `tracing`'s per-callsite interest cache
//! is — but they hold no state, receive no events, and never occupy the global
//! default subscriber slot, so nothing here can observe another module's
//! capture.

/// Counts what each test thread asks of the heap, so `scenario_frame` holds `Tester::measure`
/// to the counts it reports (ADR-0396 §1); the counters are per thread, so no module sees
/// another's.
#[global_allocator]
static ALLOCATOR: flui_testing::heap::CountingAllocator = flui_testing::heap::CountingAllocator;
#[path = "a11y_query.rs"]
mod a11y_query;
#[path = "activity_results.rs"]
mod activity_results;
#[path = "agent_service.rs"]
mod agent_service;
#[path = "async_driver.rs"]
mod async_driver;
#[path = "background_work.rs"]
mod background_work;
#[path = "capability_seam.rs"]
mod capability_seam;
#[cfg(not(target_arch = "wasm32"))]
#[path = "capture_every.rs"]
mod capture_every;
#[path = "capture_files.rs"]
mod capture_files;
#[cfg(not(target_arch = "wasm32"))]
#[path = "capture_writer.rs"]
mod capture_writer;
#[path = "close_guard.rs"]
mod close_guard;
#[path = "controller_restart.rs"]
mod controller_restart;
#[path = "drawn_window.rs"]
mod drawn_window;
#[path = "first_frame_deferral.rs"]
mod first_frame_deferral;
#[path = "frame_capture.rs"]
mod frame_capture;
#[path = "gesture_alternatives.rs"]
mod gesture_alternatives;
#[path = "headless_host.rs"]
mod headless_host;
#[path = "input_latency.rs"]
mod input_latency;
#[path = "inspect.rs"]
mod inspect;
mod lazy_children;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "lifecycle_panic_containment.rs"]
mod lifecycle_panic_containment;
#[path = "log_capture.rs"]
mod log_capture;
#[path = "motion_gate.rs"]
mod motion_gate;
#[path = "mount_bootstrap.rs"]
mod mount_bootstrap;
#[path = "multi_presentation_clock.rs"]
mod multi_presentation_clock;
#[path = "occluded_window.rs"]
mod occluded_window;
#[path = "opened_windows.rs"]
mod opened_windows;
#[path = "owner_local_write_paths.rs"]
mod owner_local_write_paths;
#[path = "recompute.rs"]
mod recompute;

#[path = "destructor_panic.rs"]
mod destructor_panic;
mod ownership_table;
#[path = "paint_panic.rs"]
mod paint_panic;
#[path = "pointer_script_replay.rs"]
mod pointer_script_replay;
mod popups;
#[cfg(not(target_arch = "wasm32"))]
#[path = "recompute_at_the_end.rs"]
mod recompute_at_the_end;
#[path = "recording.rs"]
mod recording;
#[path = "recording_vocabulary.rs"]
mod recording_vocabulary;
#[path = "recording_vocabulary_table.rs"]
mod recording_vocabulary_table;
#[expect(
    deprecated,
    reason = "ADR-0400: moves to Tester with its lay_out harness"
)]
#[path = "runtime_driver.rs"]
mod runtime_driver;
#[path = "runtime_input_lifecycle.rs"]
mod runtime_input_lifecycle;
#[path = "scenario.rs"]
mod scenario;
#[path = "scenario_frame.rs"]
mod scenario_frame;
#[path = "scenario_inspect.rs"]
mod scenario_inspect;
#[path = "scenario_layout.rs"]
mod scenario_layout;
#[path = "scenario_layout_pin.rs"]
mod scenario_layout_pin;
#[path = "scenario_macro.rs"]
mod scenario_macro;
#[path = "scenario_tree.rs"]
mod scenario_tree;
#[path = "scenario_window.rs"]
mod scenario_window;
#[path = "screen_audit.rs"]
mod screen_audit;
#[path = "scripts.rs"]
mod scripts;
#[path = "self_rescheduling_local_post_frame.rs"]
mod self_rescheduling_local_post_frame;
#[path = "settled_ticking.rs"]
mod settled_ticking;
#[path = "settledness.rs"]
mod settledness;
#[path = "tester.rs"]
#[expect(
    deprecated,
    reason = "the deprecated tester's own suite, until ADR-0400 moves its cases to `scenario::Tester`"
)]
mod tester;
#[path = "tester_scenario.rs"]
mod tester_scenario;
#[path = "tester_verbs.rs"]
mod tester_verbs;
#[path = "text_scale_audit.rs"]
mod text_scale_audit;
#[path = "text_store_kit.rs"]
mod text_store_kit;
#[path = "ticking.rs"]
mod ticking;
#[path = "timer.rs"]
mod timer;
mod trail;
#[path = "window_commands.rs"]
mod window_commands;
#[path = "window_conformance.rs"]
mod window_conformance;
#[path = "window_insets.rs"]
mod window_insets;
#[path = "window_scale_factor.rs"]
mod window_scale_factor;

/// A capture of a panicking `on_complete` closure is kept through the
/// unwind; dropped there, its own panicking `Drop` would abort the process,
/// so the case runs in a child process.
#[test]
fn background_work_callback_keeps_its_captures() {
    flui_foundation::testing::child::of_this_test()
        .run(background_work::an_on_complete_panic_keeps_its_captures);
}
