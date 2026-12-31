//! What the elements of a view were turned into for mode 0 to pack them better, and the way back.

/// A `filter` of the extension.
#[derive(Clone, Copy)]
pub(super) enum Filter {
    /// Directions, by where they meet an octahedron.
    Octahedral,
    /// Rotations, without their largest part.
    Quaternion,
    /// Floats, as whole numbers and powers of two.
    Exponential,
    /// Colours, as luma and two chromas.
    Color,
}

impl Filter {
    /// The filter called `name` where it takes elements of `stride` bytes.
    pub(super) fn try_new(name: &str, stride: usize) -> Option<Self> {
        match (name, stride) {
            ("OCTAHEDRAL", 4 | 8) => Some(Self::Octahedral),
            ("QUATERNION", 8) => Some(Self::Quaternion),
            ("EXPONENTIAL", _) => Some(Self::Exponential),
            ("COLOR", 4 | 8) => Some(Self::Color),
            _ => None,
        }
    }

    /// Turns `elements` of `stride` bytes back.
    pub(super) fn apply(self, elements: &mut [u8], stride: usize) {
        match self {
            Self::Octahedral if stride == 4 => {
                for element in elements.as_chunks_mut::<4>().0 {
                    let stored = element.map(|part| f64::from(part.cast_signed()));
                    let [x, y, z] = direction(stored).map(|part| (part * 127.0).round() as i8);
                    *element = [x, y, z, element[3].cast_signed()].map(i8::cast_unsigned);
                }
            }
            Self::Octahedral => shorts(elements, |stored| {
                let [x, y, z] = direction(stored.map(f64::from)).map(share);
                [x, y, z, stored[3]]
            }),
            Self::Quaternion => shorts(elements, rotation),
            Self::Color if stride == 4 => {
                for element in elements.as_chunks_mut::<4>().0 {
                    let [luma, orange, green, alpha] = *element;
                    let chromas = [orange, green].map(|chroma| i32::from(chroma.cast_signed()));
                    let shares = color(luma.into(), chromas, alpha.into(), 255.0);
                    *element = shares.map(|share| share as u8);
                }
            }
            Self::Color => shorts(elements, |stored| {
                let [luma, .., alpha] = stored.map(|part| i32::from(part.cast_unsigned()));
                let chromas = [stored[1], stored[2]].map(i32::from);
                let shares = color(luma, chromas, alpha, 65_535.0);
                shares.map(|share| (share as u16).cast_signed())
            }),
            Self::Exponential => {
                for float in elements.as_chunks_mut::<4>().0 {
                    let stored = i32::from_le_bytes(*float);
                    let (power, whole) = (stored >> 24, (stored << 8) >> 8);
                    let value = f64::from(whole) * 2.0_f64.powi(power);
                    *float = (value as f32).to_le_bytes();
                }
            }
        }
    }
}

/// `part` of one as a short, the nearest.
fn share(part: f64) -> i16 {
    (part * 32_767.0).round() as i16
}

/// Has `of` answer each four shorts of `elements`.
fn shorts(elements: &mut [u8], of: impl Fn([i16; 4]) -> [i16; 4]) {
    for element in elements.as_chunks_mut::<8>().0 {
        let stored =
            std::array::from_fn(|at| i16::from_le_bytes([element[at * 2], element[at * 2 + 1]]));
        for (bytes, part) in element.as_chunks_mut::<2>().0.iter_mut().zip(of(stored)) {
            *bytes = part.to_le_bytes();
        }
    }
}

/// The direction that meets the octahedron at `x` and `y`, in shares of `one`.
fn direction([x, y, one, _]: [f64; 4]) -> [f64; 3] {
    let (x, y) = (x / one, y / one);
    let z = 1.0 - x.abs() - y.abs();
    // The far half is folded over the corners of the near one.
    let folded = z.min(0.0);
    let (x, y) = (x - folded.copysign(x), y - folded.copysign(y));
    let length = (x * x + y * y + z * z).sqrt();
    [x / length, y / length, z / length]
}

/// The rotation of which `stored` has the three smaller parts, in the order they follow the largest, and which
/// part that is.
fn rotation([x, y, z, scale]: [i16; 4]) -> [i16; 4] {
    let one = f64::from(scale | 3);
    let smaller = [x, y, z].map(|part| f64::from(part) / one * std::f64::consts::FRAC_1_SQRT_2);
    let rest: f64 = smaller.iter().map(|part| part * part).sum();
    let largest = (1.0 - rest).max(0.0).sqrt();
    let mut parts = [largest, smaller[0], smaller[1], smaller[2]].map(share);
    parts.rotate_right((scale & 3) as usize);
    parts
}

/// The four shares of `most` of the colour with `luma`, the chromas from blue to orange and from purple to green,
/// and `alpha`, whose highest bit says how many bits the numbers have.
fn color(luma: i32, [orange, green]: [i32; 2], alpha: i32, most: f32) -> [f32; 4] {
    let bits = alpha.cast_unsigned().bit_width();
    let whole = (1 << bits) - 1;
    let alpha = ((alpha << 1) & whole) | (alpha & 1);
    let shares = [
        luma + orange - green,
        luma + green,
        luma - orange - green,
        alpha,
    ];
    // There is no colour of no bits: it is black.
    shares.map(|share| {
        (share as f32 * most / whole.max(1) as f32 + 0.5)
            .floor()
            .clamp(0.0, most)
    })
}
