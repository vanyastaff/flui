//! A frame gives back every buffer it recorded into, whatever became of what
//! it recorded: drawn, refused by the replay, or left out while the frame was
//! still recorded.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point};
use flui_layer::MeshSurfaceLayer;
use flui_painting::{
    Canvas, SpatialPlacement,
    paint::{BlendMode, BlurStyle, Clip, MaskFilter, Paint, Path, Shader, TileMode},
    scene3d::{Card3d, CardScene3d, MeshSurfaceId},
    styling::Color,
};

use super::clip_frames::{Stage, past_the_work_of_a_frame};
use super::*;
use crate::error::GeometryError;
use crate::record::budget::BudgetVec;
use crate::record::clip_chain::ClipOp;
use crate::record::command_ir::{DrawSegment, ImageFilterSpec, RecordError};

const SIZE: u32 = 96;

/// The buffers of each kind the pool holds before a frame, more than any row
/// takes, so a frame makes none of its own.
const PARKED: usize = 16;

/// The segments and the path shadow buffers a pool holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Buffers {
    segments: usize,
    shadows: usize,
}

impl Buffers {
    fn parked_in(painter: &FramePainter) -> Self {
        Self {
            segments: painter.segment_pool.segments.len(),
            shadows: painter.segment_pool.path_shadow_buffers.len(),
        }
    }
}

/// What a frame records.
struct Row {
    name: &'static str,
    draw: fn(&mut FramePainter),
    /// The buffers of the pool the frame holds once it is recorded: those of
    /// what it left out are back by then.
    holds: Buffers,
    /// The segments the frame makes apart from the pool, which joins them to it.
    made: usize,
}

fn fill(painter: &mut FramePainter, rect: Rect<f64>) {
    painter.draw_rect(rect, &Paint::fill(Color::RED).with_anti_alias(false));
}

/// Draws a blurred triangle that leans past what tiles are cut for (ADR-0512 §2): its mask is cut
/// from triangles, whose buffers are the pool's, and it is a draw of its own.
fn softened(painter: &mut FramePainter, [ax, ay, bx, by, cx, cy]: [f64; 6]) {
    let mut path = Path::new();
    path.move_to(Point::new(ax, ay));
    path.line_to(Point::new(bx, by));
    path.line_to(Point::new(cx, cy));
    path.close();
    let blur = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("a blur");
    painter.save();
    painter.transform(&Matrix4::new(
        1.0,
        0.0,
        0.0,
        0.0,
        -0.8,
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.8 * ay,
        0.0,
        0.0,
        1.0,
    ));
    painter.draw_path(&path, &Paint::fill(Color::BLACK).with_mask_filter(blur));
    painter.restore();
}

fn shadow(painter: &mut FramePainter) {
    softened(painter, [48.0, 30.0, 70.0, 66.0, 28.0, 60.0]);
}

fn blurred(painter: &mut FramePainter, draw: fn(&mut FramePainter)) {
    painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
        sigma_x: 2.0,
        sigma_y: 2.0,
        correlation: 0.0,
        tile_mode: TileMode::Decal,
    });
    draw(painter);
    painter.restore_layer();
}

/// A shadow, a blurred shadow and an open layer that holds another, in a list
/// that then faults.
fn faulted_list(painter: &mut FramePainter) {
    let scope = painter.begin_list();
    fill(painter, Rect::from_xywh(4.0, 4.0, 8.0, 8.0));
    shadow(painter);
    blurred(painter, shadow);
    painter.save_layer(None, &Paint::fill(Color::WHITE));
    fill(painter, Rect::from_xywh(4.0, 4.0, 8.0, 8.0));
    shadow(painter);
    painter
        .current_segment
        .budget
        .record_error(RecordError::Geometry(GeometryError::InvalidExtent));
    assert!(scope.finish(painter, None).is_some(), "the list faults");
}

/// One surface recorded twice under its id, which no scene samples.
fn untaken_surface(painter: &mut FramePainter) {
    let bounds = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
    let surface = MeshSurfaceLayer::new(MeshSurfaceId::mint(), bounds, bounds);
    for _ in 0..2 {
        assert!(painter.begin_mesh_surface(&surface), "the surface opens");
        fill(painter, Rect::from_xywh(0.0, 0.0, 8.0, 8.0));
        painter.end_mesh_surface();
    }
    painter.end_mesh_surfaces();
}

/// A card whose picture is a shadow over a rectangle, two draws of the card's own surface.
fn picture_on_a_card(painter: &mut FramePainter) {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::RED),
    );
    let card = Card3d::try_from_picture(Arc::new(canvas.finish()), 32.0, 32.0, Matrix4::IDENTITY)
        .expect("a flat picture is a valid card");
    let placement = SpatialPlacement::CardScene3d(Arc::new(CardScene3d::new().with_card(card)));
    crate::painter::scene3d::record_spatial_draw(
        painter,
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &placement,
        |painter, _| {
            fill(painter, Rect::from_xywh(0.0, 0.0, 16.0, 16.0));
            softened(painter, [16.0, 8.0, 24.0, 22.0, 8.0, 20.0]);
        },
    );
}

const ROWS: [Row; 12] = [
    Row {
        name: "a group at half opacity over a shadow",
        draw: |painter| {
            painter.save_layer(None, &Paint::fill(Color::WHITE.with_opacity(0.5)));
            fill(painter, Rect::from_xywh(8.0, 8.0, 60.0, 60.0));
            shadow(painter);
            fill(painter, Rect::from_xywh(20.0, 20.0, 60.0, 60.0));
            painter.restore_layer();
        },
        holds: Buffers {
            segments: 2,
            shadows: 1,
        },
        made: 0,
    },
    Row {
        name: "a group that holds a group of one draw",
        draw: |painter| {
            let half = Paint::fill(Color::WHITE.with_opacity(0.5));
            painter.save_layer(None, &half);
            painter.save_layer(None, &half);
            fill(painter, Rect::from_xywh(8.0, 8.0, 60.0, 60.0));
            painter.restore_layer();
            painter.restore_layer();
        },
        holds: Buffers {
            segments: 1,
            shadows: 0,
        },
        made: 0,
    },
    Row {
        name: "an image filter over a shadow",
        draw: |painter| blurred(painter, shadow),
        holds: Buffers {
            segments: 1,
            shadows: 1,
        },
        made: 0,
    },
    Row {
        name: "a gradient under a mode that reads what is under it",
        draw: |painter| {
            fill(painter, Rect::from_xywh(0.0, 0.0, 60.0, 60.0));
            painter.draw_rect(
                Rect::from_xywh(20.0, 20.0, 40.0, 40.0),
                &Paint::fill(Color::WHITE)
                    .with_anti_alias(false)
                    .with_shader(Shader::simple_linear(
                        Offset::new(20.0, 0.0),
                        Offset::new(60.0, 0.0),
                        [Color::RED, Color::BLUE],
                    ))
                    .with_blend_mode(BlendMode::Darken),
            );
        },
        holds: Buffers {
            segments: 1,
            shadows: 0,
        },
        made: 1,
    },
    Row {
        name: "a shadow",
        draw: shadow,
        holds: Buffers {
            segments: 0,
            shadows: 1,
        },
        made: 0,
    },
    Row {
        name: "a picture on a card",
        draw: picture_on_a_card,
        holds: Buffers {
            segments: 2,
            shadows: 1,
        },
        made: 0,
    },
    Row {
        name: "a group that records nothing",
        draw: |painter| {
            painter.save_layer(None, &Paint::fill(Color::WHITE.with_opacity(0.5)));
            painter.restore_layer();
        },
        holds: Buffers {
            segments: 0,
            shadows: 0,
        },
        made: 0,
    },
    Row {
        name: "a group whose region holds none of its draws",
        draw: |painter| {
            painter.save_layer(
                Some(Rect::from_xywh(0.0, 0.0, 8.0, 8.0)),
                &Paint::fill(Color::WHITE.with_opacity(0.5)),
            );
            shadow(painter);
            painter.restore_layer();
        },
        holds: Buffers {
            segments: 0,
            shadows: 0,
        },
        made: 0,
    },
    Row {
        name: "an image filter nothing shows of",
        draw: |painter| {
            painter.save_layer(
                Some(Rect::from_xywh(0.0, 0.0, 8.0, 8.0)),
                &Paint::fill(Color::WHITE.with_opacity(0.5)),
            );
            blurred(painter, shadow);
            painter.restore_layer();
        },
        holds: Buffers {
            segments: 0,
            shadows: 0,
        },
        made: 0,
    },
    Row {
        name: "a list that faults",
        draw: faulted_list,
        holds: Buffers {
            segments: 0,
            shadows: 0,
        },
        made: 0,
    },
    Row {
        name: "a surface no scene samples, recorded twice",
        draw: untaken_surface,
        holds: Buffers {
            segments: 0,
            shadows: 0,
        },
        made: 0,
    },
    Row {
        name: "a list that faults inside a group",
        draw: |painter| {
            painter.save_layer(None, &Paint::fill(Color::WHITE.with_opacity(0.5)));
            faulted_list(painter);
            painter.restore_layer();
        },
        holds: Buffers {
            segments: 0,
            shadows: 0,
        },
        made: 0,
    },
];

/// The pool holds after a frame what it held before it, and what the frame
/// made: once the frame is drawn, and once its replay is refused at its first
/// draw. What the frame left out is back before the replay.
///
/// Red-check: leave any one buffer out of what `SegmentPool::recycle_draw_items`
/// takes back, or out of what `FramePainter::queue_image_filter`,
/// `restore_layer`, `rewind_to`, `end_mesh_surface` or `end_mesh_surfaces`
/// gives back, and the row that reaches it fails.
///
/// ```diff
/// src/record/batches.rs
///  DrawItem::PathShadow(op) => {
/// -self.park_silhouette(op.silhouette);
/// ```
///
/// ```diff
/// src/record/batches.rs
///  self.recycle_draw_items(layer.items);
/// -self.park_segment(layer.final_segment.into_boxed());
/// ```
///
/// ```diff
/// src/painter/image_filter.rs
///  self.segment_pool.recycle_draw_items(items);
/// -self.segment_pool.park_segment(input);
/// ```
///
/// ```diff
/// src/painter/layer/restore.rs
/// -self.segment_pool.park_segment(empty);
/// ```
///
/// ```diff
/// src/painter/chunk_scope.rs
/// -self.segment_pool
/// -.recycle_draw_items(self.draw_order.drain(entry.items..));
/// +self.draw_order.truncate(entry.items);
/// ```
///
/// ```diff
/// src/painter/mesh_surface.rs
/// -self.segment_pool.recycle_surface(replaced);
/// ```
///
/// ```diff
/// src/painter/mesh_surface.rs
/// -self.segment_pool.recycle_surface(untaken);
/// ```
#[test]
fn a_frame_gives_back_every_buffer_it_recorded_into() {
    let window = Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE));
    let refused_clip = past_the_work_of_a_frame();
    let mut stage = Stage::new((SIZE, SIZE));
    for row in ROWS {
        for is_refused in [false, true] {
            let pool = &mut stage.painter().segment_pool;
            pool.clear();
            for _ in 0..PARKED {
                pool.park_segment(Box::new(DrawSegment::new()));
                pool.park_path_shadow_buffers(BudgetVec::new(), BudgetVec::new());
            }
            let mut holds = None;
            let frame = stage.frame(|painter| {
                if is_refused {
                    painter.save();
                    painter.clip_path_operation(&refused_clip, Clip::AntiAlias, ClipOp::Intersect);
                    fill(painter, window);
                    painter.restore();
                    painter.finish_current_segment();
                }
                let before = Buffers::parked_in(painter);
                (row.draw)(painter);
                let after = Buffers::parked_in(painter);
                holds = Some((
                    before.segments - after.segments,
                    before.shadows - after.shadows,
                ));
            });
            let case = (row.name, is_refused);
            assert_eq!(frame.is_err(), is_refused, "{case:?}");
            assert_eq!(
                holds,
                Some((row.holds.segments, row.holds.shadows)),
                "{case:?}: held once recorded"
            );
            assert_eq!(
                Buffers::parked_in(stage.painter()),
                Buffers {
                    segments: PARKED + row.made,
                    shadows: PARKED,
                },
                "{case:?}: parked after the frame"
            );
        }
    }
}

/// A frame rendered in two passes draws in the second what was recorded after
/// the first, and nothing twice.
///
/// Red-check: leave the draw order as it is at the end of
/// `FramePainter::render_with_load` and the first veil is drawn again.
///
/// ```diff
/// src/painter.rs
/// -self.segment_pool.recycle_draw_items(items.drain(..));
/// ```
#[test]
fn a_second_pass_of_a_frame_draws_what_was_recorded_after_the_first() {
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_target(
        &device,
        "a frame of two passes",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    );
    let veil = Paint::fill(Color::WHITE.with_opacity(0.5)).with_anti_alias(false);
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter.begin_frame().expect("the frame begins");
    for (left, load) in [
        (0.0, wgpu::LoadOp::Clear(wgpu::Color::BLACK)),
        (48.0, wgpu::LoadOp::Load),
    ] {
        painter.draw_rect(Rect::from_xywh(left, 0.0, 48.0, 48.0), &veil);
        painter
            .render_to_view_with_load(&view, load, &mut encoder)
            .expect("the pass renders");
    }
    painter.submit_encoder(encoder).expect("the frame submits");
    painter.finish_frame();

    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, SIZE, SIZE);
    let [first, second, bare] =
        [(24, 24), (72, 24), (24, 72)].map(|(x, y)| pixel_at(&pixels, SIZE, x, y));
    assert_eq!(first, second, "each veil is drawn once");
    assert_ne!(second, bare, "the second veil is drawn");
}
