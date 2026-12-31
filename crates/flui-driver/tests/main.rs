//! `flui-driver`'s integration tests, through its public API.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]

mod aim;
#[cfg(any(unix, windows))]
mod android_device;
mod android_edges;
#[cfg(unix)]
mod android_host;
mod android_lane;
mod android_rules;
mod android_tree;
mod apps;
#[cfg(any(unix, windows))]
mod asked_to_end;
mod chrome_browser;
mod chrome_host;
mod chrome_lane;
mod command_arguments;
mod commands;
mod connection;
mod coordinates;
mod deep_trees;
mod device;
#[cfg(any(unix, windows))]
mod emulation;
#[cfg(any(unix, windows))]
mod events;
mod explore;
// The tests `Found::to_test` writes from failures of the shop, compiled and run here as they were written.
#[rustfmt::skip]
mod explore_generated;
#[rustfmt::skip]
mod explore_generated_end;
#[rustfmt::skip]
mod explore_generated_larger_text;
mod explore_larger_text;
mod explore_stand_in;
mod failure_matrix;
mod fixtures;
#[path = "../examples/scenario_app/form.rs"]
mod form;
mod gesture_conformance;
mod input_holds;
#[cfg(any(target_os = "linux", windows))]
mod input_method_recording;
#[cfg(target_os = "linux")]
mod input_methods;
#[cfg(any(unix, windows))]
mod interrupt;
#[cfg(unix)]
mod ios_simulator;
#[cfg(unix)]
mod ios_simulator_host;
mod ios_simulator_lane;
mod ios_simulator_recorded;
mod ios_simulator_tree;
mod judgement;
#[cfg(any(unix, windows))]
mod launch;
#[cfg(target_os = "linux")]
mod linux_desktop;
#[cfg(target_os = "macos")]
mod macos_desktop;
mod macos_lane;
#[cfg(any(unix, windows))]
mod mcp;
#[cfg(any(unix, windows))]
mod mcp_traces;
#[cfg(any(unix, windows))]
mod mcp_waits;
#[cfg(windows)]
mod microsoft_ime;
#[cfg(windows)]
mod nvda;
mod nvda_log;
#[cfg(target_os = "linux")]
mod orca;
#[cfg(any(unix, windows))]
mod os_answers;
mod page_launch;
mod perf_explain;
mod pixels;
mod policy;
mod press_arguments;
#[rustfmt::skip]
mod press_arguments_generated;
mod private_desktop;
#[cfg(unix)]
mod process_tree;
#[cfg(any(unix, windows))]
mod references;
mod report;
mod scenarios;
#[cfg(any(unix, windows))]
mod session;
#[cfg(any(unix, windows))]
mod socket;
#[cfg(any(target_os = "linux", windows))]
mod spoken;
mod steps;
mod time_line;
mod time_line_file;
mod trace;
mod trace_bounds;
mod trace_codegen;
// The tests `trace::codegen` writes from a trace of the counter, compiled and run here as they were
// written: rustfmt would rewrite what the comparison holds.
#[rustfmt::skip]
mod trace_generated;
#[rustfmt::skip]
mod trace_generated_mounted;
mod trace_privacy;
mod trace_replay;
#[cfg(any(unix, windows))]
mod trace_shown;
mod trace_words;
mod trees;
mod waits;
mod wayland_lane;
#[cfg(windows)]
mod windows_desktop;
mod windows_lane;
#[cfg(target_os = "linux")]
mod x11_desktop;
mod x11_lane;
