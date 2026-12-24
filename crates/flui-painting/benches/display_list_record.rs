//! Criterion benchmark: recording a display list.
//!
//! The question: how long it takes to record a mixed scene (rects, rounded rects, a clip scope, a
//! stroked path and a translated group) into a display list, and to splice a recorded run into an
//! accumulator, to compare a change to the recorder before and after it.
//!
//! One `DrawCommand` per op, each stamped with the canvas's absolute
//! transform (`Canvas::record`), equal paints held once, paths shared
//! by `Arc`. The two shapes bound what a frame's paint walk pays:
//! - `record_mixed_scene`: a representative run — rects, rounded rects, a
//!   clip scope, a stroked path, a translated group — per iteration.
//! - `append_isolated_splice`: splicing a recorded run into an accumulator in
//!   its own save/restore scope, what the paint composer pays per inline run.
//!
//! Run with `cargo bench -p flui-painting --bench display_list_record`.

use std::hint::black_box;

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use flui_foundation::geometry::{Point, RRect, Rect};
use flui_painting::{Canvas, DisplayList, paint::Paint};
use flui_painting::{paint::Path, styling::Color};

/// Ops recorded by one `record_scene` call.
// save, clip, rect, path, 16 × (rect + rrect), save, circle, line, restore, restore.
const OPS_PER_SCENE: u64 = 4 + 2 * 16 + 5;

fn record_scene(canvas: &mut Canvas, path: &Path) {
    let fill = Paint::fill(Color::rgb(30, 60, 90));
    let stroke = Paint::stroke(Color::rgb(240, 240, 240), 2.0);
    canvas.save();
    canvas.clip_rect(Rect::from_xywh(0.0, 0.0, 800.0, 600.0));
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 800.0, 600.0), &fill);
    canvas.draw_path(path, &stroke);
    for i in 0..16 {
        let x = i as f64 * 48.0;
        canvas.draw_rect(Rect::from_xywh(x, 10.0, 40.0, 40.0), &fill);
        canvas.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(x, 60.0, 40.0, 40.0), 8.0),
            &stroke,
        );
    }
    canvas.save();
    canvas.translate(100.0, 100.0);
    canvas.draw_circle(Point::new(0.0, 0.0), 20.0, &fill);
    canvas.draw_line(Point::new(0.0, 0.0), Point::new(50.0, 50.0), &stroke);
    canvas.restore();
    canvas.restore();
}

fn star_path() -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(50.0, 0.0));
    for i in 1..5 {
        let angle = i as f64 * 4.0 * std::f64::consts::PI / 5.0;
        path.line_to(Point::new(
            50.0 + 50.0 * angle.sin(),
            50.0 - 50.0 * angle.cos(),
        ));
    }
    path.close();
    path
}

fn bench_record(c: &mut Criterion) {
    let path = star_path();
    let mut group = c.benchmark_group("display_list_record");
    group.throughput(Throughput::Elements(OPS_PER_SCENE));
    group.bench_function("record_mixed_scene", |b| {
        b.iter_batched(
            Canvas::new,
            |mut canvas| {
                record_scene(&mut canvas, black_box(&path));
                canvas.finish()
            },
            BatchSize::SmallInput,
        );
    });

    let picture: DisplayList = {
        let mut canvas = Canvas::new();
        record_scene(&mut canvas, &path);
        canvas.finish()
    };
    assert_eq!(picture.len() as u64, OPS_PER_SCENE);
    group.bench_function("append_isolated_splice", |b| {
        b.iter_batched(
            || {
                let mut accumulator = DisplayList::new();
                accumulator.append_isolated(&mut picture.clone());
                (accumulator, picture.clone())
            },
            |(mut accumulator, run)| {
                accumulator.append_isolated(&mut black_box(run));
                accumulator
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_record);
criterion_main!(benches);
