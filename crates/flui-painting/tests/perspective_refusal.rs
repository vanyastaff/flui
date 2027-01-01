//! A canvas op recorded under a transform with a perspective row is refused
//! by its kind and counted under `RefusedOps::perspective` (ADR-0465 §2).

use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Offset, Rect};
use flui_painting::paint::{BlendMode, Clip, ClipOp, Paint, Path};
use flui_painting::scene3d::Card3d;
use flui_painting::styling::{BoxDecoration, BoxShadow, Color, DecorationPaintOptions};
use flui_painting::{Canvas, DisplayList, DrawOp};

/// A camera 800 px away over a turn of 55 degrees about Y: a perspective row.
fn camera_over_a_turn() -> Matrix4 {
    let mut camera = Matrix4::identity();
    camera.m[11] = -1.0 / 800.0;
    camera * Matrix4::rotation_y(55.0_f64.to_radians())
}

/// A perspective row whose inverse is exact: `w = x / 2 + w`, undone by
/// `w = w - x / 2`.
fn exact_perspective(sign: f64) -> Matrix4 {
    let mut matrix = Matrix4::identity();
    matrix.m[3] = sign * 0.5;
    matrix
}

fn rect() -> Rect<f64> {
    Rect::from_xywh(0.0, 0.0, 20.0, 10.0)
}

fn fill() -> Paint {
    Paint::fill(Color::RED)
}

fn ops(list: &DisplayList) -> Vec<&DrawOp> {
    list.iter().map(|command| command.op).collect()
}

/// `(transform, geometry, perspective)` of a list's refusals.
fn counts(list: &DisplayList) -> (usize, usize, usize) {
    let refused = list.refused();
    (refused.transform, refused.geometry, refused.perspective)
}

/// A draw, a path, a clip and a save layer recorded after
/// `transform(camera * turn)` are refused by their kinds and counted under
/// `perspective`; after `restore` the next op records; a turn about Y without
/// a camera maps the plane affinely and records.
#[test]
pub(crate) fn a_canvas_op_under_a_perspective_row_is_refused_by_its_kind() {
    let mut path = Path::new();
    path.add_rect(rect());
    let list = flui_painting::testing::record(|canvas| {
        canvas.save();
        canvas.transform(camera_over_a_turn());
        canvas.draw_rect(rect(), &fill());
        canvas.draw_path(&path, &fill());
        canvas.clip_rect(rect());
        canvas.save_layer(Some(rect()), &Paint::fill(Color::WHITE));
        canvas.restore();
        canvas.restore();
        canvas.draw_rect(rect(), &fill());
        canvas.save();
        canvas.transform(Matrix4::rotation_y(1.0));
        canvas.draw_rect(rect(), &fill());
        canvas.restore();
    });
    let ops = ops(&list);
    assert!(
        matches!(
            ops.as_slice(),
            [
                DrawOp::Save,
                DrawOp::ClipRect {
                    rect: clipped,
                    clip_op: ClipOp::Intersect,
                    ..
                },
                DrawOp::SaveLayer { bounds: None, .. },
                DrawOp::RestoreLayer,
                DrawOp::Restore,
                DrawOp::Rect { .. },
                DrawOp::Save,
                DrawOp::Rect { .. },
                DrawOp::Restore,
            ] if *clipped == Rect::ZERO
        ),
        "refused by kind: {ops:?}"
    );
    assert_eq!(counts(&list), (0, 0, 4), "the draw, path, clip and layer");
    let turned = list.get(7).expect("the turned rect was recorded");
    assert_eq!(
        *turned.transform,
        Matrix4::rotation_y(1.0),
        "a turn without a camera records under its matrix"
    );
    assert!(
        list.iter()
            .all(|command| !command.transform.has_perspective_row()),
        "no command holds a perspective row"
    );
}

/// A row's name and the transform operations it runs on a fresh canvas.
type TransformRow = (&'static str, fn(&mut Canvas));

/// Every transform operation recomputes the refusal from the product it
/// leaves: an affine factor over a camera keeps the row, and `set_transform`
/// to a matrix with one sets it. The op after each is refused and counted
/// under `perspective`.
#[test]
pub(crate) fn every_transform_operation_that_leaves_a_perspective_row_refuses_the_next_op() {
    let rows: [TransformRow; 6] = [
        ("translate", |canvas| {
            canvas.transform(camera_over_a_turn());
            canvas.translate(5.0, 3.0);
        }),
        ("scale", |canvas| {
            canvas.transform(camera_over_a_turn());
            canvas.scale(2.0, 3.0);
        }),
        ("rotate", |canvas| {
            canvas.transform(camera_over_a_turn());
            canvas.rotate(0.3);
        }),
        ("skew", |canvas| {
            canvas.transform(camera_over_a_turn());
            canvas.skew(0.2, 0.1);
        }),
        ("transform after an affine factor", |canvas| {
            canvas.translate(5.0, 3.0);
            canvas.transform(camera_over_a_turn());
        }),
        ("set_transform", |canvas| {
            canvas.set_transform(camera_over_a_turn());
        }),
    ];
    for (name, operation) in rows {
        let list = flui_painting::testing::record(|canvas| {
            operation(canvas);
            canvas.draw_rect(rect(), &fill());
        });
        assert!(list.is_empty(), "{name}: {:?}", ops(&list));
        assert_eq!(counts(&list), (0, 0, 1), "{name}");
    }
}

/// An op holding a non-finite value under a perspective row is refused for
/// the transform first: it counts under `perspective`, not `geometry`, and
/// its replacement is recorded under the identity, not the camera.
#[test]
pub(crate) fn a_non_finite_op_under_a_perspective_row_counts_under_perspective() {
    let nan = Rect::from_xywh(f64::NAN, 0.0, 1.0, 1.0);
    let list = flui_painting::testing::record(|canvas| {
        canvas.transform(camera_over_a_turn());
        canvas.save();
        canvas.clip_rect(nan);
        canvas.draw_rect(nan, &fill());
        canvas.restore();
    });
    let ops = ops(&list);
    assert!(
        matches!(
            ops.as_slice(),
            [
                DrawOp::Save,
                DrawOp::ClipRect {
                    rect: clipped,
                    clip_op: ClipOp::Intersect,
                    ..
                },
                DrawOp::Restore,
            ] if *clipped == Rect::ZERO
        ),
        "the clip is replaced and the draw omitted: {ops:?}"
    );
    assert!(
        list.iter()
            .all(|command| *command.transform == Matrix4::IDENTITY),
        "the replacement and the markers are under the identity"
    );
    assert_eq!(counts(&list), (0, 0, 2), "the clip and the draw");
}

/// The refusal is read from each product, not carried: it holds through a
/// nested save, leaves with the restore that brings back the matrix, leaves
/// when a later factor cancels the row, and a new recording starts without
/// it after `take_recording` and `reset`.
#[test]
pub(crate) fn a_perspective_flag_follows_the_matrix_through_save_restore_and_cancellation() {
    let mut canvas = Canvas::new();
    canvas.save();
    canvas.transform(exact_perspective(1.0));
    canvas.save();
    canvas.translate(3.0, 0.0);
    canvas.restore();
    canvas.draw_rect(rect(), &fill());
    canvas.transform(exact_perspective(-1.0));
    canvas.draw_rect(rect(), &fill());
    canvas.restore();
    canvas.draw_rect(rect(), &fill());
    let list = canvas.take_recording();
    let rects = ops(&list)
        .into_iter()
        .filter(|op| matches!(op, DrawOp::Rect { .. }))
        .count();
    assert_eq!(rects, 2, "the cancelled row and the restore record");
    assert_eq!(counts(&list), (0, 0, 1), "only the draw under the row");

    canvas.transform(exact_perspective(1.0));
    let refused = canvas.take_recording();
    assert!(refused.is_empty());
    canvas.draw_rect(rect(), &fill());
    let after_take = canvas.take_recording();
    assert_eq!(after_take.len(), 1, "take_recording drops the row");
    assert!(after_take.refused().is_empty());

    canvas.save();
    canvas.transform(exact_perspective(1.0));
    canvas.reset();
    canvas.draw_rect(rect(), &fill());
    let after_reset = canvas.take_recording();
    assert_eq!(after_reset.len(), 1, "reset drops the row");
    assert!(after_reset.refused().is_empty());
}

/// A replacement and a scope marker under a perspective row are recorded
/// under the identity, so no consumer reads the camera: the list's bounds and
/// damage hold nothing of the refused draws.
#[test]
pub(crate) fn refused_ops_under_a_perspective_row_are_recorded_under_the_identity() {
    let list = flui_painting::testing::record(|canvas| {
        canvas.transform(camera_over_a_turn());
        canvas.save();
        canvas.clip_rect(rect());
        canvas.draw_rect(rect(), &fill());
        canvas.save_layer(Some(rect()), &fill());
        canvas.restore();
        canvas.restore();
    });
    assert_eq!(list.len(), 5, "{:?}", ops(&list));
    assert!(
        list.iter()
            .all(|command| *command.transform == Matrix4::IDENTITY),
        "every recorded command is under the identity"
    );
    assert_eq!(list.bounds(), None, "no draw was kept");
    assert_eq!(counts(&list), (0, 0, 3));
}

/// A save layer under a perspective row opens unbounded with a transparent
/// `SrcOver` paint, whatever blend mode it asked for, so its restore changes
/// no pixel; its markers stay paired and count nothing.
#[test]
pub(crate) fn a_save_layer_under_a_perspective_row_composites_nothing() {
    let list = flui_painting::testing::record(|canvas| {
        canvas.transform(camera_over_a_turn());
        canvas.save_layer_blend(None, BlendMode::Src);
        canvas.restore();
        canvas.save_layer_blend(Some(rect()), BlendMode::Clear);
        canvas.restore();
    });
    let ops = ops(&list);
    let [
        DrawOp::SaveLayer {
            bounds: None,
            paint: first,
        },
        DrawOp::RestoreLayer,
        DrawOp::SaveLayer {
            bounds: None,
            paint: second,
        },
        DrawOp::RestoreLayer,
    ] = ops.as_slice()
    else {
        panic!("two unbounded layers, each paired: {ops:?}");
    };
    for paint in [first, second] {
        assert_eq!(**paint, Paint::fill(Color::TRANSPARENT));
        assert_eq!(paint.blend_mode, BlendMode::SrcOver);
    }
    assert_eq!(counts(&list), (0, 0, 2), "the markers count nothing");
}

/// A clip of either op under a perspective row becomes an intersection with
/// an empty rectangle, keeping its clip behaviour: what follows it in its
/// scope draws nothing, even under an affine matrix set there, until the
/// restore.
#[test]
pub(crate) fn a_difference_clip_under_a_perspective_row_hides_what_follows_until_restore() {
    let list = flui_painting::testing::record(|canvas| {
        canvas.save();
        canvas.transform(exact_perspective(1.0));
        canvas.clip_rect_with(rect(), ClipOp::Difference, Clip::HardEdge);
        canvas.set_transform(Matrix4::IDENTITY);
        canvas.draw_rect(rect(), &fill());
        canvas.restore();
        canvas.draw_rect(rect(), &fill());
    });
    let ops = ops(&list);
    assert!(
        matches!(
            ops.as_slice(),
            [
                DrawOp::Save,
                DrawOp::ClipRect {
                    rect: clipped,
                    clip_op: ClipOp::Intersect,
                    clip_behavior: Clip::HardEdge,
                },
                DrawOp::Rect { .. },
                DrawOp::Restore,
                DrawOp::Rect { .. },
            ] if *clipped == Rect::ZERO
        ),
        "the difference clip hides its scope: {ops:?}"
    );
    assert_eq!(counts(&list), (0, 0, 1));
}

/// `draw_color` and `draw_paint` read no matrix, yet under a perspective row
/// they are refused by their kind as every draw is: the canvas is under a
/// camera, which only a `Transform3d` layer draws.
#[test]
pub(crate) fn a_color_fill_under_a_perspective_row_is_refused_by_its_kind() {
    let list = flui_painting::testing::record(|canvas| {
        canvas.transform(exact_perspective(1.0));
        canvas.draw_color(Color::RED, BlendMode::SrcOver);
        canvas.draw_paint(&fill());
    });
    assert!(list.is_empty(), "{:?}", ops(&list));
    assert_eq!(counts(&list), (0, 0, 2));
}

/// A decoration draw refused for a non-finite value before its op is built
/// counts under the transform's refusal, as a recorded op does: one refusal,
/// under `perspective`.
#[test]
pub(crate) fn a_decoration_refused_under_a_perspective_row_counts_one_refusal() {
    let decoration = BoxDecoration::new().set_box_shadow(Some(vec![
        BoxShadow::new(Color::BLACK, Offset::ZERO, f64::NAN, 0.0).with_inset(true),
    ]));
    let list = flui_painting::testing::record(|canvas| {
        canvas.transform(exact_perspective(1.0));
        decoration.paint(
            canvas,
            rect(),
            DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
    });
    assert!(list.is_empty());
    assert_eq!(counts(&list), (0, 0, 1));
}

/// Every reader of the counts takes a perspective refusal: it is a refusal
/// (`is_empty`, `append`, `append_isolated`, `Canvas::record_into`) but not a
/// non-finite value, so a 3D surface whose picture refused one stays finite
/// while one whose picture refused a NaN does not.
#[test]
pub(crate) fn refused_ops_count_a_perspective_refusal_in_every_reader() {
    let under_camera = || {
        flui_painting::testing::record(|canvas| {
            canvas.draw_rect(rect(), &fill());
            canvas.transform(exact_perspective(1.0));
            canvas.draw_rect(rect(), &fill());
        })
    };
    let list = under_camera();
    assert!(!list.refused().is_empty());
    assert_eq!(list.refused().non_finite(), 0);

    let mut combined = DisplayList::new();
    combined.append(&mut under_camera());
    combined.append_isolated(&mut under_camera());
    let mut refused_only = flui_painting::testing::record(|canvas| {
        canvas.transform(exact_perspective(1.0));
        canvas.draw_rect(rect(), &fill());
    });
    assert!(refused_only.is_empty());
    combined.append_isolated(&mut refused_only);
    assert_eq!(counts(&combined), (0, 0, 3), "appends sum the counts");

    let card = Card3d::try_from_picture(Arc::new(list), 10.0, 10.0, Matrix4::IDENTITY)
        .expect("a flat picture nests");
    assert!(card.is_finite(), "a perspective refusal leaves it finite");
    let material = flui_painting::scene3d::PbrMaterial::default()
        .try_live_2d_surface(Arc::new(under_camera()), 16, 16, Color::WHITE)
        .expect("a flat picture nests");
    assert!(material.is_finite());
    let nan = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(Rect::from_xywh(f64::NAN, 0.0, 1.0, 1.0), &fill());
    });
    let card = Card3d::try_from_picture(Arc::new(nan), 10.0, 10.0, Matrix4::IDENTITY)
        .expect("a flat picture nests");
    assert!(!card.is_finite(), "a non-finite refusal does not");

    let mut canvas = Canvas::new();
    canvas.transform(exact_perspective(1.0));
    canvas.draw_rect(rect(), &fill());
    let room = canvas.display_list().room();
    let mut buffer = DisplayList::new();
    buffer.append(&mut flui_painting::testing::record(|canvas| {
        for _ in 0..64 {
            canvas.draw_rect(rect(), &fill());
        }
    }));
    canvas.record_into(buffer);
    assert_eq!(
        canvas.display_list().room(),
        room,
        "a canvas that refused an op is not taken for untouched"
    );
    assert_eq!(counts(canvas.display_list()), (0, 0, 1));
}
