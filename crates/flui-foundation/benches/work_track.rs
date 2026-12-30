//! What a write to a [`WorkTrack`] costs (ADR-0603 §2), in nanoseconds an event.
//!
//! Run by hand: `cargo bench -p flui-foundation --bench work_track`. No check holds its numbers:
//! a wall clock on a shared runner says little, and the count of events a frame writes is what a
//! change moves.

use std::hint::black_box;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flui_foundation::work_track::{SubjectKey, WorkKind, WorkTrack};

/// Events a round writes: a quarter of a window's track, so that a round ends before the ring
/// takes any back.
const EVENTS: usize = 65_536;

/// Rounds a case runs; the fastest is reported.
const ROUNDS: usize = 20;

fn fastest(mut round: impl FnMut() -> Duration) -> f64 {
    let best = (0..ROUNDS).map(|_| round()).min().unwrap_or_default();
    best.as_secs_f64() * 1e9 / EVENTS as f64
}

fn main() {
    let track = Rc::new(WorkTrack::new(4 * EVENTS));
    let subject = track.subject(SubjectKey::Kind("Bench"), "Bench", None);

    // The work a guard is put around, alone.
    let bare = fastest(|| {
        let began = Instant::now();
        for at in 0..EVENTS {
            black_box(at);
        }
        began.elapsed()
    });

    // A guard around it: two reads of the clock and one event, as a layout or a paint writes.
    let opened = fastest(|| {
        let began = Instant::now();
        for at in 0..EVENTS {
            let work = track.open(WorkKind::Layout, subject);
            black_box(at);
            drop(work);
        }
        let spent = began.elapsed();
        track.end_segment(None);
        spent
    });

    // An event whose times the caller already read, as a build writes.
    let recorded = fastest(|| {
        let at = Instant::now();
        let began = Instant::now();
        for _ in 0..EVENTS {
            track.record(WorkKind::Build, subject, at, Duration::from_micros(3));
        }
        let spent = began.elapsed();
        track.end_segment(None);
        spent
    });

    // An owner that holds no track: the check it pays in place of a write.
    let weak = Rc::downgrade(&Rc::new(WorkTrack::new(0)));
    let absent = fastest(|| {
        let began = Instant::now();
        for at in 0..EVENTS {
            let track = black_box(&weak).upgrade();
            let work = track
                .as_deref()
                .map(|track| track.open(WorkKind::Layout, subject));
            black_box(at);
            drop(work);
        }
        began.elapsed()
    });

    println!("bare loop          {bare:6.1} ns");
    println!("open and drop      {opened:6.1} ns");
    println!("record             {recorded:6.1} ns");
    println!("no track held      {absent:6.1} ns");
}
