//! Where the repeats of an image fall, counted on the quads handed to the recorder: no GPU draws.

use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_painting::paint::{Image, ImageRepeat};
use flui_painting::{Alignment, BoxFit, Canvas, ImagePlacement};
use flui_painting::{DrawOp, ImageRegionPlacement};

use super::{ImageTiling, Repeat, TileAxis};
use crate::record::image_quad::SmoothSides;
use crate::record::state_stack::GpuStateStack;

/// Where `image`, shown at `scale` texels a unit, is placed in `bounds` as a widget places it.
fn placed(
    image: &Image,
    scale: f64,
    bounds: Rect<f64>,
    alignment: Alignment,
) -> ImageRegionPlacement {
    let mut canvas = Canvas::new();
    let natural = Size::new(
        f64::from(image.width()) / scale,
        f64::from(image.height()) / scale,
    );
    ImagePlacement::Fitted {
        fit: BoxFit::None,
        alignment,
        repeat: ImageRepeat::Repeat,
    }
    .paint(&mut canvas, bounds, image, natural, None, None);
    let list = canvas.finish();
    let command = list.iter().next().expect("the image is placed");
    let DrawOp::ImageRegion { region, .. } = &command.op else {
        panic!("a repeated image is a region, not {:?}", command.op);
    };
    *command.payload(*region)
}

/// The rectangles drawn of `image`, or `None` where it is refused.
fn quads(image: &Image, placed: ImageRegionPlacement) -> Option<Vec<Rect<f64>>> {
    let state = GpuStateStack::new();
    let mut quads = Vec::new();
    ImageTiling {
        matrix: Matrix4::IDENTITY,
        state: &state,
        image,
        atlas: [0.0, 0.0, 1.0, 1.0],
        src: placed.src,
        dst: placed.dst,
        tile: placed.tile,
        repeat: placed.repeat,
        smooth: SmoothSides::ALL,
    }
    .try_each(|quad, _source| {
        quads.push(quad.bounds);
        true
    })?;
    Some(quads)
}

/// A pattern whose repeats start or end on an edge of its box, give or take a rounding, fills the
/// box. The first four boxes hold a whole number of repeats; in the last two a repeat is as wide
/// as the box and the image wider still.
#[test]
fn a_pattern_fills_the_box_whichever_way_its_edges_round() {
    for (left, width, texels, scale, x) in [
        (0.1, 48.0, 16, 1.0, 0.0),
        (33.3, 304.0, 16, 1.0, 0.0),
        (0.0, 37.333_333_333_333_33, 16, 3.0, 1.0),
        (0.0, 416.0 / 3.0, 16, 1.5, 0.0),
        (0.0, 90.0, 400, 1.0, 0.5),
        (0.0, 62.0, 300, 1.5, 1.0),
    ] {
        let case = format!("{texels} texels at {scale}x, aligned {x}, in {width} from {left}");
        let image = Image::from_rgba8(texels, 16, vec![255; texels as usize * 16 * 4]);
        let bounds = Rect::from_xywh(left, 0.0, width, 64.0);
        let region = placed(&image, scale, bounds, Alignment::new(x, 0.0));
        let quads = quads(&image, region).unwrap_or_else(|| panic!("{case}: refused"));

        let covered = quads
            .iter()
            .copied()
            .reduce(|all, quad| all.union(&quad))
            .expect("a pattern draws");
        // The edges are drawn on whole pixels, so each may move by half of one.
        for (edge, side) in [
            (covered.left(), bounds.left()),
            (covered.top(), bounds.top()),
            (covered.right(), bounds.right()),
            (covered.bottom(), bounds.bottom()),
        ] {
            assert!((edge - side).abs() <= 0.5, "{case}: {covered:?} covered");
        }
        let area: f64 = quads.iter().map(|quad| quad.width() * quad.height()).sum();
        assert_eq!(
            area,
            covered.width() * covered.height(),
            "{case}: a gap or an overlap in {quads:?}"
        );
    }
}

/// Repeats past the last number a float tells apart are refused, not skipped.
#[test]
fn a_repeat_no_number_can_place_is_an_error() {
    let base = 9_007_199_254_740_990.0;
    let axis = TileAxis::try_new(base, base + 8.0, base, 1.0, true).expect("the first is placed");
    let repeat = |start: f64, is_first| Repeat {
        start,
        end: start + 1.0,
        is_first,
        is_last: false,
    };
    assert_eq!(
        axis.collect::<Vec<_>>(),
        [
            Ok(repeat(base, true)),
            Ok(repeat(base + 1.0, false)),
            Err(())
        ]
    );
}

/// The picture ends in the repeats at the edge of its destination, whichever way that edge and
/// theirs round: each side of it is smooth in one repeat a row or a column, and no other side is.
///
/// Red-check: number the repeats from `start` and not from past its sliver in
/// `TileAxis::try_new`, and the left side of the first and the second case is
/// nobody's.
/// ```diff
/// src/record/batches/images/tiling.rs
/// -        let seen = start + SLIVER * step;
/// +        let seen = start;
/// ```
#[test]
fn each_side_of_a_turned_pattern_is_smooth_in_one_repeat_a_row() {
    let image = Image::from_rgba8(8, 8, vec![255; 8 * 8 * 4]);
    let mut state = GpuStateStack::new();
    state.rotate(0.3);
    for (left, width, origin, tile, columns) in [
        (10.1, 24.0, 10.1 + 8.0, 8.0, 3),
        (0.7, 14.4, 0.7 + 7.2, 7.2, 2),
        (0.0, 99.9, 0.0, 33.3, 3),
        // A repeat of a thousandth of a pixel at each end is the one its side is in.
        (0.0, 16.002, 0.001, 8.0, 4),
        (0.0, 20.0, 2.0, 8.0, 4),
    ] {
        let case = format!("{tile} wide from {origin}, in {width} from {left}");
        let mut smooth = [0; 4];
        let mut drawn = 0;
        ImageTiling {
            matrix: Matrix4::rotation_z(0.3),
            state: &state,
            image: &image,
            atlas: [0.0, 0.0, 1.0, 1.0],
            src: Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
            dst: Rect::from_xywh(left, 0.0, width, 16.0),
            tile: Some(Rect::from_xywh(origin, 0.0, tile, 8.0)),
            repeat: ImageRepeat::Repeat,
            smooth: SmoothSides::ALL,
        }
        .try_each(|quad, _source| {
            let sides = quad.drawn([0.0, 0.0, 1.0, 1.0]).smooth;
            let sides = [sides.left, sides.top, sides.right, sides.bottom];
            for (count, is_smooth) in smooth.iter_mut().zip(sides) {
                *count += u32::from(is_smooth);
            }
            drawn += 1;
            true
        })
        .unwrap_or_else(|| panic!("{case}: refused"));
        assert_eq!(drawn, 2 * columns, "{case}: two rows");
        assert_eq!(smooth, [2, columns, 2, columns], "{case}");
    }
}
