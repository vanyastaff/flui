//! Where a finger is for a frame.
//!
//! The question: what a contact costs when it is followed at frame time, in
//! recording a reading and in answering a frame, from a 120 Hz and a 1000 Hz
//! digitizer. The answer is the price per finger and frame, to compare a
//! change to the path before and after it.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use flui_foundation::geometry::Point;
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::ContactPath;
use flui_platform::EventTime;
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerKind, PointerMove, PointerPosition, PointerSample,
    PointerSource,
};

fn position(x: f64) -> PointerPosition {
    PointerPosition::try_new(Point::new(x, 25.5)).expect("finite fixture position")
}

fn movement(nanos: u64) -> PointerMove {
    PointerMove::new(
        PointerSource::new(
            PointerId::try_from(1_u64).expect("a pointer id"),
            PointerKind::Touch,
        ),
        PointerButtons::only(PointerButton::PRIMARY),
        PointerSample::new(EventTime::from_nanos(nanos), position(nanos as f64 / 1e6)),
    )
}

/// The path of a finger at 1000 px a second after forty readings, and the time
/// of the last one.
fn path_at(hertz: u64) -> (ContactPath, u64) {
    let step = 1_000_000_000 / hertz;
    let mut path = ContactPath::new(EventTime::from_nanos(0), position(0.0));
    for index in 1..=40 {
        path.record(&movement(index * step));
    }
    (path, 40 * step)
}

fn bench_contact_path(c: &mut Criterion) {
    let mut group = c.benchmark_group("contact_path");
    for hertz in [120_u64, 1000] {
        let (path, newest) = path_at(hertz);
        for (place, frame) in [
            ("between_readings", newest),
            ("past_newest", newest + 8_000_000),
        ] {
            let expected = (frame - 5_000_000) as f64 / 1e6;
            let frame = EventTime::from_nanos(frame);
            assert!(
                (path.at(frame).dx - expected).abs() < 1.0,
                "the even motion goes on at the frame"
            );
            group.bench_function(BenchmarkId::new(place, hertz), |b| {
                b.iter(|| black_box(&path).at(black_box(frame)));
            });
        }
    }
    let (mut path, newest) = path_at(120);
    let mut nanos = newest;
    group.bench_function("record", |b| {
        b.iter(|| {
            nanos += 8_333_333;
            path.record(black_box(&movement(nanos)));
        });
    });
    group.finish();
}

criterion_group!(benches, bench_contact_path);
criterion_main!(benches);
