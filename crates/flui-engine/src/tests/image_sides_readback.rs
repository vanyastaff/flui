//! The sides of a picture between pixels are covered by area (ADR-0559): however an image is
//! drawn, on a device of one blend source and of two, under a clip and under none.

use flui_foundation::geometry::{Matrix4, RRect, Rect};
use flui_layer::{SceneBuilder, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, ClipOp, ColorFilter, Image, ImageRepeat, Paint, Path},
    styling::Color,
};

use crate::{
    headless::HeadlessRenderer,
    tests::{
        blend_oracle::{assert_pixel, coverage_correct},
        support::renderer_or_skip,
    },
};

const SIDE: u32 = 64;

/// The picture every case draws, before its transform.
const PICTURE: Rect<f64> = Rect::from_ltrb(-20.0, -13.0, 20.0, 13.0);

/// The most levels of 255 the coverage of a pixel is from the area of the picture in it. A side is
/// told by its distance from the pixel's middle, which is the area where the side runs along the
/// pixel; at 45 degrees the two are 0.043 of a pixel apart, and at a corner of the picture more: 20.4
/// levels at the sheared one, whose pixel comes to 45.8 for 66. Lavapipe draws it at 46, Metal and
/// Direct3D at 45.
const FAR: f64 = 21.5;

/// A map from the picture to the surface: its two rows of `x`, `y` and offset.
type Map = [[f64; 3]; 2];

fn turned(degrees: f64) -> Map {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [[cos, -sin, 32.3], [sin, cos, 31.6]]
}

/// Off the grid at every place: turned, sheared, mirrored, and level with the axes under a shear
/// too small to see (ADR-0425 §3).
fn maps() -> [(&'static str, Map); 7] {
    [
        ("level", [[1.0, 0.0, 32.3], [1e-4, 1.0, 31.6]]),
        ("turned 7", turned(7.0)),
        ("turned 45", turned(45.0)),
        ("turned -120", turned(-120.0)),
        ("mirrored", [[-0.9, 0.3, 32.3], [0.3, 0.9, 31.6]]),
        ("sheared", [[1.0, 0.6, 32.3], [0.1, 1.0, 31.6]]),
        ("stretched", [[1.4, 0.0, 32.3], [0.2, 0.3, 31.6]]),
    ]
}

/// The share of `pixel` that `picture` covers under `map`, counted on 32 by 32 points.
fn area(map: Map, picture: Rect<f64>, pixel: [u32; 2]) -> f64 {
    const POINTS: u32 = 32;
    let [across, down] = map;
    let determinant = across[0] * down[1] - across[1] * down[0];
    let mut inside = 0;
    for point in 0..POINTS * POINTS {
        let step = |at: u32| (f64::from(at) + 0.5) / f64::from(POINTS);
        let dx = f64::from(pixel[0]) + step(point % POINTS) - across[2];
        let dy = f64::from(pixel[1]) + step(point / POINTS) - down[2];
        let local = [
            (down[1] * dx - across[1] * dy) / determinant,
            (across[0] * dy - down[0] * dx) / determinant,
        ];
        let holds = (picture.left()..picture.right()).contains(&local[0])
            && (picture.top()..picture.bottom()).contains(&local[1]);
        inside += u32::from(holds);
    }
    f64::from(inside) / f64::from(POINTS * POINTS)
}

fn solid(side: u32, color: Color) -> Image {
    Image::from_rgba8(side, side, color.to_rgba8().repeat((side * side) as usize))
}

/// A white image of 8 texels in a frame 4 texels wide of red ones.
fn framed() -> Image {
    let texels = (0..16 * 16).flat_map(|at: usize| {
        let inside = (4..12).contains(&(at % 16)) && (4..12).contains(&(at / 16));
        if inside {
            [255, 255, 255, 255]
        } else {
            [255, 0, 0, 255]
        }
    });
    Image::from_rgba8(16, 16, texels.collect::<Vec<u8>>())
}

fn render(
    renderer: &HeadlessRenderer,
    under: Color,
    map: Map,
    paint: impl FnOnce(&mut Canvas),
) -> Vec<[u8; 4]> {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(under),
    );
    canvas.save();
    canvas.transform(matrix(map));
    paint(&mut canvas);
    canvas.restore();
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let bytes = renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("the scene renders");
    bytes.as_chunks::<4>().0.to_vec()
}

fn matrix([[a, b, tx], [c, d, ty]]: Map) -> Matrix4 {
    let mut matrix = Matrix4::IDENTITY;
    matrix.m[0] = a;
    matrix.m[1] = c;
    matrix.m[4] = b;
    matrix.m[5] = d;
    matrix.m[12] = tx;
    matrix.m[13] = ty;
    matrix
}

/// The furthest white drawn over black is from covering each pixel by the area of `picture` in it,
/// where that is past [`FAR`].
fn miscovered(what: &str, map: Map, picture: Rect<f64>, pixels: &[[u8; 4]]) -> Option<String> {
    let mut worst = (0.0, 0, 0, 0, 0.0);
    let mut partial = 0;
    for y in 0..SIDE {
        for x in 0..SIDE {
            let drawn = pixels[(y * SIDE + x) as usize];
            assert_eq!(
                [drawn[0], drawn[0]],
                [drawn[1], drawn[2]],
                "{what}: a colour from beside the source at {x}, {y}"
            );
            let wanted = 255.0 * area(map, picture, [x, y]);
            partial += u32::from((40.0..215.0).contains(&wanted));
            let off = (f64::from(drawn[0]) - wanted).abs();
            if off > worst.0 {
                worst = (off, x, y, drawn[0], wanted);
            }
        }
    }
    assert!(partial > 40, "{what}: {partial} pixels are covered in part");
    let (off, x, y, drawn, wanted) = worst;
    (off > FAR).then(|| format!("{what}: {drawn} for {wanted:.0} at {x}, {y}, {off:.0} off"))
}

/// Every way to draw an image covers the pixels of its sides by area and those inside whole: the
/// parts of a repeated and of a sliced image show no seam, and a source inside its image shows
/// nothing of what lies beside it.
///
/// Red-check: `ImageQuad::drawn` returning `exact` leaves whole pixels at every side; `part` and
/// `on_outline` answering `ALL` open seams between the parts.
/// ```diff
/// src/record/batches/images/quad.rs
/// -        if smooth == SmoothSides::NONE {
/// +        if true {
/// ```
/// ```diff
/// src/record/batches/images/quad.rs
/// -            smooth: self.smooth.and(outline),
/// +            smooth: SmoothSides::ALL,
/// ```
/// ```diff
/// src/record/batches/images/quad.rs
/// -            left: part.left() <= whole.left(),
/// -            top: part.top() <= whole.top(),
/// -            right: part.right() >= whole.right(),
/// -            bottom: part.bottom() >= whole.bottom(),
/// +            left: true,
/// +            top: true,
/// +            right: true,
/// +            bottom: true,
/// ```
#[test]
fn a_picture_between_pixels_covers_its_sides_by_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    type Draw = fn(&mut Canvas);
    let draws: [(&str, Draw); 5] = [
        ("image", |canvas| {
            canvas.draw_image(solid(8, Color::WHITE), PICTURE, None);
        }),
        ("region", |canvas| {
            canvas.draw_image_region(
                framed(),
                Rect::from_ltrb(4.0, 4.0, 12.0, 12.0),
                PICTURE,
                None,
            );
        }),
        ("filtered", |canvas| {
            let same = ColorFilter::mode(Color::WHITE, BlendMode::SrcIn);
            canvas.draw_image_filtered(solid(8, Color::WHITE), PICTURE, same, None);
        }),
        ("beside a path", |canvas| {
            // Its triangles give the pass four samples, which add nothing to the sides.
            let speck = Path::rectangle(Rect::from_xywh(0.0, 0.0, 1.0, 1.0));
            let paint = Paint::fill(Color::WHITE).with_shared_edges(true);
            canvas.draw_path(&speck, &paint);
            canvas.draw_image(solid(8, Color::WHITE), PICTURE, None);
        }),
        ("under a mask", |canvas| {
            for inset in [0.0, 2.0] {
                let around = PICTURE.inflate(30.0 - inset, 30.0 - inset);
                let around = RRect::from_rect_circular(around, 4.0);
                canvas.clip_rrect_with(around, ClipOp::Intersect, Clip::AntiAlias);
            }
            canvas.draw_image(solid(8, Color::WHITE), PICTURE, None);
        }),
    ];
    let drawn_in_parts: [(&str, Draw); 3] = [
        ("past the side of a texture", |canvas| {
            let strip = Image::from_rgba8(20_000, 2, vec![255; 20_000 * 2 * 4]);
            canvas.draw_image(strip, PICTURE, None);
        }),
        ("repeated", |canvas| {
            canvas.draw_image_repeat(solid(7, Color::WHITE), PICTURE, ImageRepeat::Repeat, None);
        }),
        ("sliced", |canvas| {
            canvas.draw_image_nine_slice(
                solid(8, Color::WHITE),
                Rect::from_ltrb(2.0, 3.0, 5.0, 6.0),
                PICTURE,
                None,
            );
        }),
    ];
    let mut failures = Vec::new();
    for (turn, map) in maps() {
        for (name, draw) in draws.into_iter().chain(drawn_in_parts) {
            let pixels = render(&renderer, Color::BLACK, map, draw);
            let what = format!("{name}, {turn}");
            failures.extend(miscovered(&what, map, PICTURE, &pixels));
        }
        // One row of repeats ends with its repeat, not with the destination.
        let row = Rect::from_ltrb(-20.0, -13.0, 20.0, 3.0);
        let pixels = render(&renderer, Color::BLACK, map, |canvas| {
            let image = solid(16, Color::WHITE);
            canvas.draw_image_repeat(image, PICTURE, ImageRepeat::RepeatX, None);
        });
        failures.extend(miscovered(&format!("a row, {turn}"), map, row, &pixels));
    }
    // Under a pixel high. A part of such a picture knows the sides of its own alone (ADR-0559 §2).
    let thin = [[1.2, 0.0, 32.3], [0.1, 0.03, 31.6]];
    for (name, draw) in draws {
        let pixels = render(&renderer, Color::BLACK, thin, draw);
        failures.extend(miscovered(&format!("{name}, thin"), thin, PICTURE, &pixels));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A side covers what is under it in part in every mode that mixes it: what was there, and the mode
/// at full strength, by the coverage a plain draw of the same picture has there.
///
/// Red-check: leave `has_smooth_sides` out of `run_needs_portable`, and the device of one source
/// darkens the sides of `Src`.
/// ```diff
/// src/replay/flush/coverage.rs
/// -                (is_cut || draw.instance.has_smooth_sides()) && needs_portable(device, draw.mode)
/// +                is_cut && needs_portable(device, draw.mode)
/// ```
#[test]
fn a_side_between_pixels_is_mixed_as_its_mode_mixes_the_rest() {
    const SOURCE: Color = Color::rgba(0, 220, 40, 128);
    const UNDER: Color = Color::rgba(200, 120, 60, 255);
    let Some(native) = renderer_or_skip() else {
        return;
    };
    let portable = pollster::block_on(native.without_dual_source_blending())
        .expect("adapter must answer with fewer features");
    let map = turned(20.0);
    for (device, renderer) in [("native", &native), ("one source", &portable)] {
        let plain = render(renderer, Color::BLACK, map, |canvas| {
            canvas.draw_image(solid(8, Color::WHITE), PICTURE, None);
        });
        for mode in [
            BlendMode::SrcOver,
            BlendMode::Clear,
            BlendMode::Src,
            BlendMode::SrcIn,
            BlendMode::DstIn,
            BlendMode::SrcOut,
            BlendMode::DstOut,
            BlendMode::DstAtop,
            BlendMode::Modulate,
            BlendMode::Plus,
            BlendMode::Screen,
        ] {
            let drawn = render(renderer, UNDER, map, |canvas| {
                let paint = Paint::fill(Color::WHITE).with_blend_mode(mode);
                canvas.draw_image(solid(8, SOURCE), PICTURE, Some(&paint));
            });
            let mut partial = 0;
            for (at, (plain, drawn)) in plain.iter().zip(&drawn).enumerate() {
                let coverage = f32::from(plain[0]) / 255.0;
                partial += u32::from((0.2..0.8).contains(&coverage));
                assert_pixel(
                    *drawn,
                    coverage_correct(mode, SOURCE, UNDER, coverage),
                    &format!("{mode:?} on {device}, pixel {at} covered {coverage}"),
                );
            }
            assert!(partial > 40, "{partial} pixels are covered in part");
        }
    }
}

/// A paint that asks for whole pixels gets them, and so do the sprites of an atlas, which stand
/// side by side: two that share a side leave nothing of what is under them along it.
#[test]
fn whole_pixels_where_the_paint_or_the_atlas_asks_for_them() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let whole = |what: &str, pixels: &[[u8; 4]]| {
        let odd = pixels.iter().find(|pixel| ![0, 255].contains(&pixel[0]));
        assert_eq!(odd, None, "{what}: a pixel covered in part");
        assert!(pixels.iter().any(|pixel| pixel[0] == 255), "{what}: drawn");
    };
    let map = turned(20.0);
    let hard = render(&renderer, Color::BLACK, map, |canvas| {
        let paint = Paint::fill(Color::WHITE).with_anti_alias(false);
        canvas.draw_image(solid(8, Color::WHITE), PICTURE, Some(&paint));
    });
    whole("without anti-aliasing", &hard);
    // Beside the triangles of a path the pass has four samples, and a hard side has theirs.
    let beside = render(&renderer, Color::BLACK, map, |canvas| {
        let speck = Path::rectangle(Rect::from_xywh(0.0, 0.0, 1.0, 1.0));
        canvas.draw_path(&speck, &Paint::fill(Color::WHITE).with_shared_edges(true));
        let paint = Paint::fill(Color::WHITE).with_anti_alias(false);
        canvas.draw_image(solid(8, Color::WHITE), PICTURE, Some(&paint));
    });
    let levels: std::collections::BTreeSet<_> = beside.iter().map(|pixel| pixel[0]).collect();
    assert_eq!(levels.len(), 5, "quarters of a pixel: {levels:?}");
    let atlas = render(&renderer, Color::BLACK, map, |canvas| {
        let places = [-16.0, -8.0, 0.0, 8.0].map(|x| Matrix4::translation(x, -4.0, 0.0));
        let sprite = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
        canvas.draw_atlas(
            solid(8, Color::WHITE),
            vec![sprite; places.len()],
            places.to_vec(),
            None,
            BlendMode::SrcOver,
            None,
        );
    });
    whole("an atlas", &atlas);
}

/// An image that grows is between pixels in each frame of its motion though its map is level with
/// the axes; at the same map at rest it is on whole pixels, and so is one that slides, which moves
/// by whole pixels (ADR-0425 §3).
///
/// Red-check: keep the grid under a moving matrix that scales, in `Ctm::concat`, and the image that
/// grows has whole pixels alone.
/// ```diff
/// src/record/ctm.rs
///                 } else {
///                     self.draw *= *matrix;
/// -                    self.grid = Grid::Off;
/// ```
#[test]
fn an_image_that_grows_has_smooth_sides_and_one_that_slides_whole_pixels() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let shown = |layer: fn(Matrix4) -> TransformLayer, map: Map| {
        let mut under = Canvas::new();
        let surface = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
        under.draw_rect(surface, &Paint::fill(Color::BLACK));
        let mut canvas = Canvas::new();
        canvas.draw_image(solid(8, Color::WHITE), PICTURE, None);
        let mut builder = SceneBuilder::new();
        builder.add_picture(under.finish());
        builder.push_transform(layer(matrix(map)));
        builder.add_picture(canvas.finish());
        builder.pop();
        let bytes = renderer
            .render_scene(&builder.build(), (SIDE, SIDE))
            .expect("the scene renders");
        bytes.as_chunks::<4>().0.to_vec()
    };
    let is_whole = |pixels: &[[u8; 4]]| pixels.iter().all(|pixel| [0, 255].contains(&pixel[0]));
    let grown = [[1.13, 0.0, 32.3], [0.0, 1.13, 31.6]];
    let slid = [[1.0, 0.0, 32.3], [0.0, 1.0, 31.6]];
    let grows = shown(TransformLayer::moving, grown);
    assert_eq!(miscovered("grows", grown, PICTURE, &grows), None);
    assert!(is_whole(&shown(TransformLayer::at_rest, grown)), "at rest");
    assert!(is_whole(&shown(TransformLayer::moving, slid)), "slides");
}

/// The two sides of a sharp corner go on past it, and pixels far beyond the corner are near both:
/// they are not drawn, since the damage of the picture does not hold them.
///
/// Red-check: leave `in_box` out of `coveredBySides`, and the image reaches three pixels past its box.
/// ```diff
/// src/shaders/texture_instanced.wgsl
/// -    return select(0.0, along.x * along.y, in_box);
/// +    return along.x * along.y;
/// ```
#[test]
fn a_sharp_corner_ends_where_the_damage_of_its_picture_does() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let square = Rect::from_ltrb(-2.4, -2.4, 2.4, 2.4);
    for (stretch, middle) in [
        (8.0, [32.3, 31.6]),
        (6.0, [31.9, 32.5]),
        (8.0, [31.5, 32.0]),
    ] {
        let map = [
            [stretch * half, -stretch * half, middle[0]],
            [half, half, middle[1]],
        ];
        let pixels = render(&renderer, Color::BLACK, map, |canvas| {
            canvas.draw_image(solid(8, Color::WHITE), square, None);
        });
        // The box of the picture, rounded outward, and a pixel: `DamageRect::try_covering`.
        let [wide, high] = [2.0 * 2.4 * half * stretch, 2.0 * 2.4 * half];
        let across = (middle[0] - wide).floor() - 1.0..(middle[0] + wide).ceil() + 1.0;
        let down = (middle[1] - high).floor() - 1.0..(middle[1] + high).ceil() + 1.0;
        let mut drawn = 0;
        for (at, pixel) in pixels.iter().enumerate() {
            let (x, y) = (at as u32 % SIDE, at as u32 / SIDE);
            if pixel[0] > 0 {
                drawn += 1;
                assert!(
                    across.contains(&f64::from(x)) && down.contains(&f64::from(y)),
                    "{} at {x}, {y}, past {across:?} and {down:?}",
                    pixel[0]
                );
            }
        }
        assert!(drawn > 60, "{drawn} pixels are drawn");
    }
}
