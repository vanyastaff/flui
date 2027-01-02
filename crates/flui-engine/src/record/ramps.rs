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
use glam::{Mat3A, Vec3A, Vec4};
use rustc_hash::{FxHashMap, FxHasher};
use smallvec::SmallVec;

use super::{
    budget::{BudgetVec, RecordingBudget},
    effects::GradientStop,
};

/// The most steps the points of a ramp take: 4 KiB of them.
const MOST_STEPS: u32 = 256;

/// The most stops of a ramp that points are looked for: two on each point of the most steps. It
/// bounds the search and what a kept ramp weighs, whatever a draw of it covers.
const MOST_STOPS: usize = 2 * (MOST_STEPS as usize + 1);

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
    pub(crate) const EVEN: Self = Self(3);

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
        Self::of_colors(ramp.color_space(), ramp.alpha())
    }

    /// Colours in `space`, weighed as `alpha` says.
    pub(crate) const fn of_colors(space: GradientColorSpace, alpha: GradientAlpha) -> Self {
        let space = match space {
            GradientColorSpace::Srgb => 0,
            GradientColorSpace::LinearSrgb => 1,
            GradientColorSpace::Oklab => 2,
        };
        let premultiplied = match alpha {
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
struct KnownRamp {
    ramp: ColorRamp,
    points: Points,
}

impl KnownRamp {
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
    ramps: FxHashMap<u64, KnownRamp>,
    bytes: usize,
}

impl Generation {
    const MOST_BYTES: usize = 128 << 10;

    fn insert(&mut self, hash: u64, known_ramp: KnownRamp) {
        self.bytes += known_ramp.bytes();
        if let Some(replaced) = self.ramps.insert(hash, known_ramp) {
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
    ///
    /// Points are taken only within half of what `budget` lets a frame record: a gradient past that
    /// keeps its few stops, so gradients alone never use a frame up.
    pub(crate) fn pack(
        &mut self,
        shader: &Shader,
        opacity: f32,
        pixels: f64,
        budget: &RecordingBudget,
    ) -> Option<PackedRamp> {
        if let Shader::Solid { color } = shader {
            return Some(PackedRamp::of_color(*color));
        }
        let ramp = shader.ramp()?;
        // The cast takes a size that is not a number to none and one past the most to the most.
        let most = ((pixels / PIXELS_PER_STEP) as u32).min(MOST_STEPS);
        let points = self.points(ramp, most);
        Some(
            match points.filter(|(points, _)| budget.has_half_left_after(points.len())) {
                Some((points, steps)) => PackedRamp::of_points(points, steps, opacity),
                None => PackedRamp::of_stops(ramp, opacity),
            },
        )
    }

    /// The points of `ramp` in `most` steps or fewer, if so many follow it.
    fn points(&mut self, ramp: &ColorRamp, most: u32) -> Option<(Arc<[GradientStop]>, u32)> {
        if most == 0 || ramp.stops().len() > MOST_STOPS {
            return None;
        }
        let hash = hash_of(ramp);
        if !self.young.ramps.contains_key(&hash)
            && let Some(known_ramp) = self.old.ramps.remove(&hash)
        {
            self.old.bytes -= known_ramp.bytes();
            self.keep(hash, known_ramp);
        }
        let known_ramp = self.young.ramps.get(&hash);
        match known_ramp.filter(|known_ramp| known_ramp.ramp == *ramp) {
            Some(KnownRamp {
                points: Points::Even { points, steps },
                ..
            }) => return (*steps <= most).then(|| (Arc::clone(points), *steps)),
            Some(KnownRamp {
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
        self.keep(hash, KnownRamp { ramp, points });
        found
    }

    fn keep(&mut self, hash: u64, known_ramp: KnownRamp) {
        if self.young.bytes >= Generation::MOST_BYTES {
            std::mem::swap(&mut self.young, &mut self.old);
            // Its table stays, so a full cache allocates none.
            self.young.ramps.clear();
            self.young.bytes = 0;
        }
        self.young.insert(hash, known_ramp);
    }

    /// What the ramps it knows weigh.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.young.bytes + self.old.bytes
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
fn pairs(points: &[Vec4]) -> Arc<[GradientStop]> {
    let pair = |pair: &[Vec4]| {
        GradientStop::of_points([pair[0], *pair.last().unwrap_or(&pair[0])].map(<[f32; 4]>::from))
    };
    points.chunks(2).map(pair).collect()
}

/// The fewest points at even steps from 0 to 1 that follow `ramp` with a mix of the two around a
/// place, in `most` steps or fewer: with a point on each stop, and twice the steps until the
/// middle and the quarters of each are as the ramp has them. The middle alone would do for a
/// curve, but a ramp may cross its chord there: light from below zero to as far above it does.
///
/// `None` where that takes more, as it does a hard edge.
fn lay_points(ramp: &ColorRamp, most: u32) -> Option<Vec<Vec4>> {
    let mut steps = steps_onto_stops(ramp, most)?;
    let sampler = Sampler::new(ramp);
    let at = |index: u32, steps: u32| sampler.point(f64::from(index) / f64::from(steps));
    // The colours halfway between the points of so many steps.
    let halves = |steps: u32| (0..steps).map(move |step| at(2 * step + 1, 2 * steps));
    let mut points: Vec<Vec4> = (0..=steps).map(|index| at(index, steps)).collect();
    let mut middles: Vec<Vec4> = halves(steps).collect();
    loop {
        let mut off = furthest_off(&points, &middles);
        let mut quarters = Vec::new();
        if off <= TOLERANCE {
            quarters.extend(halves(2 * steps));
            off = furthest_off(&points, &quarters);
            if off <= TOLERANCE {
                return Some(points);
            }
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
        middles = if quarters.is_empty() {
            halves(steps).collect()
        } else {
            quarters
        };
    }
}

/// The fewest even steps from 0 to 1 that put a point on each stop of `ramp`, no two stops of
/// different colours on one.
fn steps_onto_stops(ramp: &ColorRamp, most: u32) -> Option<u32> {
    let stops = ramp.stops();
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

/// How far the mixes of `points` are from the colours `between` them, as many of those in each step
/// and each in the middle of an even share of it, in the channel that is furthest.
fn furthest_off(points: &[Vec4], between: &[Vec4]) -> f32 {
    let weighed = |color: Vec4| color * Vec4::splat(color.w).with_w(1.0);
    let each = between.len() / (points.len() - 1);
    let mut furthest = Vec4::ZERO;
    for (around, between) in points.windows(2).zip(between.chunks_exact(each)) {
        for (place, color) in between.iter().enumerate() {
            let share = (2 * place + 1) as f32 / (2 * each) as f32;
            let mixed = around[0].lerp(around[1], share);
            furthest = furthest.max((weighed(mixed) - weighed(*color)).abs());
        }
    }
    furthest.max_element()
}

/// A ramp ready to be asked for many of its colours, each what [`ColorRamp::color_at`] answers in
/// straight sRGB.
struct Sampler<'a> {
    ramp: &'a ColorRamp,
    /// The colour of each stop as the ramp blends it, and as it is.
    stops: SmallVec<[[Vec4; 2]; 8]>,
}

impl<'a> Sampler<'a> {
    fn new(ramp: &'a ColorRamp) -> Self {
        let both = |stop: &ColorStop| {
            [ramp.encoded(stop.color), stop.color.to_rgba_f32_array()].map(Vec4::from)
        };
        Self {
            ramp,
            stops: ramp.stops().iter().map(both).collect(),
        }
    }

    /// The point at `at`.
    ///
    /// Where a premultiplied ramp has no alpha there is no colour to divide out, and the shader
    /// mixes one all the same: it is the one the ramp fades to there.
    fn point(&self, at: f64) -> Vec4 {
        /// Nearer than any two points.
        const BESIDE: f64 = 1.0 / 65536.0;

        let color = self.color(at);
        if color.w > 0.0 || self.ramp.alpha() == GradientAlpha::Straight {
            return color;
        }
        let beside = [at - BESIDE, at + BESIDE].map(|beside| self.color(beside));
        let fades_to = *beside.iter().find(|color| color.w > 0.0).unwrap_or(&color);
        fades_to.with_w(0.0)
    }

    fn color(&self, at: f64) -> Vec4 {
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
        let low = from_color.min(*to_color).min(Vec4::ZERO);
        let high = from_color.max(*to_color).max(Vec4::ONE);
        decode(self.ramp, from.lerp(*to, share)).clamp(low, high)
    }
}

/// A colour `ramp` encodes as `mixed` in straight sRGB, as `decodeGradientColor` of `stops.wgsl`
/// decodes it.
fn decode(ramp: &ColorRamp, mixed: Vec4) -> Vec4 {
    const TO_CONES: Mat3A = Mat3A::from_cols(
        Vec3A::ONE,
        Vec3A::new(0.396_337_78, -0.105_561_346, -0.089_484_18),
        Vec3A::new(0.215_803_76, -0.063_854_17, -1.291_485_5),
    );
    const TO_LIGHT: Mat3A = Mat3A::from_cols(
        Vec3A::new(4.076_741_7, -1.268_438, -0.004_196_086_3),
        Vec3A::new(-3.307_711_6, 2.609_757_4, -0.703_418_6),
        Vec3A::new(0.230_969_94, -0.341_319_38, 1.707_614_7),
    );

    let alpha = mixed.w;
    let mut color = Vec3A::from_vec4(mixed);
    if ramp.alpha() == GradientAlpha::Premultiplied && alpha > 0.0 {
        color /= alpha;
    }
    let color = match ramp.color_space() {
        GradientColorSpace::Srgb => color,
        GradientColorSpace::LinearSrgb => srgb_of_light(color),
        GradientColorSpace::Oklab => {
            let cones = TO_CONES * color;
            srgb_of_light(TO_LIGHT * (cones * cones * cones))
        }
    };
    color.extend(alpha)
}

/// [`linear_to_srgb`] of three channels at once. Up to 1 the power is a polynomial in the fourth
/// root of a channel, off by 1e-5 at most: three calls of `powf` cost as much as the rest of a
/// point.
fn srgb_of_light(light: Vec3A) -> Vec3A {
    let magnitude = light.abs();
    if magnitude.max_element() > 1.0 {
        return light.map(linear_to_srgb);
    }
    let root = magnitude.sqrt().sqrt();
    let curve = [
        0.272_752_26,
        -0.557_555_7,
        1.244_213_9,
        0.164_974,
        -0.061_629_705,
    ]
    .into_iter()
    .fold(Vec3A::splat(-0.062_758_99), |sum, factor| {
        sum * root + factor
    });
    let straight = magnitude.cmple(Vec3A::splat(0.003_130_8));
    Vec3A::select(straight, 12.92 * magnitude, curve).copysign(light)
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Offset;
    use flui_painting::paint::TileMode;

    use super::*;

    /// `ramp` packed for a draw of `pixels` in a frame that recorded nothing yet.
    fn pack(ramps: &mut Ramps, ramp: &ColorRamp, opacity: f32, pixels: f64) -> PackedRamp {
        let budget = RecordingBudget::default_frame();
        let packed = ramps.pack(&linear(ramp.clone()), opacity, pixels, &budget);
        packed.expect("a gradient")
    }

    fn linear(ramp: ColorRamp) -> Shader {
        Shader::linear_gradient(Offset::ZERO, Offset::new(1.0, 0.0), ramp, TileMode::Clamp)
    }

    /// The mix of `points` at `at`, as `mixGradientPoints` makes it.
    fn mix(points: &[Vec4], at: f64) -> [f32; 4] {
        let steps = points.len() - 1;
        let place = at * steps as f64;
        let before = (place as usize).min(steps - 1);
        let share = (place - before as f64) as f32;
        let (from, to) = (points[before], points[before + 1]);
        from.lerp(to, share).to_array()
    }

    /// How far the mixes of `points` are from `ramp`, weighed by alpha, at 4001 places.
    fn furthest(ramp: &ColorRamp, points: &[Vec4]) -> f32 {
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

    /// The channels of light are encoded as one at a time is, from below zero to above one.
    #[test]
    fn light_is_encoded_by_three() {
        for step in -5000..=5000_i16 {
            let light = Vec3A::new(0.5, 1.2, -0.03) * (f32::from(step) / 5000.0);
            let off = srgb_of_light(light) - light.map(linear_to_srgb);
            assert!(off.abs().max_element() < 1.2e-5, "{light}: {off}");
        }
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
        let light = |level| Color::display_p3(level, level, level, 1.0);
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
            // The middle of a step of these lies nearer its chord than what is beside it.
            (
                "light from below zero to above it",
                even(vec![light(-0.5), light(0.5)]).in_color_space(GradientColorSpace::LinearSrgb),
                256,
            ),
            (
                "crossing its chord",
                even(vec![
                    Color::rgba(50, 165, 156, 83),
                    Color::rgba(154, 162, 163, 52),
                ]),
                4,
            ),
            (
                "crossing its chord, opaque",
                even(vec![Color::rgb(4, 38, 25), Color::rgb(99, 134, 79)])
                    .in_alpha(GradientAlpha::Straight),
                16,
            ),
        ] {
            let points = lay_points(&ramp, MOST_STEPS).unwrap_or_else(|| panic!("{what}"));
            let off = furthest(&ramp, &points);
            assert!(off <= 1.05 * TOLERANCE, "{what}: off by {off}");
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
            let packed = pack(&mut Ramps::default(), &ramp, 1.0, 1e9);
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
        let ramp = ColorRamp::from([Color::BLACK, Color::WHITE]);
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
                let packed = pack(&mut ramps, &ramp, 0.5, pixels);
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

    /// A ramp drawn again gives the points it was given, from either generation, and two ramps with
    /// one hash each their own.
    #[test]
    fn a_ramp_drawn_again_is_not_laid_out_again() {
        let mut ramps = Ramps::default();
        let (first, second) = (Color::BLACK, Color::WHITE);
        let (one, other) = (
            ColorRamp::from([first, second]),
            ColorRamp::from([second, first]),
        );
        let laid = |ramps: &mut Ramps, ramp| ramps.points(ramp, MOST_STEPS).expect("points").0;
        let points = laid(&mut ramps, &one);
        assert!(Arc::ptr_eq(&points, &laid(&mut ramps, &one)));
        ramps.old = std::mem::take(&mut ramps.young);
        assert!(Arc::ptr_eq(&points, &laid(&mut ramps, &one)));
        assert!(ramps.old.ramps.is_empty() && ramps.young.ramps.contains_key(&hash_of(&one)));

        let known_ramp = ramps
            .young
            .ramps
            .remove(&hash_of(&one))
            .expect("it is known");
        ramps.young.ramps.insert(hash_of(&other), known_ramp);
        let bytes = |points: &[GradientStop]| bytemuck::cast_slice::<_, u8>(points).to_vec();
        assert_ne!(bytes(&laid(&mut ramps, &other)), bytes(&points));
    }

    /// Where a premultiplied ramp has no alpha its point has the colour it fades to there, at an
    /// end and between its stops, and that of a straight one the stop's own.
    #[test]
    fn a_fade_keeps_its_hue_to_the_end() {
        let (pink, gone) = (Color::rgb(236, 72, 153), Color::rgba(0, 0, 0, 0));
        let hue = |color: Vec4| Vec3A::from_vec4(color);
        let pink_hue = hue(Vec4::from(pink.to_rgba_f32_array()));
        for (ramp, at) in [
            (ColorRamp::from([pink, gone]), 1.0),
            (ColorRamp::from([gone, pink]), 0.0),
            (ColorRamp::from([pink, gone, pink]), 0.5),
        ] {
            let point = |ramp: &ColorRamp| Sampler::new(ramp).point(at);
            let faded = point(&ramp);
            assert_eq!(faded.w, 0.0);
            assert!(hue(faded).abs_diff_eq(pink_hue, 0.01), "{faded}");
            assert_eq!(point(&ramp.in_alpha(GradientAlpha::Straight)), Vec4::ZERO);
        }
    }

    /// What a draw shows does not depend on what was drawn before it: a ramp seen for the first time
    /// has the points of one that is known, whatever was asked of it then.
    #[test]
    fn a_known_ramp_is_drawn_as_a_new_one() {
        let grey = |value| Color::rgb(value, value, value);
        let (light, dark) = (grey(243), grey(229));
        for ramp in [
            ColorRamp::from([(0.0, light), (0.0, light), (1.0, dark), (1.0, dark)]),
            ColorRamp::from([Color::BLACK, Color::WHITE]),
            ColorRamp::from([Color::RED, Color::BLUE]),
            ColorRamp::from([(0.0, light), (0.5, light), (0.5, dark), (1.0, dark)]),
        ] {
            let seen = |ramps: &mut Ramps, most: u32| {
                let packed = pack(ramps, &ramp, 1.0, f64::from(most) * PIXELS_PER_STEP);
                (packed.encoding().bits(), packed.count())
            };
            let steps: Vec<u32> = [0, 1, 2, 3, 4, 63, 64, 255, 256].into();
            for first in &steps {
                let mut ramps = Ramps::default();
                let _ = seen(&mut ramps, *first);
                for most in &steps {
                    let new = seen(&mut Ramps::default(), *most);
                    assert_eq!(seen(&mut ramps, *most), new, "{ramp:?}: {first}, {most}");
                }
            }
        }
    }

    /// Points fill no more than half of what a frame may record, and the gradients past it keep
    /// their stops, so thousands more of them fit.
    #[test]
    fn points_fill_no_more_than_half_of_a_recording() {
        let shader = linear(ColorRamp::from([Color::RED, Color::BLUE]));
        let mut ramps = Ramps::default();
        let mut budget = RecordingBudget::new(1 << 20, 1000);
        let mut table = BudgetVec::new();
        let mut taken = [0, 0];
        while budget.charges().elements < 990 {
            let packed = ramps.pack(&shader, 1.0, 1e9, &budget).expect("a gradient");
            packed.append_to(&mut table, &mut budget);
            taken[usize::from(packed.encoding() == StopEncoding::EVEN)] += 1;
        }
        assert!(budget.error().is_none());
        assert_eq!(taken, [(990 - 3 * 129_u32).div_ceil(2), 3]);
    }

    /// A ramp of more stops than points could stand on is drawn by them, and is not kept.
    #[test]
    fn a_ramp_of_very_many_stops_is_not_kept() {
        let of = |stops: usize| {
            let at = |stop: usize| if stop < stops / 2 { 0.0 } else { 1.0 };
            let stop = |stop| ColorStop {
                at: at(stop),
                color: Color::RED,
            };
            ColorRamp::try_new((0..stops).map(stop)).expect("stops")
        };
        for (stops, count) in [(MOST_STOPS, 2), (MOST_STOPS + 1, MOST_STOPS + 1)] {
            let mut ramps = Ramps::default();
            let packed = pack(&mut ramps, &of(stops), 1.0, 1e9);
            assert_eq!(packed.count() as usize, count);
            assert_eq!(ramps.bytes() == 0, stops > MOST_STOPS);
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
            let _ = pack(&mut ramps, &ramp(green), 1.0, 1e9);
            // The first is drawn beside each of the others.
            let _ = pack(&mut ramps, &ramp(0), 1.0, 1e9);
            assert!(known(&ramps, &ramp(green)) && known(&ramps, &ramp(0)));
            for generation in [&ramps.young, &ramps.old] {
                let weigh = |known_ramp: &KnownRamp| known_ramp.bytes();
                assert_eq!(
                    generation.ramps.values().map(weigh).sum::<usize>(),
                    generation.bytes
                );
                assert!(generation.bytes < Generation::MOST_BYTES + 8 * 1024);
            }
        }
        assert!(!known(&ramps, &ramp(1)), "the ones drawn long ago are gone");
        ramps.release();
        assert_eq!(ramps.bytes(), 0);
    }
}
