//! GPU readback of where a decorated box ends: its image cut by its corners as its fill is, and a
//! border on either side of its edge.

use flui_foundation::geometry::{DevicePixelRatio, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    BoxFit, BoxShape, Canvas,
    paint::{Image, Paint},
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, Color,
        DecorationImage, DecorationPaintOptions,
    },
};

const SIZE: u32 = 160;

/// The pixels of `decoration` painted into `rect` over black at `ratio`.
fn render(
    renderer: &crate::headless::HeadlessRenderer,
    decoration: &BoxDecoration,
    rect: Rect<f64>,
    ratio: f64,
) -> Vec<[u8; 4]> {
    let mut canvas = Canvas::new();
    let whole = Rect::from_ltrb(0.0, 0.0, f64::from(SIZE), f64::from(SIZE));
    canvas.draw_rect(whole, &Paint::fill(Color::BLACK));
    canvas.scale(ratio, ratio);
    let ratio = DevicePixelRatio::try_new(ratio).expect("a finite ratio");
    decoration.paint(&mut canvas, rect, ratio, DecorationPaintOptions::default());
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (SIZE, SIZE))
        .expect("render")
        .as_chunks::<4>()
        .0
        .to_vec()
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIZE + x) as usize]
}

/// The furthest a clip's edge is from a fill's: the clip takes the area of the pixel, the fill a
/// smoothstep across it, and the two are 0.0963 apart at most.
const EDGE: u8 = 26;

/// The image of a box ends where the box's fill does: an image of one colour draws what the colour
/// itself draws, in the corners too.
#[test]
fn an_image_is_cut_as_the_fill_of_its_box() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let shapes = [
        BoxDecoration::new().set_border_radius(Some(BorderRadius::circular(20.0))),
        BoxDecoration::new().set_border_radius(Some(BorderRadius::elliptical(36.0, 9.0))),
        BoxDecoration::new().set_shape(BoxShape::Circle),
    ];
    for shape in shapes {
        // The engine fits a rounded box to the device grid with its image, and a circle to none.
        let rect = match shape.shape {
            BoxShape::Circle => Rect::from_ltrb(10.0, 12.0, 90.0, 68.0),
            BoxShape::Rectangle => Rect::from_ltrb(10.3, 12.7, 90.3, 68.7),
        };
        for ratio in [1.0, 1.25] {
            let image =
                DecorationImage::new(Image::solid_color(4, 4, Color::RED)).with_fit(BoxFit::Fill);
            let with_image = BoxDecoration::with_image(image)
                .set_shape(shape.shape)
                .set_border_radius(shape.border_radius);
            let filled = shape.clone().set_color(Some(Color::RED));
            let drawn = render(&renderer, &with_image, rect, ratio);
            let expected = render(&renderer, &filled, rect, ratio);
            assert_eq!(at(&drawn, 60, 50), [255, 0, 0, 255], "{shape:?}");
            let corner = |by: f64| (by * ratio) as u32 + 2;
            assert_eq!(
                at(&drawn, corner(rect.left()), corner(rect.top())),
                [0, 0, 0, 255],
                "{shape:?}"
            );
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let (got, want) = (at(&drawn, x, y), at(&expected, x, y));
                    assert!(
                        got[0].abs_diff(want[0]) <= EDGE && got[1..] == want[1..],
                        "({x}, {y}) at {ratio}: {got:?}, not {want:?}: {shape:?}"
                    );
                }
            }
        }
    }
}

/// A border around the box leaves all of the box's fill and paints its own width past it; one
/// centred on the edge covers as much of the fill as it paints past it.
#[test]
fn a_border_is_drawn_on_the_side_of_the_edge_it_is_aligned_to() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    const FILL: [u8; 4] = [255, 0, 0, 255];
    const BAND: [u8; 4] = [0, 0, 255, 255];
    const NONE: [u8; 4] = [0, 0, 0, 255];
    // The box's left edge is the device pixel 40 at either ratio.
    for ratio in [1.0, 1.25] {
        let edge = 40.0 / ratio;
        let rect = Rect::from_ltrb(edge, edge, edge + 64.0, edge + 64.0);
        for (align, outside, inside) in [(0.0, 0, 4), (0.5, 2, 2), (1.0, 4, 0)] {
            // Four device pixels wide.
            let side = BorderSide::new(Color::BLUE, 4.0 / ratio, BorderStyle::Solid)
                .with_stroke_align(align);
            for radius in [0.0, 12.0] {
                let decoration = BoxDecoration::with_color(Color::RED)
                    .set_border_radius(Some(BorderRadius::circular(radius)))
                    .set_border(Some(Border::all(side)));
                let drawn = render(&renderer, &decoration, rect, ratio);
                let middle = 40 + (32.0 * ratio) as u32;
                for x in 30..50 {
                    let want = if x < 40 - outside {
                        NONE
                    } else if x < 40 + inside {
                        BAND
                    } else {
                        FILL
                    };
                    assert_eq!(
                        at(&drawn, x, middle),
                        want,
                        "({x}, {middle}) at {ratio}, aligned {align}, a radius of {radius}"
                    );
                }
            }
        }
    }
}
