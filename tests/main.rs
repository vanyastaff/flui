//! The facade's integration tests, through its public API only.
//!
//! One binary for the package (`facade_it`): each suite is a module of this file, so the
//! dependency stack links once. `thread_boundary_ui` (trybuild, a member of nextest's `trybuild`
//! group), `wasm_consumer` (compiled for wasm32 by CI's `wasm-check` job), `perf` (the
//! acceptance application's perf scenarios, which install a counting global allocator) and
//! `golden` (the frames a tester holds against `tests/goldens/`, one test at a time on the
//! adapter its `goldens.toml` names, ADR-0400 §6) are
//! targets of their own.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]

/// Runs every named row of `family`, even after one fails, then panics once
/// naming each failed row with its message. A failed row's payload is
/// discarded under containment (ADR-0281).
pub(crate) fn run_rows(family: &str, rows: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for &(name, row) in rows {
        if let Err(payload) = std::panic::catch_unwind(row) {
            let message = flui_foundation::panic::payload_text(&*payload)
                .unwrap_or("<non-string panic payload>");
            failures.push(format!("  {name}: {message}"));
            flui_foundation::panic::discard_payload(payload);
        }
    }
    assert!(
        failures.is_empty(),
        "{family}: {} of {} rows failed:\n{}",
        failures.len(),
        rows.len(),
        failures.join("\n")
    );
}

// The counter template's tree: `flui::testing` exists only with `testing`, and the tree
// includes an `ElevatedButton`, which needs `material`.
#[cfg(all(feature = "testing", feature = "material"))]
mod agent_workflow;

// As above, and a build that keeps the places of its code, as one with debug assertions does.
#[cfg(all(feature = "testing", feature = "material", debug_assertions))]
mod agent_trail;

// The GPU readback of update-only composited-layer commits; `#[ignore]`d without an adapter.
mod composited_layer_update_readback;

mod facade_consumer;

// The GPU readback of the focus ring a control paints; `#[ignore]`d without an adapter.
mod focus_ring_readback;

// The GPU readback of an image's colour, blend mode and opacity; `#[ignore]`d without an
// adapter.
mod image_paint_readback;

// `flui/serde` is what gives each owner crate's value types their `Serialize` impls.
#[cfg(feature = "serde")]
mod facade_serde;

// `flui::testing` exists only with `testing`.
#[cfg(feature = "testing")]
mod facade_scenarios;
mod facade_smoke;

// `flui::testing` exists only with `testing`.
#[cfg(feature = "testing")]
mod host_events_app;

// The GPU readbacks of two adjacent clipped slivers: at a whole-pixel scroll offset, in CI's
// readback filter, and at a fractional one, which CI leaves out until the engine snaps edges
// (ADR-0098 §6).
mod sliver_clip_readback;

mod surface;
