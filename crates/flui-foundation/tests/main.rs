//! Consumer contracts share one native integration test binary.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
#[path = "cross_thread_lock.rs"]
mod cross_thread_lock;

#[path = "notifier.rs"]
mod notifier;

#[path = "hosted.rs"]
mod hosted;

#[path = "app_id.rs"]
mod app_id;

#[path = "capability.rs"]
mod capability;

#[path = "claim_slot.rs"]
mod claim_slot;

#[path = "frame_arena.rs"]
mod frame_arena;

#[path = "generation.rs"]
mod generation;

#[path = "slot_index.rs"]
mod slot_index;

#[path = "sequence.rs"]
mod sequence;

#[path = "reached.rs"]
mod reached;

#[path = "short_sort.rs"]
mod short_sort;

// A build without `debug_assertions` records no location (ADR-0537), which every case asserts.
#[cfg(debug_assertions)]
#[path = "panic_location.rs"]
mod panic_location;

#[path = "panic_recovery.rs"]
mod panic_recovery;

#[path = "commit.rs"]
mod commit;

#[path = "retired.rs"]
mod retired;

#[path = "reclaim_memory.rs"]
mod reclaim_memory;

#[path = "text_edit.rs"]
mod text_edit;

#[path = "geometry/transform.rs"]
mod transform;

#[path = "geometry/matrix.rs"]
mod matrix;

#[path = "geometry/scalar.rs"]
mod scalar;

#[path = "geometry/lerp.rs"]
mod lerp;

#[path = "geometry/unit_quaternion.rs"]
mod unit_quaternion;

#[path = "geometry/matrix4_lerp.rs"]
mod matrix4_lerp;

#[path = "geometry/rect.rs"]
mod rect;

#[path = "geometry/corners.rs"]
mod corners;

#[path = "geometry/angle.rs"]
mod angle;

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
    assert!(failures.is_empty(), "failed numerical cases: {failures:?}");
}

#[path = "inspect.rs"]
mod inspect;

#[path = "seam_record.rs"]
mod seam_record;

#[path = "geometry/stroke_width.rs"]
mod stroke_width;

#[path = "geometry/window_metrics.rs"]
mod window_metrics;

// The `testing` feature's wakers.
mod testing_kit;

mod child;
mod eventually;
mod goals;
mod pending_references;
mod schedules;

// The owner thread's seams carry no thread bound (ADR-0323 §4).
mod owner_local;

#[path = "os_boundary.rs"]
mod os_boundary;

// A frame's raster counters sum field by field.
mod raster_counters;

#[path = "work_track.rs"]
mod work_track;
