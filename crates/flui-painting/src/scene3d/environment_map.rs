//! What a scene's surroundings look like in a surface of each roughness: a cube of radiance whose
//! levels are blurred by the lobe the surface reflects with (ADR-0569).

use std::{f32::consts::TAU, num::NonZeroU64, sync::Arc};

use flui_foundation::AtomicIdMint;

use super::radiance::{EnvironmentMapError, Equirect, RadianceSh9};
use crate::paint::Image;

mod cube;

use cube::{CubeLevel, FACES, FramedLevel, Radiance, texel_direction, texel_solid_angle};

static ENVIRONMENT_MAP_MINT: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

/// The texels a side of a face of the sharpest level has at most.
const MAX_FACE: u32 = 256;
/// The texels a side of a face of the sharpest level has at least, so that a map of a small image
/// has levels enough between a mirror and a matt surface.
const MIN_FACE: u32 = 64;
/// The texels a side of a face of the last level has, which roughness 1 reads: its lobe is far
/// wider than one of them.
const LAST_FACE: u32 = 8;
/// The roughness from which a level is summed over every texel of the source level with faces of
/// [`INTEGRATED_FACE`]; a sharper level reads [`LOBE_SAMPLES`] of its lobe.
const INTEGRATED_ROUGHNESS: f32 = 0.5;
/// The texels a side of a face of that source level has: 5.6 degrees each, narrow beside the lobe.
const INTEGRATED_FACE: u32 = 16;
/// The directions a texel of a level reads its lobe from.
const LOBE_SAMPLES: usize = 32;
/// How much wider than its share of the lobe a sample reads: the constant `K` of Filament's
/// pre-filtered importance sampling.
const SAMPLE_OVERLAP: f32 = 4.0;
/// The most radiance a texel holds, the largest value of `RGB9E5`.
const MAX_RADIANCE: f32 = 65_408.0;

/// The surroundings of a scene as its surfaces reflect them: what a smooth metal mirrors, and what
/// a rougher one sees of it, blurred by its lobe.
///
/// Building one reads the whole image and filters it, 50 ms to 0.3 s of work that no
/// frame repeats: build it once, off the UI thread where the application has a worker, and hand
/// clones to the scenes. A clone shares the texels.
///
/// Give it to a scene with
/// [`EnvironmentLight3d::from_map`](super::EnvironmentLight3d::from_map).
#[derive(Clone)]
pub struct EnvironmentMap {
    shared: Arc<FilteredFace>,
}

struct FilteredFace {
    id: NonZeroU64,
    content_hash: u64,
    face: u32,
    /// The texels in `RGB9E5`, level after level from the sharpest, each its six faces in the
    /// order `+X -X +Y -Y +Z -Z`, rows from the top.
    texels: Box<[u32]>,
    radiance: RadianceSh9,
}

impl std::fmt::Debug for EnvironmentMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvironmentMap")
            .field("id", &self.shared.id)
            .field("face", &self.shared.face)
            .field("levels", &self.level_count())
            .finish_non_exhaustive()
    }
}

impl PartialEq for EnvironmentMap {
    fn eq(&self, other: &Self) -> bool {
        self.shared.id == other.shared.id
            || (self.shared.content_hash == other.shared.content_hash
                && self.shared.face == other.shared.face
                && self.shared.texels == other.shared.texels
                && self.shared.radiance == other.shared.radiance)
    }
}

impl EnvironmentMap {
    /// Filters an equirectangular image, read as [`RadianceSh9::try_from_equirect`] reads it: its
    /// top row is `+Y` and its centre column looks along `-Z`.
    ///
    /// The faces of the sharpest level are a quarter of the image wide, a power of two between 64
    /// and 256. Radiance below zero, which an image wider than sRGB can hold, reflects as none.
    ///
    /// # Errors
    /// As [`RadianceSh9::try_from_equirect`], and [`EnvironmentMapError::IdExhausted`] where the
    /// process made all the maps it can name.
    pub fn try_from_equirect(image: &Image) -> Result<Self, EnvironmentMapError> {
        let equirect = Equirect::try_new(image)?;
        let quarter = u32::try_from(equirect.width / 4).unwrap_or(u32::MAX);
        let face = quarter.clamp(MIN_FACE, MAX_FACE);
        let face = 1 << face.ilog2();

        let mut sources = vec![CubeLevel::from_equirect(&equirect, face)];
        while let Some(last) = sources.last().filter(|level| level.face() > 1) {
            sources.push(last.halved());
        }
        let framed: Vec<_> = sources.iter().map(FramedLevel::new).collect();
        let count = levels_of(face);
        let mut texels = Vec::with_capacity(texels_of(face, count));
        for level in 0..count {
            let roughness = level as f32 / (count - 1) as f32;
            let side = face >> level;
            let alpha = roughness * roughness;
            let filtered = match level {
                0 => None,
                _ if roughness >= INTEGRATED_ROUGHNESS => {
                    let source = &sources[(face / INTEGRATED_FACE).ilog2() as usize];
                    Some(integrated(source, side, alpha))
                }
                _ => Some(Lobe::new(alpha, face).filtered(&framed, side)),
            };
            let level = filtered.as_ref().unwrap_or(&sources[0]);
            texels.extend(
                level
                    .texels()
                    .iter()
                    .map(|&radiance| encode_rgb9e5(radiance)),
            );
        }
        let radiance = RadianceSh9::project(&equirect);
        let id = ENVIRONMENT_MAP_MINT
            .next()
            .map_err(|_| EnvironmentMapError::IdExhausted)?;
        Ok(Self {
            shared: Arc::new(FilteredFace {
                id,
                content_hash: content_hash(face, &texels, &radiance),
                face,
                texels: texels.into_boxed_slice(),
                radiance,
            }),
        })
    }

    /// The radiance as nine spherical-harmonic coefficients, which lights matt surfaces.
    #[must_use]
    pub fn radiance(&self) -> &RadianceSh9 {
        &self.shared.radiance
    }

    /// The name of this map in the process, which its clones share.
    #[must_use]
    pub fn id(&self) -> NonZeroU64 {
        self.shared.id
    }

    /// A hash of the map's texels, the same in every process.
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        self.shared.content_hash
    }

    /// The texels a side of a face of the sharpest level has.
    #[must_use]
    pub fn face_size(&self) -> u32 {
        self.shared.face
    }

    /// How many levels the map has. Level `i` holds what a surface of roughness
    /// `i / (level_count - 1)` reflects, in faces half as wide as the level before it.
    #[must_use]
    pub fn level_count(&self) -> u32 {
        levels_of(self.shared.face)
    }

    /// The texels of every level in `RGB9E5` (`wgpu`'s `Rgb9e5Ufloat`): level after level from the
    /// sharpest, each its six faces in the order `+X -X +Y -Y +Z -Z`, rows from the top.
    #[must_use]
    pub fn texels(&self) -> &[u32] {
        &self.shared.texels
    }
}

/// The levels of a map whose sharpest has faces of `face` texels.
const fn levels_of(face: u32) -> u32 {
    face.ilog2() - LAST_FACE.ilog2() + 1
}

/// The texels of the first `levels` levels.
fn texels_of(face: u32, levels: u32) -> usize {
    (0..levels)
        .map(|level| FACES * ((face >> level) as usize).pow(2))
        .sum()
}

/// One direction of a lobe around `+Z`, and the level of the source it reads there.
struct LobeSample {
    direction: [f32; 3],
    weight: f32,
    level: usize,
}

/// The directions a texel of one level reads: the light a surface seen head on reflects under the
/// GGX distribution of `alpha`, each weighed by its cosine (Karis 2013).
struct Lobe {
    samples: Vec<LobeSample>,
}

impl Lobe {
    /// The lobe of `alpha` over a source whose sharpest level has faces of `face` texels. A sample
    /// reads the level whose texel is [`SAMPLE_OVERLAP`] times the solid angle it stands for
    /// (Křivánek and Colbert 2008), so few of them hold a bright small light too.
    fn new(alpha: f32, face: u32) -> Self {
        let a2 = alpha * alpha;
        let texel = 2.0 * TAU / (FACES as f32 * (face * face) as f32);
        let mut samples = Vec::with_capacity(LOBE_SAMPLES);
        for index in 0..LOBE_SAMPLES {
            let u = (index as f32 + 0.5) / LOBE_SAMPLES as f32;
            let phi = TAU * radical_inverse(index as u32);
            let cos2 = (1.0 - u) / (1.0 + (a2 - 1.0) * u);
            let (cos_h, sin_h) = (cos2.sqrt(), (1.0 - cos2).max(0.0).sqrt());
            // The light the half vector mirrors the view into, the view along the normal.
            let n_dot_l = 2.0 * cos2 - 1.0;
            if n_dot_l <= 0.0 {
                continue;
            }
            let sin_l = 2.0 * cos_h * sin_h;
            let pdf = ggx(cos2, a2) / 4.0;
            let solid_angle = 1.0 / (LOBE_SAMPLES as f32 * pdf);
            samples.push(LobeSample {
                direction: [sin_l * phi.cos(), sin_l * phi.sin(), n_dot_l],
                weight: n_dot_l,
                level: (0.5 * (SAMPLE_OVERLAP * solid_angle / texel).log2())
                    .round()
                    .max(0.0) as usize,
            });
        }
        let total: f32 = samples.iter().map(|sample| sample.weight).sum();
        for sample in &mut samples {
            sample.weight /= total;
        }
        Self { samples }
    }

    /// What the lobe sees of `sources` around every direction of a level with faces of `side`.
    fn filtered(&self, sources: &[FramedLevel], side: u32) -> CubeLevel {
        let last = sources.len() - 1;
        CubeLevel::from_directions(side, |normal| {
            let (tangent, bitangent) = tangents(normal);
            let mut sum = Radiance::default();
            for sample in &self.samples {
                let [x, y, z] = sample.direction;
                let radiance =
                    sources[sample.level.min(last)].sample(std::array::from_fn(|axis| {
                        tangent[axis] * x + bitangent[axis] * y + normal[axis] * z
                    }));
                for (sum, radiance) in sum.iter_mut().zip(radiance) {
                    *sum += radiance * sample.weight;
                }
            }
            sum
        })
    }
}

/// How many lights [`integrated`] weighs at once: two of the narrowest vector registers, so that
/// the sums of one are not waited for by the next.
const LANES: usize = 8;

/// Some texels of a level as lights, an array for each of their parts so that a processor works on
/// all of them at once. The lights past the last texel have no size, and so no weight.
struct Lights {
    direction: [[f32; LANES]; 3],
    solid_angle: [f32; LANES],
    radiance: [[f32; LANES]; 3],
}

impl Lights {
    /// The texels of `source`.
    fn of(source: &CubeLevel) -> Vec<Self> {
        let count = source.texels().len();
        let first_of_each = (0..count).step_by(LANES);
        first_of_each
            .map(|first| {
                let mut lights = Self {
                    direction: [[0.0; LANES]; 3],
                    solid_angle: [0.0; LANES],
                    radiance: [[0.0; LANES]; 3],
                };
                for (lane, index) in (first..count.min(first + LANES)).enumerate() {
                    let direction = texel_direction(source.face(), index);
                    lights.solid_angle[lane] = texel_solid_angle(source.face(), index);
                    for axis in 0..3 {
                        lights.direction[axis][lane] = direction[axis];
                        lights.radiance[axis][lane] = source.texels()[index][axis];
                    }
                }
                lights
            })
            .collect()
    }
}

/// What the lobe of `alpha` sees around every direction of a level with faces of `side`, summed
/// over every texel of `source`.
fn integrated(source: &CubeLevel, side: u32, alpha: f32) -> CubeLevel {
    let a2 = alpha * alpha;
    let lights = Lights::of(source);
    CubeLevel::from_directions(side, |[x, y, z]| {
        let mut sums = [[0.0_f32; LANES]; 3];
        let mut totals = [0.0_f32; LANES];
        for lights in &lights {
            let [across, up, along] = &lights.direction;
            let weights: [f32; LANES] = std::array::from_fn(|lane| {
                // A light behind the surface weighs nothing.
                let n_dot_l = (x * across[lane] + y * up[lane] + z * along[lane]).max(0.0);
                // The half vector lies halfway between the light and the normal.
                ggx(0.5 + 0.5 * n_dot_l, a2) * n_dot_l * lights.solid_angle[lane]
            });
            totals = add(totals, weights);
            for (sums, radiance) in sums.iter_mut().zip(&lights.radiance) {
                *sums = add(
                    *sums,
                    std::array::from_fn(|lane| radiance[lane] * weights[lane]),
                );
            }
        }
        let total: f32 = totals.iter().sum();
        let [red, green, blue] = sums.map(|sums| sums.iter().sum::<f32>() / total);
        [red, green, blue, 0.0]
    })
}

fn add(a: [f32; LANES], b: [f32; LANES]) -> [f32; LANES] {
    std::array::from_fn(|lane| a[lane] + b[lane])
}

/// The GGX distribution at a half vector whose cosine to the normal, squared, is `cos2`.
#[inline]
fn ggx(cos2: f32, a2: f32) -> f32 {
    let denominator = cos2 * (a2 - 1.0) + 1.0;
    a2 / (std::f32::consts::PI * denominator * denominator)
}

/// The base-2 van der Corput sequence.
fn radical_inverse(index: u32) -> f32 {
    index.reverse_bits() as f32 / 4_294_967_296.0
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Two unit vectors that make a right-handed frame with the unit `normal`, which no direction
/// leaves without length (Duff and others 2017).
fn tangents([x, y, z]: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let sign = 1.0_f32.copysign(z);
    let share = -1.0 / (sign + z);
    let skew = x * y * share;
    (
        [1.0 + sign * x * x * share, sign * skew, -sign * x],
        [skew, sign + y * y * share, -y],
    )
}

/// `red`, `green` and `blue` as nine bits a channel over one exponent of five (`RGB9E5`), to the nearest.
fn encode_rgb9e5([red, green, blue, _]: Radiance) -> u32 {
    let rgb = [red, green, blue].map(|value| value.clamp(0.0, MAX_RADIANCE));
    let largest = rgb[0].max(rgb[1]).max(rgb[2]);
    if largest <= 0.0 {
        return 0;
    }
    // The exponent of the largest, biased by 15, one more where nine bits round past the last.
    let mut exponent = floor_log2(largest).max(-16) + 16;
    // How many steps of nine bits make one: a power of two, so to multiply by it is exact.
    let steps = |exponent: i32| f32::from_bits(((24 - exponent + 127) as u32) << 23);
    if rounded(largest * steps(exponent)) >= 512 {
        exponent += 1;
    }
    let steps = steps(exponent);
    let [r, g, b] = rgb.map(|value| rounded(value * steps));
    r | g << 9 | b << 18 | (exponent as u32) << 27
}

/// The whole part of the base-2 logarithm of a positive `value`, which its exponent is; below the
/// least normal number, -127.
fn floor_log2(value: f32) -> i32 {
    (value.to_bits() >> 23) as i32 - 127
}

/// `value`, which is not below zero, to the nearest whole number, a half upwards. `f32::round` is
/// a call into the C library where the processor is not known to have the instruction.
fn rounded(value: f32) -> u32 {
    let whole = value as u32;
    whole + u32::from(value - whole as f32 >= 0.5)
}

fn content_hash(face: u32, texels: &[u32], radiance: &RadianceSh9) -> u64 {
    use std::hash::Hasher;

    let mut hasher = rustc_hash::FxHasher::default();
    hasher.write_u32(face);
    for texel in texels {
        hasher.write_u32(*texel);
    }
    for value in radiance.coefficients().iter().flatten() {
        hasher.write_u32(value.to_bits());
    }
    hasher.finish()
}
