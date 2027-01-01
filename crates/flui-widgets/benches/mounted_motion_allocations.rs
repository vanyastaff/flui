//! Full mounted CPU-frame allocation observations, separate from timing.
//!
//! The question: how many allocation requests and how many requested bytes a mounted frame makes
//! while a color, an opacity or both animate over 1, 100 or 1,000 visible cells and while a list
//! scrolls (steady, admission, cancel and idle frames), to compare a change to the frame pipeline
//! before and after it.
//!
//! Run `cargo bench -p flui-widgets --bench mounted_motion_allocations`.
//! Add `-- --normal` to exclude the separate fractional-alpha control.
//! Counts allocation requests and requested bytes, not peak live memory.

use std::hint::black_box;

use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

#[path = "support/mounted_motion.rs"]
mod mounted;
use mounted::{
    BATCH, FRAME, MountedMotion, MountedScroll, Workload, assert_population, assert_progress,
    verify_scroll,
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[derive(Default, Debug)]
struct Allocations {
    requests: u64,
    bytes: u64,
}

impl Allocations {
    fn measure<R>(f: impl FnOnce() -> R) -> Self {
        let (spent, _done) = HeapCounts::during(f);
        Self {
            requests: spent.allocations,
            bytes: spent.allocated_bytes,
        }
    }

    fn add(&mut self, other: Self) {
        self.requests += other.requests;
        self.bytes += other.bytes;
    }
}

fn observe(count: usize, workload: Workload) {
    let mut motion = MountedMotion::new(count, workload);
    let mut active = Allocations::default();
    for _ in 0..3 {
        motion.prepare_active();
        let mut previous = motion.scene();
        assert_population(&previous, count);
        for _ in 0..BATCH {
            let submits = motion.host.sink().submits();
            active.add(Allocations::measure(|| motion.host.pump(FRAME)));
            assert_eq!(motion.host.sink().submits() - submits, 1);
            let current = motion.scene();
            assert_population(&current, count);
            assert_progress(&previous, &current, workload);
            previous = current;
        }
    }
    motion.prepare_active();
    let admission = Allocations::measure(|| motion.retarget());
    motion.finish_run();
    let submits = motion.host.sink().submits();
    let idle = Allocations::measure(|| {
        for _ in 0..8 {
            let _outcome = motion.host.pump(FRAME);
        }
    });
    assert_eq!(motion.host.sink().submits(), submits);
    assert_population(&motion.scene(), count);
    println!(
        "{workload:?}/{count}: active96={active:?}; retarget+admission={admission:?}; idle8={idle:?}"
    );
}

fn main() {
    let control = Allocations::measure(|| {
        black_box(Box::new(black_box([0_u8; 4096])));
    });
    assert!(
        control.requests > 0 && control.bytes >= 4096,
        "positive allocation control"
    );
    for workload in [
        Workload::Color,
        Workload::Opacity,
        Workload::ColorAndOpacity,
    ] {
        for count in [1, 100, 1000] {
            observe(count, workload);
        }
    }
    if !std::env::args().any(|arg| arg == "--normal") {
        for count in [1, 100, 1000] {
            observe(count, Workload::FractionalAlpha);
        }
    }
    verify_scroll();
    let mut scroll = MountedScroll::new();
    let mut active = Allocations::default();
    for _ in 0..3 {
        scroll.prepare_active();
        for _ in 0..BATCH {
            let before = scroll.pixels();
            active.add(Allocations::measure(|| scroll.host.pump(FRAME)));
            assert!(scroll.pixels() > before);
            scroll.assert_marker();
        }
    }
    scroll.prepare_active();
    let before = scroll.pixels();
    let admission = Allocations::measure(|| scroll.animate());
    assert_eq!(scroll.pixels(), before);
    for _ in 0..3 {
        let _outcome = scroll.host.pump(FRAME);
    }
    assert!(scroll.pixels() > before);
    scroll.assert_marker();
    scroll.prepare_active();
    let stopped = scroll.pixels();
    let cancellation = Allocations::measure(|| scroll.interrupt());
    let idle = Allocations::measure(|| {
        for _ in 0..8 {
            let _outcome = scroll.host.pump(FRAME);
        }
    });
    assert_eq!(scroll.pixels(), stopped);
    scroll.assert_marker();
    println!(
        "Scroll: active96={active:?}; animate+admission={admission:?}; cancel+admission={cancellation:?}; cancelled_idle8={idle:?}"
    );
}
