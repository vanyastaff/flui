//! Where the repeats of an image fall, counted on the quads handed to the recorder: no GPU draws.

use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_painting::paint::{Image, ImageRepeat};
use flui_painting::{Alignment, BoxFit, Canvas, ImagePlacement};
use flui_painting::{DrawOp, ImageRegionPlacement};

use super::super::quad::SmoothSides;
use super::{ImageTiling, TileAxis};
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
    let edges: Vec<_> = axis.collect();
    assert_eq!(
        edges,
        [
            Ok((base, base + 1.0)),
            Ok((base + 1.0, base + 2.0)),
            Err(())
        ]
    );
}
