//! What a layer records is charged to the frame where it is drawn, and given back where it is not.

use super::{clip_frames::Stage, *};
use crate::record::command_ir::ImageFilterSpec;
use flui_painting::{
    paint::{BlendMode, ImageShader, Paint, Path, Shader, TileMode},
    styling::Color,
};

const SIZE: (u32, u32) = (96, 96);

/// What a frame draws.
type Draw<'a> = &'a dyn Fn(&mut FramePainter);

/// A triangle in one colour, whose mesh lies in the arenas of the segment.
fn mesh(painter: &mut FramePainter, area: Rect<f64>) {
    let mut path = Path::new();
    path.move_to(area.top_left());
    path.line_to(area.top_right());
    path.line_to(area.bottom_left());
    path.close();
    painter.draw_path(&path, &Paint::fill(Color::RED).with_shared_edges(true));
}

/// Nothing of a layer that is not drawn stays on the count of the frame: of one outside the clip, of
/// one with no opacity, and of a blur of what lies outside.
///
/// Red-check: leave the charges of a filter that shows nothing.
/// ```diff
/// src/painter/layer/restore.rs
/// -if !self.queue_image_filter(spec, content.last, content.items, clip) {
/// +if !self.queue_image_filter(spec, content.last, content.items, clip) && false {
/// ```
/// Or those of a group that shows nothing.
/// ```diff
/// src/painter/layer/restore.rs
/// -if !self.composite_layer(content, composite, region) {
/// +if !self.composite_layer(content, composite, region) && false {
/// ```
#[test]
fn a_layer_that_is_not_drawn_gives_back_what_it_recorded() {
    let outside = Rect::from_xywh(300.0, 300.0, 20.0, 20.0);
    let inside = Rect::from_xywh(10.0, 10.0, 60.0, 60.0);
    let half = Paint::fill(Color::WHITE.with_opacity(0.5));
    let rows: [(&str, bool, Draw<'_>); 4] = [
        ("a layer that shows", true, &|painter| {
            painter.save_layer(None, &half);
            mesh(painter, inside);
            mesh(painter, inside);
            painter.restore_layer();
        }),
        ("a layer outside the frame", false, &|painter| {
            painter.save_layer(Some(outside), &half);
            mesh(painter, inside);
            mesh(painter, inside);
            painter.restore_layer();
        }),
        ("a layer of no opacity", false, &|painter| {
            painter.save_layer(None, &Paint::fill(Color::WHITE.with_opacity(0.0)));
            mesh(painter, inside);
            painter.restore_layer();
        }),
        ("a blur of what lies outside", false, &|painter| {
            painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
                sigma_x: 2.0,
                sigma_y: 2.0,
                correlation: 0.0,
                tile_mode: TileMode::Decal,
            });
            mesh(painter, outside);
            painter.restore_layer();
        }),
    ];
    let mut stage = Stage::new(SIZE);
    for (name, shows, draw) in rows {
        stage
            .frame(|painter| {
                let elements =
                    |painter: &FramePainter| painter.current_segment.budget.used_elements();
                let empty = elements(painter);
                mesh(painter, inside);
                let before = elements(painter);
                // The bounds of a layer are a clip, whose record stays charged: less than a mesh.
                let one_mesh = before - empty;
                draw(painter);
                assert_eq!(elements(painter) - before >= one_mesh, shows, "{name}");
            })
            .expect("the frame renders");
    }
}

/// The capacity a segment of the pool retains is charged once, however many layers take that segment
/// one after another and record nothing in it themselves.
///
/// Red-check: park the last segment of such a layer with its charge on the frame.
/// ```diff
/// src/painter/layer/restore.rs
/// -        if content.last.is_empty() {
/// -            self.park_unused(content.last);
/// +        if content.last.is_empty() {
/// +            self.segment_pool.park_segment(content.last);
/// ```
#[test]
fn layers_that_record_nothing_themselves_charge_no_capacity_twice() {
    let area = Rect::from_xywh(10.0, 10.0, 60.0, 60.0);
    // The bytes charged for one picture under Overlay that lies in `depth` layers of its size.
    let charged = |depth: usize| {
        let mut stage = Stage::new(SIZE);
        // Segments with room of their own are left in the pool.
        stage
            .frame(|painter| {
                for _ in 0..48 {
                    painter.save_layer(None, &Paint::fill(Color::WHITE.with_opacity(0.5)));
                    (0..50).for_each(|_| mesh(painter, area));
                    painter.restore_layer();
                }
            })
            .expect("the frame renders");
        let mut bytes = 0;
        stage
            .frame(|painter| {
                (0..depth).for_each(|_| painter.save_layer(None, &Paint::fill(Color::WHITE)));
                let mixed = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Overlay);
                painter.save_layer(None, &mixed);
                mesh(painter, area);
                painter.restore_layer();
                (0..depth).for_each(|_| painter.restore_layer());
                bytes = painter.current_segment.budget.charges().bytes;
            })
            .expect("the frame renders");
        bytes
    };
    let (one, many) = (charged(1), charged(32));
    assert!(many < 2 * one, "{many} bytes in 32 layers, {one} in one");
}

/// A filter that shows nothing leaves the segment around it open and charged, so a layer that holds
/// such filters never lowers the count of the frame.
///
/// Red-check: take the next segment before the filter is known to show.
/// ```diff
/// src/painter/layer/restore.rs
/// -if !self.queue_image_filter(spec, content.last, content.items, clip) {
/// +self.finish_current_segment();
/// +if !self.queue_image_filter(spec, content.last, content.items, clip) {
/// ```
#[test]
fn a_filter_that_shows_nothing_lowers_no_count() {
    let area = Rect::from_xywh(10.0, 10.0, 60.0, 60.0);
    let outside = Rect::from_xywh(300.0, 300.0, 20.0, 20.0);
    let mut stage = Stage::new(SIZE);
    // Segments with room of their own are left in the pool.
    stage
        .frame(|painter| {
            for _ in 0..8 {
                painter.save_layer(None, &Paint::fill(Color::WHITE.with_opacity(0.5)));
                (0..200).for_each(|_| mesh(painter, area));
                painter.restore_layer();
            }
        })
        .expect("the frame renders");
    stage
        .frame(|painter| {
            let mut charged = Vec::new();
            for _ in 0..8 {
                painter.save_layer(None, &Paint::fill(Color::WHITE));
                mesh(painter, area);
                painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
                    sigma_x: 2.0,
                    sigma_y: 2.0,
                    correlation: 0.0,
                    tile_mode: TileMode::Decal,
                });
                mesh(painter, outside);
                painter.restore_layer();
                painter.restore_layer();
                charged.push(painter.current_segment.budget.charges().bytes);
            }
            assert!(charged.is_sorted(), "{charged:?}");
        })
        .expect("the frame renders");
}

/// A draw that is mixed as a layer of its own nests nothing, so it is drawn in the deepest layer a
/// caller may open.
///
/// Red-check: open its layer as one of the caller's.
/// ```diff
/// src/painter/layer.rs
/// -self.open_layer(
/// -    Some(region),
/// -    GroupComposite::new(1.0, mode),
/// -    filters,
/// -    clip,
/// -    None,
/// -);
/// +self.save_layer_impl(Some(region), GroupComposite::new(1.0, mode), filters, clip);
/// ```
#[test]
fn a_mixed_draw_is_drawn_in_the_deepest_layer() {
    let area = Rect::from_xywh(10.0, 10.0, 60.0, 60.0);
    let image = flui_painting::paint::Image::from_rgba8(1, 1, vec![40, 90, 200, 255]);
    let shader = Shader::image(ImageShader::from_image(
        image,
        TileMode::Repeat,
        TileMode::Repeat,
    ));
    let fills = [
        Paint::fill(Color::RED).with_blend_mode(BlendMode::Overlay),
        (Paint::fill(Color::WHITE).with_shader(shader)).with_blend_mode(BlendMode::Multiply),
    ];
    let mut stage = Stage::new(SIZE);
    for fill in fills {
        let frame = stage
            .frame(|painter| {
                painter.draw_rect(
                    area.inflate(8.0, 8.0),
                    &Paint::fill(Color::rgb(120, 120, 120)),
                );
                for _ in 0..64 {
                    painter.save_layer(None, &Paint::fill(Color::WHITE));
                }
                painter.draw_rect(area, &fill);
                (0..64).for_each(|_| painter.restore_layer());
            })
            .expect("the frame renders");
        let mixed = pixel_at(&frame.pixels, SIZE.0, 30, 30);
        assert_ne!(
            mixed,
            [120, 120, 120, 255],
            "{:?} is drawn",
            fill.blend_mode
        );
    }
}

/// A picture of which no part shows gives back what it recorded.
///
/// Red-check: leave its charges.
/// ```diff
/// src/painter/held_picture.rs
/// -budget.set_charges(budget.charges().since(picture.charged));
/// +let _ = (budget, picture.charged);
/// ```
#[test]
fn a_picture_that_is_not_shown_gives_back_what_it_recorded() {
    let area = Rect::from_xywh(10.0, 10.0, 60.0, 60.0);
    let mut stage = Stage::new(SIZE);
    // Segments with room of their own are left in the pool.
    stage
        .frame(|painter| {
            for _ in 0..8 {
                painter.save_layer(None, &Paint::fill(Color::WHITE.with_opacity(0.5)));
                (0..200).for_each(|_| mesh(painter, area));
                painter.restore_layer();
            }
        })
        .expect("the frame renders");
    stage
        .frame(|painter| {
            let elements = |painter: &FramePainter| painter.current_segment.budget.used_elements();
            let empty = elements(painter);
            mesh(painter, area);
            let before = elements(painter);
            let bytes = painter.current_segment.budget.charges().bytes;
            painter.begin_picture(None);
            painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
                sigma_x: 2.0,
                sigma_y: 2.0,
                correlation: 0.0,
                tile_mode: TileMode::Decal,
            });
            (0..3).for_each(|_| mesh(painter, area));
            painter.restore_layer();
            let held = painter.end_picture().expect("it shows");
            let recorded = elements(painter) - before;
            assert!(recorded > before - empty, "{empty}, {before}, {recorded}");
            painter.forget_picture(held);
            assert!(elements(painter) - before < before - empty);
            assert!(painter.current_segment.budget.charges().bytes >= bytes);
        })
        .expect("the frame renders");
}
