//! flui-animation's integration tests, through the public API only.
//!
//! One binary for the crate (`animation_it`): each suite is a module of this
//! file. `tick_allocation` is a target of its own because it installs a
//! counting `#[global_allocator]`.

#![allow(
    clippy::disallowed_methods,
    reason = "test code catches a panic to assert on it (ADR-0303 §5)"
)]
#![allow(
    clippy::unwrap_used,
    reason = "scenario functions are rows of the contract tables, so clippy no longer sees them as test functions"
)]

#[path = "support/child_process.rs"]
mod child_process;

#[path = "contracts/diagnostics.rs"]
mod diagnostics;

#[path = "support/motion_trace.rs"]
mod motion_trace;

#[path = "contracts/animated_value.rs"]
mod animated_value;

#[path = "contracts/builder.rs"]
mod builder;

#[path = "contracts/controller_sources.rs"]
mod controller_sources;

#[path = "contracts/controller_commands.rs"]
mod controller_commands;

#[path = "contracts/vsync.rs"]
mod vsync;

#[path = "contracts/sampling.rs"]
mod sampling;

#[path = "contracts/controller_robustness.rs"]
mod controller_robustness;

#[path = "contracts/frame_path.rs"]
mod frame_path;

#[path = "contracts/ownership.rs"]
mod ownership;

#[path = "contracts/run_ownership.rs"]
mod run_ownership;

#[path = "contracts/status_delivery.rs"]
mod status_delivery;

#[path = "contracts/status_subscription.rs"]
mod status_subscription;

#[path = "contracts/curve.rs"]
mod curve;

#[path = "contracts/curved.rs"]
mod curved;

#[path = "contracts/curves.rs"]
mod curves;

#[path = "contracts/easing.rs"]
mod easing;

#[path = "contracts/keyframes.rs"]
mod keyframes;

mod derive_motion_value;

#[path = "contracts/motion_clock.rs"]
mod motion_clock;
#[path = "contracts/rest_distance.rs"]
mod rest_distance;

#[path = "contracts/retarget.rs"]
mod retarget;

#[path = "contracts/proxy.rs"]
mod proxy;

#[path = "contracts/simulation.rs"]
mod simulation;

#[path = "contracts/spring.rs"]
mod spring;

#[path = "contracts/tween.rs"]
mod tween;

/// Execute every named scenario before reporting failures. A failed row's
/// payload is discarded under containment (ADR-0281).
pub(crate) fn run_table(cases: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            failures.push(name);
            flui_foundation::panic::discard_payload(payload);
        }
    }
    assert!(failures.is_empty(), "failed cases: {failures:?}");
}
