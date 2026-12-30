//! A gradient shows the colour its ramp has at each place: between two stops blended as the ramp
//! says, in each colour space, with its alpha premultiplied and straight, whatever it fills; on
//! the right side of a hard edge; and inside sRGB where its colours are.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_layer::{Layer, LayerTree, OffsetLayer, PictureLayer, SceneBuilder, ShaderMaskLayer};
use flui_painting::paint::{
    BlendMode, BlurStyle, MaskFilter, Paint, Path, Shader, VertexBlendMode, VertexMode,
};
use flui_painting::styling::{Color, ColorRamp, GradientAlpha, GradientColorSpace, LinearGradient};
use flui_painting::typography::{FontWeight, TextSpan, TextStyle};
use flui_painting::{Canvas, FontCollection, TextContext, TextPainter, VertexMesh};

use crate::headless::HeadlessRenderer;
use crate::record::{
    budget::RecordingBudget,
    ramps::{Ramps, StopEncoding},
};

const SIDE: u32 = 128;
/// The gradient runs across this much of the surface, from its left edge.
const ACROSS: f64 = 128.0;
/// The row each fill is read along.
const ROW: u32 = 64;
/// How far a channel may be off: the dither moves it by up to one step, and it is rounded twice.
const DITHER: u8 = 3;

/// A solid red to a green that barely shows: the two weigh apart in every way there is to blend, and
/// a ramp between them has points in each of those (ADR-0525).
fn ramp(space: GradientColorSpace, alpha: GradientAlpha) -> ColorRamp {
    ColorRamp::from([Color::rgba(224, 32, 0, 255), Color::rgba(128, 255, 192, 48)])
        .in_color_space(space)
        .in_alpha(alpha)
}

/// `ramp` with one stop more, which changes no colour and stands where no even steps meet it, so
/// it is read by its stops and not by points (ADR-0525).
fn by_its_stops(ramp: &ColorRamp) -> ColorRamp {
    let at = 0.300_123_456;
    let [first, last] = [0, 1].map(|stop| ramp.stops()[stop]);
    let color = ramp.color_at(at);
    ColorRamp::from([(first.at, first.color), (at, color), (last.at, last.color)])
        .in_color_space(ramp.color_space())
        .in_alpha(ramp.alpha())
}

/// `color` over white, its channels as they are.
fn over_white(color: Color) -> [f32; 3] {
    let [red, green, blue, alpha] = color.to_rgba_f32_array();
    [red, green, blue].map(|channel| channel * alpha + (1.0 - alpha))
}

/// `ramp` at the centre of the pixel `x`, over white, in bytes.
fn expected(ramp: &ColorRamp, x: u32) -> [u8; 4] {
    in_bytes(ramp.color_at((f64::from(x) + 0.5) / ACROSS))
}

fn in_bytes(color: Color) -> [u8; 4] {
    let [red, green, blue] =
        over_white(color).map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
    [red, green, blue, 255]
}

fn near(shown: [u8; 4], expected: [u8; 4]) -> bool {
    (shown.iter().zip(expected)).all(|(shown, expected)| shown.abs_diff(expected) <= DITHER)
}

/// The row [`ROW`] of a white surface with `layer` on it.
fn shown(renderer: &HeadlessRenderer, layer: Layer) -> Vec<[u8; 4]> {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    tree.push_child(tree.root(), layer);
    let bytes = renderer
        .render_layer_tree(&tree, (SIDE, SIDE))
        .expect("the frame renders");
    let row = (ROW * SIDE) as usize;
    bytes.as_chunks::<4>().0[row..row + SIDE as usize].to_vec()
}

fn picture(paint: impl FnOnce(&mut Canvas)) -> Layer {
    let mut canvas = Canvas::new();
    paint(&mut canvas);
    Layer::from(PictureLayer::new(canvas.finish()))
}

fn across(ramp: &ColorRamp) -> Shader {
    Shader::simple_linear(Offset::ZERO, Offset::new(ACROSS, 0.0), ramp.clone())
}

fn filled(ramp: &ColorRamp) -> Paint {
    Paint::fill(Color::WHITE).with_shader(across(ramp))
}

/// A box in `paint`, whose fragment is the gradient's own pipeline.
fn boxed(paint: &Paint) -> Layer {
    picture(|canvas| canvas.draw_rect(Rect::from_xywh(0.0, 32.0, ACROSS, 64.0), paint))
}

/// A shape drawn from its triangles.
fn meshed(ramp: &ColorRamp) -> Layer {
    let hexagon = [
        (0.0, 64.0),
        (32.0, 20.0),
        (96.0, 20.0),
        (128.0, 64.0),
        (96.0, 108.0),
        (32.0, 108.0),
    ];
    let path = Path::polygon(&hexagon.map(|(x, y)| Point::new(x, y)));
    picture(|canvas| canvas.draw_path(&path, &filled(ramp)))
}

/// A line as wide as the box is high.
fn stroked(ramp: &ColorRamp) -> Layer {
    let paint = Paint::stroke(Color::WHITE, 64.0).with_shader(across(ramp));
    let (from, to) = (Point::new(-8.0, 64.0), Point::new(ACROSS + 8.0, 64.0));
    picture(|canvas| canvas.draw_line(from, to, &paint))
}

/// A box with a blurred edge, which lies outside the surface.
fn blurred(ramp: &ColorRamp) -> Layer {
    let blur = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("a finite positive sigma");
    let paint = filled(ramp).with_mask_filter(blur);
    let around = Rect::from_xywh(0.0, 0.0, ACROSS, ACROSS).inflate(32.0, 32.0);
    picture(|canvas| canvas.draw_rect(around, &paint))
}

/// A mask that stands in for what it is over.
fn masked(ramp: &ColorRamp) -> Layer {
    let bounds = Rect::from_xywh(0.0, 32.0, ACROSS, 64.0);
    Layer::from(ShaderMaskLayer::new(across(ramp), BlendMode::Src, bounds))
}

/// Letters as wide together as the ramp is long, in `style`.
fn letters(style: TextStyle) -> TextPainter {
    let style = style
        .with_font_size(72.0)
        .with_font_weight(FontWeight::W900);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled("HH", style))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&FontCollection::new()), 0.0, 400.0)
        .expect("a valid fixture lays out");
    painter
}

#[test]
fn a_gradient_blends_as_its_ramp_says() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The letters lie where the whole surface is the ramp: their box is stretched over it.
    let black = letters(TextStyle::new());
    let stretch = |canvas: &mut Canvas| canvas.scale(ACROSS / black.size().width, 1.0);
    let ink = shown(
        &renderer,
        picture(|canvas| {
            stretch(canvas);
            black.paint(canvas, Offset::ZERO);
        }),
    );

    let spaces = [
        GradientColorSpace::Oklab,
        GradientColorSpace::LinearSrgb,
        GradientColorSpace::Srgb,
    ];
    let alphas = [GradientAlpha::Premultiplied, GradientAlpha::Straight];
    let ramps = spaces.map(|space| alphas.map(|alpha| ramp(space, alpha)));
    let ramps = ramps.as_flattened();
    for (at, one) in ramps.iter().enumerate() {
        for other in &ramps[at + 1..] {
            let apart = (0..SIDE).filter(|x| !near(expected(one, *x), expected(other, *x)));
            assert!(
                apart.count() > 32,
                "{:?} {:?} and {:?} {:?} look alike: the test tells them apart by nothing",
                one.color_space(),
                one.alpha(),
                other.color_space(),
                other.alpha()
            );
        }
    }

    let by_stops: Vec<ColorRamp> = ramps.iter().map(by_its_stops).collect();
    // The smallest of the fills below, the box, covers so many pixels.
    let pixels = ACROSS * 64.0;
    let has_points = |ramp: &ColorRamp| {
        let budget = RecordingBudget::default_frame();
        let packed = Ramps::default().pack(&across(ramp), 1.0, pixels, &budget);
        packed.is_some_and(|packed| packed.encoding() == StopEncoding::EVEN)
    };
    assert!(ramps.iter().all(has_points) && !by_stops.iter().any(has_points));
    for ramp in ramps.iter().chain(&by_stops) {
        let text =
            letters(TextStyle::new().with_gradient(LinearGradient::horizontal(ramp.clone())));
        let lettered = picture(|canvas| {
            stretch(canvas);
            text.paint(canvas, Offset::ZERO);
        });
        // Darkened by the ramp, white shows what it would under it, by a pass that reads the
        // surface.
        let darkened = boxed(&filled(ramp).with_blend_mode(BlendMode::Darken));
        let fills = [
            ("box", boxed(&filled(ramp)), None),
            ("shape", meshed(ramp), None),
            ("line", stroked(ramp), None),
            ("blurred box", blurred(ramp), None),
            ("darkened box", darkened, None),
            ("mask", masked(ramp), None),
            ("text", lettered, Some(&ink)),
        ];
        for (fill, layer, ink) in fills {
            let row = shown(&renderer, layer);
            let mut read = 0;
            // The first and the last pixel hold an edge of the fill.
            for x in 1..SIDE - 1 {
                let at = x as usize;
                if ink.is_some_and(|ink| ink[at] != [0, 0, 0, 255]) {
                    continue;
                }
                read += 1;
                let expected = expected(ramp, x);
                assert!(
                    near(row[at], expected),
                    "{:?} {:?}, {fill}: {:?} at {x}, the ramp is {expected:?}",
                    ramp.color_space(),
                    ramp.alpha(),
                    row[at]
                );
            }
            assert!(read > 40, "{fill}: {read} pixels are covered whole");
        }
    }
}

/// Two colours at one place are a hard edge wherever it stands: past a gradient's end the last
/// colour shows and before its start the first, though another stands at the same place, and
/// between them each colour is on its own side. At the place itself, where a line of no length
/// stands whole, the last one shows.
#[test]
fn a_gradient_shows_both_colors_of_a_hard_edge() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (red, green, blue, white) = (Color::RED, Color::GREEN, Color::BLUE, Color::WHITE);
    let ramps = [
        ColorRamp::from([(1.0, red), (1.0, blue)]),
        ColorRamp::from([(0.0, red), (0.0, blue)]),
        ColorRamp::from([(0.0, red), (1.0, green), (1.0, blue)]),
        ColorRamp::from([(0.0, blue), (0.0, red), (1.0, green), (1.0, white)]),
        ColorRamp::from([(0.0, red), (0.5, blue), (0.5, green), (1.0, red)]),
        ColorRamp::from([
            (0.125, red),
            (0.25, blue),
            (0.25, green),
            (0.25, white),
            (0.5, red),
            (0.75, green),
            (0.75, red),
            (0.875, blue),
            (0.875, white),
        ]),
    ];
    // The gradient runs across the middle half, no pixel's centre on a stop, or nowhere, every
    // pixel at its start.
    let start = 32.0;
    for (length, ramp) in [64.0, 0.0]
        .into_iter()
        .flat_map(|length| ramps.iter().map(move |ramp| (length, ramp)))
    {
        let line = (Offset::new(start, 0.0), Offset::new(start + length, 0.0));
        let paint = Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
            line.0,
            line.1,
            ramp.clone(),
        ));
        let row = shown(&renderer, boxed(&paint));
        for x in 1..SIDE - 1 {
            let place = if length > 0.0 {
                (f64::from(x) + 0.5 - start) / length
            } else {
                0.0
            };
            let expected = in_bytes(ramp.color_at(place));
            let shown = row[x as usize];
            assert!(
                near(shown, expected),
                "{shown:?} at {x} of a line of {length}, the ramp is {expected:?}: {:?}",
                ramp.stops()
            );
        }
    }
}

/// A gradient of two sRGB colours stays in sRGB on a target that could show more, and is as bright
/// under its alpha as its ramp says: Oklab's middle of blue and green has less than no red, and
/// that of red and white more than all of it. One of a wider colour keeps its range, on a vertex mesh
/// as in a box.
///
/// Red-check: hold every channel to the alpha in `include/vertex_blend.wgsl`.
/// ```diff
/// src/shaders/include/vertex_blend.wgsl
/// -    return vec4<f32>(clamp(sum.rgb, least, most), alpha);
/// +    return vec4<f32>(clamp(sum.rgb, vec3<f32>(0.0), vec3<f32>(alpha)), alpha);
/// ```
#[test]
fn a_gradient_leaves_srgb_no_further_than_its_colors() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let wide = Color::display_p3(0.0, 1.0, 0.0, 1.0);
    let half = |color: Color| color.with_alpha(128);
    let pairs = [
        [Color::BLUE, Color::GREEN],
        [half(Color::RED), half(Color::WHITE)],
        [Color::BLUE, wide],
    ];
    for pair in pairs {
        let kinds = [GradientAlpha::Premultiplied, GradientAlpha::Straight];
        for (alpha, meshed) in kinds
            .into_iter()
            .flat_map(|alpha| [(alpha, false), (alpha, true)])
        {
            let ramp = ColorRamp::from(pair).in_alpha(alpha);
            let mut canvas = Canvas::new();
            let surface = Rect::from_xywh(0.0, 0.0, ACROSS, 8.0);
            canvas.draw_rect(surface, &Paint::fill(Color::WHITE));
            if meshed {
                let mesh = VertexMesh::new(
                    VertexMode::TriangleFan,
                    [(0.0, 0.0), (ACROSS, 0.0), (ACROSS, 8.0), (0.0, 8.0)]
                        .map(Point::from)
                        .to_vec(),
                    None,
                    None,
                    vec![0, 1, 2, 3],
                );
                canvas.draw_vertices(mesh, VertexBlendMode::Modulate, &filled(&ramp));
            } else {
                canvas.draw_rect(surface, &filled(&ramp));
            }
            let mut scene = SceneBuilder::new();
            scene.add_picture(canvas.finish());
            let pixels = renderer
                .render_scene_rgba16f(&scene.build(), (SIDE, 8))
                .expect("the frame renders");
            for (x, pixel) in (0..SIDE).zip(&pixels) {
                let expected = over_white(ramp.color_at((f64::from(x) + 0.5) / ACROSS));
                assert!(
                    (pixel.iter().zip(expected)).all(|(shown, expected)| {
                        // The dither, 0.4 of a step, and the rounding of a half float.
                        (shown - expected).abs() < 0.004
                    }),
                    "{pair:?}, {alpha:?}, a mesh {meshed}: {pixel:?} at {x}, the ramp is {expected:?}"
                );
            }
        }
    }
}
