//! GPU readback of where a decorated box ends: its image cut by its corners as its fill is, and a
//! border on either side of its edge, each side of it in its own colour.

use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Point, Radius, Rect};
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
        BoxDecoration::new().set_border_radius(Some(BorderRadius {
            top_left: Radius::new(30.0, 12.0),
            top_right: Radius::new(8.0, 26.0),
            bottom_right: Radius::ZERO,
            bottom_left: Radius::new(20.0, 20.0),
        })),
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

/// A box with a border whose sides differ, and what of it each point has by definition.
#[derive(Clone, Debug)]
struct Sided {
    rect: Rect<f64>,
    /// The corners, `[top_left, top_right, bottom_right, bottom_left]`; `None` for a circle.
    radii: Option<[(f64, f64); 4]>,
    /// `[left, top, right, bottom]`, as the colours are.
    widths: [f64; 4],
    colors: [Color; 4],
}

impl Sided {
    fn decoration(&self) -> BoxDecoration {
        let [left, top, right, bottom] = [0, 1, 2, 3]
            .map(|side| BorderSide::new(self.colors[side], self.widths[side], BorderStyle::Solid));
        let decoration = BoxDecoration::new().set_border(Some(Border {
            top: Some(top),
            right: Some(right),
            bottom: Some(bottom),
            left: Some(left),
        }));
        match self.radii {
            None => decoration.set_shape(BoxShape::Circle),
            Some(radii) => {
                let [top_left, top_right, bottom_right, bottom_left] =
                    radii.map(|(x, y)| Radius::new(x, y));
                decoration.set_border_radius(Some(BorderRadius {
                    top_left,
                    top_right,
                    bottom_right,
                    bottom_left,
                }))
            }
        }
    }

    /// The colour of the band at `point`: none outside the box and in its hole, else that of the
    /// side the point is least deep in.
    fn color_at(&self, point: Point<f64>) -> Option<Color> {
        let half = self.rect.width() * 0.5;
        let radii = self.radii.unwrap_or([(half, half); 4]);
        let [left, top, right, bottom] = self.widths;
        let hole = Rect::from_ltrb(
            self.rect.left() + left,
            self.rect.top() + top,
            self.rect.right() - right,
            self.rect.bottom() - bottom,
        );
        let beside = [(left, top), (right, top), (right, bottom), (left, bottom)];
        let hole_radii = [0, 1, 2, 3].map(|corner| {
            let ((x, y), (across, down)) = (radii[corner], beside[corner]);
            (x - across, y - down)
        });
        if !is_in(self.rect, radii, point) || is_in(hole, hole_radii, point) {
            return None;
        }
        let distances = [
            point.x - self.rect.left(),
            point.y - self.rect.top(),
            self.rect.right() - point.x,
            self.rect.bottom() - point.y,
        ];
        (0..4)
            .filter(|&side| self.widths[side] > 0.0)
            .min_by(|&a, &b| {
                (distances[a] / self.widths[a]).total_cmp(&(distances[b] / self.widths[b]))
            })
            .map(|side| self.colors[side])
    }
}

/// Whether `point` is in the box `rect` with elliptical corners; one without a radius is square.
fn is_in(rect: Rect<f64>, radii: [(f64, f64); 4], point: Point<f64>) -> bool {
    let [left, top, right, bottom] = [
        point.x - rect.left(),
        point.y - rect.top(),
        rect.right() - point.x,
        rect.bottom() - point.y,
    ];
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
    [left, top, right, bottom]
        .iter()
        .all(|&inside| inside > 0.0)
        && corners.iter().zip(radii).all(|(&(x, y), (rx, ry))| {
            rx <= 0.0
                || ry <= 0.0
                || x >= rx
                || y >= ry
                || ((rx - x) / rx).powi(2) + ((ry - y) / ry).powi(2) <= 1.0
        })
}

/// What the definition of a band gives one pixel.
#[derive(Clone, Copy)]
struct Expected {
    /// The mean of the pixel's points over the background, `0.0..=255.0`.
    mean: [f64; 3],
    /// Whether every point has one colour, or none has any.
    is_flat: bool,
    /// Whether the band covers every point.
    is_covered: bool,
}

/// The mean over an 8 by 8 grid of points of the pixel `(x, y)`, `to_box` leading from the device
/// to the space of `border`.
fn expected(border: &Sided, to_box: &Matrix4, background: Color, x: u32, y: u32) -> Expected {
    const POINTS: u32 = 8;
    let place = |cell: u32, of: u32| f64::from(cell) + (f64::from(of) + 0.5) / f64::from(POINTS);
    let colors: Vec<Option<Color>> = (0..POINTS * POINTS)
        .map(|point| {
            let (x, y) = to_box.transform_point(place(x, point % POINTS), place(y, point / POINTS));
            border.color_at(Point::new(x, y))
        })
        .collect();
    let [under @ .., _] = background.to_rgba_f32_array().map(f64::from);
    let mut mean = [0.0; 3];
    for color in &colors {
        let [over @ .., alpha] = color
            .unwrap_or(Color::TRANSPARENT)
            .to_rgba_f32_array()
            .map(f64::from);
        for channel in 0..3 {
            let drawn = over[channel] * alpha + under[channel] * (1.0 - alpha);
            mean[channel] += drawn * 255.0 / f64::from(POINTS * POINTS);
        }
    }
    Expected {
        mean,
        is_flat: colors.iter().all(|color| *color == colors[0]),
        is_covered: colors.iter().all(Option::is_some),
    }
}

/// Each side of a border is drawn in its colour, whatever the corners, the widths and the
/// transform: every pixel is the mean of what the band's definition gives its points.
#[test]
fn each_side_of_a_border_is_drawn_in_its_colour() {
    // A byte's rounding, where neither the pixel nor one beside it has an edge or a joint.
    const FLAT: f64 = 1.0;
    // On a joint the 8 by 8 points are up to a sixteenth of the pixel off its two shares. Two
    // sides drawn apart would let a quarter of the background through, which is 54 off.
    const JOINT: f64 = 17.0;
    // An edge's coverage is a smoothstep, not an area, and the colours of a pixel that an edge and
    // a joint both cross are mixed as if the edge did not cut them.
    const EDGE: f64 = 66.0;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let solid = [Color::RED, Color::GREEN, Color::BLUE, Color::WHITE];
    let clear = solid.map(|color| color.with_opacity(0.5));
    // The box and the hole stand on the device grid under every transform that keeps to it, so
    // the engine moves no edge.
    let rect = Rect::from_ltrb(20.0, 30.0, 140.0, 120.0);
    let round = Rect::from_ltrb(20.3, 20.6, 120.3, 120.6);
    let square = [(0.0, 0.0); 4];
    let even = [(24.0, 24.0); 4];
    let uneven = [(10.0, 30.0), (40.0, 12.0), (0.0, 0.0), (25.0, 25.0)];
    let borders = [
        (rect, Some(square), [6.0, 12.0, 20.0, 4.0], solid),
        (rect, Some(square), [6.0, 12.0, 20.0, 4.0], clear),
        (rect, Some(even), [8.0; 4], solid),
        (rect, Some(even), [8.0; 4], clear),
        (rect, Some(even), [4.0, 12.0, 0.0, 30.0], solid),
        (rect, Some(uneven), [6.0, 12.0, 20.0, 4.0], clear),
        // The widths leave no hole.
        (rect, Some(uneven), [70.0, 12.0, 60.0, 4.0], solid),
        (round, None, [8.0; 4], clear),
        (round, None, [4.0, 2.0, 0.0, 10.0], solid),
        // A side past the circle's centre cuts the arcs of the hole.
        (round, None, [4.0, 60.0, 2.0, 10.0], solid),
        (round, None, [10.0, 2.0, 80.0, 6.0], solid),
        (round, None, [70.0, 60.0, 2.0, 4.0], clear),
        // The hole's box has an area, all of it outside the one arc left.
        (round, None, [90.0, 90.0, 2.0, 2.0], solid),
        (round, None, [30.0, 2.0, 80.0, 6.0], solid),
    ]
    .map(|(rect, radii, widths, colors)| Sided {
        rect,
        radii,
        widths,
        colors,
    });
    let turned = Matrix4::translation(80.0, 78.0, 0.0)
        * Matrix4::rotation_z(0.4)
        * Matrix4::scaling(0.8, 0.8, 1.0)
        * Matrix4::translation(-80.0, -75.0, 0.0);
    let background = Color::rgb(40, 40, 40);
    let whole = Rect::from_ltrb(0.0, 0.0, f64::from(SIZE), f64::from(SIZE));
    for border in &borders {
        for transform in [Matrix4::IDENTITY, turned, Matrix4::scaling(1.0, 0.5, 1.0)] {
            let mut canvas = Canvas::new();
            canvas.draw_rect(whole, &Paint::fill(background));
            canvas.transform(transform);
            border.decoration().paint(
                &mut canvas,
                border.rect,
                DevicePixelRatio::ONE,
                DecorationPaintOptions::default(),
            );
            let mut builder = SceneBuilder::new();
            builder.add_picture(canvas.finish());
            let drawn = renderer
                .render_scene(&builder.build(), (SIZE, SIZE))
                .expect("render");
            let drawn = drawn.as_chunks::<4>().0;
            let to_box = transform
                .try_inverse()
                .expect("a transform with an inverse");
            let expected: Vec<Expected> = (0..SIZE * SIZE)
                .map(|index| expected(border, &to_box, background, index % SIZE, index / SIZE))
                .collect();
            for y in 1..SIZE - 1 {
                for x in 1..SIZE - 1 {
                    let pixel = |x: u32, y: u32| expected[(y * SIZE + x) as usize];
                    let (got, want) = (at(drawn, x, y), pixel(x, y).mean);
                    let around =
                        || (y - 1..=y + 1).flat_map(|y| (x - 1..=x + 1).map(move |x| (x, y)));
                    let allowed =
                        if around().all(|(x, y)| pixel(x, y).is_flat && pixel(x, y).mean == want) {
                            FLAT
                        } else if around().all(|(x, y)| pixel(x, y).is_covered) {
                            JOINT
                        } else {
                            EDGE
                        };
                    for channel in 0..3 {
                        assert!(
                            (f64::from(got[channel]) - want[channel]).abs() <= allowed,
                            "({x}, {y}): {got:?}, not {want:?} give or take {allowed}, \
                             under {transform:?}: {border:?}"
                        );
                    }
                }
            }
        }
    }
}

/// A hole that an arc cuts is drawn from two device pixels on, as it stands on the grid: 1.6 pixels
/// that fit to two are a hole, and two pixels are two at every ratio and place.
///
/// Red-check: judge the hole before it is fitted.
/// ```diff
/// src/record/batches/elliptical_rings.rs
/// -            .and_then(|_| hole_within(outer, widths))
/// ```
/// Red-check: judge the hole without the slack for the rounding.
/// ```diff
/// src/record/batches/elliptical_rings.rs
/// -    const TWO: f64 = 2.0 - 1.0 / 1024.0;
/// +    const TWO: f64 = 2.0;
/// ```
#[test]
fn a_small_hole_of_a_border_is_judged_where_it_is_drawn() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let decoration = |ratio: f64| {
        let side =
            |color, width: f64| Some(BorderSide::new(color, width / ratio, BorderStyle::Solid));
        BoxDecoration::new()
            .set_border_radius(Some(BorderRadius::circular(7.0 / ratio)))
            .set_border(Some(Border {
                top: side(Color::RED, 4.0),
                right: side(Color::BLUE, 35.0),
                bottom: side(Color::RED, 35.0),
                left: side(Color::BLUE, 4.0),
            }))
    };
    let rect = Rect::from_ltrb(0.45, 0.45, 41.05, 41.05);
    let drawn = render(&renderer, &decoration(1.0), rect, 1.0);
    assert_eq!(at(&drawn, 5, 5), [0, 0, 0, 255], "the hole");
    assert_ne!(at(&drawn, 6, 5), [0, 0, 0, 255], "the side beside it");
    for ratio in [1.25, 1.5, 1.75] {
        for start in 0..8_u32 {
            let near = f64::from(start) / ratio;
            let far = f64::from(start + 41) / ratio;
            let rect = Rect::from_ltrb(near, near, far, far);
            let drawn = render(&renderer, &decoration(ratio), rect, ratio);
            assert_eq!(
                at(&drawn, start + 5, start + 5),
                [0, 0, 0, 255],
                "the hole at {start}, ratio {ratio}"
            );
        }
    }
}

/// The colours of a band's sides keep what an 8-bit channel has no room for, a wide gamut's channels
/// below zero and past one, and leave each channel in its place.
#[test]
fn the_colours_of_a_band_keep_a_wide_gamut() {
    use crate::record::instancing::EllipticalRectInstance;

    let colors = [
        Color::display_p3(1.0, 0.0, 0.0, 1.0),
        Color::display_p3(0.0, 1.0, 0.0, 0.5),
        Color::BLUE,
        Color::display_p3(0.0, 0.0, 1.0, 0.25),
    ];
    assert!(colors[0].is_extended() && colors[1].is_extended());
    let band =
        <EllipticalRectInstance as bytemuck::Zeroable>::zeroed().with_sides([1.0; 4], colors, true);
    let words = band.hole.concat();
    for (side, color) in colors.iter().enumerate() {
        for (channel, want) in color.to_rgba_f32_array().into_iter().enumerate() {
            let word = words[side * 2 + channel / 2];
            let half = half::f16::from_bits((word >> (16 * (channel % 2))) as u16);
            assert_eq!(
                half,
                half::f16::from_f32(want),
                "side {side}, channel {channel}"
            );
        }
    }
}
