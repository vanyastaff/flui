//! A pane of glass shows the page behind it bent by its rim, and lit: read against a model in `f64`
//! that follows the edge of the pane and takes the mean of the stretch each pixel shows. It shows the
//! same drawn in the pass of what lies on it and in one of its own.

use std::array::from_fn;

use flui_foundation::geometry::{Corners, Matrix4, Point, RRect, Radius, Rect};
use flui_layer::{
    BackdropFilterLayer, BackdropGroupKey, ClipRRectLayer, Layer, LayerTree, OffsetLayer,
    PictureLayer, TransformLayer,
};
use flui_painting::Canvas;
use flui_painting::paint::{
    BlendMode, Clip, CornerCurve, FilterLength, FilterQuality, GlassLens, Image, ImageFilter,
    ImagePixels, Paint, RimLight, UnitAmount,
};
use flui_painting::styling::Color;

use crate::headless::HeadlessRenderer;

const PAGE: (u32, u32) = (160, 120);
const BOX: Rect<f64> = Rect {
    min: Point::new(20.0, 16.0),
    max: Point::new(140.0, 100.0),
};

/// The page at the middle of a pixel: waves whose lengths no two pixels of a bend share.
fn waves(x: f64, y: f64) -> [f64; 4] {
    let wave = |at: f64| 0.5 + 0.5 * at.sin();
    [
        255.0 * wave(x * 0.21 + y * 0.05),
        255.0 * wave(y * 0.24 - x * 0.03),
        255.0 * wave((x + y) * 0.13),
        255.0,
    ]
}

fn page() -> Layer {
    let texels = (0..PAGE.1)
        .flat_map(|y| (0..PAGE.0).map(move |x| (f64::from(x) + 0.5, f64::from(y) + 0.5)))
        .flat_map(|(x, y)| waves(x, y).map(|channel| channel.round() as u8))
        .collect::<Vec<_>>();
    let image = Image::try_from_pixels(PAGE.0, PAGE.1, texels, ImagePixels::Rgba8)
        .expect("a page of pixels");
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(PAGE.0), f64::from(PAGE.1));
    let paint = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::None);
    let mut canvas = Canvas::new();
    canvas.draw_image(image, whole, Some(&paint));
    Layer::from(PictureLayer::new(canvas.finish()))
}

fn mark() -> Layer {
    let mut canvas = Canvas::new();
    let rect = Rect::from_xywh(150.0, 110.0, 4.0, 4.0);
    canvas.draw_rect(rect, &Paint::fill(Color::RED));
    Layer::from(PictureLayer::new(canvas.finish()))
}

fn pane(lens: Option<GlassLens>) -> BackdropFilterLayer {
    let clear = ImageFilter::blur(FilterLength::ZERO);
    BackdropFilterLayer::new(clear, BlendMode::SrcOver, BOX).with_lens(lens)
}

fn render(renderer: &HeadlessRenderer, tree: &LayerTree) -> Vec<[u8; 4]> {
    let bytes = renderer
        .render_layer_tree(tree, PAGE)
        .expect("the page draws");
    bytes.as_chunks::<4>().0.to_vec()
}

/// The page under `above`, each in the one before it, and a mark over them.
fn shown(renderer: &HeadlessRenderer, above: impl IntoIterator<Item = Layer>) -> Vec<[u8; 4]> {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    tree.push_child(tree.root(), page());
    let mut at = tree.root();
    for layer in above {
        at = tree.push_child(at, layer);
    }
    tree.push_child(tree.root(), mark());
    render(renderer, &tree)
}

fn furthest(a: &[[u8; 4]], b: &[[u8; 4]]) -> u8 {
    std::iter::zip(a, b)
        .flat_map(|(a, b)| from_fn::<u8, 4, _>(|n| a[n].abs_diff(b[n])))
        .fold(0, u8::max)
}

/// A lens in `f64` over `over`, all in pixels of the page.
struct Model {
    over: Rect<f64>,
    /// Along x and along y, from the top left clockwise.
    radii: [[f64; 2]; 4],
    power: i32,
    bevel: f64,
    depth: f64,
    dispersion: f64,
}

impl Model {
    /// How far inside the edge `at` lies and the way out of the pane there.
    fn rim(&self, at: Point<f64>) -> (f64, [f64; 2]) {
        let half = [0.5 * self.over.width(), 0.5 * self.over.height()];
        let centre = self.over.center();
        let from_middle = [at.x - centre.x, at.y - centre.y];
        let radii = match (from_middle[0] > 0.0, from_middle[1] > 0.0) {
            (false, false) => self.radii[0],
            (true, false) => self.radii[1],
            (true, true) => self.radii[2],
            (false, true) => self.radii[3],
        };
        // The gradient of the norm that is 1 on a corner of these radii, and the norm.
        let norm = |past: [f64; 2], radii: [f64; 2]| {
            let along = [0, 1].map(|axis| (past[axis].max(0.0) / radii[axis]).powi(self.power));
            let whole = (along[0] + along[1]).powf(1.0 / f64::from(self.power));
            let slope = [0, 1].map(|axis| {
                let part = past[axis].max(0.0) / radii[axis] / whole.max(1e-12);
                part.powi(self.power - 1) / radii[axis]
            });
            (whole, slope)
        };
        let within = [0, 1].map(|axis| half[axis] - from_middle[axis].abs());
        let past = [0, 1].map(|axis| radii[axis] - within[axis]);
        let inside = if radii[0] > 0.0 && past[0] > 0.0 && past[1] > 0.0 {
            let (whole, [x, y]) = norm(past, radii);
            // No point is further inside than its nearer side.
            ((1.0 - whole) / x.hypot(y).max(1e-12))
                .min(within[0])
                .min(within[1])
        } else {
            within[0].min(within[1])
        };
        let round = [0, 1].map(|axis| radii[axis].max(self.bevel).min(half[axis]));
        let (_, out) = norm([0, 1].map(|axis| round[axis] - within[axis]), round);
        let out = [0, 1].map(|axis| out[axis] * from_middle[axis].signum());
        let length = out[0].hypot(out[1]).max(1e-12);
        (inside, out.map(|along| along / length))
    }

    fn bend(&self, inside: f64) -> f64 {
        let t = (inside / self.bevel).clamp(0.0, 1.0);
        self.depth * (1.0 - (t * (2.0 - t)).sqrt())
    }

    fn shows(&self, at: Point<f64>) -> [f64; 3] {
        const READS: u32 = 200;
        let (inside, out) = self.rim(at);
        let ends = [(inside - 0.5).max(0.0), inside + 0.5];
        let stretch = ((ends[1] - self.bend(ends[0]) + self.bend(ends[1]) - ends[0])
            / (ends[1] - ends[0]))
            .abs();
        from_fn(|channel| {
            let bent = self.bend(inside) * (1.0 + self.dispersion * (channel as f64 - 1.0));
            let mean = (0..READS).map(|read| {
                let along = (f64::from(read) + 0.5) / f64::from(READS) - 0.5;
                let further = bent + if bent > 0.0 { along * stretch } else { 0.0 };
                waves(at.x - out[0] * further, at.y - out[1] * further)[channel]
            });
            mean.sum::<f64>() / f64::from(READS)
        })
    }

    /// Holds `glass` to the model wherever a pixel is wholly in the pane or wholly out of it.
    fn check(&self, name: &str, glass: &[[u8; 4]], flat: &[[u8; 4]]) {
        let (mut level, mut bent) = (0, 0);
        for y in 0..PAGE.1 {
            for x in 0..PAGE.0 {
                let at = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let index = (y * PAGE.0 + x) as usize;
                let (inside, _) = self.rim(at);
                if inside < -1.0 || inside > self.bevel + 1.0 || !self.over.contains(at) {
                    let off = furthest(&glass[index..=index], &flat[index..=index]);
                    assert!(off <= 1, "{name} at {at:?}: {off} off the page");
                    level += 1;
                } else if inside > 0.8 {
                    let expected = self.shows(at);
                    for channel in 0..3 {
                        let shown = f64::from(glass[index][channel]);
                        assert!(
                            (shown - expected[channel]).abs() <= 6.0,
                            "{name} at {at:?}, {inside} inside, channel {channel}: {shown}, \
                             {} by the model",
                            expected[channel]
                        );
                    }
                    bent += 1;
                }
            }
        }
        assert!(
            level > 1000 && bent > 500,
            "{name}: {level} level, {bent} bent"
        );
    }
}

fn lens(bevel: f64, depth: f64, dispersion: f64) -> GlassLens {
    GlassLens::new(0.0)
        .bevel(FilterLength::new(bevel))
        .depth(FilterLength::new(depth))
        .dispersion(UnitAmount::new(dispersion as f32))
        .light(RimLight::NONE)
}

/// `lens` with these radii, along x and along y from the top left clockwise.
fn cornered(lens: GlassLens, radii: [[f64; 2]; 4]) -> GlassLens {
    let [top_left, top_right, bottom_right, bottom_left] = radii.map(|[x, y]| Radius { x, y });
    let parts = lens.parts();
    GlassLens::with_corners(Corners {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    })
    .bevel(parts.bevel.expect("stated by `lens`"))
    .depth(parts.depth.expect("stated by `lens`"))
    .dispersion(parts.dispersion)
    .light(parts.light)
}

const CURVES: [(CornerCurve, i32); 2] =
    [(CornerCurve::Circular, 2), (CornerCurve::Superellipse, 4)];

/// Each pixel wholly inside a pane shows what the model of its lens does.
#[test]
fn a_pane_bends_the_page_by_its_edge() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let flat = shown(&renderer, []);
    for (curve, power) in CURVES {
        for (radii, bevel, depth, dispersion) in [
            ([[30.0; 2]; 4], 20.0, 30.0, 0.0),
            ([[30.0; 2]; 4], 20.0, 30.0, 0.25),
            ([[8.0; 2]; 4], 24.0, 16.0, 0.0),
            ([[0.0; 2]; 4], 16.0, 24.0, 0.1),
            ([[42.0; 2]; 4], 42.0, 10.0, 0.0),
            ([[40.0; 2], [6.0; 2], [0.0; 2], [24.0; 2]], 20.0, 30.0, 0.0),
            ([[8.0, 40.0]; 4], 20.0, 30.0, 0.0),
        ] {
            let lens = cornered(lens(bevel, depth, dispersion), radii).curve(curve);
            let model = Model {
                over: BOX,
                radii,
                power,
                bevel,
                depth,
                dispersion,
            };
            let glass = shown(&renderer, [Layer::from(pane(Some(lens)))]);
            model.check(&format!("{lens:?}"), &glass, &flat);
        }
    }
}

/// The numbers of a lens are held to its pane: a radius to half of a side, the bevel to half of the
/// shorter one, and the depth to what keeps blue there.
#[test]
fn a_lens_is_held_to_its_pane() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let flat = shown(&renderer, []);
    let over = Rect::from_xywh(20.0, 30.0, 100.0, 40.0);
    let half = 20.0;
    for (curve, power) in CURVES {
        for (radius, held) in [
            (f64::INFINITY, half),
            (1e300, half),
            (-3.0, 0.0),
            (f64::NAN, 0.0),
        ] {
            let lens = cornered(lens(500.0, 500.0, 0.25), [[radius; 2]; 4]).curve(curve);
            let clear = ImageFilter::blur(FilterLength::ZERO);
            let glass = BackdropFilterLayer::new(clear, BlendMode::SrcOver, over);
            let glass = shown(&renderer, [Layer::from(glass.with_lens(Some(lens)))]);
            let model = Model {
                over,
                radii: [[held; 2]; 4],
                power,
                bevel: half,
                depth: half / 1.25,
                dispersion: 0.25,
            };
            model.check(&format!("{curve:?}, a radius of {radius}"), &glass, &flat);
        }
    }
}

/// A bevel nobody stated follows the pane, a fifth of its shorter side up to 20 logical pixels, and
/// the depth follows the bevel, so most of a low pane is flat. Under a map they grow with it.
#[test]
fn an_unstated_bevel_leaves_a_low_pane_flat() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let flat = shown(&renderer, []);
    let low = Rect::from_xywh(20.0, 30.0, 100.0, 40.0);
    for (over, scale, lens, bevel, depth) in [
        (low, 1.0, GlassLens::new(0.0), 8.0, 14.4),
        (low, 2.0, GlassLens::new(0.0), 8.0, 14.4),
        (low, 0.25, GlassLens::new(0.0), 5.0, 9.0),
        (
            low,
            1.0,
            GlassLens::new(0.0).bevel(FilterLength::new(4.0)),
            4.0,
            7.2,
        ),
    ] {
        let lens = lens.dispersion(UnitAmount::ZERO).light(RimLight::NONE);
        let own = Rect::from_ltrb(
            over.left() / scale,
            over.top() / scale,
            over.right() / scale,
            over.bottom() / scale,
        );
        let map = Layer::from(TransformLayer::at_rest(Matrix4::scaling(scale, scale, 1.0)));
        let clear = ImageFilter::blur(FilterLength::ZERO);
        let glass = BackdropFilterLayer::new(clear, BlendMode::SrcOver, own);
        let glass = shown(&renderer, [map, Layer::from(glass.with_lens(Some(lens)))]);
        let model = Model {
            over,
            radii: [[0.0; 2]; 4],
            power: 4,
            bevel,
            depth,
            dispersion: 0.0,
        };
        model.check(&format!("a scale of {scale}"), &glass, &flat);
    }
}

/// A lens grows with the map of its layer, and one squeezed along an axis is a lens still, whose bevel
/// and depth are those of the even map that keeps its area.
#[test]
fn a_lens_follows_the_map_of_its_layer() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let flat = shown(&renderer, []);
    for (curve, power) in CURVES {
        for (x, y) in [(2.0, 2.0), (0.3, 1.2), (1.0, 0.25)] {
            let scale = f64::sqrt(x * y);
            let map = Matrix4::scaling(x, y, 1.0);
            let over = Rect::from_ltrb(BOX.min.x / x, BOX.min.y / y, BOX.max.x / x, BOX.max.y / y);
            let lens = cornered(lens(12.0 / scale, 14.0 / scale, 0.0), [[16.0; 2]; 4]);
            let clear = ImageFilter::blur(FilterLength::ZERO);
            let glass = BackdropFilterLayer::new(clear, BlendMode::SrcOver, over);
            let glass = Layer::from(glass.with_lens(Some(lens.curve(curve))));
            let shown = shown(
                &renderer,
                [Layer::from(TransformLayer::at_rest(map)), glass],
            );
            let model = Model {
                over: BOX,
                radii: [[16.0 * x, 16.0 * y]; 4],
                power,
                bevel: 12.0,
                depth: 14.0,
                dispersion: 0.0,
            };
            model.check(&format!("{curve:?} at {x} by {y}"), &shown, &flat);
        }
    }
}

/// A square pane whose sides lean by a sheer bends what lies behind it.
#[test]
fn a_leaning_pane_is_glass_still() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut lean = Matrix4::IDENTITY;
    lean.m[4] = 0.5;
    let over = Rect::from_xywh(10.0, 20.0, 80.0, 70.0);
    let glass = |lens| {
        let clear = ImageFilter::blur(FilterLength::ZERO);
        let glass = BackdropFilterLayer::new(clear, BlendMode::SrcOver, over).with_lens(lens);
        let lean = Layer::from(TransformLayer::at_rest(lean));
        shown(&renderer, [lean, Layer::from(glass)])
    };
    let (bent, plain) = (glass(Some(lens(20.0, 30.0, 0.0))), glass(None));
    let changed = std::iter::zip(&bent, &plain).filter(|(bent, plain)| bent != plain);
    assert!(changed.count() > 2000);
}

/// A pane of glass is drawn over the page whatever the mode of its layer.
#[test]
fn a_lens_takes_no_blend_mode() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let glass = |mode| {
        let clear = ImageFilter::blur(FilterLength::ZERO);
        let lens = Some(lens(20.0, 30.0, 0.0));
        let glass = BackdropFilterLayer::new(clear, mode, BOX).with_lens(lens);
        shown(&renderer, [Layer::from(glass)])
    };
    assert_eq!(glass(BlendMode::Multiply), glass(BlendMode::SrcOver));
    assert_eq!(glass(BlendMode::Hue), glass(BlendMode::SrcOver));
}

/// A pane shows the same in the pass of what lies on it, in a pass of its own at the end of a page,
/// in a group, and under a clip that needs a mask; one a clip cuts bends what the clip hides too.
#[test]
fn a_pane_shows_the_same_in_any_pass() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let renderer = &renderer;
    let lens = GlassLens::new(30.0).dispersion(UnitAmount::new(0.2));
    let glass = || Layer::from(pane(Some(lens)));
    let beneath = shown(renderer, [glass()]);
    let grouped = pane(Some(lens)).with_group(Some(BackdropGroupKey::new()));
    assert!(furthest(&beneath, &shown(renderer, [Layer::from(grouped)])) <= 1);

    let mut last = LayerTree::new(Layer::from(OffsetLayer::zero()));
    last.push_child(last.root(), page());
    last.push_child(last.root(), mark());
    last.push_child(last.root(), glass());
    assert!(furthest(&beneath, &render(renderer, &last)) <= 1);

    let clip = |rect: Rect<f64>, radius| {
        Layer::from(ClipRRectLayer::new(
            RRect::from_rect_circular(rect, radius),
            Clip::AntiAlias,
        ))
    };
    // Two clips that both cut the pane, beside the pane's own edge.
    let left = Rect::from_xywh(-20.0, -20.0, 130.0, 200.0);
    let lower = Rect::from_xywh(-20.0, 40.0, 220.0, 200.0);
    let cut = shown(renderer, [clip(left, 12.0), clip(lower, 9.0), glass()]);
    let mut bent = 0;
    for y in 56..PAGE.1 {
        for x in 0..90 {
            let at = (y * PAGE.0 + x) as usize;
            assert!(
                furthest(&cut[at..=at], &beneath[at..=at]) <= 1,
                "at {x}, {y}"
            );
            bent += 1;
        }
    }
    assert!(bent > 1000);
}

/// The rim that faces the light returns the most of it, the one across from it some, and the sides
/// between them none.
#[test]
fn the_rim_that_faces_the_light_is_lit() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let renderer = &renderer;
    let light = RimLight::DEFAULT
        .from_angle(-std::f64::consts::FRAC_PI_2)
        .strength(UnitAmount::ONE)
        .width(FilterLength::new(4.0));
    // As wide with no bevel, on square corners.
    for lens in [
        GlassLens::new(20.0),
        GlassLens::new(0.0).bevel(FilterLength::ZERO),
    ] {
        let lens = lens.depth(FilterLength::ZERO);
        let lit = shown(renderer, [Layer::from(pane(Some(lens.light(light))))]);
        let plain = shown(
            renderer,
            [Layer::from(pane(Some(lens.light(RimLight::NONE))))],
        );
        let gain = |x: u32, y: u32| {
            let at = (y * PAGE.0 + x) as usize;
            let sum = |pixel: [u8; 4]| pixel.map(i32::from).iter().sum::<i32>();
            sum(lit[at]) - sum(plain[at])
        };
        let mean = |over: &dyn Fn(u32) -> i32| (0..20).map(over).sum::<i32>() / 20;
        let top = mean(&|n| gain(70 + n, 17));
        let bottom = mean(&|n| gain(70 + n, 98));
        let left = mean(&|n| gain(21, 48 + n));
        assert!(top > 150, "{top} at the top");
        assert!(
            bottom > 40 && bottom < top * 3 / 4,
            "{bottom} at the bottom"
        );
        assert!(left.abs() <= 3, "{left} at the left");
        assert_eq!(gain(80, 60), 0);
    }
}

/// A light wider than the pane falls off by its own width, not by that of the pane.
///
/// Red-check: hold the width of the light to the pane in `PaneLens::over`.
/// ```diff
/// src/record/lens.rs
/// -        let width = width.get() * scale;
/// +        let width = (width.get() * scale).min(most);
/// ```
#[test]
fn a_light_wider_than_the_pane_falls_off_slowly() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let lens = GlassLens::new(0.0)
        .bevel(FilterLength::ZERO)
        .depth(FilterLength::ZERO);
    let light = RimLight::DEFAULT
        .from_angle(-std::f64::consts::FRAC_PI_2)
        .strength(UnitAmount::ONE)
        .width(FilterLength::new(400.0));
    let [lit, plain] = [light, RimLight::NONE]
        .map(|light| shown(&renderer, [Layer::from(pane(Some(lens.light(light))))]));
    // How far towards white the light takes the page.
    let share = |x: u32, y: u32| {
        let at = (y * PAGE.0 + x) as usize;
        let short = |pixel: [u8; 4]| {
            pixel
                .map(|part| 255.0 - f64::from(part))
                .iter()
                .sum::<f64>()
        };
        1.0 - short(lit[at]) / short(plain[at]).max(1.0)
    };
    let mean = |y| (70..90).map(|x| share(x, y)).sum::<f64>() / 20.0;
    // Smoothstep of 20 in 400 is 0.007, and of 20 in the 84 of the pane 0.14.
    assert!(mean(38) > 0.96, "{} well inside", mean(38));
}

/// The width of the light is not that of the bevel: on sharp corners too it leaves the bend alone.
///
/// Red-check: take the direction of the bend from the rim the light lies on.
/// ```diff
/// src/shaders/texture_lens.wgsl
/// -    let rim = Rim(insideOf(shape, corner), outwardOf(shape, corner, lens.bevel));
/// +    let rim = Rim(insideOf(shape, corner), outwardOf(shape, corner, max(lens.bevel, lens.light_width)));
/// ```
#[test]
fn a_wide_light_leaves_the_bend_as_it_is() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let renderer = &renderer;
    let lens = GlassLens::new(0.0)
        .bevel(FilterLength::new(6.0))
        .depth(FilterLength::new(20.0));
    let under = |width| {
        let light = RimLight::DEFAULT
            .strength(UnitAmount::ZERO)
            .width(FilterLength::new(width));
        shown(renderer, [Layer::from(pane(Some(lens.light(light))))])
    };
    assert!(under(1.5) == under(30.0), "another bend");
}

/// A pane turned with its layer bends the page along its own sides.
#[test]
fn a_turned_pane_bends_along_its_sides() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let renderer = &renderer;
    let lens = GlassLens::new(12.0)
        .depth(FilterLength::new(20.0))
        .light(RimLight::NONE);
    let centre = BOX.center();
    let quarter = Matrix4::translation(centre.x + centre.y, centre.y - centre.x, 0.0)
        * Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
    let square = Rect::from_xywh(centre.x - 40.0, centre.y - 40.0, 80.0, 80.0);
    let clear = || ImageFilter::blur(FilterLength::ZERO);
    let glass = || {
        Layer::from(
            BackdropFilterLayer::new(clear(), BlendMode::SrcOver, square).with_lens(Some(lens)),
        )
    };
    let upright = shown(renderer, [glass()]);
    let turned = shown(
        renderer,
        [Layer::from(TransformLayer::at_rest(quarter)), glass()],
    );
    let inner = Rect::from_ltrb(24.0, 24.0, 116.0, 92.0);
    for y in 0..PAGE.1 {
        for x in 0..PAGE.0 {
            let at = (y * PAGE.0 + x) as usize;
            if inner.contains(Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)) {
                let off = furthest(&upright[at..=at], &turned[at..=at]);
                assert!(off <= 2, "{off} of 255 at {x}, {y}");
            }
        }
    }
}

/// Panes of a group share the run of their blur, bent or not, and are drawn in one pass.
#[test]
fn panes_of_glass_share_the_run_of_their_blur() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let passes = |lens: Option<GlassLens>, count: u32| {
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        tree.push_child(tree.root(), page());
        let group = BackdropGroupKey::new();
        for index in 0..count {
            let at = Rect::from_xywh(2.0 + 38.0 * f64::from(index), 20.0, 34.0, 60.0);
            let blur = ImageFilter::blur(FilterLength::new(3.0));
            let glass = BackdropFilterLayer::new(blur, BlendMode::SrcOver, at)
                .with_group(Some(group.clone()))
                .with_lens(lens);
            let pane = tree.push_child(tree.root(), Layer::from(glass));
            tree.push_child(pane, mark());
        }
        render(&renderer, &tree);
        renderer.last_counters().gpu.render_passes
    };
    let lens = Some(GlassLens::new(12.0));
    assert_eq!(passes(lens, 4), passes(None, 4));
    assert_eq!(passes(lens, 4), passes(lens, 1));
}
