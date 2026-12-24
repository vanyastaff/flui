//! The colours of a gradient as its shaders read them (ADR-0525): points of straight sRGB at even
//! steps, which a pixel mixes two of, or the stops themselves, which it looks through and decodes.

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use flui_painting::{
    paint::Shader,
    styling::{Color, ColorRamp, ColorStop, GradientAlpha, GradientColorSpace, linear_to_srgb},
};
use rustc_hash::{FxHashMap, FxHasher};
use smallvec::SmallVec;

use super::{
    budget::{BudgetVec, RecordingBudget},
    effects::GradientStop,
};

/// The most steps the points of a ramp take: 4 KiB of them.
const MOST_STEPS: u32 = 256;

/// The pixels a gradient covers for each step its points may take: below that, the pixels do not
/// save what placing and uploading the points costs.
const PIXELS_PER_STEP: f64 = 32.0;

/// How far a mix of two points may be from the ramp, in a channel weighed by its alpha: a quarter
/// of a step of eight bits, or one of ten.
const TOLERANCE: f32 = 1.0 / 1024.0;

/// How far from a point a stop may stand, in steps.
const OFF_POINT: f64 = 1.0 / 1024.0;

/// How the shaders read the stops of a gradient: the number `gradientEncoding` of `stops.wgsl`
/// takes out of its flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StopEncoding(u32);

impl StopEncoding {
    /// Points at even steps: `EVEN_POINTS` of `stops.wgsl`.
    const EVEN: Self = Self(3);

    /// Every number of the encodings.
    #[cfg(test)]
    pub(crate) const ALL: [Self; 7] = [
        Self(0),
        Self(1),
        Self(2),
        Self(3),
        Self(4),
        Self(5),
        Self(6),
    ];

    /// The stops of `ramp` themselves: its colour space in the low two bits and whether they are
    /// premultiplied above them.
    fn of_stops(ramp: &ColorRamp) -> Self {
        let space = match ramp.color_space() {
            GradientColorSpace::Srgb => 0,
            GradientColorSpace::LinearSrgb => 1,
            GradientColorSpace::Oklab => 2,
        };
        let premultiplied = match ramp.alpha() {
            GradientAlpha::Straight => 0,
            GradientAlpha::Premultiplied => 1,
        };
        Self(space | (premultiplied << 2))
    }

    pub(crate) const fn bits(self) -> u32 {
        self.0
    }
}

/// The colours of one gradient, ready for the table of a segment.
#[derive(Clone, Debug)]
pub(crate) struct PackedRamp {
    entries: Entries,
    /// The stops or the points there are.
    count: u32,
    encoding: StopEncoding,
}

#[derive(Clone, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "it lives on the stack for one draw, so a gradient of few stops allocates nothing"
)]
enum Entries {
    Stops(SmallVec<[GradientStop; 8]>),
    /// Points, two in an entry, and the opacity they are drawn at.
    Points(Arc<[GradientStop]>, f32),
}

impl PackedRamp {
    fn of_stops(ramp: &ColorRamp, opacity: f32) -> Self {
        let stops = ramp.stops().iter().map(|&ColorStop { at, color }| {
            let color = color.with_opacity(f64::from(color.alpha_f32() * opacity));
            GradientStop::of_ramp(ramp, color, at as f32)
        });
        let stops: SmallVec<_> = stops.collect();
        Self {
            count: stops.len() as u32,
            entries: Entries::Stops(stops),
            encoding: StopEncoding::of_stops(ramp),
        }
    }

    fn of_points(points: Arc<[GradientStop]>, steps: u32, opacity: f32) -> Self {
        Self {
            entries: Entries::Points(points, opacity),
            count: steps + 1,
            encoding: StopEncoding::EVEN,
        }
    }

    /// One colour everywhere.
    fn of_color(color: Color) -> Self {
        let point = color.to_rgba_f32_array();
        Self {
            entries: Entries::Stops(smallvec::smallvec![GradientStop::of_points([point; 2])]),
            count: 2,
            encoding: StopEncoding::EVEN,
        }
    }

    /// How many entries of a segment's table it takes.
    pub(crate) fn len(&self) -> usize {
        match &self.entries {
            Entries::Stops(stops) => stops.len(),
            Entries::Points(points, _) => points.len(),
        }
    }

    /// The stops or the points there are, as an instance says it.
    pub(crate) const fn count(&self) -> u32 {
        self.count
    }

    pub(crate) const fn encoding(&self) -> StopEncoding {
        self.encoding
    }

    /// Adds the entries to `table`.
    pub(crate) fn append_to(
        &self,
        table: &mut BudgetVec<GradientStop>,
        budget: &mut RecordingBudget,
    ) {
        match &self.entries {
            Entries::Stops(stops) => table.extend_from_slice(budget, stops),
            Entries::Points(points, opacity) => {
                let first = table.len();
                table.extend_from_slice(budget, points);
                if *opacity < 1.0 {
                    // Empty where the budget refused the points.
                    for points in &mut table[first..] {
                        points.fade_points(*opacity);
                    }
                }
            }
        }
    }
}

/// What is known of the points of one ramp.
#[derive(Debug)]
enum Points {
    Even {
        points: Arc<[GradientStop]>,
        steps: u32,
    },
    /// No points of this many steps or fewer follow it.
    Past(u32),
}

#[derive(Debug)]
struct Known {
    ramp: ColorRamp,
    points: Points,
}

impl Known {
    /// What it weighs against [`Generation::MOST_BYTES`].
    fn bytes(&self) -> usize {
        let points = match &self.points {
            Points::Even { points, .. } => size_of_val(&**points),
            Points::Past(_) => 0,
        };
        size_of::<Self>() + size_of_val(self.ramp.stops()) + points
    }
}

/// Ramps by the hash of what they are.
#[derive(Debug, Default)]
struct Generation {
    ramps: FxHashMap<u64, Known>,
    bytes: usize,
}

impl Generation {
    const MOST_BYTES: usize = 128 << 10;

    fn insert(&mut self, hash: u64, known: Known) {
        self.bytes += known.bytes();
        if let Some(replaced) = self.ramps.insert(hash, known) {
            self.bytes -= replaced.bytes();
        }
    }
}

/// The points of the ramps drawn lately, so that a gradient drawn again costs a lookup.
///
/// Two generations: a ramp is looked for in both and put in the younger, which becomes the older
/// once it is full, so what was not drawn since the turn before goes. Together they hold 256 KiB
/// and the ramp that filled each.
#[derive(Debug, Default)]
pub(crate) struct Ramps {
    young: Generation,
    old: Generation,
}

impl Ramps {
    /// The colours of `shader` for a draw that covers `pixels`, their alpha scaled by `opacity`,
    /// the paint's alpha. A solid shader supplies its whole colour, its alpha included, so
    /// `opacity` leaves it. `None` for a shader that is no gradient.
    pub(crate) fn pack(
        &mut self,
        shader: &Shader,
        opacity: f32,
        pixels: f64,
    ) -> Option<PackedRamp> {
        if let Shader::Solid { color } = shader {
            return Some(PackedRamp::of_color(*color));
        }
        let ramp = shader.ramp()?;
        // The cast takes a size that is not a number to none and one past the most to the most.
        let most = ((pixels / PIXELS_PER_STEP) as u32).min(MOST_STEPS);
        Some(match self.points(ramp, most) {
            Some((points, steps)) => PackedRamp::of_points(points, steps, opacity),
            None => PackedRamp::of_stops(ramp, opacity),
        })
    }

    /// The points of `ramp` in `most` steps or fewer, if so many follow it.
    fn points(&mut self, ramp: &ColorRamp, most: u32) -> Option<(Arc<[GradientStop]>, u32)> {
        if most == 0 {
            return None;
        }
        let hash = hash_of(ramp);
        if !self.young.ramps.contains_key(&hash)
            && let Some(known) = self.old.ramps.remove(&hash)
        {
            self.old.bytes -= known.bytes();
            self.keep(hash, known);
        }
        let known = self.young.ramps.get(&hash);
        match known.filter(|known| known.ramp == *ramp) {
            Some(Known {
                points: Points::Even { points, steps },
                ..
            }) => return (*steps <= most).then(|| (Arc::clone(points), *steps)),
            Some(Known {
                points: Points::Past(tried),
                ..
            }) if *tried >= most => return None,
            _ => {}
        }
        let laid = lay_points(ramp, most);
        let points = match &laid {
            Some(points) => Points::Even {
                points: pairs(points),
                steps: points.len() as u32 - 1,
            },
            None => Points::Past(most),
        };
        let found = match &points {
            Points::Even { points, steps } => Some((Arc::clone(points), *steps)),
            Points::Past(_) => None,
        };
        let ramp = ramp.clone();
        self.keep(hash, Known { ramp, points });
        found
    }

    fn keep(&mut self, hash: u64, known: Known) {
        if self.young.bytes >= Generation::MOST_BYTES {
            std::mem::swap(&mut self.young, &mut self.old);
            // Its table stays, so a full cache allocates none.
            self.young.ramps.clear();
            self.young.bytes = 0;
        }
        self.young.insert(hash, known);
    }

    /// Lets every ramp go.
    pub(crate) fn release(&mut self) {
        *self = Self::default();
    }
}

fn hash_of(ramp: &ColorRamp) -> u64 {
    let mut hasher = FxHasher::default();
    StopEncoding::of_stops(ramp).0.hash(&mut hasher);
    for ColorStop { at, color } in ramp.stops() {
        at.to_bits().hash(&mut hasher);
        color
            .to_rgba_f32_array()
            .map(f32::to_bits)
            .hash(&mut hasher);
    }
    hasher.finish()
}

/// `points`, two in an entry, the last one twice where they are odd.
fn pairs(points: &[[f32; 4]]) -> Arc<[GradientStop]> {
    let pair =
        |pair: &[[f32; 4]]| GradientStop::of_points([pair[0], *pair.last().unwrap_or(&pair[0])]);
    points.chunks(2).map(pair).collect()
}

/// The fewest points at even steps from 0 to 1 that follow `ramp` with a mix of the two around a
/// place, in `most` steps or fewer: with a point on each stop, and twice the steps until the
/// middle of each is as the ramp has it.
///
/// `None` where that takes more, as it does a hard edge.
fn lay_points(ramp: &ColorRamp, most: u32) -> Option<Vec<[f32; 4]>> {
    let mut steps = steps_onto_stops(ramp, most)?;
    let sampler = Sampler::new(ramp);
    let at = |index: u32, steps: u32| sampler.point(f64::from(index) / f64::from(steps));
    let mut points: Vec<[f32; 4]> = (0..=steps).map(|index| at(index, steps)).collect();
    loop {
        let middles: Vec<[f32; 4]> = (0..steps).map(|step| at(2 * step + 1, 2 * steps)).collect();
        let off = middles
            .iter()
            .zip(points.windows(2))
            .map(|(middle, around)| off_by([around[0], around[1]], *middle))
            .fold(0.0, f32::max);
        if off <= TOLERANCE {
            return Some(points);
        }
        // Twice the steps leave a quarter of what a curve is off by, and more of a corner: what
        // is this far off stays so. Asked of the most steps there are and not of `most`, so that
        // a small draw and a large one never disagree on what the ramp needs.
        let left = (MOST_STEPS / steps) as f32;
        if 2 * steps > most || off > 4.0 * TOLERANCE * left * left {
            return None;
        }
        points = points
            .iter()
            .zip(&middles)
            .flat_map(|(point, middle)| [*point, *middle])
            .chain(points.last().copied())
            .collect();
        steps *= 2;
    }
}

/// The fewest even steps from 0 to 1 that put a point on each stop of `ramp`, no two stops of
/// different colours on one.
fn steps_onto_stops(ramp: &ColorRamp, most: u32) -> Option<u32> {
    let stops = ramp.stops();
    if stops.len() > most as usize + 1 {
        return None;
    }
    (1..=most).find(|&steps| {
        let place = |stop: &ColorStop| stop.at * f64::from(steps);
        stops
            .iter()
            .all(|stop| (place(stop) - place(stop).round()).abs() <= OFF_POINT)
            && stops.windows(2).all(|pair| {
                place(&pair[0]).round() < place(&pair[1]).round() || pair[0].color == pair[1].color
            })
    })
}

/// How far from `middle` the mix of the points around it is, in the channel that is furthest.
fn off_by([before, after]: [[f32; 4]; 2], middle: [f32; 4]) -> f32 {
    let mixed: [f32; 4] =
        std::array::from_fn(|channel| f32::midpoint(before[channel], after[channel]));
    let weighed =
        |[red, green, blue, alpha]: [f32; 4]| [red * alpha, green * alpha, blue * alpha, alpha];
    let (mixed, middle) = (weighed(mixed), weighed(middle));
    (0..4)
        .map(|channel| (mixed[channel] - middle[channel]).abs())
        .fold(0.0, f32::max)
}

/// A ramp ready to be asked for many of its colours, each what [`ColorRamp::color_at`] answers in
/// straight sRGB.
struct Sampler<'a> {
    ramp: &'a ColorRamp,
    /// The colour of each stop as the ramp blends it, and as it is.
    stops: SmallVec<[[[f32; 4]; 2]; 8]>,
}

impl<'a> Sampler<'a> {
    fn new(ramp: &'a ColorRamp) -> Self {
        let both = |stop: &ColorStop| [ramp.encoded(stop.color), stop.color.to_rgba_f32_array()];
        Self {
            ramp,
            stops: ramp.stops().iter().map(both).collect(),
        }
    }

    /// The point at `at`.
    ///
    /// Where a premultiplied ramp has no alpha there is no colour to divide out, and the shader
    /// mixes one all the same: it is the one the ramp fades to there.
    fn point(&self, at: f64) -> [f32; 4] {
        /// Nearer than any two points.
        const BESIDE: f64 = 1.0 / 65536.0;

        let color = self.color(at);
        if color[3] > 0.0 || self.ramp.alpha() == GradientAlpha::Straight {
            return color;
        }
        let beside = [at - BESIDE, at + BESIDE].map(|beside| self.color(beside));
        let [red, green, blue, _] = *beside.iter().find(|color| color[3] > 0.0).unwrap_or(&color);
        [red, green, blue, 0.0]
    }

    fn color(&self, at: f64) -> [f32; 4] {
        let places = self.ramp.stops();
        let after = places.partition_point(|stop| stop.at <= at);
        let Some(before) = after.checked_sub(1) else {
            return self.stops[0][1];
        };
        let [from, from_color] = self.stops[before];
        let Some([to, to_color]) = self.stops.get(after) else {
            return from_color;
        };
        let share = ((at - places[before].at) / (places[after].at - places[before].at)) as f32;
        if share == 0.0 {
            return from_color;
        }
        let mixed: [f32; 4] =
            std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * share);
        let decoded = decode(self.ramp, mixed);
        std::array::from_fn(|channel| {
            let (low, high) = (from_color[channel], to_color[channel]);
            decoded[channel].clamp(low.min(high).min(0.0), low.max(high).max(1.0))
        })
    }
}

/// A colour `ramp` encodes as `mixed` in straight sRGB, as `decodeGradientColor` of `stops.wgsl`
/// decodes it.
fn decode(ramp: &ColorRamp, mixed: [f32; 4]) -> [f32; 4] {
    let [first, second, third, alpha] = mixed;
    let weight = match ramp.alpha() {
        GradientAlpha::Premultiplied if alpha > 0.0 => alpha.recip(),
        GradientAlpha::Premultiplied | GradientAlpha::Straight => 1.0,
    };
    let [first, second, third] = [first * weight, second * weight, third * weight];
    let [red, green, blue] = match ramp.color_space() {
        GradientColorSpace::Srgb => [first, second, third],
        GradientColorSpace::LinearSrgb => [first, second, third].map(linear_to_srgb),
        GradientColorSpace::Oklab => {
            let cube = |a: f32, b: f32| (first + a * second + b * third).powi(3);
            let long = cube(0.396_337_78, 0.215_803_76);
            let medium = cube(-0.105_561_346, -0.063_854_17);
            let short = cube(-0.089_484_18, -1.291_485_5);
            [
                4.076_741_7 * long - 3.307_711_6 * medium + 0.230_969_94 * short,
                -1.268_438 * long + 2.609_757_4 * medium - 0.341_319_38 * short,
                -0.004_196_086_3 * long - 0.703_418_6 * medium + 1.707_614_7 * short,
            ]
            .map(linear_to_srgb)
        }
    };
    [red, green, blue, alpha]
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Offset;
    use flui_painting::paint::TileMode;

    use super::*;

    fn linear(ramp: ColorRamp) -> Shader {
        Shader::linear_gradient(Offset::ZERO, Offset::new(1.0, 0.0), ramp, TileMode::Clamp)
    }

    /// The mix of `points` at `at`, as `mixGradientPoints` makes it.
    fn mix(points: &[[f32; 4]], at: f64) -> [f32; 4] {
        let steps = points.len() - 1;
        let place = at * steps as f64;
        let before = (place as usize).min(steps - 1);
        let share = (place - before as f64) as f32;
        let (from, to) = (points[before], points[before + 1]);
        std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * share)
    }

    /// How far the mixes of `points` are from `ramp`, weighed by alpha, at 4001 places.
    fn furthest(ramp: &ColorRamp, points: &[[f32; 4]]) -> f32 {
        let weighed =
            |[red, green, blue, alpha]: [f32; 4]| [red * alpha, green * alpha, blue * alpha, alpha];
        let at = (0..=4000).map(|place| f64::from(place) / 4000.0);
        at.flat_map(|at| {
            let mixed = weighed(mix(points, at));
            let exact = weighed(ramp.color_at(at).to_rgba_f32_array());
            std::array::from_fn::<f32, 4, _>(|channel| (mixed[channel] - exact[channel]).abs())
        })
        .fold(0.0, f32::max)
    }

    /// Each ramp has as few points as follow it to a quarter of a step of eight bits, whatever
    /// its space, its stops and its alpha.
    #[test]
    fn points_follow_their_ramp() {
        let hex = |value: u32| Color::from_argb(0xFF00_0000 | value);
        let (indigo, pink) = (hex(0x0063_66F1), hex(0x00EC_4899));
        let faded = Color::rgba(236, 72, 153, 0);
        let even = |colors: Vec<Color>| ColorRamp::try_even(colors).expect("colours");
        let greys = [hex(0x00F3_F4F6), hex(0x00E5_E7EB)];
        for (what, ramp, steps) in [
            ("one colour", even(vec![indigo]), 1),
            ("near greys", even(greys.to_vec()), 1),
            ("a brand", even(vec![indigo, pink]), 16),
            ("black to white", even(vec![Color::BLACK, Color::WHITE]), 64),
            ("red to blue", even(vec![Color::RED, Color::BLUE]), 256),
            ("a fade", even(vec![pink, faded]), 1),
            ("a fade in and out", even(vec![faded, pink, faded]), 2),
            (
                "in sRGB, at a fifth",
                ColorRamp::from([(0.2, Color::RED), (1.0, Color::BLUE)])
                    .in_color_space(GradientColorSpace::Srgb),
                5,
            ),
            (
                "in light",
                even(vec![indigo, pink]).in_color_space(GradientColorSpace::LinearSrgb),
                32,
            ),
            (
                "straight",
                even(vec![Color::rgba(0, 0, 0, 0), pink, indigo])
                    .in_color_space(GradientColorSpace::Srgb)
                    .in_alpha(GradientAlpha::Straight),
                2,
            ),
        ] {
            let points = lay_points(&ramp, MOST_STEPS).unwrap_or_else(|| panic!("{what}"));
            let off = furthest(&ramp, &points);
            assert!(off <= 1.25 * TOLERANCE, "{what}: off by {off}");
            assert_eq!(points.len() as u32 - 1, steps, "{what}");
            // A draw that may take just as many has the same, and one that may not has none.
            assert_eq!(lay_points(&ramp, steps), Some(points), "{what}");
            assert_eq!(lay_points(&ramp, steps - 1), None, "{what}");
        }
    }

    /// A ramp whose stops no even steps meet, one with a hard edge and one of more steps than the
    /// draw may take keep their stops.
    #[test]
    fn a_ramp_no_even_steps_follow_keeps_its_stops() {
        let (red, blue) = (Color::RED, Color::BLUE);
        let edge = ColorRamp::from([(0.0, red), (0.5, red), (0.5, blue), (1.0, blue)]);
        let apart = ColorRamp::from([(0.0, red), (0.123_456, blue), (1.0, red)]);
        for ramp in [edge, apart] {
            assert!(lay_points(&ramp, MOST_STEPS).is_none(), "{ramp:?}");
            let packed = Ramps::default().pack(&linear(ramp.clone()), 1.0, 1e9);
            let packed = packed.expect("a gradient");
            assert_eq!(packed.encoding(), StopEncoding::of_stops(&ramp));
            assert_eq!(packed.count() as usize, ramp.stops().len());
        }
        let twice = ColorRamp::from([(0.0, red), (0.5, blue), (0.5, blue), (1.0, red)])
            .in_color_space(GradientColorSpace::Srgb);
        assert_eq!(
            lay_points(&twice, MOST_STEPS).map(|points| points.len()),
            Some(3)
        );
    }

    /// A small draw keeps its stops and a large one of the same gradient takes points, in either
    /// order, and their alpha is scaled by the paint's.
    #[test]
    fn a_draw_takes_the_points_its_pixels_pay_for() {
        let shader = linear(ColorRamp::from([Color::BLACK, Color::WHITE]));
        let mut ramps = Ramps::default();
        let pays = 64.0 * PIXELS_PER_STEP;
        for _ in 0..2 {
            for (pixels, encoding, count) in [
                (0.0, 6, 2),
                (pays - 1.0, 6, 2),
                (pays, 3, 65),
                (f64::INFINITY, 3, 65),
                (f64::NAN, 6, 2),
            ] {
                let packed = ramps.pack(&shader, 0.5, pixels).expect("a gradient");
                assert_eq!(
                    (packed.encoding().bits(), packed.count()),
                    (encoding, count)
                );
                assert_eq!(packed.len(), if count == 65 { 33 } else { 2 });
                let mut table = BudgetVec::new();
                let mut budget = RecordingBudget::default_frame();
                packed.append_to(&mut table, &mut budget);
                assert_eq!(table.len(), packed.len());
                if count == 65 {
                    let points: &[[f32; 4]] = bytemuck::cast_slice(&table);
                    assert_eq!(points[0], [0.0, 0.0, 0.0, 0.5]);
                    assert_eq!(points[64], [1.0, 1.0, 1.0, 0.5]);
                    assert_eq!(points[65], points[64], "the odd one twice");
                }
            }
        }
    }

    /// Ramps drawn in turn stay known, and what they weigh together stays in its bound.
    #[test]
    fn the_ramps_drawn_lately_are_known() {
        let ramp = |green: u32| {
            ColorRamp::from([Color::RED, Color::rgb(0, (green % 256) as u8, 255)]).in_alpha(
                [GradientAlpha::Straight, GradientAlpha::Premultiplied][green as usize / 256],
            )
        };
        let mut ramps = Ramps::default();
        let known = |ramps: &Ramps, ramp: &ColorRamp| {
            let hash = hash_of(ramp);
            ramps.young.ramps.contains_key(&hash) || ramps.old.ramps.contains_key(&hash)
        };
        for green in 0..400 {
            let _ = ramps.pack(&linear(ramp(green)), 1.0, 1e9);
            // The first is drawn beside each of the others.
            let _ = ramps.pack(&linear(ramp(0)), 1.0, 1e9);
            assert!(known(&ramps, &ramp(green)) && known(&ramps, &ramp(0)));
            for generation in [&ramps.young, &ramps.old] {
                let weigh = |known: &Known| known.bytes();
                assert_eq!(
                    generation.ramps.values().map(weigh).sum::<usize>(),
                    generation.bytes
                );
                assert!(generation.bytes < Generation::MOST_BYTES + 8 * 1024);
            }
        }
        assert!(!known(&ramps, &ramp(1)), "the ones drawn long ago are gone");
        ramps.release();
        assert!(!known(&ramps, &ramp(0)));
    }
}
