//! Single-binary consolidation of flui-cli's root integration tests.
//!
//! Each former standalone test target linked the full dependency stack
//! separately; compiling them as modules of one `cli_it` binary cuts
//! link time and `target/` disk. Source files stay in place (see
//! `autotests = false` + `[[test]]` in `Cargo.toml`). All tests here
//! drive the built `flui` binary in subprocesses via assert_cmd, so
//! consolidation does not change any process-level isolation.
//!
//! Convention: tests that WRITE process-global state live in their own
//! [[test]] target instead — process isolation beats opt-in locking.
//! (flui-cli currently has none; see flui-view's error_view_recovery
//! for the reference case.)

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
#[path = "cli_add.rs"]
mod cli_add;
#[path = "cli_agent.rs"]
mod cli_agent;
#[path = "cli_analyze.rs"]
mod cli_analyze;
#[path = "cli_build.rs"]
mod cli_build;
mod cli_build_pgo;
mod cli_check;
#[path = "cli_completions.rs"]
mod cli_completions;
#[path = "cli_create.rs"]
mod cli_create;
#[path = "cli_devices.rs"]
mod cli_devices;
#[path = "cli_doctor.rs"]
mod cli_doctor;
#[path = "cli_drive.rs"]
mod cli_drive;
mod cli_drive_explore;
mod cli_drive_session;
mod cli_drive_trace;
mod cli_drive_trace_show;
#[path = "cli_errors.rs"]
mod cli_errors;
mod cli_inspect;
#[path = "cli_live_agent.rs"]
mod cli_live_agent;
#[path = "cli_live_device.rs"]
mod cli_live_device;
#[path = "cli_live_package.rs"]
mod cli_live_package;
#[path = "cli_live_talkback.rs"]
mod cli_live_talkback;
#[path = "cli_perf.rs"]
mod cli_perf;
#[path = "cli_platform.rs"]
mod cli_platform;
#[path = "cli_record.rs"]
mod cli_record;
#[path = "cli_run.rs"]
mod cli_run;
#[path = "cli_skills.rs"]
mod cli_skills;
#[path = "cli_test.rs"]
mod cli_test;
#[path = "cli_test_coverage.rs"]
mod cli_test_coverage;
mod cli_test_goldens;
#[path = "cli_test_processes.rs"]
mod cli_test_processes;
#[path = "cli_test_watch.rs"]
mod cli_test_watch;
mod peer;
mod platform_floor;

#[path = "../src/test_cases.rs"]
mod test_cases;
