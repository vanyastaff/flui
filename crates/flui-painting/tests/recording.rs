//! Recording contracts of `Canvas` and `DisplayList`: save/restore balance,
//! isolated appends, paint interning, hand-off to another thread, and how the
//! id of a texture a command draws describes itself.

use std::sync::Arc;
use std::thread;

use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Offset, Point, RRect, Rect};
use flui_painting::glyphs::Synthesis;
use flui_painting::paint::Path;
use flui_painting::styling::{Color, Shadow};
use flui_painting::typography::{TextDecoration, TextSpan, TextStyle};
use flui_painting::{
    BlurSigma, BoxShadowSide, BoxShape, Canvas, DamageExtent, DisplayList, DrawCommand, DrawOp,
    EdgePlacement, MeasuringCanvas, PayloadId, RecordingCanvas, RefusedOps, paint::Paint,
};

#[test]
pub(crate) fn save_restore_tracks_the_save_count() {
    let mut canvas = Canvas::new();
    assert_eq!(canvas.save_count(), 1);
    canvas.save();
    assert_eq!(canvas.save_count(), 2);
    canvas.translate(50.0, 50.0);
    canvas.save();
    assert_eq!(canvas.save_count(), 3);
    canvas.restore();
    assert_eq!(canvas.save_count(), 2);
    canvas.restore();
    assert_eq!(canvas.save_count(), 1);

    for _ in 0..4 {
        canvas.save();
        canvas.translate(1.0, 0.0);
    }
    for (count, left) in [(9, 5), (5, 5), (3, 3), (2, 2), (0, 1)] {
        canvas.restore_to_count(count);
        assert_eq!(canvas.save_count(), left, "restored to {count}");
        let moved = canvas.transform_matrix().transform_point(0.0, 0.0).0;
        assert_eq!(moved, (left - 1) as f64, "restored to {count}");
    }
}

#[test]
pub(crate) fn shear_factors_map_the_named_axes_in_recorded_commands() {
    let list = flui_painting::testing::record(|canvas| {
        canvas.translate(10.0, 20.0);
        canvas.skew(2.0, 3.0);
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            &Paint::fill(Color::RED),
        );
    });
    let command = list.iter().next().expect("the rectangle was recorded");
    assert_eq!(command.transform.transform_point(4.0, 5.0), (24.0, 37.0));
    assert_eq!(list.bounds(), Some(Rect::from_ltrb(10.0, 20.0, 13.0, 24.0)));
}

/// `Canvas::finish` wires a `debug_assert!` to catch unrestored `save()`
/// calls; release builds finalise silently, so the row is debug-only.
#[cfg(debug_assertions)]
#[test]
pub(crate) fn finish_panics_in_debug_on_unrestored_save() {
    let payload = flui_foundation::panic::catch(|| {
        let mut canvas = Canvas::new();
        canvas.save();
        canvas.translate(50.0, 50.0);
        let _ = canvas.finish();
    })
    .expect_err("finish() must reject an unrestored save() in debug builds");
    let message = payload
        .payload()
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.payload().downcast_ref::<&str>().copied())
        .unwrap_or_default();
    assert!(
        message.contains("unrestored save() calls"),
        "unexpected panic message: {message:?}"
    );
}

#[test]
pub(crate) fn isolated_append_preserves_bounds_and_scopes_the_run() {
    let rect = Rect::from_xywh(100.0, 200.0, 30.0, 40.0);
    let mut run = flui_painting::testing::record(|canvas| {
        canvas.clip_rect(rect);
        canvas.draw_rect(rect, &Paint::fill(Color::RED));
    });
    let mut combined = DisplayList::new();
    combined.append_isolated(&mut DisplayList::new());
    assert!(combined.is_empty());
    combined.append_isolated(&mut run);
    assert_eq!(combined.bounds(), Some(rect));
    let ops: Vec<&DrawOp> = combined.iter().map(|c| c.op).collect();
    assert!(matches!(
        ops.as_slice(),
        [
            DrawOp::Save,
            DrawOp::ClipRect { .. },
            DrawOp::Rect { .. },
            DrawOp::Restore,
        ]
    ));
    combined.append_isolated(&mut DisplayList::new());
    assert_eq!(combined.len(), 4);
    assert_eq!(combined.bounds(), Some(rect));
}

/// A run that only draws changes no replay state, so it is spliced as it
/// stands; a run that clips keeps the scope that ends its clip before the
/// next run.
#[test]
pub(crate) fn isolated_append_scopes_only_a_run_that_changes_replay_state() {
    let first = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
    let clip = Rect::from_xywh(20.0, 0.0, 10.0, 10.0);
    let last = Rect::from_xywh(40.0, 0.0, 10.0, 10.0);
    let draws = |rect| {
        flui_painting::testing::record(move |canvas| {
            canvas.draw_rect(rect, &Paint::fill(Color::RED));
        })
    };
    let mut clips = flui_painting::testing::record(|canvas| {
        canvas.clip_rect(clip);
        canvas.draw_rect(clip, &Paint::fill(Color::BLUE));
    });
    let mut combined = DisplayList::new();
    combined.append_isolated(&mut draws(first));
    combined.append_isolated(&mut clips);
    combined.append_isolated(&mut draws(last));
    let ops: Vec<&DrawOp> = combined.iter().map(|c| c.op).collect();
    assert!(
        matches!(
            ops.as_slice(),
            [
                DrawOp::Rect { .. },
                DrawOp::Save,
                DrawOp::ClipRect { .. },
                DrawOp::Rect { .. },
                DrawOp::Restore,
                DrawOp::Rect { .. },
            ]
        ),
        "{ops:#?}"
    );
    assert_eq!(combined.bounds(), Some(first.union(&last)));
}

/// A first run of one clip becomes the list's own buffer: its scope leaves
/// the inline command for one buffer with room for all three commands.
#[test]
pub(crate) fn an_isolated_first_run_of_one_command_spills_once() {
    use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

    assert!(
        CountingAllocator::is_installed(),
        "the painting contracts count allocations"
    );
    let mut run = flui_painting::testing::record(|canvas| {
        canvas.clip_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
    });
    let mut combined = DisplayList::new();
    let (spent, ()) = HeapCounts::during(|| combined.append_isolated(&mut run));
    assert_eq!(
        (combined.len(), spent.allocations, spent.reallocations),
        (3, 1, 0)
    );
}

fn rect_paint(cmd: DrawCommand<'_>) -> &Arc<Paint> {
    match cmd.op {
        DrawOp::Rect { paint, .. } => paint,
        other => panic!("expected DrawRect, got {other:?}"),
    }
}

/// Two `draw_rect` calls with the same `Paint` value share one `Arc<Paint>`.
#[test]
pub(crate) fn interning_shares_arc_for_identical_paints() {
    let mut canvas = Canvas::new();
    let paint = Paint::fill(Color::RED);
    canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 10.0, 10.0), &paint);
    canvas.draw_rect(Rect::from_ltrb(20.0, 20.0, 30.0, 30.0), &paint);

    let dl = canvas.finish();
    let cmds: Vec<DrawCommand<'_>> = dl.iter().collect();
    assert_eq!(cmds.len(), 2);
    assert!(
        Arc::ptr_eq(rect_paint(cmds[0]), rect_paint(cmds[1])),
        "identical paints must share one Arc allocation"
    );
}

/// A taken recording leaves the canvas empty at the identity transform, and
/// the next recording shares the paint allocations of the last unless the
/// paint holds a shader.
#[test]
pub(crate) fn a_taken_recording_shares_its_plain_paints_with_the_next() {
    use flui_foundation::geometry::{Matrix4, Offset};
    use flui_painting::paint::Shader;
    use flui_painting::paint::TileMode;

    let plain = Paint::fill(Color::RED);
    let mut shaded = Paint::fill(Color::RED);
    shaded.shader = Some(Shader::linear_gradient(
        Offset::ZERO,
        Offset::new(10.0, 0.0),
        [Color::RED, Color::BLUE],
        TileMode::Clamp,
    ));
    let rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
    let mut canvas = Canvas::new();
    canvas.translate(5.0, 5.0);
    canvas.draw_rect(rect, &plain);
    canvas.draw_rect(rect, &shaded);
    let first = canvas.take_recording();
    assert_eq!(first.len(), 2);
    assert!(canvas.is_empty());
    assert_eq!(canvas.transform_matrix(), Matrix4::identity());

    canvas.draw_rect(rect, &plain);
    canvas.draw_rect(rect, &shaded);
    let second = canvas.finish();
    assert_eq!(
        second.bounds(),
        Some(rect),
        "the translation did not carry over"
    );
    let (first, second): (Vec<DrawCommand<'_>>, Vec<DrawCommand<'_>>) =
        (first.iter().collect(), second.iter().collect());
    assert!(
        Arc::ptr_eq(rect_paint(first[0]), rect_paint(second[0])),
        "a plain paint is interned across recordings"
    );
    assert!(
        !Arc::ptr_eq(rect_paint(first[1]), rect_paint(second[1])),
        "a paint with a shader is let go with its recording"
    );
}

/// A canvas kept between recordings lets go of the room a recording that
/// interned many paints or saved deeply grew, so one heavy frame does not pin
/// its memory for every frame after it.
#[test]
pub(crate) fn a_taken_recording_lets_go_of_a_heavy_frames_room() {
    let rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
    let mut canvas = Canvas::new();
    for shade in 0..=u8::MAX {
        canvas.save();
        canvas.draw_rect(rect, &Paint::fill(Color::rgb(shade, 0, 0)));
    }
    for _ in 0..256 {
        canvas.restore();
    }
    let (paints, saves) = canvas.kept_room();
    assert!(paints >= 256 && saves >= 256, "the heavy frame grew both");
    drop(canvas.take_recording());
    let (paints, saves) = canvas.kept_room();
    assert!(paints <= 4, "the paint pool kept room for {paints} paints");
    assert!(saves <= 32, "the save stack kept room for {saves} states");
}

/// A canvas handed an emptied list records into it, so a frame recorded
/// after the first starts with the room the earlier one grew; a canvas that
/// has already recorded keeps its own list.
#[test]
pub(crate) fn a_canvas_records_into_a_buffer_it_was_handed() {
    let rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
    let heavy = || {
        let mut heavy = Canvas::new();
        for _ in 0..64 {
            heavy.draw_rect(rect, &Paint::fill(Color::RED));
        }
        heavy.take_recording()
    };
    let buffer = heavy();
    let room = buffer.room();
    assert!(room >= 64, "the heavy recording grew its list");

    let mut canvas = Canvas::new();
    canvas.record_into(buffer);
    canvas.draw_rect(rect, &Paint::fill(Color::BLUE));
    let recorded = canvas.take_recording();
    assert_eq!(recorded.iter().count(), 1, "the old ops are gone");
    assert!(
        recorded.room() >= room,
        "the recording kept the buffer's room"
    );
    let mut lent = RecordingCanvas::new();
    lent.record_into(heavy());
    lent.canvas().draw_rect(rect, &Paint::fill(Color::BLUE));
    assert!(lent.take().list.room() >= room, "so does a lent canvas");

    for (name, draws) in [("a draw", true), ("a clip, which has no extent", false)] {
        let mut touched = Canvas::new();
        if draws {
            touched.draw_rect(rect, &Paint::fill(Color::BLUE));
        } else {
            touched.clip_rect(rect);
        }
        touched.record_into(heavy());
        assert_eq!(
            touched.take_recording().iter().count(),
            1,
            "a canvas that recorded {name} keeps it"
        );
    }
}
/// The paints without a shader a canvas drew with stay with it: the next runs of a page draw
/// with the same few dozen, whichever of them each run needs. A canvas that has met 64 begins
/// again, so a colour animation does not fill it for good.
#[test]
pub(crate) fn a_page_of_plain_paints_is_shared_by_the_recordings_after() {
    let rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
    let mut canvas = Canvas::new();
    let mut run = |shades: &[u8]| {
        for &shade in shades {
            canvas.draw_rect(rect, &Paint::fill(Color::rgb(shade, 0, 0)));
        }
        canvas.take_recording()
    };
    let page: Vec<u8> = (0..63).collect();
    let first = run(&page);
    let backwards: Vec<u8> = page.iter().rev().copied().collect();
    for shades in [&backwards[..], &[40], &backwards] {
        for (command, &shade) in run(shades).iter().zip(shades) {
            let before = first
                .get(shade.into())
                .expect("the page drew with every shade");
            assert!(
                Arc::ptr_eq(rect_paint(command), rect_paint(before)),
                "shade {shade} is held once"
            );
        }
    }
    let _the_64th = run(&[200]);
    let anew = run(&[40]);
    let (anew, before) = (
        anew.get(0).expect("drawn just now"),
        first.get(40).expect("the page drew with every shade"),
    );
    assert!(
        !Arc::ptr_eq(rect_paint(anew), rect_paint(before)),
        "the canvas began again with its 64th paint"
    );
}

/// A list appended to another is recorded into again, buffer by buffer: a run like the last
/// one asks for nothing, whichever of its buffers left the list's inline room.
#[test]
pub(crate) fn a_run_is_recorded_into_the_buffers_of_the_one_before() {
    use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

    assert!(
        CountingAllocator::is_installed(),
        "the painting contracts count allocations"
    );
    let rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
    let fill = Paint::fill(Color::RED);
    let mut triangle = Path::new();
    triangle.move_to(Point::new(0.0, 0.0));
    triangle.line_to(Point::new(10.0, 0.0));
    triangle.line_to(Point::new(0.0, 10.0));
    triangle.close();
    let rows: [(&str, Drawing<'_>); 4] = [
        ("one path", &|canvas| canvas.draw_path(&triangle, &fill)),
        ("three boxes", &|canvas| {
            for _ in 0..3 {
                canvas.draw_rect(rect, &fill);
            }
        }),
        ("a box in each of three places", &|canvas| {
            for _ in 0..3 {
                canvas.translate(5.0, 0.0);
                canvas.draw_rect(rect, &fill);
            }
        }),
        ("a path clipped", &|canvas| {
            canvas.clip_rect(rect);
            canvas.draw_path(&triangle, &fill);
        }),
    ];
    for (name, draw) in rows {
        let mut canvas = Canvas::new();
        let mut chunk = DisplayList::new();
        // The third run's own list is the first one's, which the second grew.
        for _ in 0..3 {
            draw(&mut canvas);
            let mut run = canvas.take_recording();
            chunk.append_isolated(&mut run);
            assert!(run.is_empty() && run.bounds().is_none(), "{name}");
            canvas.record_into(run);
        }
        let (spent, ()) = HeapCounts::during(|| draw(&mut canvas));
        assert_eq!(spent.allocations, 0, "{name}");
        assert!(!canvas.is_empty(), "{name}");
    }
}

/// A run a scene keeps stands in buffers of exactly its length, and the list it was recorded in
/// keeps its room for the next, which is given back down to the room asked for.
#[test]
pub(crate) fn a_kept_run_fills_its_buffers() {
    use flui_foundation::testing::heap::HeapCounts;

    let fill = Paint::fill(Color::RED);
    // Each of its own: a list keeps a path drawn twice in a row once.
    let triangles: Vec<Path> = (0..300)
        .map(|side| {
            let mut triangle = Path::new();
            triangle.move_to(Point::new(0.0, 0.0));
            triangle.line_to(Point::new(10.0 + f64::from(side), 0.0));
            triangle.line_to(Point::new(0.0, 10.0));
            triangle.close();
            triangle
        })
        .collect();
    let mut canvas = Canvas::new();
    let mut recorded = |paths: usize, into: DisplayList| {
        canvas.record_into(into);
        let (spent, ()) = HeapCounts::during(|| {
            for triangle in &triangles[..paths] {
                canvas.draw_path(triangle, &fill);
            }
        });
        (canvas.take_recording(), spent.allocations)
    };

    let mut bytes_a_path = Vec::new();
    let (mut run, _) = recorded(6, DisplayList::new());
    for paths in [2, 3, 5, 6] {
        let mut kept = DisplayList::new();
        run.clear();
        let grown;
        (run, grown) = recorded(paths, run);
        assert_eq!(grown, 0, "{paths} paths go where the run before stood");
        let bounds = run.bounds();
        let (spent, ()) = HeapCounts::during(|| kept.refill(&mut run));
        assert_eq!(
            spent.allocations, 2,
            "the commands of {paths} paths, and the paths"
        );
        assert_eq!((kept.len(), run.len()), (paths, 0));
        assert_eq!((kept.bounds(), run.bounds()), (bounds, None));
        bytes_a_path.push(spent.allocated_bytes / paths as u64);

        (run, _) = recorded(paths, run);
        let (spent, ()) = HeapCounts::during(|| kept.refill(&mut run));
        assert_eq!(
            spent.allocations, 0,
            "a run of {paths} is written over the one before"
        );
        assert_eq!(kept.len(), paths);
    }
    assert!(
        bytes_a_path.iter().all(|&bytes| bytes == bytes_a_path[0]),
        "no path has more room than it takes: {bytes_a_path:?}"
    );

    let (mut longest, _) = recorded(300, DisplayList::new());
    longest.clear();
    let (mut long, _) = recorded(100, longest);
    let mut kept = DisplayList::new();
    kept.refill(&mut long);
    assert_eq!(
        (kept.len(), kept.room()),
        (100, 100),
        "the scene keeps the room of the run, not of the longest one before it"
    );
    let room = long.room();
    assert!(room >= 300, "the emptied list keeps it: {room}");
    long.shrink_to(room);
    assert_eq!(long.room(), room, "no more than was asked for");
    long.shrink_to(128);
    assert_eq!(long.room(), 128);
    kept.shrink_to(8);
    assert_eq!((kept.len(), kept.room()), (100, 100), "a list in use stays");

    let (mut fitting, _) = recorded(100, DisplayList::new());
    let room = fitting.room();
    assert!((101..200).contains(&room), "it grew to {room}");
    let mut kept = DisplayList::new();
    kept.refill(&mut fitting);
    assert_eq!(
        (kept.room(), fitting.room()),
        (100, room),
        "a run near the room it was recorded in is moved out of it too"
    );
}

/// A finished `DisplayList` moves to another thread (the GPU hand-off) intact.
#[test]
pub(crate) fn a_finished_display_list_is_sendable_to_another_thread() {
    let mut canvas = Canvas::new();
    for i in 0..100 {
        let rect = Rect::from_ltrb(f64::from(i), 0.0, f64::from(i + 1), 50.0);
        canvas.draw_rect(rect, &Paint::fill(Color::RED));
    }
    let display_list = canvas.finish();
    let executed = thread::spawn(move || display_list.iter().count())
        .join()
        .expect("the consumer thread must not panic");
    assert_eq!(executed, 100);
}

/// What a refused op leaves in the list (ADR-0306 §4).
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// A draw: absent.
    Omitted,
    /// A clip: an intersection with an empty rectangle, so what it would have
    /// clipped draws nothing.
    EmptyClip,
    /// A save-layer: opened unbounded, its restore still paired.
    Unbounded,
}

type Record = Box<dyn Fn(&mut Canvas)>;
/// The same, over what the test holds.
type Drawing<'a> = &'a dyn Fn(&mut Canvas);

/// One row per recorded variant: a call holding one non-finite value.
fn non_finite_rows() -> Vec<(&'static str, Record, Refusal)> {
    use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse};
    use flui_painting::paint::{
        ColorFilter, ColorMatrix, DashPattern, FilterQuality, Image, ImageRepeat, Path, TextureId,
        TileMode,
    };
    use flui_painting::{paint::BlendMode, paint::PointMode, paint::Shader};

    const NAN: f64 = f64::NAN;
    let fill = || Paint::fill(Color::RED);
    let rect = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
    let bad = Rect::from_xywh(NAN, 0.0, 10.0, 10.0);
    let image = || Image::from_rgba8(1, 1, vec![255; 4]);
    let paragraph = shaped_paragraph();
    let shadow_paragraph = Arc::clone(&paragraph);
    let mut nan_path = Path::new();
    nan_path.move_to(Point::new(0.0, 0.0));
    nan_path.line_to(Point::new(NAN, 4.0));
    let clip_path = nan_path.clone();
    let shadow_path = nan_path.clone();
    let rows: Vec<(&'static str, Record, Refusal)> = vec![
        (
            "clip_rect",
            Box::new(move |c| c.clip_rect(bad)),
            Refusal::EmptyClip,
        ),
        (
            "clip_rrect",
            Box::new(move |c| c.clip_rrect(RRect::from_rect_circular(rect, NAN))),
            Refusal::EmptyClip,
        ),
        (
            "clip_rsuperellipse",
            Box::new(move |c| c.clip_rsuperellipse(RSuperellipse::from_rect_circular(bad, 2.0))),
            Refusal::EmptyClip,
        ),
        (
            "clip_path",
            Box::new(move |c| c.clip_path(&clip_path)),
            Refusal::EmptyClip,
        ),
        (
            "line",
            Box::new(move |c| c.draw_line(Point::new(0.0, 0.0), Point::new(NAN, 1.0), &fill())),
            Refusal::Omitted,
        ),
        (
            "rect",
            Box::new(move |c| c.draw_rect(bad, &fill())),
            Refusal::Omitted,
        ),
        (
            "rrect",
            Box::new(move |c| c.draw_rrect(RRect::from_rect_xy(rect, 2.0, NAN), &fill())),
            Refusal::Omitted,
        ),
        (
            "circle",
            Box::new(move |c| c.draw_circle(Point::new(5.0, 5.0), NAN, &fill())),
            Refusal::Omitted,
        ),
        (
            "oval",
            Box::new(move |c| c.draw_oval(bad, &fill())),
            Refusal::Omitted,
        ),
        (
            "path",
            Box::new(move |c| c.draw_path(&nan_path, &fill())),
            Refusal::Omitted,
        ),
        (
            "paragraph",
            Box::new(move |c| c.draw_paragraph(&paragraph, Offset::new(NAN, 0.0), Color::BLACK)),
            Refusal::Omitted,
        ),
        (
            "paragraph_shadow",
            Box::new(move |c| {
                c.draw_paragraph_shadow(
                    &shadow_paragraph,
                    Offset::new(0.0, NAN),
                    Color::BLACK,
                    BlurSigma::ZERO,
                );
            }),
            Refusal::Omitted,
        ),
        (
            "image",
            Box::new(move |c| c.draw_image(image(), bad, None)),
            Refusal::Omitted,
        ),
        (
            "image_region",
            Box::new(move |c| c.draw_image_region(image(), bad, rect, None)),
            Refusal::Omitted,
        ),
        (
            "image_repeat",
            Box::new(move |c| c.draw_image_repeat(image(), bad, ImageRepeat::Repeat, None)),
            Refusal::Omitted,
        ),
        (
            "image_nine_slice",
            Box::new(move |c| c.draw_image_nine_slice(image(), bad, rect, None)),
            Refusal::Omitted,
        ),
        (
            "image_filtered",
            Box::new(move |c| {
                c.draw_image_filtered(
                    image(),
                    bad,
                    ColorFilter::Matrix(ColorMatrix::identity()),
                    None,
                );
            }),
            Refusal::Omitted,
        ),
        (
            "texture",
            Box::new(move |c| {
                c.draw_texture(TextureId::new(1), rect, None, FilterQuality::None, NAN);
            }),
            Refusal::Omitted,
        ),
        (
            "shadow",
            Box::new(move |c| c.draw_shadow(&shadow_path, Color::BLACK, 4.0)),
            Refusal::Omitted,
        ),
        (
            "arc",
            Box::new(move |c| c.draw_arc(rect, 0.0, NAN, false, &fill())),
            Refusal::Omitted,
        ),
        (
            "drrect",
            Box::new(move |c| {
                c.draw_drrect(
                    RRect::from_rect(rect),
                    RRect::from_rect(Rect::from_xywh(2.0, 2.0, NAN, 4.0)),
                    &fill(),
                );
            }),
            Refusal::Omitted,
        ),
        (
            "rsuperellipse",
            Box::new(move |c| {
                c.draw_rsuperellipse(
                    flui_foundation::geometry::RSuperellipse::from_rect_and_radius(
                        rect,
                        flui_foundation::geometry::Radius::circular(NAN),
                    ),
                    &fill(),
                );
            }),
            Refusal::Omitted,
        ),
        (
            "inset_shadow",
            Box::new(move |c| {
                c.draw_box_shadow(
                    RRect::from_rect_circular(rect, 4.0),
                    BoxShadowSide::inset(1.0),
                    Offset::new(NAN, 2.0),
                    BlurSigma::ZERO,
                    Color::BLACK,
                );
            }),
            Refusal::Omitted,
        ),
        (
            "path_from_rrect_nan_corner",
            Box::new(move |c| {
                let bad_rrect = RRect::from_rect_and_corners(
                    rect,
                    flui_foundation::geometry::Radius::new(NAN, 4.0),
                    flui_foundation::geometry::Radius::circular(4.0),
                    flui_foundation::geometry::Radius::circular(4.0),
                    flui_foundation::geometry::Radius::circular(4.0),
                );
                c.draw_path(&Path::from_rrect(bad_rrect), &fill());
            }),
            Refusal::Omitted,
        ),
        (
            "path_from_rsuperellipse_nan_corner",
            Box::new(move |c| {
                let bad_rse = flui_foundation::geometry::RSuperellipse::from_rect_and_corners(
                    rect,
                    flui_foundation::geometry::Radius::new(NAN, 4.0),
                    flui_foundation::geometry::Radius::circular(4.0),
                    flui_foundation::geometry::Radius::circular(4.0),
                    flui_foundation::geometry::Radius::circular(4.0),
                );
                c.draw_path(&Path::from_rsuperellipse(bad_rse), &fill());
            }),
            Refusal::Omitted,
        ),
        (
            "points",
            Box::new(move |c| {
                c.draw_points_with_mode(PointMode::Points, vec![Point::new(NAN, 0.0)], &fill());
            }),
            Refusal::Omitted,
        ),
        (
            "vertices",
            Box::new(move |c| {
                c.draw_vertices(
                    flui_painting::VertexMesh::new(
                        flui_painting::paint::VertexMode::Triangles,
                        vec![
                            Point::new(0.0, 0.0),
                            Point::new(4.0, 0.0),
                            Point::new(0.0, 4.0),
                        ],
                        None,
                        Some(vec![
                            Point::new(0.0, 0.0),
                            Point::new(NAN, 0.0),
                            Point::new(0.0, 1.0),
                        ]),
                        vec![0, 1, 2],
                    ),
                    flui_painting::paint::VertexBlendMode::Modulate,
                    &fill(),
                );
            }),
            Refusal::Omitted,
        ),
        (
            "paint (stroke width)",
            Box::new(move |c| {
                let mut paint = fill();
                paint.stroke_width = NAN;
                c.draw_paint(&paint);
            }),
            Refusal::Omitted,
        ),
        (
            "paint (dash phase)",
            Box::new(move |c| {
                let mut paint = Paint::stroke(Color::RED, 1.0);
                paint.dash_pattern = Some(DashPattern::new(vec![2.0, 2.0], NAN));
                c.draw_rect(rect, &paint);
            }),
            Refusal::Omitted,
        ),
        (
            "paint (shader point)",
            Box::new(move |c| {
                let mut paint = fill();
                paint.shader = Some(Shader::linear_gradient(
                    Offset::ZERO,
                    Offset::new(10.0, NAN),
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                ));
                c.draw_rect(rect, &paint);
            }),
            Refusal::Omitted,
        ),
        (
            "atlas",
            Box::new(move |c| {
                let mut transform = Matrix4::IDENTITY;
                transform.m[12] = NAN;
                c.draw_atlas(
                    image(),
                    vec![Rect::from_xywh(0.0, 0.0, 1.0, 1.0)],
                    vec![transform],
                    None,
                    BlendMode::SrcOver,
                    None,
                );
            }),
            Refusal::Omitted,
        ),
        (
            "save_layer",
            Box::new(move |c| {
                c.save_layer(Some(bad), &fill());
                c.restore();
            }),
            Refusal::Unbounded,
        ),
        (
            "save_layer (paint stroke_width)",
            Box::new(move |c| {
                let mut paint = Paint::fill(Color::rgba(10, 20, 30, 128))
                    .with_blend_mode(BlendMode::Multiply)
                    .with_anti_alias(false);
                paint.stroke_width = NAN;
                c.save_layer(Some(rect), &paint);
                c.restore();
            }),
            Refusal::Unbounded,
        ),
        (
            "save_layer (paint dash)",
            Box::new(move |c| {
                let mut paint = Paint::fill(Color::rgba(10, 20, 30, 128))
                    .with_blend_mode(BlendMode::Multiply)
                    .with_anti_alias(false);
                paint.dash_pattern = Some(DashPattern::new(vec![2.0, NAN], 0.0));
                c.save_layer(Some(rect), &paint);
                c.restore();
            }),
            Refusal::Unbounded,
        ),
        (
            "save_layer (paint shader)",
            Box::new(move |c| {
                let paint = Paint::fill(Color::rgba(10, 20, 30, 128))
                    .with_blend_mode(BlendMode::Multiply)
                    .with_anti_alias(false)
                    .with_shader(Shader::linear_gradient(
                        Offset::ZERO,
                        Offset::new(NAN, 10.0),
                        [Color::RED, Color::BLUE],
                        TileMode::Clamp,
                    ));
                c.save_layer(Some(rect), &paint);
                c.restore();
            }),
            Refusal::Unbounded,
        ),
    ];
    let mut rows = rows;
    rows.extend(non_finite_box_shadow_rows());
    rows.extend(non_finite_border_rows());
    rows.extend(non_finite_line_rows());
    rows
}

/// A box decoration's shadow with one value that is not a number: the canvas counts it as
/// refused on either side of the box, even where the box has no area to cast one from.
fn non_finite_box_shadow_rows() -> Vec<(&'static str, Record, Refusal)> {
    use flui_foundation::geometry::{DevicePixelRatio, Offset, Radius};
    use flui_painting::styling::{BorderRadius, BoxDecoration, BoxShadow, DecorationPaintOptions};

    const NAN: f64 = f64::NAN;
    let rect = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
    let outer = BoxShadow::new(Color::BLACK, Offset::ZERO, 4.0, 1.0);
    let inset = outer.with_inset(true);
    let row = |name, rect: Rect<f64>, radius: f64, shadow: BoxShadow| {
        let decoration = BoxDecoration::new()
            .set_border_radius(Some(BorderRadius::all(Radius::circular(radius))))
            .set_box_shadow(Some(vec![shadow]));
        let record: Record = Box::new(move |c| {
            decoration.paint(
                c,
                rect,
                DevicePixelRatio::ONE,
                DecorationPaintOptions::default(),
            );
        });
        (name, record, Refusal::Omitted)
    };
    let blur = |shadow: BoxShadow| shadow.with_blur_radius(NAN);
    let spread = |shadow: BoxShadow| shadow.with_spread_radius(NAN);
    let offset = |shadow: BoxShadow| shadow.with_offset(Offset::new(NAN, 0.0));
    // A spread would give the shadow of an empty box an area.
    let spreadless = offset(outer).with_spread_radius(0.0);
    vec![
        row("outer shadow (blur)", rect, 0.0, blur(outer)),
        row("inset shadow (blur)", rect, 0.0, blur(inset)),
        row("outer shadow (border radius)", rect, NAN, outer),
        row("inset shadow (border radius)", rect, NAN, inset),
        row("outer shadow (spread)", rect, 2.0, spread(outer)),
        row("inset shadow (spread)", rect, 2.0, spread(inset)),
        row("outer shadow (offset)", rect, 2.0, offset(outer)),
        row("inset shadow (offset)", rect, 2.0, offset(inset)),
        row("outer shadow of no area", Rect::ZERO, 0.0, spreadless),
        row("inset shadow of no area", Rect::ZERO, 0.0, offset(inset)),
    ]
}

/// Lines of a width that is not a number, or without end.
fn non_finite_line_rows() -> Vec<(&'static str, Record, Refusal)> {
    use flui_painting::{LineMesh, LineWidth};

    let row = |name, width: LineWidth| {
        let mut lines = LineMesh::builder();
        lines.line([[0.0, 0.0], [9.0, 9.0]]);
        let mesh = lines.finish().expect("points within reach");
        let record: Record =
            Box::new(move |c| c.draw_line_mesh(&mesh, width.clone(), Color::BLACK));
        (name, record, Refusal::Omitted)
    };
    vec![
        row("line mesh (NaN)", LineWidth::Local(f64::NAN)),
        row("line mesh (infinite)", LineWidth::Physical(f64::INFINITY)),
        row(
            "line mesh (infinite below zero)",
            LineWidth::Physical(f64::NEG_INFINITY),
        ),
    ]
}

/// A decoration's border with a solid side whose width is not a number or infinite, on a
/// circle, a rectangle and a rounded rectangle: refused and counted, whether all its sides are
/// so or one among sides that would paint.
fn non_finite_border_rows() -> Vec<(&'static str, Record, Refusal)> {
    use flui_foundation::geometry::DevicePixelRatio;
    use flui_painting::BoxShape;
    use flui_painting::styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration,
        DecorationPaintOptions,
    };

    let side = |width| BorderSide::new(Color::BLACK, width, BorderStyle::Solid);
    let one_of = |width| Border {
        left: Some(side(width)),
        ..Border::all(side(2.0))
    };
    let circle = BoxDecoration::new().set_shape(BoxShape::Circle);
    let square = BoxDecoration::new();
    let round = BoxDecoration::new().set_border_radius(Some(BorderRadius::circular(3.0)));
    let every_width = |width| Border::all(side(width));
    [
        ("circle border (NaN)", &circle, every_width(f64::NAN)),
        (
            "circle border (infinite)",
            &circle,
            every_width(f64::INFINITY),
        ),
        ("circle border (one side NaN)", &circle, one_of(f64::NAN)),
        (
            "circle border (one side infinite)",
            &circle,
            one_of(f64::INFINITY),
        ),
        ("border (NaN)", &square, every_width(f64::NAN)),
        ("border (one side infinite)", &square, one_of(f64::INFINITY)),
        ("rounded border (NaN)", &round, every_width(f64::NAN)),
        (
            "rounded border (one side infinite)",
            &round,
            one_of(f64::INFINITY),
        ),
    ]
    .into_iter()
    .map(|(name, shape, border)| {
        let decoration = shape.clone().set_border(Some(border));
        let record: Record = Box::new(move |c| {
            decoration.paint(
                c,
                Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
                DevicePixelRatio::ONE,
                DecorationPaintOptions::default(),
            );
        });
        (name, record, Refusal::Omitted)
    })
    .collect()
}

/// A painter of "Ag", laid out from the bundled faces.
fn laid_out_text() -> flui_painting::TextPainter {
    laid_out(flui_painting::TextPainter::new().with_text(TextSpan::new("Ag")))
}

/// `painter` laid out from the bundled faces.
fn laid_out(painter: flui_painting::TextPainter) -> flui_painting::TextPainter {
    use flui_foundation::TextDirection;
    use flui_painting::{FontCollection, TextContext};

    let fonts = FontCollection::new();
    let mut painter = painter.with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&fonts), 0.0, 200.0)
        .expect("valid fixture lays out");
    painter
}

/// The paragraph [`laid_out_text`] records.
fn shaped_paragraph() -> Arc<flui_painting::ShapedParagraph> {
    let mut canvas = Canvas::new();
    laid_out_text().paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("a laid-out painter records its paragraph")
}

/// Whether every value the list reports about itself is finite.
fn extents_are_finite(list: &DisplayList) -> bool {
    let bounds_finite = list.bounds().is_none_or(|rect| rect.is_finite());
    let damage_finite = match list.damage_extent() {
        None | Some(flui_painting::DamageExtent::Unbounded) => true,
        Some(flui_painting::DamageExtent::Bounded(rect)) => rect.is_finite(),
    };
    bounds_finite && damage_finite
}

/// Every recorded variant holding a non-finite value is refused by its kind,
/// and so is every op under a non-finite transform: a draw is absent, a clip
/// is empty, a save-layer is unbounded, the scope markers remain, the list's
/// extents stay finite and `refused()` counts the reason (ADR-0306 §4).
#[test]
pub(crate) fn a_non_finite_op_is_refused_by_kind() {
    use flui_painting::paint::ClipOp;

    let mut failures = Vec::new();
    for (name, record, refusal) in non_finite_rows() {
        let list = flui_painting::testing::record(|canvas| {
            canvas.save();
            record(canvas);
            canvas.restore();
        });
        let ops: Vec<&DrawOp> = list.iter().map(|command| command.op).collect();
        let kept = match refusal {
            Refusal::Omitted => matches!(ops.as_slice(), [DrawOp::Save, DrawOp::Restore]),
            Refusal::EmptyClip => matches!(
                ops.as_slice(),
                [
                    DrawOp::Save,
                    DrawOp::ClipRect {
                        rect,
                        clip_op: ClipOp::Intersect,
                        ..
                    },
                    DrawOp::Restore,
                ] if *rect == Rect::ZERO
            ),
            Refusal::Unbounded => matches!(
                ops.as_slice(),
                [
                    DrawOp::Save,
                    DrawOp::SaveLayer { bounds: None, paint },
                    DrawOp::RestoreLayer,
                    DrawOp::Restore,
                ] if paint.stroke_width.is_finite()
                    && paint.dash_pattern.is_none()
                    && paint.shader.is_none()
                    && (!name.starts_with("save_layer (paint")
                        || (paint.color == Color::rgba(10, 20, 30, 128)
                            && paint.blend_mode == flui_painting::paint::BlendMode::Multiply
                            && !paint.anti_alias))
            ),
        };
        let counted = list.refused().geometry == 1 && list.refused().transform == 0;
        if !kept || !counted || !extents_are_finite(&list) {
            failures.push(format!("{name}: {ops:?}, {:?}", list.refused()));
        }
    }
    assert!(failures.is_empty(), "refused by kind: {failures:#?}");

    // When `save_layer` is refused for non-finite bounds while its `Paint` is finite,
    // the replacement `DrawOp::SaveLayer` keeps the original `Arc<Paint>` (including finite shader and anti_alias).
    let finite_shaded = Paint::fill(Color::rgba(40, 80, 120, 200))
        .with_blend_mode(flui_painting::paint::BlendMode::Screen)
        .with_anti_alias(false)
        .with_shader(flui_painting::paint::Shader::linear_gradient(
            Offset::ZERO,
            Offset::new(10.0, 0.0),
            [Color::RED, Color::BLUE],
            flui_painting::paint::TileMode::Clamp,
        ));
    let finite_paint_refused = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 4.0, 4.0), &finite_shaded);
        canvas.save_layer(
            Some(Rect::from_xywh(f64::NAN, 0.0, 10.0, 10.0)),
            &finite_shaded,
        );
        canvas.restore();
    });
    let kept_cmds: Vec<DrawCommand<'_>> = finite_paint_refused.iter().collect();
    match (kept_cmds[0].op, kept_cmds[1].op) {
        (
            DrawOp::Rect {
                paint: drawn_paint, ..
            },
            DrawOp::SaveLayer {
                bounds: None,
                paint: layer_paint,
            },
        ) => {
            assert!(
                Arc::ptr_eq(drawn_paint, layer_paint),
                "finite SaveLayer paint must keep its interned Arc<Paint> when refused for bounds"
            );
            assert!(layer_paint.shader.is_some());
            assert_eq!(
                layer_paint.blend_mode,
                flui_painting::paint::BlendMode::Screen
            );
            assert!(!layer_paint.anti_alias);
        }
        other => panic!("expected Rect + unbounded SaveLayer, got {other:?}"),
    }

    // Under a non-finite transform: the draw, the clip and the save-layer are
    // refused for the transform, and the markers stay, under the identity.
    let bounded = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
    let mut list = flui_painting::testing::record(|canvas| {
        canvas.save();
        canvas.translate(f64::NAN, 0.0);
        canvas.draw_rect(bounded, &Paint::fill(Color::RED));
        canvas.clip_rect(bounded);
        canvas.save_layer(Some(bounded), &Paint::fill(Color::WHITE));
        canvas.restore();
        canvas.restore();
        canvas.draw_rect(bounded, &Paint::fill(Color::BLUE));
    });
    let ops: Vec<&DrawOp> = list.iter().map(|command| command.op).collect();
    assert!(
        matches!(
            ops.as_slice(),
            [
                DrawOp::Save,
                DrawOp::ClipRect { rect, .. },
                DrawOp::SaveLayer { bounds: None, .. },
                DrawOp::RestoreLayer,
                DrawOp::Restore,
                DrawOp::Rect { .. },
            ] if *rect == Rect::ZERO
        ),
        "a non-finite transform refuses by kind: {ops:?}"
    );
    assert!(
        list.iter()
            .all(|command| command.transform.m.iter().all(|value| value.is_finite())),
        "no recorded transform is non-finite"
    );
    assert_eq!(list.refused().transform, 3);
    assert_eq!(list.refused().geometry, 0);
    assert_eq!(list.bounds(), Some(bounded), "only the finite draw counts");
    assert!(extents_are_finite(&list));

    // `append` sums the counts.
    let mut combined = DisplayList::new();
    combined.append_isolated(&mut list.clone());
    combined.append(&mut list);
    assert_eq!(combined.refused().transform, 6);

    // A run whose every op was refused is empty, and an isolated append
    // still counts it.
    let mut refused = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(
            Rect::from_ltrb(0.0, 0.0, f64::NAN, 10.0),
            &Paint::fill(Color::RED),
        );
    });
    assert!(refused.is_empty());
    combined.append_isolated(&mut refused);
    assert_eq!(combined.refused().geometry, 1);
    assert_eq!(combined.refused().transform, 6);
}

/// Font bytes whose destructor panics: user code a recorded paragraph's last
/// owner runs.
struct PanicOnDrop(&'static [u8]);

impl AsRef<[u8]> for PanicOnDrop {
    fn as_ref(&self) -> &[u8] {
        self.0
    }
}

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("font bytes dropped");
    }
}

/// A paragraph whose last owner's drop panics.
fn paragraph_that_panics_on_drop() -> Arc<flui_painting::ShapedParagraph> {
    let bytes: flui_painting::glyphs::FontBytes = Arc::new(PanicOnDrop(b""));
    Arc::new(flui_painting::testing::paragraph_with_font_bytes(
        &shaped_paragraph(),
        &bytes,
    ))
}

/// `DisplayList::clear` resets what the list caches before it drops what it
/// recorded, so a destructor that panics, a command's own or the one of a scene the list
/// keeps beside its commands, leaves an empty list with no cached extent, and what is
/// appended to it next reports only its own (ADR-0306 §7).
#[test]
pub(crate) fn a_destructor_that_panics_during_clear_leaves_the_list_empty() {
    use flui_painting::scene3d::{Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d};

    let own = |canvas: &mut Canvas| {
        let paragraph = paragraph_that_panics_on_drop();
        canvas.draw_paragraph(&paragraph, Offset::ZERO, Color::BLACK);
    };
    let of_a_scene = |canvas: &mut Canvas| {
        let paragraph = paragraph_that_panics_on_drop();
        let mut label = Canvas::new();
        label.draw_paragraph(&paragraph, Offset::ZERO, Color::BLACK);
        let material = PbrMaterial::from_color(Color::RED, 0.5)
            .try_live_2d_surface(Arc::new(label.finish()), 8, 8, Color::WHITE)
            .expect("one surface deep");
        let sphere =
            MeshInstance3d::new(Mesh3d::uv_sphere(1.0, 4, 4), material, Matrix4::identity());
        canvas.draw_scene3d(
            Rect::from_xywh(0.0, 0.0, 40.0, 40.0),
            Scene3d::new(Camera3d::default()).with_instance(sphere),
        );
    };
    let cases: [(&str, Drawing<'_>); 2] = [("a paragraph", &own), ("a scene", &of_a_scene)];
    for (name, draw) in cases {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 40.0, 40.0),
            &Paint::fill(Color::RED),
        );
        draw(&mut canvas);
        let mut list = canvas.take_recording();

        let unwound = flui_foundation::panic::catch(|| list.clear());
        assert!(
            unwound.is_err(),
            "{name}: the list was the last owner of the bytes"
        );
        assert!(list.is_empty(), "{name}");
        assert_eq!(list.bounds(), None, "{name}");
        assert_eq!(list.damage_extent(), None, "{name}");
        assert_eq!(list.volatile_extent(), None, "{name}");
        assert_eq!(list.refused(), RefusedOps::default(), "{name}");

        let rect = Rect::from_xywh(1.0, 2.0, 3.0, 4.0);
        let mut next = Canvas::new();
        next.draw_rect(rect, &Paint::fill(Color::RED));
        list.append(&mut next.finish());
        assert_eq!(list.bounds(), Some(rect), "{name}: the list records again");
    }
}

/// A measure hands back a recording whose drop can run a caller's code, where the code runs,
/// and drops every other itself. The canvas measures the next drawing either way.
#[test]
pub(crate) fn a_measure_hands_back_what_a_callers_code_may_drop() {
    use flui_painting::scene3d::{Camera3d, Scene3d};

    let rect = Rect::from_xywh(0.0, 0.0, 400.0, 400.0);
    let extent = |rect| Some(DamageExtent::Bounded(rect));
    let mut measuring = MeasuringCanvas::new();
    let paragraph = paragraph_that_panics_on_drop();
    let canvas = measuring.start_at(Offset::new(7.0, 9.0));
    canvas.draw_rect(rect, &Paint::fill(Color::RED));
    canvas.draw_paragraph(&paragraph, Offset::new(100.0, 100.0), Color::BLACK);
    drop(paragraph);
    let measured = measuring.take();
    assert_eq!(
        measured.extent,
        extent(Rect::from_xywh(7.0, 9.0, 400.0, 400.0))
    );
    assert!(measured.moves_with_start && measured.drawn_blind);
    assert!(measuring.is_empty());
    let held = measured.held.expect("it holds a paragraph");
    let dropped = flui_foundation::panic::catch(|| drop(held));
    assert!(dropped.is_err(), "the taker dropped the caller's bytes");

    let shadow = shaped_paragraph();
    let holds: [(&str, Drawing<'_>); 2] = [
        ("the shadow of a paragraph", &|canvas| {
            canvas.draw_paragraph_shadow(&shadow, Offset::ZERO, Color::BLACK, BlurSigma::ZERO);
        }),
        ("a scene, whose materials hold lists", &|canvas| {
            canvas.draw_scene3d(rect, Scene3d::new(Camera3d::default()));
        }),
    ];
    for (name, draw) in holds {
        draw(measuring.start_at(Offset::ZERO));
        assert!(measuring.take().held.is_some(), "{name}");
    }

    let canvas = measuring.start_at(Offset::ZERO);
    canvas.draw_rect(rect, &Paint::fill(Color::RED));
    laid_out_text().paint(canvas, Offset::new(100.0, 100.0));
    let measured = measuring.take();
    assert!(measured.held.is_none(), "nothing of a caller is recorded");
    assert_eq!(measured.extent, extent(rect), "the text lies in the rect");
    let nothing = measuring.take();
    assert!(nothing.extent.is_none() && nothing.held.is_none());
}

/// A list dropped while another stands runs no caller's code where the other holds each of its
/// paragraphs at the same command. One shaped anew, one at another command and any scene are
/// the list's own to drop.
#[test]
pub(crate) fn a_list_tells_which_paragraphs_another_holds() {
    use flui_painting::scene3d::{Camera3d, Scene3d};

    let rect = Rect::from_xywh(0.0, 0.0, 40.0, 40.0);
    let [text, again] = [shaped_paragraph(), shaped_paragraph()];
    let list = |draw: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(rect, &Paint::fill(Color::RED));
        draw(&mut canvas);
        canvas.finish()
    };
    let drawn = |paragraph: &Arc<_>| {
        list(&|canvas| canvas.draw_paragraph(paragraph, Offset::ZERO, Color::BLACK))
    };
    let cast = |paragraph: &Arc<_>| {
        list(&|canvas| {
            canvas.draw_paragraph_shadow(paragraph, Offset::ZERO, Color::BLACK, BlurSigma::ZERO);
        })
    };
    let twice = list(&|canvas| {
        canvas.draw_rect(rect, &Paint::fill(Color::RED));
        canvas.draw_paragraph(&text, Offset::ZERO, Color::BLACK);
    });
    let scene = || list(&|canvas| canvas.draw_scene3d(rect, Scene3d::new(Camera3d::default())));
    let cases = [
        ("no paragraph", list(&|_| {}), drawn(&text), true),
        ("the same", drawn(&text), drawn(&text), true),
        ("the same shadow", cast(&text), cast(&text), true),
        ("shaped anew", drawn(&again), drawn(&text), false),
        ("a shadow shaped anew", cast(&again), cast(&text), false),
        ("at another command", twice, drawn(&text), false),
        ("a scene", scene(), scene(), false),
    ];
    for (name, list, kept, shares) in cases {
        assert_eq!(list.shares_callers_values(&kept), shares, "{name}");
    }
}

/// A canvas that measures records into the room of the drawing before, and gives back the room
/// of a drawing far larger than a node's: one such node leaves every later pass no more.
#[test]
pub(crate) fn a_measuring_canvas_keeps_room_up_to_a_bound() {
    use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

    assert!(CountingAllocator::is_installed());
    let paint = Paint::fill(Color::RED);
    let mut measuring = MeasuringCanvas::new();
    let mut measure = |draws: usize| {
        HeapCounts::during(|| {
            let canvas = measuring.start_at(Offset::ZERO);
            for _ in 0..draws {
                canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 1.0, 1.0), &paint);
            }
            assert!(measuring.take().extent.is_some());
        })
        .0
    };
    for (draws, keeps) in [(100, true), (10_000, false)] {
        let first = measure(draws).allocated_bytes;
        let again = measure(draws).allocated_bytes;
        assert_eq!(
            again < first / 4,
            keeps,
            "{draws} draws: {first} bytes, then {again}"
        );
    }
}

/// A painter that reads the list it drew on a canvas that measures reads one its text is missing
/// from, and one that starts the canvas anew or puts another in its place takes what it measured
/// out of it: the canvas says of each that only a drawing tells how far it reaches, until the
/// next recording. How many draws there are and which box they take it answers as a canvas that
/// draws does, so a painter may ask that.
#[test]
pub(crate) fn a_painter_that_reads_or_replaces_a_measure_is_told_of() {
    type Read = fn(&mut Canvas, &DisplayList);
    let reads: [(&str, bool, Read); 7] = [
        ("len", true, |canvas, drawn| {
            assert_eq!(canvas.len(), drawn.len());
        }),
        ("bounds", true, |canvas, drawn| {
            assert_eq!(canvas.bounds(), drawn.bounds());
        }),
        ("display_list", false, |canvas, _| {
            assert!(canvas.display_list().is_empty());
        }),
        ("as_ref", false, |canvas, _| {
            assert!(AsRef::<DisplayList>::as_ref(canvas).is_empty());
        }),
        ("take_recording", false, |canvas, _| {
            assert!(canvas.take_recording().is_empty());
        }),
        ("reset", false, |canvas, _| canvas.reset()),
        ("mem::take", false, |canvas, _| drop(std::mem::take(canvas))),
    ];
    let text = laid_out_text();
    let drawn = flui_painting::testing::record(|canvas| text.paint(canvas, Offset::ZERO));
    let mut measuring = MeasuringCanvas::new();
    for (name, still_blind, read) in reads {
        text.paint(measuring.start_at(Offset::ZERO), Offset::ZERO);
        assert!(!measuring.canvas().is_empty(), "{name}: the text is drawn");
        let whole = measuring.take();
        assert!(whole.drawn_blind, "{name}: nothing read it");
        assert!(whole.extent.is_some());

        text.paint(measuring.start_at(Offset::ZERO), Offset::ZERO);
        read(measuring.canvas(), &drawn);
        text.paint(measuring.canvas(), Offset::ZERO);
        assert_eq!(measuring.take().drawn_blind, still_blind, "{name}");
        assert_eq!(measuring.canvas().len(), 0, "{name}: nothing is drawn yet");
    }
    // What a painter starts anew is a canvas like any other, and draws.
    let anew: [fn(&mut Canvas); 2] = [Canvas::reset, |canvas| drop(canvas.take_recording())];
    for start_anew in anew {
        let canvas = measuring.start_at(Offset::ZERO);
        start_anew(canvas);
        text.paint(canvas, Offset::ZERO);
        assert_eq!(canvas.display_list().iter().count(), drawn.len());
        drop(measuring.take());
    }
}

/// A shadow is known to have no glyph to cast it once it is drawn, as one of a span on a line
/// that is cut off: a measure counts it, and both canvases say of a painter that asked for the
/// count or the box after it that only a drawing answers.
///
/// Fails against a drawing that says a measure would have answered: the painter's node is
/// measured again before each of its paints.
#[test]
pub(crate) fn a_count_a_shadow_may_not_be_in_is_told_of() {
    let shadowed =
        TextStyle::new().with_shadow(Shadow::new(Color::BLACK, Offset::new(0.0, 40.0), 0.0));
    let text = laid_out(
        flui_painting::TextPainter::new()
            .with_text(TextSpan::new("Ag\n").with_child(TextSpan::styled("cut", shadowed)))
            .with_max_lines(Some(1)),
    );
    let drawn = flui_painting::testing::record(|canvas| text.paint(canvas, Offset::ZERO));
    let mut measuring = MeasuringCanvas::new();
    let reads: [fn(&Canvas); 2] = [
        |canvas| {
            let _ = canvas.len();
        },
        |canvas| {
            let _ = canvas.bounds();
        },
    ];
    let canvas = measuring.start_at(Offset::ZERO);
    text.paint(canvas, Offset::ZERO);
    assert_eq!(canvas.len(), drawn.len() + 1, "the shadow draws nothing");
    let _ = measuring.take();
    let mut recording = RecordingCanvas::new();
    for read in reads {
        for asks_after in [false, true] {
            let paint = |canvas: &mut Canvas| {
                if !asks_after {
                    read(canvas);
                }
                text.paint(canvas, Offset::ZERO);
                if asks_after {
                    read(canvas);
                }
            };
            paint(measuring.start_at(Offset::ZERO));
            assert!(!measuring.is_empty(), "the lender's own question");
            assert_eq!(measuring.take().drawn_blind, !asks_after);
            paint(recording.start_at(Offset::ZERO));
            assert_eq!(recording.take().drawn_blind, !asks_after);
        }
    }
}

/// A buffer handed to a canvas that measured something and recorded no command leaves what it
/// measured: the canvas takes a buffer only where it holds nothing.
#[test]
pub(crate) fn a_buffer_handed_to_a_measure_leaves_its_extent() {
    let mut drawn = Canvas::new();
    for _ in 0..64 {
        drawn.draw_rect(
            Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            &Paint::fill(Color::RED),
        );
    }
    let mut measuring = MeasuringCanvas::new();
    let text = laid_out_text();
    text.paint(measuring.start_at(Offset::ZERO), Offset::ZERO);
    measuring.canvas().record_into(drawn.finish());
    let measured = measuring.take();
    text.paint(measuring.start_at(Offset::ZERO), Offset::ZERO);
    assert!(measured.extent.is_some());
    assert_eq!(measured.extent, measuring.take().extent);
}

/// `Canvas::reset` resets every field before it drops what it recorded, so a
/// destructor that panics leaves an empty canvas with no cached extent, an
/// identity transform and no open save, and the canvas records again
/// (ADR-0306 §7).
#[test]
pub(crate) fn a_destructor_that_panics_during_reset_leaves_the_canvas_empty() {
    use flui_foundation::geometry::Offset;

    let bytes: flui_painting::glyphs::FontBytes = Arc::new(PanicOnDrop(b""));
    let paragraph = Arc::new(flui_painting::testing::paragraph_with_font_bytes(
        &shaped_paragraph(),
        &bytes,
    ));
    drop(bytes);
    let mut canvas = Canvas::new();
    canvas.save();
    canvas.translate(7.0, 9.0);
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
        &Paint::fill(Color::RED),
    );
    canvas.draw_paragraph(&paragraph, Offset::ZERO, Color::BLACK);
    drop(paragraph);

    let unwound = flui_foundation::panic::catch(|| canvas.reset());
    assert!(
        unwound.is_err(),
        "the recorded paragraph was the bytes' last owner"
    );
    assert!(canvas.is_empty());
    assert_eq!(canvas.bounds(), None);
    assert_eq!(canvas.display_list().damage_extent(), None);
    assert_eq!(canvas.display_list().refused(), RefusedOps::default());
    assert_eq!(canvas.save_count(), 1);
    assert_eq!(
        canvas.transform_matrix(),
        flui_foundation::geometry::Matrix4::IDENTITY
    );

    let rect = Rect::from_xywh(1.0, 2.0, 3.0, 4.0);
    canvas.draw_rect(rect, &Paint::fill(Color::RED));
    assert_eq!(
        canvas.finish().bounds(),
        Some(rect),
        "the canvas records again"
    );
}

/// The ops of one run share one transform entry: a reader gets the same
/// reference for each, the identity is one shared constant, and a moved CTM
/// takes an entry of its own (ADR-0306 §1, §5).
#[test]
pub(crate) fn ops_under_one_transform_share_its_entry() {
    let paint = Paint::fill(Color::RED);
    let rect = Rect::from_xywh(0.0, 0.0, 4.0, 4.0);
    let list = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(rect, &paint);
        canvas.translate(10.0, 0.0);
        canvas.draw_rect(rect, &paint);
        canvas.draw_rect(rect, &paint);
        canvas.translate(0.0, 5.0);
        canvas.draw_rect(rect, &paint);
    });
    let commands: Vec<DrawCommand<'_>> = list.iter().collect();
    assert_eq!(commands.len(), 4);
    assert_eq!(*commands[0].transform, Matrix4::IDENTITY);
    assert!(
        std::ptr::eq(
            commands[0].transform,
            list.get(0).expect("recorded").transform
        ),
        "the identity is one shared constant"
    );
    assert!(
        std::ptr::eq(commands[1].transform, commands[2].transform),
        "two ops under one CTM share its entry"
    );
    assert_eq!(*commands[1].transform, Matrix4::translation(10.0, 0.0, 0.0));
    assert!(!std::ptr::eq(commands[2].transform, commands[3].transform));
    assert_eq!(*commands[3].transform, Matrix4::translation(10.0, 5.0, 0.0));
    assert_eq!(list.bounds(), Some(Rect::from_ltrb(0.0, 0.0, 14.0, 9.0)));
    assert_eq!(list.iter().rev().count(), 4);
    assert!(list.get(4).is_none());
}

/// Appending moves each op with the transform it was recorded under, into a
/// receiver that already holds entries of its own, both by `append` and by
/// `append_isolated`, and a receiver that was empty takes the run as it is.
#[test]
pub(crate) fn appended_commands_keep_their_transforms() {
    let paint = Paint::fill(Color::RED);
    let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
    let run = |dx: f64, clip: bool| {
        flui_painting::testing::record(|canvas| {
            canvas.translate(dx, 0.0);
            if clip {
                canvas.save();
                canvas.clip_rect(rect);
            }
            canvas.draw_rect(rect, &paint);
            canvas.translate(0.0, 1.0);
            canvas.draw_rect(rect, &paint);
            if clip {
                canvas.restore();
            }
        })
    };
    let transforms = |list: &DisplayList| -> Vec<(Matrix4, &'static str)> {
        list.iter()
            .map(|command| {
                let kind = match command.op {
                    DrawOp::Rect { .. } => "rect",
                    DrawOp::Save => "save",
                    DrawOp::Restore => "restore",
                    DrawOp::ClipRect { .. } => "clip",
                    other => panic!("unexpected op {other:?}"),
                };
                (*command.transform, kind)
            })
            .collect()
    };
    let at = |dx: f64, dy: f64| Matrix4::translation(dx, dy, 0.0);

    let mut appended = run(1.0, false);
    appended.append(&mut run(20.0, false));
    assert_eq!(
        transforms(&appended),
        vec![
            (at(1.0, 0.0), "rect"),
            (at(1.0, 1.0), "rect"),
            (at(20.0, 0.0), "rect"),
            (at(20.0, 1.0), "rect"),
        ],
    );

    let mut isolated = run(1.0, false);
    isolated.append_isolated(&mut run(30.0, true));
    assert_eq!(
        transforms(&isolated),
        vec![
            (at(1.0, 0.0), "rect"),
            (at(1.0, 1.0), "rect"),
            (Matrix4::IDENTITY, "save"),
            (at(30.0, 0.0), "save"),
            (at(30.0, 0.0), "clip"),
            (at(30.0, 0.0), "rect"),
            (at(30.0, 1.0), "rect"),
            (at(30.0, 1.0), "restore"),
            (Matrix4::IDENTITY, "restore"),
        ],
    );

    // An empty list takes the appended run's storage, its transforms with it.
    let mut empty = DisplayList::new();
    empty.append(&mut run(60.0, false));
    assert_eq!(
        transforms(&empty),
        vec![(at(60.0, 0.0), "rect"), (at(60.0, 1.0), "rect")],
    );

    let mut first = DisplayList::new();
    first.append_isolated(&mut run(40.0, true));
    first.append(&mut run(50.0, false));
    assert_eq!(
        transforms(&first),
        vec![
            (Matrix4::IDENTITY, "save"),
            (at(40.0, 0.0), "save"),
            (at(40.0, 0.0), "clip"),
            (at(40.0, 0.0), "rect"),
            (at(40.0, 1.0), "rect"),
            (at(40.0, 1.0), "restore"),
            (Matrix4::IDENTITY, "restore"),
            (at(50.0, 0.0), "rect"),
            (at(50.0, 1.0), "rect"),
        ],
    );
}

/// A shape, a shadowed and filled card, a clip and a ring: every kind of op
/// that keeps its large data beside the commands, plus a plain rect.
fn draw_payloads(canvas: &mut Canvas, card: &Path, curve: &Path) {
    let paint = Paint::fill(Color::RED);
    let outer = RRect::from_rect_circular(Rect::from_ltrb(0.0, 0.0, 40.0, 40.0), 8.0);
    let inner = RRect::from_rect_circular(Rect::from_ltrb(4.0, 4.0, 36.0, 36.0), 4.0);
    canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), &paint);
    canvas.draw_shadow(card, Color::BLACK, 4.0);
    canvas.draw_path(card, &paint);
    canvas.draw_path(curve, &paint);
    canvas.draw_drrect(outer, inner, &paint);
    canvas.save();
    canvas.clip_path(curve);
    canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 2.0, 2.0), &paint);
    canvas.restore();
}

fn sample_paths() -> (Path, Path) {
    let card = Path::from_rrect(RRect::from_rect_circular(
        Rect::from_ltrb(0.0, 0.0, 30.0, 20.0),
        6.0,
    ));
    let mut curve = Path::new();
    curve.move_to(Point::new(0.0, 0.0));
    curve.quadratic_bezier_to(Point::new(10.0, 20.0), Point::new(20.0, 0.0));
    curve.close();
    // Built once here, so each clone the canvas keeps shares the curves.
    let _ = curve.compute_bounds();
    (card, curve)
}

/// A list a scene let go of is recorded into again without asking the heap
/// for a block: its commands, transforms and payloads keep their room
/// through `clear`, so a repaint that draws paths, shadows, rings and path
/// clips again allocates nothing (ADR-0333).
#[test]
pub(crate) fn re_recording_a_warm_list_with_payloads_allocates_nothing() {
    let (card, curve) = sample_paths();
    let mut canvas = Canvas::new();
    canvas.translate(3.0, 5.0);
    draw_payloads(&mut canvas, &card, &curve);
    let first = canvas.take_recording();
    let commands = first.len();
    canvas.record_into(first);

    let (allocations, second) = crate::foreign_image::allocations_during(|| {
        canvas.translate(3.0, 5.0);
        draw_payloads(&mut canvas, &card, &curve);
        canvas.take_recording()
    });
    assert_eq!(second.len(), commands, "the same frame was recorded again");
    assert_eq!(
        allocations, 0,
        "re-recording into a warm list asked the heap for {allocations} blocks"
    );
}

/// Ops name their payloads by id: a shadowed and filled card keeps its path
/// once, and appending rebases the ids of the moved run, so every command
/// of the joined list reads the payload it was recorded with.
#[test]
pub(crate) fn appended_payloads_follow_their_commands() {
    let (card, curve) = sample_paths();
    let record = |path: &Path| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_shadow(path, Color::BLACK, 2.0);
            canvas.draw_path(path, &Paint::fill(Color::BLUE));
            canvas.clip_path(&curve);
        })
    };
    let paths = |list: &DisplayList| -> Vec<Path> {
        list.iter()
            .filter_map(|command| match command.op {
                DrawOp::Shadow { path, .. }
                | DrawOp::Path { path, .. }
                | DrawOp::ClipPath { path, .. } => Some(command.payload(*path).clone()),
                _ => None,
            })
            .collect()
    };
    let ids = |list: &DisplayList| -> Vec<PayloadId<Path>> {
        list.iter()
            .filter_map(|command| match command.op {
                DrawOp::Shadow { path, .. } | DrawOp::Path { path, .. } => Some(*path),
                _ => None,
            })
            .collect()
    };

    let shared = record(&card);
    let [shadow, fill] = ids(&shared)[..] else {
        panic!("a shadow and a fill were recorded");
    };
    assert_eq!(shadow, fill, "the shadowed and filled card is kept once");

    let square_again = || Path::rectangle(Rect::from_ltrb(0.0, 0.0, 5.0, 5.0));
    let square = square_again();
    let mut joined = record(&card);
    joined.append(&mut record(&square));
    assert_eq!(
        paths(&joined),
        [
            card.clone(),
            card.clone(),
            curve.clone(),
            square.clone(),
            square,
            curve.clone()
        ]
    );

    let mut empty = DisplayList::new();
    empty.append(&mut record(&card));

    // An id names nothing outside the command whose op holds it.
    let clip = joined.get(2).expect("the first run's clip");
    let DrawOp::ClipPath { path: clip_id, .. } = clip.op else {
        panic!("the third command is the clip");
    };
    assert_eq!(clip.try_payload(*clip_id), Some(&curve));
    let DrawOp::Shadow {
        path: own_shadow, ..
    } = joined.get(0).expect("the first run's shadow").op
    else {
        panic!("the first command is the shadow");
    };
    assert_eq!(clip.try_payload(*own_shadow), None, "another command's id");
    let rect = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(
            Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
            &Paint::fill(Color::RED),
        );
    });
    let rect = rect.get(0).expect("the rectangle");
    assert_eq!(
        rect.try_payload(*clip_id),
        None,
        "an op that holds no payload"
    );
    assert_eq!(paths(&empty), [card.clone(), card.clone(), curve.clone()]);

    // A receiver with a transform of its own but no payloads, by `append`
    // and by `append_isolated`, first run and later run alike.
    let moved = || {
        flui_painting::testing::record(|canvas| {
            canvas.translate(7.0, 0.0);
            canvas.draw_rect(
                Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
                &Paint::fill(Color::RED),
            );
        })
    };
    // A run under a transform of its own, shadowed and filled, appended
    // after a receiver whose one op has another transform: each moved
    // command keeps its transform and its payload.
    let lifted = || {
        flui_painting::testing::record(|canvas| {
            canvas.translate(0.0, 9.0);
            canvas.draw_shadow(&square_again(), Color::BLACK, 2.0);
            canvas.draw_path(&square_again(), &Paint::fill(Color::BLUE));
            canvas.clip_path(&curve);
        })
    };
    let lifted_square = || (Matrix4::translation(0.0, 9.0, 0.0), square_again());
    let placed = |list: &DisplayList| -> Vec<(Matrix4, Path)> {
        list.iter()
            .filter_map(|command| match command.op {
                DrawOp::Shadow { path, .. } | DrawOp::Path { path, .. } => {
                    Some((*command.transform, command.payload(*path).clone()))
                }
                _ => None,
            })
            .collect()
    };
    let mut plain = moved();
    plain.append(&mut record(&card));
    plain.append(&mut lifted());
    assert_eq!(
        placed(&plain),
        [
            (Matrix4::IDENTITY, card.clone()),
            (Matrix4::IDENTITY, card.clone()),
            lifted_square(),
            lifted_square()
        ]
    );
    let mut isolated = DisplayList::new();
    isolated.append_isolated(&mut record(&card));
    isolated.append_isolated(&mut record(&square_again()));
    assert_eq!(
        paths(&isolated),
        [
            card.clone(),
            card,
            curve.clone(),
            square_again(),
            square_again(),
            curve.clone()
        ]
    );
    let mut after_moved = moved();
    after_moved.append_isolated(&mut lifted());
    assert_eq!(placed(&after_moved), [lifted_square(), lifted_square()]);
    let mut after_moved_plainly = moved();
    after_moved_plainly.append(&mut lifted());
    assert_eq!(
        placed(&after_moved_plainly),
        [lifted_square(), lifted_square()]
    );
    let kinds: Vec<&str> = after_moved
        .iter()
        .map(|command| match command.op {
            DrawOp::Rect { .. } => "rect",
            DrawOp::Save => "save",
            DrawOp::Shadow { .. } => "shadow",
            DrawOp::Path { .. } => "path",
            DrawOp::ClipPath { .. } => "clip",
            DrawOp::Restore => "restore",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        ["rect", "save", "shadow", "path", "clip", "restore"],
        "a run that clips is scoped where it lands"
    );
    let clip = after_moved.get(4).expect("the scoped clip");
    assert_eq!(*clip.transform, Matrix4::translation(0.0, 9.0, 0.0));
}

/// A command describes what it draws, not where its list keeps the payload:
/// the same run reads the same alone and appended after other payloads, and
/// a command reads the same from its list, as an owned copy and borrowed
/// back from that copy.
#[test]
pub(crate) fn a_command_describes_itself_wherever_its_payload_sits() {
    let (card, curve) = sample_paths();
    let run = || {
        flui_painting::testing::record(|canvas| {
            canvas.draw_path(&card, &Paint::fill(Color::BLUE));
            canvas.clip_path(&curve);
        })
    };
    let texts = |list: &DisplayList| -> Vec<String> {
        list.iter().map(|command| format!("{command:?}")).collect()
    };
    let alone = run();
    let mut after = flui_painting::testing::record(|canvas| {
        canvas.draw_path(&curve, &Paint::fill(Color::RED));
    });
    after.append(&mut run());
    assert_eq!(
        texts(&alone),
        texts(&after)[1..],
        "a moved payload reads the same"
    );

    for command in &alone {
        let owned = command.to_buf();
        let text = format!("{command:?}");
        assert_eq!(format!("{owned:?}"), text);
        assert_eq!(format!("{:?}", owned.command()), text);
    }
}

/// A paint's fingerprint takes an extended colour as it is (ADR-0470 §1): a Display
/// P3 red reads apart from the sRGB red its bytes clip to, in a fill and in a
/// gradient's stops, and two extended colours read apart from each other.
#[test]
pub(crate) fn paint_fingerprint_distinguishes_extended_colours() {
    use flui_painting::paint::Shader;

    let p3_red = Color::display_p3(1.0, 0.0, 0.0, 1.0);
    let p3_orange = Color::display_p3(1.0, 0.5, 0.0, 1.0);
    assert_eq!(
        p3_red.to_rgba8(),
        Color::RED.to_rgba8(),
        "the two reds share their bytes"
    );
    let fill = |color: Color| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0), &Paint::fill(color));
        })
    };
    let ramp = |color: Color| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_rect(
                Rect::from_ltrb(0.0, 0.0, 4.0, 4.0),
                &Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
                    Offset::new(0.0, 0.0),
                    Offset::new(4.0, 0.0),
                    [Color::BLACK, color],
                )),
            );
        })
    };
    let mut values = flui_painting::CommandValues::default();
    let lists: [(&str, &dyn Fn(Color) -> DisplayList); 2] =
        [("a fill", &fill), ("a gradient stop", &ramp)];
    for (what, list) in lists {
        let wide = list(p3_red);
        assert_eq!(
            wide.fingerprint(),
            list(p3_red).fingerprint(),
            "{what}: one extended colour reads alike"
        );
        assert!(wide.draws_as(&list(p3_red), &mut values), "{what}");
        for (other, name) in [(Color::RED, "sRGB red"), (p3_orange, "P3 orange")] {
            let other = list(other);
            assert_ne!(
                wide.fingerprint(),
                other.fingerprint(),
                "{what}: P3 red reads apart from {name}"
            );
            assert!(!wide.draws_as(&other, &mut values), "{what} against {name}");
        }
    }
}

/// A list's fingerprint follows what its commands draw: the same drawing
/// reads alike wherever the list keeps its payloads, and a change of any value
/// a command draws with, a payload's content included, reads apart.
#[test]
pub(crate) fn a_fingerprint_reads_what_the_commands_draw() {
    use flui_painting::paint::{
        BlendMode, ColorFilter, ColorMatrix, GainMap, GainMapChannels, GainMapMetadata,
        GainMapPixels, Image, ImageRange,
    };

    let (card, curve) = sample_paths();
    let pixel = |red: u8| Image::from_rgba8(1, 1, vec![red, 0, 0, 255]);
    let drawing = |path: &Path, color: Color, dx: f64, red: u8| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_shadow(path, Color::BLACK, 4.0);
            canvas.draw_path(path, &Paint::fill(color));
            canvas.translate(dx, 0.0);
            canvas.draw_image(pixel(red), Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), None);
        })
    };
    let base = drawing(&card, Color::BLUE, 5.0, 10);

    // The shadow and the fill share one entry here, and keep one each when
    // the fill comes from a list appended after the shadow's.
    let mut split = flui_painting::testing::record(|canvas| {
        canvas.draw_shadow(&card, Color::BLACK, 4.0);
    });
    split.append(&mut flui_painting::testing::record(|canvas| {
        canvas.draw_path(&card, &Paint::fill(Color::BLUE));
        canvas.translate(5.0, 0.0);
        canvas.draw_image(pixel(10), Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), None);
    }));
    assert_eq!(
        base.fingerprint(),
        drawing(&card, Color::BLUE, 5.0, 10).fingerprint(),
        "the same drawing reads alike"
    );
    assert_eq!(
        base.fingerprint(),
        split.fingerprint(),
        "a payload is read by content, not by position"
    );

    // The same curves without the rounded-rectangle shape the engine draws
    // the analytic shadow and the rounded fill from.
    let unshaped = card
        .transform(&Matrix4::IDENTITY)
        .expect("the identity transforms a finite path");
    let changed = [
        ("the path's shape", drawing(&unshaped, Color::BLUE, 5.0, 10)),
        ("the path's curves", drawing(&curve, Color::BLUE, 5.0, 10)),
        ("the paint", drawing(&card, Color::RED, 5.0, 10)),
        ("the transform", drawing(&card, Color::BLUE, 6.0, 10)),
        ("the image's pixels", drawing(&card, Color::BLUE, 5.0, 11)),
    ];
    for (what, list) in changed {
        assert_eq!(list.len(), base.len());
        assert_ne!(
            list.fingerprint(),
            base.fingerprint(),
            "a change of {what} reads apart"
        );
    }

    // Images of the same pixels read apart by what those pixels mean above SDR
    // white: the range, the gain map's samples and its metadata.
    let ranged = |range: Option<ImageRange>| {
        let image = pixel(10);
        let image = match range {
            Some(range) => image
                .try_with_range(range)
                .expect("a one-sample map fits a one-pixel image"),
            None => image,
        };
        flui_painting::testing::record(|canvas| {
            canvas.draw_image(image, Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), None);
        })
        .fingerprint()
    };
    let gain_map = |sample: u8, metadata: GainMapMetadata| {
        let pixels =
            GainMapPixels::try_new(1, 1, GainMapChannels::One, vec![sample]).expect("one sample");
        Some(ImageRange::GainMapped(
            GainMap::try_new(pixels, metadata).expect("metadata in range"),
        ))
    };
    let metadata = GainMapMetadata::new(0.0, 2.0);
    let ranges = [
        ("SDR", ranged(None)),
        ("HDR", ranged(Some(ImageRange::Hdr))),
        ("gain-mapped", ranged(gain_map(128, metadata))),
        ("another map sample", ranged(gain_map(129, metadata))),
        (
            "another alternate headroom",
            ranged(gain_map(128, GainMapMetadata::new(0.0, 3.0))),
        ),
        (
            "another offset",
            ranged(gain_map(128, metadata.offsets([0.0; 3], [1.0 / 64.0; 3]))),
        ),
        (
            "another gamma",
            ranged(gain_map(128, metadata.gamma([1.0, 1.0, 2.0]))),
        ),
    ];
    for (index, (what, fingerprint)) in ranges.iter().enumerate() {
        for (other, other_fingerprint) in &ranges[index + 1..] {
            assert_ne!(
                fingerprint, other_fingerprint,
                "{what} reads apart from {other}"
            );
        }
    }

    // An image drawn through a blend and then a matrix reads apart by each of the three.
    let filtered = |color: Color, blend_mode: BlendMode, matrix: ColorMatrix| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_image_filtered(
                pixel(10),
                Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
                ColorFilter::mode_then_matrix(color, blend_mode, matrix),
                None,
            );
        })
        .fingerprint()
    };
    let invert = ColorMatrix::invert();
    let inverted_tint = filtered(Color::RED, BlendMode::SrcIn, invert);
    for (what, fingerprint) in [
        (
            "the filter's colour",
            filtered(Color::BLUE, BlendMode::SrcIn, invert),
        ),
        (
            "the filter's mode",
            filtered(Color::RED, BlendMode::Modulate, invert),
        ),
        (
            "the filter's matrix",
            filtered(Color::RED, BlendMode::SrcIn, ColorMatrix::identity()),
        ),
    ] {
        assert_ne!(fingerprint, inverted_tint, "a change of {what} reads apart");
    }
    assert_eq!(
        ranges[2].1,
        ranged(gain_map(128, metadata)),
        "the same gain map reads alike"
    );

    // A paragraph reads apart by what its glyphs rasterize with, though its
    // text, glyphs and placement stay the same.
    let shaped = flui_painting::ShapedParagraph::clone(&shaped_paragraph());
    let text = |paragraph: flui_painting::ShapedParagraph| {
        let paragraph = Arc::new(paragraph);
        flui_painting::testing::record(|canvas| {
            canvas.draw_paragraph(&paragraph, Offset::ZERO, Color::BLACK);
        })
    };
    let styled = |synthesis, coords: &[i16]| {
        flui_painting::testing::paragraph_with_run_styles(&shaped, synthesis, coords)
            .expect("the fixture coordinates fit u32")
    };
    let plain = text(styled(Synthesis::default(), &[]));
    assert_eq!(plain.fingerprint(), text(shaped.clone()).fingerprint());
    let faced = |first_id| {
        text(
            flui_painting::testing::paragraph_with_font_ids(&shaped, first_id)
                .expect("fixture font ids fit u64"),
        )
    };
    let emboldened = Synthesis::new(Synthesis::FULL_EMBOLDEN_WEIGHT, 0);
    let changed = [
        ("the face", faced(1).fingerprint(), faced(2).fingerprint()),
        (
            "the synthesis",
            plain.fingerprint(),
            text(styled(emboldened, &[])).fingerprint(),
        ),
        (
            "the variation coordinates",
            text(styled(Synthesis::default(), &[100])).fingerprint(),
            text(styled(Synthesis::default(), &[200])).fingerprint(),
        ),
    ];
    for (what, before, after) in changed {
        assert_ne!(before, after, "a change of {what} reads apart");
    }
}

/// A list draws as another when each command holds the same values: wherever
/// either keeps its payloads, an image by the allocation that holds its
/// pixels, a paragraph by what was shaped. A change of any value, one command
/// more or fewer, or the same commands in another order reads apart.
#[test]
pub(crate) fn a_list_draws_as_another_that_holds_the_same_values() {
    use flui_painting::paint::Image;
    use flui_painting::{CommandValues, DisplayList};

    let mut values = CommandValues::default();
    let mut same = |list: &DisplayList, other: &DisplayList| list.draws_as(other, &mut values);

    let (card, curve) = sample_paths();
    let pixel = Image::from_rgba8(1, 1, vec![10, 0, 0, 255]);
    let drawing = |path: &Path, color: Color, dx: f64, image: &Image| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_shadow(path, Color::BLACK, 4.0);
            canvas.draw_path(path, &Paint::fill(color));
            canvas.translate(dx, 0.0);
            canvas.draw_image(image.clone(), Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), None);
        })
    };
    let base = drawing(&card, Color::BLUE, 5.0, &pixel);
    assert!(same(&base, &base));
    assert!(
        same(&base, &drawing(&card, Color::BLUE, 5.0, &pixel)),
        "the same drawing recorded again"
    );

    let mut split = flui_painting::testing::record(|canvas| {
        canvas.draw_shadow(&card, Color::BLACK, 4.0);
    });
    split.append(&mut flui_painting::testing::record(|canvas| {
        canvas.draw_path(&card, &Paint::fill(Color::BLUE));
        canvas.translate(5.0, 0.0);
        canvas.draw_image(pixel.clone(), Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), None);
    }));
    assert!(
        same(&base, &split) && same(&split, &base),
        "a payload is read by content, not by position"
    );

    let rounder = Path::from_rrect(RRect::from_rect_circular(
        Rect::from_ltrb(0.0, 0.0, 30.0, 20.0),
        7.0,
    ));
    assert!(
        same(&base, &drawing(&sample_paths().0, Color::BLUE, 5.0, &pixel)),
        "a shape constructed again from the same values"
    );
    let decoded_again = Image::from_rgba8(1, 1, vec![10, 0, 0, 255]);
    let mut even_odd = sample_paths().0;
    even_odd.set_fill_type(flui_painting::paint::PathFillType::EvenOdd);
    let changed = [
        (
            "the path's curves",
            drawing(&curve, Color::BLUE, 5.0, &pixel),
        ),
        (
            "the shape a path was constructed as",
            drawing(&rounder, Color::BLUE, 5.0, &pixel),
        ),
        (
            "the offset a constructed shape was moved by",
            drawing(
                &card.translate(Offset::new(1.0, 0.0)),
                Color::BLUE,
                5.0,
                &pixel,
            ),
        ),
        (
            "the fill type",
            drawing(&even_odd, Color::BLUE, 5.0, &pixel),
        ),
        ("the paint", drawing(&card, Color::RED, 5.0, &pixel)),
        ("the transform", drawing(&card, Color::BLUE, 6.0, &pixel)),
        (
            "the image's allocation",
            drawing(&card, Color::BLUE, 5.0, &decoded_again),
        ),
    ];
    for (what, list) in changed {
        assert_eq!(list.len(), base.len());
        assert!(!same(&base, &list), "a change of {what} reads apart");
        assert!(!same(&list, &base), "a change of {what} reads apart");
    }

    let shadow = |side: BoxShadowSide, radius: f64, dy: f64, sigma: f64, color: Color| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_box_shadow(
                RRect::from_rect_circular(Rect::from_ltrb(0.0, 0.0, 30.0, 20.0), radius),
                side,
                Offset::new(0.0, dy),
                flui_painting::BlurSigma::try_new(sigma).expect("a sigma in range"),
                color,
            );
        })
    };
    let (outer, inset) = (BoxShadowSide::Outer, BoxShadowSide::inset(0.0));
    let base = shadow(inset, 4.0, 1.0, 3.0, Color::BLACK);
    assert!(
        same(&base, &shadow(inset, 4.0, 1.0, 3.0, Color::BLACK)),
        "the same box shadow"
    );
    for (what, list) in [
        ("side", shadow(outer, 4.0, 1.0, 3.0, Color::BLACK)),
        (
            "spread",
            shadow(BoxShadowSide::inset(2.0), 4.0, 1.0, 3.0, Color::BLACK),
        ),
        (
            "cut",
            shadow(
                BoxShadowSide::Inset {
                    spread: 0.0,
                    cut: EdgePlacement::AsRecorded,
                },
                4.0,
                1.0,
                3.0,
                Color::BLACK,
            ),
        ),
        ("silhouette", shadow(inset, 5.0, 1.0, 3.0, Color::BLACK)),
        ("offset", shadow(inset, 4.0, 2.0, 3.0, Color::BLACK)),
        ("blur", shadow(inset, 4.0, 1.0, 4.0, Color::BLACK)),
        ("color", shadow(inset, 4.0, 1.0, 3.0, Color::RED)),
    ] {
        assert!(!same(&base, &list), "a box shadow's {what} reads apart");
        assert_ne!(
            base.fingerprint(),
            list.fingerprint(),
            "a box shadow's {what} is hashed"
        );
    }

    let border = |radius: f64, left: f64, top: Color, shape: BoxShape| {
        use flui_painting::styling::{
            Border, BorderRadius, BorderRadiusExt as _, BorderSide, BorderStyle, BoxDecoration,
            DecorationPaintOptions,
        };
        let side = |color, width| Some(BorderSide::new(color, width, BorderStyle::Solid));
        let decoration = BoxDecoration::new()
            .set_shape(shape)
            .set_border(Some(Border {
                top: side(top, 2.0),
                right: side(Color::RED, 2.0),
                bottom: side(Color::BLACK, 2.0),
                left: side(Color::BLACK, left),
            }));
        let decoration = match shape {
            BoxShape::Circle => decoration,
            BoxShape::Rectangle => {
                decoration.set_border_radius(Some(BorderRadius::circular(radius)))
            }
        };
        flui_painting::testing::record(|canvas| {
            decoration.paint(
                canvas,
                Rect::from_ltrb(0.0, 0.0, 30.0, 30.0),
                DevicePixelRatio::ONE,
                DecorationPaintOptions::default(),
            );
        })
    };
    let base = border(15.0, 3.0, Color::RED, BoxShape::Rectangle);
    assert!(
        same(&base, &border(15.0, 3.0, Color::RED, BoxShape::Rectangle)),
        "the same border"
    );
    for (what, list) in [
        ("corners", border(4.0, 3.0, Color::RED, BoxShape::Rectangle)),
        ("width", border(15.0, 4.0, Color::RED, BoxShape::Rectangle)),
        (
            "colour",
            border(15.0, 3.0, Color::BLUE, BoxShape::Rectangle),
        ),
        // The same band but for the grid.
        ("grid", border(15.0, 3.0, Color::RED, BoxShape::Circle)),
    ] {
        assert!(!same(&base, &list), "a border's {what} reads apart");
        assert_ne!(
            base.fingerprint(),
            list.fingerprint(),
            "a border's {what} is hashed"
        );
    }

    // A 2D surface a 3D card samples is read value by value, as the outer
    // list is: the image it draws by its allocation, not by a hash of its
    // pixels.
    let carded = |image: &Image| {
        use flui_painting::scene3d::{Card3d, CardScene3d};
        let surface = Arc::new(drawing(&card, Color::BLUE, 5.0, image));
        let card = Card3d::try_from_picture(surface, 80.0, 60.0, Matrix4::IDENTITY)
            .expect("a surface one level deep is admitted");
        flui_painting::testing::record(|canvas| {
            canvas.draw_card_scene3d(
                Rect::from_xywh(0.0, 0.0, 200.0, 200.0),
                CardScene3d::new().with_card(card),
            );
        })
    };
    assert!(same(&carded(&pixel), &carded(&pixel)), "the same card");
    assert!(
        !same(&carded(&pixel), &carded(&decoded_again)),
        "a card whose surface draws another allocation reads apart"
    );
    use flui_painting::scene3d::{Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d};
    let quad = Mesh3d::quad(1.0, 1.0);
    let meshed = |mesh: &Mesh3d, image: &Image| {
        let surface = Arc::new(drawing(&card, Color::BLUE, 5.0, image));
        let material = PbrMaterial::default()
            .try_live_2d_surface(surface, 64, 64, Color::WHITE)
            .expect("a surface one level deep is admitted");
        let scene = Scene3d::new(Camera3d::default()).with_instance(MeshInstance3d::new(
            mesh.clone(),
            material,
            Matrix4::IDENTITY,
        ));
        flui_painting::testing::record(|canvas| {
            canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 200.0, 200.0), scene);
        })
    };
    assert!(
        same(&meshed(&quad, &pixel), &meshed(&quad, &pixel)),
        "the same textured mesh"
    );
    assert!(
        !same(&meshed(&quad, &pixel), &meshed(&quad, &decoded_again)),
        "a mesh whose picture texture draws another allocation reads apart"
    );
    assert!(
        !same(
            &meshed(&quad, &pixel),
            &meshed(&Mesh3d::quad(1.0, 1.0), &pixel)
        ),
        "a mesh built again from the same vertices reads apart"
    );

    // A list that only begins as the other does, and the same two commands
    // in the other order.
    let fill = |color| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0), &Paint::fill(color));
        })
    };
    let pair = |first, second| {
        let mut list = fill(first);
        list.append(&mut fill(second));
        list
    };
    let red_blue = pair(Color::RED, Color::BLUE);
    assert!(!same(&fill(Color::RED), &red_blue));
    assert!(!same(&red_blue, &fill(Color::RED)));
    assert!(!same(&red_blue, &pair(Color::BLUE, Color::RED)));
    assert!(same(&red_blue, &pair(Color::RED, Color::BLUE)));
    // A rectangle and an oval over one rectangle are two constructed shapes.
    let shape = |path: Path| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_path(&path, &Paint::fill(Color::BLUE));
        })
    };
    let square = Rect::from_ltrb(0.0, 0.0, 8.0, 8.0);
    assert!(same(
        &shape(Path::rectangle(square)),
        &shape(Path::rectangle(square))
    ));
    assert!(!same(
        &shape(Path::rectangle(square)),
        &shape(Path::oval(square))
    ));
    let superellipse = |radius: f64| {
        shape(Path::from_rsuperellipse(
            flui_foundation::geometry::RSuperellipse::from_rect_circular(square, radius),
        ))
    };
    assert!(same(&superellipse(2.0), &superellipse(2.0)));
    assert!(
        !same(&superellipse(2.0), &superellipse(3.0)),
        "a superellipse constructed with another radius reads apart"
    );
    // Paths drawn element by element are read by their curves.
    let drawn = |control: f64| {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.quadratic_bezier_to(Point::new(4.0, control), Point::new(8.0, 0.0));
        path.close();
        shape(path)
    };
    assert!(same(&drawn(8.0), &drawn(8.0)));
    assert!(
        !same(&drawn(8.0), &drawn(9.0)),
        "paths drawn element by element with other curves read apart"
    );
    let empty = flui_painting::testing::record(|_| {});
    assert!(same(&empty, &flui_painting::testing::record(|_| {})));
    assert!(!same(&empty, &fill(Color::RED)));

    // Two shapings of one text draw alike; another synthesis does not.
    let shaped = flui_painting::ShapedParagraph::clone(&shaped_paragraph());
    let text = |paragraph: flui_painting::ShapedParagraph| {
        let paragraph = Arc::new(paragraph);
        flui_painting::testing::record(|canvas| {
            canvas.draw_paragraph(&paragraph, Offset::ZERO, Color::BLACK);
        })
    };
    let styled = |synthesis| {
        flui_painting::testing::paragraph_with_run_styles(&shaped, synthesis, &[])
            .expect("the fixture coordinates fit u32")
    };
    let plain = text(styled(Synthesis::default()));
    assert!(same(&plain, &text(shaped.clone())));
    let emboldened = Synthesis::new(Synthesis::FULL_EMBOLDEN_WEIGHT, 0);
    assert!(!same(&plain, &text(styled(emboldened))));
}

/// A comparison asks the heap for one block, the room its values start
/// with, and none once that room is warm, constructed shapes included, whose
/// curves it does not build; room shrunk to nothing is asked for again.
#[test]
pub(crate) fn a_comparison_allocates_only_for_the_room_its_values_take() {
    use flui_painting::{CommandValues, DisplayList};

    // Paths constructed for each list, so no comparison finds curves built.
    let drawing = || {
        let card = Path::from_rrect(RRect::from_rect_circular(
            Rect::from_ltrb(0.0, 0.0, 30.0, 20.0),
            6.0,
        ));
        flui_painting::testing::record(|canvas| {
            canvas.draw_shadow(&card, Color::BLACK, 4.0);
            canvas.draw_path(&card, &Paint::fill(Color::BLUE));
            canvas.draw_path(
                &Path::oval(Rect::from_ltrb(0.0, 0.0, 8.0, 8.0)),
                &Paint::fill(Color::RED),
            );
        })
    };
    let compare = |values: &mut CommandValues, list: &DisplayList, other: &DisplayList| {
        crate::foreign_image::allocations_during(|| list.draws_as(other, values))
    };
    let mut values = CommandValues::default();
    let (first, second) = (drawing(), drawing());
    assert_eq!(
        compare(&mut values, &first, &second),
        (1, true),
        "the first comparison asks for its room once"
    );
    let (third, fourth) = (drawing(), drawing());
    assert_eq!(
        compare(&mut values, &third, &fourth),
        (0, true),
        "a warm comparison, of shapes whose curves are not built, asks for nothing"
    );
    // One command, so the values the last comparison left are all this one
    // needs: only room given back is asked for again.
    let dot = || {
        flui_painting::testing::record(|canvas| {
            canvas.draw_rect(
                Rect::from_ltrb(0.0, 0.0, 2.0, 2.0),
                &Paint::fill(Color::RED),
            );
        })
    };
    let (dot, same_dot) = (dot(), dot());
    assert_eq!(compare(&mut values, &dot, &same_dot), (0, true));
    values.shrink_to(0);
    assert_eq!(
        compare(&mut values, &dot, &same_dot),
        (1, true),
        "room shrunk to nothing is asked for again"
    );
}

/// A comparison reads nothing of a paragraph both lists draw from one allocation, and nothing
/// of one that only moved: neither outgrows the room of a short command, as the values of a
/// long text do. Lists that draw equal paragraphs of their own are compared by their values.
///
/// Fails against a comparison that writes a command's values before it compares any of them.
#[test]
pub(crate) fn a_comparison_reads_no_paragraph_both_lists_draw() {
    use flui_foundation::TextDirection;
    use flui_painting::typography::TextSpan;
    use flui_painting::{CommandValues, DisplayList, FontCollection, TextContext, TextPainter};

    let mut painter = TextPainter::new()
        .with_text(TextSpan::new("a page of text ".repeat(200)))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&FontCollection::new()), 0.0, 400.0)
        .expect("valid fixture lays out");
    let page = flui_painting::testing::record(|canvas| painter.paint(canvas, Offset::ZERO));
    let shaped = page
        .iter()
        .find_map(|command| match command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("a paragraph is drawn");
    let reshaped = Arc::new(flui_painting::ShapedParagraph::clone(&shaped));
    let draw = |paragraph: &Arc<flui_painting::ShapedParagraph>, down: f64, color: Color| {
        flui_painting::testing::record(|canvas| {
            canvas.translate(0.0, down);
            canvas.draw_paragraph(paragraph, Offset::ZERO, color);
        })
    };
    let compare = |list: &DisplayList, other: &DisplayList| {
        let mut values = CommandValues::default();
        crate::foreign_image::allocations_during(|| list.draws_as(other, &mut values))
    };
    let list = draw(&shaped, 5.0, Color::BLACK);
    for (name, other, answer) in [
        ("the same", draw(&shaped, 5.0, Color::BLACK), (1, true)),
        ("moved", draw(&shaped, 6.0, Color::BLACK), (1, false)),
        (
            "in another colour",
            draw(&shaped, 5.0, Color::RED),
            (1, false),
        ),
        (
            "shaped anew and moved",
            draw(&reshaped, 6.0, Color::BLACK),
            (1, false),
        ),
    ] {
        assert_eq!(
            compare(&list, &other),
            answer,
            "{name}: the room of a command"
        );
    }
    let (blocks, same) = compare(&list, &draw(&reshaped, 5.0, Color::BLACK));
    assert!(same, "an equal paragraph of its own draws alike");
    assert!(
        blocks > 1,
        "whose values outgrow that room: the text is long"
    );
}

/// Counts the spans and events a subscriber at the default `info` filter
/// would hear.
struct InfoCounter {
    spans: std::sync::atomic::AtomicU64,
    events: std::sync::atomic::AtomicU64,
}

impl tracing::Subscriber for InfoCounter {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let count = self
            .spans
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tracing::span::Id::from_u64(count + 1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, _event: &tracing::Event<'_>) {
        self.events
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// A recording runs on every repaint of every frame: under the default
/// `info` filter it opens no span and reports nothing while it is balanced
/// and finite.
#[test]
pub(crate) fn a_balanced_recording_is_silent_at_the_default_filter() {
    let counter = Arc::new(InfoCounter {
        spans: std::sync::atomic::AtomicU64::new(0),
        events: std::sync::atomic::AtomicU64::new(0),
    });
    tracing::subscriber::with_default(Arc::clone(&counter), || {
        // Interest cached by an earlier dispatcher would hide this one.
        tracing::callsite::rebuild_interest_cache();
        let paint = Paint::fill(Color::RED);
        let mut canvas = Canvas::new();
        canvas.save_layer(None, &paint);
        canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 10.0, 10.0), &paint);
        canvas.restore();
        let _taken = canvas.take_recording();
        canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 10.0, 10.0), &paint);
        let _finished = canvas.finish();
    });
    assert_eq!(
        counter.spans.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "recording opened a span at the default filter"
    );
    assert_eq!(
        counter.events.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "a balanced, finite recording reported an event at the default filter"
    );
}

/// A texture describes itself by the order a record met it among the textures it holds, not by
/// the id its registry minted: one texture met twice reads as one, and two registries that
/// minted other ids describe one frame alike.
#[test]
pub(crate) fn a_texture_reads_by_the_order_it_was_met() {
    use flui_foundation::inspect::{Fields, Inspect};
    use flui_foundation::testing::seam::{Names, NodeDetails, Record};
    use flui_painting::paint::TextureId;

    struct TextureDraw(TextureId);
    impl Inspect for TextureDraw {
        fn kind(&self) -> &'static str {
            "TextureDraw"
        }
        fn inspect(&self, out: &mut Fields<'_>) {
            out.field("texture", &self.0);
        }
    }

    let frame = |ids: [u64; 3]| {
        let texture_draws = ids.map(|id| TextureDraw(TextureId::new(id)));
        let mut record = Record::new();
        for texture in &texture_draws {
            record.node(0, texture, NodeDetails::kind().fields(Names::All));
        }
        record.finish()
    };
    let minted_by_one = frame([900, 900, 17]);
    assert_eq!(
        minted_by_one,
        "TextureDraw  texture=Texture#1\nTextureDraw  texture=Texture#1\nTextureDraw  texture=Texture#2\n",
    );
    assert_eq!(frame([5, 5, 6]), minted_by_one, "another registry's ids");

    let mut record = Record::new();
    let numbers = [900, 17, 900].map(|id| record.number(TextureId::new(id).shared()).get());
    assert_eq!(
        numbers,
        [1, 2, 1],
        "a seam numbers a texture id as a field reads it"
    );
}

/// A lent recording is the same one, moved, wherever it starts while its painter only composes
/// transforms and draws. Setting the transform outright, reading it, the list or its box, and
/// starting the canvas anew each end that until the next start, and all but the transform's and
/// the box's are told of as a reading of the commands too.
#[test]
pub(crate) fn a_recording_moves_with_its_start_until_the_painter_uses_where_it_is() {
    type Use = fn(&mut Canvas);
    let uses: [(&str, bool, Use); 7] = [
        ("set_transform", true, |canvas| {
            canvas.set_transform(Matrix4::identity());
        }),
        ("transform_matrix", true, |canvas| {
            let _ = canvas.transform_matrix();
        }),
        ("bounds", true, |canvas| {
            let _ = canvas.bounds();
        }),
        ("display_list", false, |canvas| {
            assert!(!canvas.display_list().is_empty());
        }),
        ("take_recording", false, |canvas| {
            let _ = canvas.take_recording();
        }),
        ("reset", false, Canvas::reset),
        ("another canvas", false, |canvas| *canvas = Canvas::new()),
    ];
    let mut lent = RecordingCanvas::new();
    for (name, still_blind, uses) in uses {
        let draw = |canvas: &mut Canvas| {
            canvas.scale(2.0, 2.0);
            canvas.draw_rect(
                Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
                &Paint::fill(Color::RED),
            );
            assert!(!canvas.is_empty(), "{name}: asking that reads nothing");
            assert_ne!(canvas.len(), 0, "{name}");
        };
        draw(lent.start_at(Offset::new(5.0, 0.0)));
        let recorded = lent.take();
        assert!(recorded.moves_with_start && recorded.drawn_blind, "{name}");
        assert_eq!(
            recorded.list.bounds(),
            Some(Rect::from_ltrb(5.0, 0.0, 7.0, 2.0)),
            "{name}"
        );

        draw(lent.start_at(Offset::new(5.0, 0.0)));
        uses(lent.canvas());
        draw(lent.canvas());
        let recorded = lent.take();
        assert!(!recorded.moves_with_start, "{name}");
        assert_eq!(recorded.drawn_blind, still_blind, "{name}");
        assert!(lent.is_empty(), "{name}");
    }
}

/// Interning hundreds of distinct paints deduplicates equal paints (including
/// `-0.0` vs `+0.0` floats, shaders, and dash patterns) without quadratic pool
/// scans, keeps distinct middle-element dashes/stops apart, and releases the
/// auxiliary index capacity on `take_recording` / `reset`.
#[test]
pub(crate) fn interning_many_paints_deduplicates_across_signed_zero_and_shaders() {
    use flui_foundation::geometry::Offset;
    use flui_painting::paint::{DashPattern, Image, ImageShader, Shader, TileMode};
    use flui_painting::styling::{ColorRamp, GradientAlpha, GradientColorSpace};

    let rect = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
    let tile_img = Image::solid_color(4, 4, Color::GREEN);
    let mut canvas = Canvas::new();

    let build_paint = |i: u8, zero: f64, img: &Image| {
        let mut paint = Paint::fill(Color::rgb(i, 255 - i, i / 2));
        paint.stroke_width = zero;
        if i.is_multiple_of(8) {
            paint.dash_pattern = Some(DashPattern::new(vec![4.0, zero, 2.0], zero));
        }
        paint.shader = match i % 16 {
            0 => Some(Shader::linear_gradient(
                Offset::new(zero, zero),
                Offset::new(10.0, zero),
                [
                    (zero, Color::rgb(i, 0, 0)),
                    (0.5, Color::GREEN),
                    (1.0, Color::BLUE),
                ],
                TileMode::Clamp,
            )),
            1 => Some(Shader::radial_gradient(
                Offset::new(zero, 4.0),
                8.0,
                [(zero, Color::RED), (1.0, Color::BLUE)],
                TileMode::Mirror,
                Some(Offset::new(zero, 1.0)),
                Some(zero),
            )),
            2 => Some(Shader::sweep_gradient(
                Offset::new(zero, zero),
                [(zero, Color::RED), (1.0, Color::BLUE)],
                TileMode::Repeat,
                zero,
                std::f64::consts::TAU,
            )),
            3 => Some(Shader::solid(Color::rgb(i, 10, 20))),
            4 => Some(Shader::image(
                ImageShader::from_image(img.clone(), TileMode::Clamp, TileMode::Repeat)
                    .with_transform([[1.0, zero, zero], [zero, 1.0, zero], [zero, zero, 1.0]]),
            )),
            5 => Some(Shader::linear_gradient(
                Offset::new(zero, zero),
                Offset::new(8.0, zero),
                ColorRamp::from([Color::RED, Color::BLUE])
                    .in_color_space(GradientColorSpace::LinearSrgb)
                    .in_alpha(GradientAlpha::Straight),
                TileMode::Clamp,
            )),
            _ => None,
        };
        paint
    };

    for i in 0..=u8::MAX {
        canvas.draw_rect(rect, &build_paint(i, 0.0, &tile_img));
    }
    for i in 0..=u8::MAX {
        canvas.draw_rect(rect, &build_paint(i, -0.0, &tile_img));
    }

    // Two paints that differ only in a middle dash interval or middle gradient stop must NOT share an Arc.
    let mut dash_a = Paint::stroke(Color::WHITE, 2.0);
    dash_a.dash_pattern = Some(DashPattern::new(vec![4.0, 1.0, 2.0, 4.0], 0.0));
    let mut dash_b = Paint::stroke(Color::WHITE, 2.0);
    dash_b.dash_pattern = Some(DashPattern::new(vec![4.0, 3.0, 2.0, 4.0], 0.0));
    canvas.draw_rect(rect, &dash_a);
    canvas.draw_rect(rect, &dash_b);

    let list = canvas.take_recording();
    let cmds: Vec<DrawCommand<'_>> = list.iter().collect();
    assert_eq!(cmds.len(), 514);
    for i in 0..256 {
        assert!(
            Arc::ptr_eq(rect_paint(cmds[i]), rect_paint(cmds[i + 256])),
            "paint {i} must share one Arc across +0.0 and -0.0 fields"
        );
    }
    assert!(
        !Arc::ptr_eq(rect_paint(cmds[512]), rect_paint(cmds[513])),
        "paints differing in middle dash intervals must keep distinct Arcs"
    );
    let (paints, _) = canvas.kept_room();
    assert!(
        paints <= 4,
        "take_recording shrinks paint pool room to {paints}"
    );
}

/// The vertex blend mode and the vertex mode each reach a vertex draw's fingerprint:
/// two draws of one mesh that differ in either draw differently.
///
/// Red-check: drop `self.tag(blend_mode)` from the `DrawOp::Vertices` arm of `fingerprint.rs` and
/// the fingerprints match.
/// ```diff
/// src/display_list/fingerprint.rs
/// -                mesh: _,
/// -                blend_mode,
/// -                paint,
/// -            } => {
/// -                self.tag(blend_mode);
/// +                mesh: _,
/// +                blend_mode: _,
/// +                paint,
/// +            } => {
/// ```
///
/// Red-check: drop `self.tag(&mesh.mode)` from the mesh's payload arm and the fingerprints match.
/// ```diff
/// src/display_list/fingerprint.rs
/// -                self.tag(&mesh.mode);
/// ```
#[test]
fn two_vertex_draws_that_differ_in_the_blend_mode_have_distinct_fingerprints() {
    use flui_painting::VertexMesh;
    use flui_painting::paint::{VertexBlendMode, VertexMode};

    let record = |mode: VertexMode, blend: VertexBlendMode| {
        let mut canvas = Canvas::new();
        canvas.draw_vertices(
            VertexMesh::new(
                mode,
                vec![
                    Point::new(0.0, 0.0),
                    Point::new(10.0, 0.0),
                    Point::new(0.0, 10.0),
                    Point::new(10.0, 10.0),
                ],
                Some(vec![Color::RED; 4]),
                None,
                vec![0, 1, 2, 3],
            ),
            blend,
            &Paint::fill(Color::WHITE),
        );
        canvas.finish().fingerprint()
    };
    let modulate = record(VertexMode::TriangleStrip, VertexBlendMode::Modulate);
    assert_eq!(
        modulate,
        record(VertexMode::TriangleStrip, VertexBlendMode::Modulate)
    );
    assert_ne!(
        modulate,
        record(VertexMode::TriangleStrip, VertexBlendMode::SrcOver),
        "the vertex blend mode reaches the fingerprint"
    );
    assert_ne!(
        modulate,
        record(VertexMode::TriangleFan, VertexBlendMode::Modulate),
        "the vertex mode reaches the fingerprint"
    );
}

/// Whether a fill shares its edges with the fills beside it reaches a draw's
/// fingerprint: the two are drawn by different routes, so a recording kept
/// for one is not the other's. The builder and the paint set the same field.
///
/// Red-check: drop `self.bool(*shares_edges)` from `fingerprint.rs` and the fingerprints match.
/// ```diff
/// src/display_list/fingerprint.rs
/// -        self.bool(*shares_edges);
/// ```
#[test]
fn two_fills_that_differ_in_sharing_their_edges_have_distinct_fingerprints() {
    use flui_painting::paint::PaintBuilder;

    let record = |paint: &Paint| {
        let mut path = Path::new();
        path.move_to(Point::new(2.0, 3.0));
        path.line_to(Point::new(40.0, 9.0));
        path.line_to(Point::new(11.0, 30.0));
        path.close();
        let mut canvas = Canvas::new();
        canvas.draw_path(&path, paint);
        canvas.finish().fingerprint()
    };
    let alone = Paint::fill(Color::RED);
    let shared = Paint::fill(Color::RED).with_shared_edges(true);
    assert!(!alone.shares_edges && shared.shares_edges);
    // No constructor sets it: a paint shares no edge until its author says so.
    assert!(
        !Paint::stroke(Color::RED, 2.0).shares_edges
            && !Paint::default().shares_edges
            && !PaintBuilder::new().build().shares_edges
    );
    assert_eq!(record(&alone), record(&Paint::fill(Color::RED)));
    assert_ne!(record(&alone), record(&shared));
    assert_eq!(
        PaintBuilder::new()
            .color(Color::RED)
            .shares_edges(true)
            .build(),
        shared
    );
}

#[test]
fn mask_filter_and_miter_limit_affect_fingerprint_and_finiteness() {
    use flui_painting::paint::{BlurStyle, MaskFilter};

    assert_eq!(MaskFilter::blur(BlurStyle::Normal, 0.0), None);
    assert_eq!(MaskFilter::blur(BlurStyle::Normal, -1.0), None);
    assert_eq!(MaskFilter::blur(BlurStyle::Normal, f64::NAN), None);
    assert_eq!(MaskFilter::blur(BlurStyle::Normal, f64::INFINITY), None);

    let f_normal = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("positive finite sigma");
    let f_solid = MaskFilter::blur(BlurStyle::Solid, 4.0).expect("positive finite sigma");
    assert_eq!(f_normal.style(), BlurStyle::Normal);
    assert_eq!(f_normal.sigma(), 4.0);

    let rect = Rect::from_xywh(0.0, 0.0, 20.0, 20.0);
    let record = |paint: &Paint| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(rect, paint);
        canvas.finish()
    };

    let base = Paint::stroke(Color::RED, 4.0);
    assert_eq!(base.stroke_miter_limit, 4.0);
    assert_eq!(base.mask_filter, None);

    let fp_base = record(&base).fingerprint();
    let fp_miter = record(&base.clone().with_stroke_miter_limit(8.0)).fingerprint();
    let fp_normal = record(&base.clone().with_mask_filter(f_normal)).fingerprint();
    let fp_solid = record(&base.clone().with_mask_filter(f_solid)).fingerprint();

    assert_ne!(
        fp_base, fp_miter,
        "stroke_miter_limit must affect fingerprint"
    );
    assert_ne!(fp_base, fp_normal, "mask_filter must affect fingerprint");
    assert_ne!(fp_normal, fp_solid, "BlurStyle must affect fingerprint");

    let non_finite_miter = record(&base.with_stroke_miter_limit(f64::NAN));
    assert_eq!(
        non_finite_miter.refused().geometry,
        1,
        "non-finite stroke_miter_limit must be refused as non-finite geometry"
    );
    assert!(
        non_finite_miter.is_empty(),
        "refused draw must be omitted from the display list"
    );
}

/// Each draw whose paint's mask filter no engine route draws (an image of
/// every kind, an atlas, a vertex mesh)
/// is kept whole and counted once under `RefusedOps::dropped_mask_filters`,
/// refused nowhere; the same draw without a mask filter, and a shape that
/// blurs, add nothing there. A draw refused for its transform counts under
/// the transform only, and `append` sums the count.
///
/// Red-check: move any variant of `DrawOp::drops_mask_filter`'s first two arms to its `false` arm
/// and that row's count is zero.
/// ```diff
/// src/display_list/finite.rs
///          let blurs = |paint: &Paint| paint.mask_filter.is_some();
///          match self {
/// +            DrawOp::Image { .. } => false,
/// ```
/// ```diff
/// src/display_list/finite.rs
///          let blurs = |paint: &Paint| paint.mask_filter.is_some();
///          match self {
/// +            DrawOp::ImageRegion { .. } => false,
/// ```
/// ```diff
/// src/display_list/finite.rs
///          let blurs = |paint: &Paint| paint.mask_filter.is_some();
///          match self {
/// +            DrawOp::ImageRepeat { .. } => false,
/// ```
/// ```diff
/// src/display_list/finite.rs
///          let blurs = |paint: &Paint| paint.mask_filter.is_some();
///          match self {
/// +            DrawOp::ImageNineSlice { .. } => false,
/// ```
/// ```diff
/// src/display_list/finite.rs
///          let blurs = |paint: &Paint| paint.mask_filter.is_some();
///          match self {
/// +            DrawOp::ImageFiltered { .. } => false,
/// ```
/// ```diff
/// src/display_list/finite.rs
///          let blurs = |paint: &Paint| paint.mask_filter.is_some();
///          match self {
/// +            DrawOp::Atlas { .. } => false,
/// ```
/// ```diff
/// src/display_list/finite.rs
/// -            DrawOp::Vertices { paint, .. } | DrawOp::MeshGradient { paint, .. } => blurs(paint),
/// +            DrawOp::Vertices { .. } | DrawOp::MeshGradient { .. } => false,
/// ```
///
/// Red-check: drop the call of `drops_mask_filter` from `record_parts` and no row is counted.
/// ```diff
/// src/display_list.rs
/// -            if op.drops_mask_filter() {
/// +            if false {
/// ```
#[test]
fn a_mask_filter_no_route_blurs_is_counted_once_and_its_draw_kept() {
    use flui_painting::VertexMesh;
    use flui_painting::paint::{
        BlendMode, BlurStyle, ColorFilter, Image, ImageRepeat, MaskFilter, VertexBlendMode,
        VertexMode,
    };

    type Draw = Box<dyn Fn(&mut Canvas, &Paint)>;
    let blurred = Paint::fill(Color::WHITE)
        .with_mask_filter(MaskFilter::blur(BlurStyle::Normal, 3.0).expect("positive finite sigma"));
    let image = || Image::from_rgba8(2, 2, vec![255; 16]);
    let dst = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
    let part = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
    let rows: [(&str, Draw, usize); 10] = [
        (
            "image",
            Box::new(move |c, paint| c.draw_image(image(), dst, Some(paint))),
            1,
        ),
        (
            "image region",
            Box::new(move |c, paint| c.draw_image_region(image(), part, dst, Some(paint))),
            1,
        ),
        (
            "image repeat",
            Box::new(move |c, paint| {
                c.draw_image_repeat(image(), dst, ImageRepeat::Repeat, Some(paint));
            }),
            1,
        ),
        (
            "image nine slice",
            Box::new(move |c, paint| c.draw_image_nine_slice(image(), part, dst, Some(paint))),
            1,
        ),
        (
            "image filtered",
            Box::new(move |c, paint| {
                c.draw_image_filtered(
                    image(),
                    dst,
                    ColorFilter::mode(Color::RED, BlendMode::Modulate),
                    Some(paint),
                );
            }),
            1,
        ),
        (
            "atlas",
            Box::new(move |c, paint| {
                c.draw_atlas(
                    image(),
                    vec![part],
                    vec![Matrix4::IDENTITY],
                    None,
                    BlendMode::SrcOver,
                    Some(paint),
                );
            }),
            1,
        ),
        (
            "vertex mesh",
            Box::new(|c, paint| {
                c.draw_vertices(
                    VertexMesh::new(
                        VertexMode::Triangles,
                        vec![
                            Point::new(0.0, 0.0),
                            Point::new(10.0, 0.0),
                            Point::new(0.0, 10.0),
                        ],
                        None,
                        None,
                        vec![0, 1, 2],
                    ),
                    VertexBlendMode::Modulate,
                    paint,
                );
            }),
            1,
        ),
        (
            "arc, which blurs",
            Box::new(move |c, paint| c.draw_arc(dst, 0.0, 1.0, true, paint)),
            0,
        ),
        (
            "double rounded rectangle, which blurs",
            Box::new(move |c, paint| {
                c.draw_drrect(
                    RRect::from_rect_circular(dst, 2.0),
                    RRect::from_rect_circular(dst.inset(2.0), 1.0),
                    paint,
                );
            }),
            0,
        ),
        (
            "rectangle, which blurs",
            Box::new(move |c, paint| c.draw_rect(dst, paint)),
            0,
        ),
    ];
    for (name, draw, dropped) in &rows {
        let mut canvas = Canvas::new();
        draw(&mut canvas, &blurred);
        draw(&mut canvas, &Paint::fill(Color::WHITE));
        canvas.save();
        canvas.translate(f64::NAN, 0.0);
        draw(&mut canvas, &blurred);
        canvas.restore();
        let mut list = canvas.finish();

        let refused = list.refused();
        assert_eq!(
            refused.dropped_mask_filters, *dropped,
            "{name}: {refused:?}"
        );
        assert_eq!(refused.transform, 1, "{name}: {refused:?}");
        assert_eq!(refused.geometry, 0, "{name}: {refused:?}");
        assert_eq!(
            refused.non_finite(),
            1,
            "{name}: a sharp draw is not refused"
        );
        assert_eq!(
            list.iter()
                .filter(|command| !matches!(command.op, DrawOp::Save | DrawOp::Restore))
                .count(),
            2,
            "{name}: both finite draws are kept, the mask filter with its own"
        );

        let mut combined = DisplayList::new();
        combined.append_isolated(&mut list.clone());
        combined.append(&mut list);
        assert_eq!(
            combined.refused().dropped_mask_filters,
            2 * dropped,
            "{name}"
        );
    }
}

/// A measure adds the backgrounds and the lines beside a text's glyphs as one box where a drawing
/// records each: the count and the box after them are a drawing's to answer, in both walks.
#[test]
pub(crate) fn a_count_of_what_is_beside_glyphs_is_told_of() {
    use flui_painting::{FontCollection, TextContext};

    let styles = [
        TextStyle::new().with_decoration(TextDecoration::UNDERLINE),
        TextStyle::new().with_background_color(Color::GREEN),
    ];
    let mut ctx = TextContext::new(&FontCollection::new());
    for style in styles {
        let words = "a link of enough words to take several lines ";
        let mut text = flui_painting::TextPainter::new()
            .with_text(TextSpan::styled(words, style))
            .with_text_direction(flui_foundation::TextDirection::Ltr);
        // The lines stand where Parley put them at the first two widths, and are counted at the last.
        for width in [200.0, 150.0, 100.0] {
            text.layout(&mut ctx, 0.0, width).expect("lays out");
            let paint = |canvas: &mut Canvas, asks: bool| {
                text.paint(canvas, Offset::ZERO);
                if asks {
                    let _ = canvas.len();
                }
            };
            for asks in [false, true] {
                let mut measuring = MeasuringCanvas::new();
                paint(measuring.start_at(Offset::ZERO), asks);
                assert_eq!(measuring.take().drawn_blind, !asks, "measured at {width}");
            }
        }
        for asks in [false, true] {
            let mut recording = RecordingCanvas::new();
            let canvas = recording.start_at(Offset::ZERO);
            text.paint(canvas, Offset::ZERO);
            if asks {
                let _ = canvas.len();
            }
            assert_eq!(recording.take().drawn_blind, !asks);
        }
    }
}

#[test]
pub(crate) fn shared_fragment_program_draws_as_avoids_spilling_command_values() {
    use flui_foundation::testing::heap::HeapCounts;
    use flui_painting::CommandValues;
    use flui_painting::paint::{FragmentProgram, Shader};

    // Build a valid WGSL program > 2048 bytes so copying `wgsl_source` would spill past
    // `CommandValues`' initial 512-byte buffer onto the heap.
    let padding_comment = "// ".to_owned() + &"x".repeat(2400) + "\n";
    let wgsl_a = format!(
        "{padding_comment}fn flui_fragment(coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ \
         let u = flui_uniform(0u); return vec4<f32>(uv.x + u.x + coord.x * 0.0, uv.y, 0.5, 1.0); }}"
    );
    let wgsl_b = format!(
        "{padding_comment}fn flui_fragment(coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ \
         let u = flui_uniform(0u); return vec4<f32>(uv.x + u.x + coord.x * 0.0, uv.y, 0.25, 1.0); }}"
    );

    let program = FragmentProgram::try_new("test_large", wgsl_a.clone(), 16).unwrap();
    let twin_program = FragmentProgram::try_new("test_large_twin", wgsl_a, 16).unwrap();
    let other_program = FragmentProgram::try_new("test_other", wgsl_b, 16).unwrap();

    let record_with = |prog: &FragmentProgram, uniform_x: f32| {
        let shader = prog.shader().try_f32(0, uniform_x).unwrap();
        let paint = Paint::fill(Color::WHITE).with_shader(Shader::Fragment(shader));
        let mut canvas = Canvas::new();
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 100.0, 50.0), &paint);
        canvas.finish()
    };

    let list_a = record_with(&program, 1.0);
    let list_a_same = record_with(&program, 1.0);
    let list_a_changed = record_with(&program, 2.0);
    let list_twin = record_with(&twin_program, 1.0);
    let list_other = record_with(&other_program, 1.0);

    let mut values = CommandValues::default();
    // Prime the 512-byte buffer on an ordinary rect draw.
    let mut plain_canvas = Canvas::new();
    plain_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
        &Paint::fill(Color::RED),
    );
    let plain = plain_canvas.finish();
    assert!(plain.draws_as(&plain, &mut values));

    // Comparing commands that share the same `FragmentProgram` registration must not spill
    // `CommandValues` past 512 bytes onto the heap.
    let (spent_same, same) = HeapCounts::during(|| list_a.draws_as(&list_a_same, &mut values));
    assert!(same);
    assert_eq!(spent_same.allocations, 0);

    let (spent_diff, diff) = HeapCounts::during(|| list_a.draws_as(&list_a_changed, &mut values));
    assert!(!diff);
    assert_eq!(spent_diff.allocations, 0);

    // Separately registered programs still compare by value (`wgsl_source`).
    assert!(list_a.draws_as(&list_twin, &mut values));
    assert!(!list_a.draws_as(&list_other, &mut values));
}
