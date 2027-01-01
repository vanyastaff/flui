//! The image of a glyph the host draws (ADR-0644 §5): a mask, a picture, or a distance field of a mask.

use super::host_glyphs::{HostGlyph, HostGlyphs};
use super::key::GlyphKey;
use super::{FieldFineness, GlyphContent, GlyphImage};

/// The longest side of an image taken from a host, in pixels.
const MAX_AXIS: u32 = 2048;

/// The image of `glyph` for `key`, a distance field no finer than `finest`.
///
/// The stripes of an LCD pixel are not asked for: a host draws for the whole pixel.
pub(super) fn image(
    host: &dyn HostGlyphs,
    glyph: &HostGlyph<'_>,
    key: GlyphKey,
    finest: FieldFineness,
) -> Option<GlyphImage> {
    let synthesis = key.synthesis();
    let size = key.size();
    let draw = |size: f32, offset: f32| {
        let image = host.draw(glyph, size, offset, synthesis.skew_degrees)?;
        let wanted = if glyph.in_colour {
            GlyphContent::Color
        } else {
            GlyphContent::Mask
        };
        let fits = image.width() <= MAX_AXIS && image.height() <= MAX_AXIS;
        (image.content() == wanted && fits).then_some(image)
    };
    if glyph.in_colour {
        // A picture is seen on any ground.
        return if synthesis.halo == 0 {
            draw(size, key.x_bin().offset())
        } else {
            GlyphImage::try_new(0, 0, 0, 0, GlyphContent::Mask, Vec::new()).ok()
        };
    }
    if key.msdf() {
        // A mask has no corners to tell, so the field is a plain one, and a Han letter has strokes too
        // thin for the coarsest.
        let fineness = if finest == FieldFineness::Once {
            finest
        } else {
            FieldFineness::Twice
        };
        #[expect(clippy::cast_precision_loss, reason = "one or two texels")]
        let finer = fineness.texels() as f32;
        let mask = draw(size * finer, 0.0)?;
        let range = GlyphContent::MSDF_PX_RANGE * finer;
        let halo = synthesis.halo_width(size) * finer;
        let field = DistanceField::around(&mask, range / 2.0 + halo)?;
        return field.image(GlyphContent::Msdf(fineness), |distance| {
            [byte(0.5 + (distance + halo) / range); 4]
        });
    }
    let mask = draw(size, key.x_bin().offset())?;
    let halo = synthesis.halo_width(size);
    if halo > 0.0 {
        return DistanceField::around(&mask, halo + 1.0)?
            .image(GlyphContent::Mask, |distance| [byte(0.5 + distance + halo)]);
    }
    Some(mask)
}

fn byte(share: f32) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to a byte"
    )]
    let byte = (share.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

/// How far the middle of each pixel is inside the edge of a mask, in pixels; outside it is negative.
struct DistanceField {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    distances: Vec<f32>,
}

impl DistanceField {
    /// The distances in and about `mask`, as far as `reach` past it.
    fn around(mask: &GlyphImage, reach: f32) -> Option<Self> {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a few pixels"
        )]
        let pad = reach.ceil() as u32;
        if mask.width() == 0 || mask.height() == 0 {
            return Some(Self {
                left: 0,
                top: 0,
                width: 0,
                height: 0,
                distances: Vec::new(),
            });
        }
        let inner = usize::try_from(mask.width()).ok()?;
        let width = usize::try_from(mask.width() + 2 * pad).ok()?;
        let height = usize::try_from(mask.height() + 2 * pad).ok()?;
        // The squares of the distances to the nearest pixel inside, and to the nearest outside. A pixel
        // the edge crosses tells by its coverage how far from its middle the edge lies.
        let mut outside = vec![FAR; width * height];
        let mut inside = vec![0.0; width * height];
        let start = usize::try_from(pad).ok()?;
        for (row, coverage) in mask.data().chunks_exact(inner).enumerate() {
            let at = (row + start) * width + start;
            for (at, coverage) in (at..).zip(coverage) {
                let to_edge = 0.5 - f32::from(*coverage) / 255.0;
                match *coverage {
                    0 => {}
                    u8::MAX => (outside[at], inside[at]) = (0.0, FAR),
                    _ => {
                        outside[at] = to_edge.max(0.0).powi(2);
                        inside[at] = (-to_edge).max(0.0).powi(2);
                    }
                }
            }
        }
        spread(&mut outside, width, height);
        spread(&mut inside, width, height);
        let distances = outside
            .iter()
            .zip(&inside)
            .map(|(outside, inside)| inside.sqrt() - outside.sqrt());
        Some(Self {
            left: mask.left().checked_sub_unsigned(pad)?,
            top: mask.top().checked_add_unsigned(pad)?,
            width,
            height,
            distances: distances.collect(),
        })
    }

    fn image<const N: usize>(
        &self,
        content: GlyphContent,
        texel: impl Fn(f32) -> [u8; N],
    ) -> Option<GlyphImage> {
        let data = self.distances.iter().flat_map(|distance| texel(*distance));
        let side = |side: usize| u32::try_from(side).ok();
        let (width, height) = (side(self.width)?, side(self.height)?);
        GlyphImage::try_new(self.left, self.top, width, height, content, data.collect()).ok()
    }
}

/// The square of a distance nothing in an image has.
const FAR: f32 = 1e12;

/// Gives each pixel the least sum of a pixel's value and the square of the distance to it: the exact
/// transform of Felzenszwalb and Huttenlocher, along the columns and then the rows.
fn spread(values: &mut [f32], width: usize, height: usize) {
    let longest = width.max(height);
    let mut line = vec![0.0; longest];
    let mut lowest = Vec::with_capacity(longest);
    for column in 0..width {
        for (held, value) in line.iter_mut().zip(values[column..].iter().step_by(width)) {
            *held = *value;
        }
        spread_line(&line[..height], &mut lowest, |at, value| {
            values[at * width + column] = value;
        });
    }
    for row in values.chunks_exact_mut(width) {
        line[..width].copy_from_slice(row);
        spread_line(&line[..width], &mut lowest, |at, value| row[at] = value);
    }
}

/// One line of [`spread`]. `lowest` is room for the parabolas that are lowest somewhere: where each stands
/// and from where on it is.
#[expect(
    clippy::cast_precision_loss,
    reason = "a place on a line of at most a few thousand pixels"
)]
fn spread_line(line: &[f32], lowest: &mut Vec<(usize, f32)>, mut give: impl FnMut(usize, f32)) {
    lowest.clear();
    for (at, value) in line.iter().enumerate() {
        let mut from = f32::NEG_INFINITY;
        while let Some((other, other_from)) = lowest.last() {
            let (x, o) = (at as f32, *other as f32);
            from = ((value + x * x) - (line[*other] + o * o)) / (2.0 * (x - o));
            if from > *other_from {
                break;
            }
            lowest.pop();
            from = f32::NEG_INFINITY;
        }
        lowest.push((at, from));
    }
    let mut stretch = lowest.iter().peekable();
    let mut current = 0;
    for at in 0..line.len() {
        while let Some((place, _)) = stretch.next_if(|(_, from)| *from <= at as f32) {
            current = *place;
        }
        let apart = at as f32 - current as f32;
        give(at, apart.mul_add(apart, line[current]));
    }
}
