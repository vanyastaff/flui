//! GPU readback of the blurred shadow of a path no analytic instance fits
//! (`DrawItem::PathShadow`, ADR-0428), against a Gaussian convolution of its
//! silhouette computed here.

use flui_foundation::geometry::{Point, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlurStyle, MaskFilter, Paint, Path},
    styling::Color,
};

const SIDE: u32 = 96;
const ELEVATION: f64 = 4.0;
/// The fraction of the colour's alpha a shadow is drawn in.
const SHADOW_ALPHA: f64 = 0.32;
/// Levels of 255 a pixel may differ from the reference: the first blur pass
/// and the tile each round to 8 bits, and the composite rounds once more.
const TOLERANCE: i32 = 3;

/// A ten-point star, concave at every inner vertex, centred off the pixel
/// grid so no edge passes through a pixel centre.
fn star() -> Vec<(f64, f64)> {
    let (cx, cy) = (48.3, 45.7);
    (0..10)
        .map(|index| {
            let radius = if index % 2 == 0 { 22.0 } else { 9.0 };
            let angle = std::f64::consts::PI * f64::from(index) / 5.0 - std::f64::consts::FRAC_PI_2;
            (cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .collect()
}

fn polygon_path(points: &[(f64, f64)]) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(points[0].0, points[0].1));
    for &(x, y) in &points[1..] {
        path.line_to(Point::new(x, y));
    }
    path.close();
    path
}

/// Even-odd point in polygon; the star does not cross itself, so every fill
/// rule agrees.
fn contains(points: &[(f64, f64)], x: f64, y: f64) -> bool {
    let mut inside = false;
    let mut previous = points[points.len() - 1];
    for &current in points {
        if (current.1 > y) != (previous.1 > y)
            && x < (previous.0 - current.0) * (y - current.1) / (previous.1 - current.1) + current.0
        {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

/// The red channel of a black shadow of `points` over white: the silhouette
/// sampled at pixel centres, convolved with a normalized Gaussian of
/// `sigma = ELEVATION` out to three sigma on each axis, moved half an
/// elevation down.
fn reference(points: &[(f64, f64)]) -> Vec<f64> {
    let side = SIDE as usize;
    let sigma = ELEVATION;
    let radius = (3.0 * sigma).ceil() as i64;
    let weights: Vec<f64> = (-radius..=radius)
        .map(|tap| (-((tap * tap) as f64) / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f64 = weights.iter().sum();
    let mask: Vec<f64> = (0..side * side)
        .map(|index| {
            let (x, y) = ((index % side) as f64 + 0.5, (index / side) as f64 + 0.5);
            f64::from(u8::from(contains(points, x, y)))
        })
        .collect();
    let blur = |source: &[f64], step: (i64, i64)| -> Vec<f64> {
        (0..side * side)
            .map(|index| {
                let (x, y) = ((index % side) as i64, (index / side) as i64);
                (-radius..=radius)
                    .zip(&weights)
                    .map(|(tap, weight)| {
                        let (sx, sy) = (x + tap * step.0, y + tap * step.1);
                        if (0..i64::from(SIDE)).contains(&sx) && (0..i64::from(SIDE)).contains(&sy)
                        {
                            weight * source[sy as usize * side + sx as usize]
                        } else {
                            0.0
                        }
                    })
                    .sum::<f64>()
                    / total
            })
            .collect()
    };
    let coverage = blur(&blur(&mask, (1, 0)), (0, 1));
    let shift = (ELEVATION * 0.5) as usize;
    (0..side * side)
        .map(|index| {
            let (x, y) = (index % side, index / side);
            let covered = if y >= shift {
                coverage[(y - shift) * side + x]
            } else {
                0.0
            };
            255.0 * (1.0 - SHADOW_ALPHA * covered)
        })
        .collect()
}

fn render(path: &Path) -> Vec<u8> {
    let renderer = crate::tests::support::renderer_or_skip().expect("checked by the caller");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(Color::WHITE),
    );
    canvas.draw_shadow(path, Color::BLACK, ELEVATION);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("render the shadow")
}

fn red(pixels: &[u8], x: usize, y: usize) -> i32 {
    i32::from(pixels[(y * SIDE as usize + x) * 4])
}

/// A non-convex path's shadow is its silhouette blurred by an isotropic
/// Gaussian: every pixel, in each quadrant around the star, is within
/// [`TOLERANCE`] of the convolution computed here, and the penumbra reaches
/// up and left of the star as far as down and right.
///
/// Red-check: cast the shadow with no offset in `DrawBatcher::draw_shadow`,
/// and the pixels miss the convolution moved half an elevation down.
/// ```diff
/// src/record/batches/shadows.rs
/// -                offset: elevation_offset(blur),
/// +                offset: [0.0, 0.0],
/// ```
#[test]
fn a_star_shadow_matches_a_gaussian_convolution_in_every_quadrant() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let points = star();
    let pixels = render(&polygon_path(&points));
    let expected = reference(&points);
    let side = SIDE as usize;

    let mut worst = [(0_i32, 0_usize, 0_usize); 4];
    let mut penumbra = [0_usize; 4];
    let (cx, cy) = (48, 47);
    for y in 0..side {
        for x in 0..side {
            let quadrant = usize::from(x >= cx) + 2 * usize::from(y >= cy);
            let want = expected[y * side + x];
            let error = (red(&pixels, x, y) - want.round() as i32).abs();
            if error > worst[quadrant].0 {
                worst[quadrant] = (error, x, y);
            }
            if !contains(&points, x as f64 + 0.5, y as f64 + 0.5 - 2.0) && want < 250.0 {
                penumbra[quadrant] += 1;
            }
        }
    }
    for (quadrant, (error, x, y)) in worst.into_iter().enumerate() {
        assert!(
            error <= TOLERANCE,
            "quadrant {quadrant}: pixel ({x}, {y}) is {} where the convolution gives {:.1}",
            red(&pixels, x, y),
            expected[y * side + x]
        );
    }
    assert!(
        penumbra.iter().all(|count| *count > 100),
        "each quadrant holds a penumbra outside the silhouette: {penumbra:?}"
    );
}

/// The blurred path and the analytic instance draw one shadow: a rectangle
/// spelled as four lines, which no analytic instance takes, matches
/// `Path::rectangle` of the same rectangle within [`TOLERANCE`] at every
/// pixel, its corners included, since both are the separable convolution
/// (ADR-0479, ADR-0428).
///
/// Red-check: double the path shadow's sigma in `DrawBatcher::draw_shadow`,
/// and the two differ.
/// ```diff
/// src/record/batches/shadows.rs
/// -        let Some(blur) = state.carried_blur(f64::from(elevation)) else {
/// +        let Some(blur) = state.carried_blur(2.0 * f64::from(elevation)) else {
///              return;
/// ```
///
/// Red-check: cast it with no offset there, and they differ.
/// ```diff
/// src/record/batches/shadows.rs
/// -                offset: elevation_offset(blur),
/// +                offset: [0.0, 0.0],
/// ```
///
/// Red-check: cast it in half of the colour's alpha there, and they differ.
/// ```diff
/// src/record/batches/shadows.rs
/// -            .with_opacity(f64::from(color.opacity()) * 0.32)
/// +            .with_opacity(f64::from(color.opacity()) * 0.5)
/// ```
///
/// Red-check: blur the analytic rectangle by its nearer side alone, and they
/// part at its corners.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -    return 0.25 * along_x * along_y;
/// +    return 0.5 * min(along_x, along_y);
/// ```
#[test]
fn a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let rect = Rect::from_xywh(28.0, 30.0, 40.0, 30.0);
    let lines = polygon_path(&[
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.right(), rect.bottom()),
        (rect.left(), rect.bottom()),
    ]);
    assert!(lines.rect_hint().is_none(), "precondition: no analytic fit");
    let blurred = render(&lines);
    let analytic = render(&Path::rectangle(rect));
    let side = SIDE as usize;
    let mut differing = Vec::new();
    for y in 0..side {
        for x in 0..side {
            let error = (red(&blurred, x, y) - red(&analytic, x, y)).abs();
            if error > TOLERANCE {
                differing.push((x, y, red(&blurred, x, y), red(&analytic, x, y)));
            }
        }
    }
    assert!(
        differing.is_empty(),
        "(x, y, blurred, analytic) beyond tolerance: {:?}",
        &differing[..differing.len().min(12)]
    );
    assert!(
        red(&blurred, 48, 64) < 250,
        "precondition: the shadow is visible below the rectangle"
    );
}

/// Levels of 255 a pixel of [`blurred`] may differ from the exact coverage: the mask, the
/// first blur and the tile round to 8 bits each, and the reference counts 256 samples a pixel.
const CLOSE: f64 = 4.0;
/// The levels a turn adds: the box a pixel is given lies along the axes of the path, which is up to
/// 6% of the pixel off (ADR-0512 §4).
const TURNED: f64 = 0.06 * 255.0;

/// The red channel of the closed polygon `points`, moved from the middle of [`star`] to the origin and
/// drawn there by `place` through a blur of the `filter`'s style and its sigma on the device, white on
/// black.
fn blurred(
    points: &[(f64, f64)],
    place: Place,
    filter: (BlurStyle, f64),
    anti_alias: bool,
) -> Vec<u8> {
    let (style, sigma) = filter;
    let renderer = crate::tests::support::renderer_or_skip().expect("checked by the caller");
    let mut canvas = Canvas::new();
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    canvas.draw_rect(whole, &Paint::fill(Color::BLACK));
    canvas.translate(48.3, 45.7);
    canvas.rotate(place.turn);
    canvas.scale(place.scale.0, place.scale.1);
    let blur = MaskFilter::blur(style, sigma / place.scale.1).expect("a blur");
    let paint = Paint::fill(Color::WHITE)
        .with_mask_filter(blur)
        .with_anti_alias(anti_alias);
    let centred: Vec<_> = points.iter().map(|(x, y)| (x - 48.3, y - 45.7)).collect();
    canvas.draw_path(&polygon_path(&centred), &paint);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("render the blurred star")
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[0])
        .collect()
}

/// A turn and the scale before it, whose sides are as long as each other.
#[derive(Clone, Copy, Debug)]
struct Place {
    turn: f64,
    scale: (f64, f64),
}

/// The levels of [`blurred`]: the share of each pixel `points` cover, at 16 by 16 samples,
/// blurred by a normalized Gaussian of `sigma` out to three sigma.
fn blurred_coverage(points: &[(f64, f64)], place: Place, sigma: f64) -> Vec<f64> {
    let (sin, cos) = place.turn.sin_cos();
    let corners: Vec<_> = points
        .iter()
        .map(|(x, y)| {
            let (x, y) = ((x - 48.3) * place.scale.0, (y - 45.7) * place.scale.1);
            (48.3 + x * cos - y * sin, 45.7 + x * sin + y * cos)
        })
        .collect();
    let side = SIDE as usize;
    let mask: Vec<f64> = (0..side * side)
        .map(|at| {
            let (x, y) = ((at % side) as f64, (at / side) as f64);
            let inside = (0..256).filter(|sample| {
                let [across, down] =
                    [sample % 16, sample / 16].map(|n| (f64::from(n) + 0.5) / 16.0);
                contains(&corners, x + across, y + down)
            });
            inside.count() as f64 / 256.0
        })
        .collect();
    let radius = (3.0 * sigma).ceil() as i64;
    let weight = |tap: i64| (-((tap * tap) as f64) / (2.0 * sigma * sigma)).exp();
    let total: f64 = (-radius..=radius).map(weight).sum();
    let spread = |source: &[f64], step: usize| -> Vec<f64> {
        (0..source.len())
            .map(|at| {
                let taps = -radius..=radius;
                let read = |tap: i64| at.checked_add_signed((tap * step as i64) as isize);
                taps.filter_map(|tap| Some(weight(tap) * source.get(read(tap)?)?))
                    .sum::<f64>()
                    / total
            })
            .collect()
    };
    let covered = spread(&spread(&mask, 1), side);
    covered.into_iter().map(|share| 255.0 * share).collect()
}

/// The largest difference between `drawn` and `expected`.
fn furthest(drawn: &[u8], expected: &[f64]) -> f64 {
    assert_eq!(drawn.len(), expected.len());
    let apart = drawn.iter().zip(expected);
    apart
        .map(|(drawn, expected)| (f64::from(*drawn) - expected).abs())
        .fold(0.0, f64::max)
}

/// A path under a blur narrower than a pixel is the exact coverage of its silhouette, blurred:
/// its edges do not show the pixel grid, upright, turned, scaled and mirrored.
///
/// Red-check: refuse every path in `DrawBatcher::tiled_silhouette`, and the
/// mask of triangles, whose texel is all or nothing, is over fifty levels off.
/// ```diff
/// src/record/batches/shadows.rs
/// -            .tiles(path, paint, scale, state.max_scale())?;
/// +            .tiles(path, paint, scale, state.max_scale()).filter(|_| false)?;
/// ```
#[test]
fn a_narrow_blur_of_a_path_softens_its_exact_coverage() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let places = [
        (0.0, (1.0, 1.0)),
        (0.4, (1.0, 1.0)),
        (-1.1, (1.7, 1.7)),
        (0.3, (-0.6, 0.6)),
    ];
    for (turn, scale) in places {
        let place = Place { turn, scale };
        for sigma in [0.3, 0.7, 2.0] {
            let drawn = blurred(&star(), place, (BlurStyle::Normal, sigma), true);
            let expected = blurred_coverage(&star(), place, sigma);
            let off = furthest(&drawn, &expected);
            let bound = if turn == 0.0 { CLOSE } else { CLOSE + TURNED };
            assert!(
                off <= bound,
                "{place:?} at sigma {sigma}: {off:.1} levels off"
            );
            assert!(
                expected.iter().any(|level| *level > 200.0),
                "{place:?} shows"
            );
        }
    }
}

/// The styles that mix the blur with the silhouette mix it with the exact coverage: an edge they
/// keep sharp does not show the pixel grid either.
///
/// Red-check: refuse every path in `DrawBatcher::tiled_silhouette`, and the
/// solid style is over a hundred levels off.
/// ```diff
/// src/record/batches/shadows.rs
/// -            .tiles(path, paint, scale, state.max_scale())?;
/// +            .tiles(path, paint, scale, state.max_scale()).filter(|_| false)?;
/// ```
#[test]
fn a_blur_style_mixes_with_the_exact_coverage() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let place = Place {
        turn: 0.0,
        scale: (1.0, 1.0),
    };
    let sigma = 0.7;
    /// The level of a pixel, from its sharp and its blurred coverage.
    type Mix = fn(f64, f64) -> f64;
    // A blur this narrow leaves the coverage itself.
    let sharp = blurred_coverage(&star(), place, 0.01);
    let soft = blurred_coverage(&star(), place, sigma);
    let styles = [
        (
            BlurStyle::Solid,
            (|sharp, soft| sharp + soft * (1.0 - sharp)) as Mix,
        ),
        (BlurStyle::Outer, |sharp, soft| soft * (1.0 - sharp)),
        (BlurStyle::Inner, |sharp, soft| soft * sharp),
    ];
    for (style, mix) in styles {
        let drawn = blurred(&star(), place, (style, sigma), true);
        let expected: Vec<_> = sharp
            .iter()
            .zip(&soft)
            .map(|(sharp, soft)| 255.0 * mix(sharp / 255.0, soft / 255.0))
            .collect();
        let off = furthest(&drawn, &expected);
        assert!(off <= CLOSE, "{style:?}: {off:.1} levels off");
        assert!(
            expected.iter().any(|level| *level > 60.0),
            "{style:?} shows"
        );
    }
}

/// A paint without anti-aliasing keeps the mask of whole pixels: under a blur too narrow to reach
/// a neighbour each pixel is the star or is not.
///
/// Red-check: leave the tiles of a paint without anti-aliasing smooth in
/// `PathCache::tiles`.
/// ```diff
/// src/record/path_cache.rs
/// -                        tiles.harden();
/// ```
#[test]
fn a_blurred_path_without_anti_aliasing_is_cut_from_whole_pixels() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let place = Place {
        turn: 0.4,
        scale: (1.0, 1.0),
    };
    let between = |anti_alias| {
        let drawn = blurred(&star(), place, (BlurStyle::Normal, 0.1), anti_alias);
        assert!(drawn.contains(&255), "the star is drawn");
        drawn
            .iter()
            .filter(|level| !matches!(level, 0 | 255))
            .count()
    };
    assert_eq!(between(false), 0);
    assert!(between(true) > 60, "its smooth self has an edge");
}

/// A blur wide enough to make the texel of its mask two pixels wide has tiles cut for that texel:
/// a box whose sides split texels keeps its width.
///
/// Red-check: cut the tiles for a device pixel in
/// `DrawBatcher::tiled_silhouette`, and the middle of the box is ten levels
/// too bright.
/// ```diff
/// src/record/batches/shadows.rs
/// -        let texel = ShadowTile::texel_of(blur);
/// +        let texel = [1.0_f64; 2];
/// ```
#[test]
fn a_mask_of_wide_texels_holds_the_share_of_each_the_path_covers() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let upright = Place {
        turn: 0.0,
        scale: (1.0, 1.0),
    };
    // The mask starts at an even pixel, 26 left of the target.
    let corners = [(40.5, 20.5), (55.5, 20.5), (55.5, 75.5), (40.5, 75.5)];
    let sigma = 8.2;
    let drawn = blurred(&corners, upright, (BlurStyle::Normal, sigma), true);
    let off = furthest(&drawn, &blurred_coverage(&corners, upright, sigma));
    assert!(off <= CLOSE, "{off:.1} levels off");
}
