//! What a draw reads of its image's texels ([`TexelRead`]).
//!
//! The map from an image draw's pixels to its texels is affine, so the footprint of a pixel,
//! the mip level it asks for, the points averaged along it and the texels a crop may take are
//! one answer for the whole draw. The host works it out here, in `f64`, and packs it into the
//! draw's instance; `texture_image.wgsl` follows it at every pixel and decides nothing
//! (ADR-0501 §2).

use flui_painting::paint::{BlendMode, FilterQuality};

/// How a draw filters its image: its [`FilterQuality`] over the levels its texture has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ImageSampling {
    minify_filter: MinifyFilter,
    /// `FilterQuality::High`: the Mitchell cubic of level zero where the draw magnifies
    /// along both axes (ADR-0457 §1).
    cubic: bool,
}

/// How a draw that the cubic does not magnify reads its image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MinifyFilter {
    /// The nearest texel of level zero.
    Nearest,
    /// Four texels of level zero.
    Bilinear,
    /// The first `levels` levels: trilinear, with up to four points along the longer axis
    /// of a pixel's footprint.
    Trilinear { levels: u32 },
}

impl ImageSampling {
    /// The sampling of a draw at `quality` over a texture of `levels` levels, `None` where
    /// it has level zero alone.
    pub(crate) fn new(quality: FilterQuality, levels: Option<u32>) -> Self {
        let minify_filter = match (quality, levels) {
            (FilterQuality::None, _) => MinifyFilter::Nearest,
            (FilterQuality::Medium | FilterQuality::High, Some(levels)) => {
                MinifyFilter::Trilinear { levels }
            }
            _ => MinifyFilter::Bilinear,
        };
        Self {
            minify_filter,
            cubic: quality == FilterQuality::High,
        }
    }
}

/// The texels a draw may read: whole texels of level zero of a texture `size` texels wide
/// and high, from `first` up to `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TexelWindow {
    pub(crate) size: [u32; 2],
    pub(crate) first: [u32; 2],
    pub(crate) end: [u32; 2],
    /// The end of the source's own texels at level zero; those up to `end` repeat them.
    own_end: [u32; 2],
}

impl TexelWindow {
    /// The window of `[left, top, right, bottom]` texels in a texture of `size`, widened to
    /// one texel and cut to the texture.
    pub(crate) fn new(size: [u32; 2], texels: [f64; 4]) -> Self {
        let axis = |start: f64, end: f64, size: u32| {
            // Saturating float-to-int casts.
            let first = (start.round() as u32).min(size.saturating_sub(1));
            (first, (end.round() as u32).clamp(first + 1, size.max(1)))
        };
        let (left, right) = axis(texels[0], texels[2], size[0]);
        let (top, bottom) = axis(texels[1], texels[3], size[1]);
        Self {
            size,
            first: [left, top],
            end: [right, bottom],
            own_end: [right, bottom],
        }
    }

    /// The texels of the next level of the chain that take nothing from the texels beside
    /// this window (`mipmap_downsample.wgsl`; the repeats past an image stand for it), or `None`
    /// where one axis has none. A `KTX2` image brings
    /// levels of its author's, whose filter may have reached further.
    fn halved(self) -> Option<Self> {
        let axis = |axis: usize| -> Option<(u32, u32, u32)> {
            let (size, first, end) = (self.size[axis], self.first[axis], self.end[axis]);
            let half = (size / 2).max(1);
            // Texel `t` of the next level covers texels `2t` and `2t + 1`, and along an odd
            // side a part of `2t + 2`; a side of one texel is its own next level.
            let reach = if size == 1 { 1 } else { 2 + size % 2 };
            let start = first.div_ceil(2);
            let past = (end + 2).saturating_sub(reach) / 2;
            (start < past).then_some((half, start, past))
        };
        let (x, y) = (axis(0)?, axis(1)?);
        Some(Self {
            size: [x.0, y.0],
            first: [x.1, y.1],
            end: [x.2, y.2],
            own_end: self.own_end,
        })
    }

    /// This window with the texels up to `end` after it, which repeat its last ones
    /// (`CachedTexture::texels_held`): a read may take them, and they show nothing new.
    pub(crate) fn repeated_to(self, end: [u32; 2]) -> Self {
        Self { end, ..self }
    }

    /// Whether this window of some level holds enough of `source` of level zero to stand for
    /// it: three quarters of the span `source` has there, and a whole texel, or two texels, or
    /// all of it, along both axes. With fewer a texel would be stretched over the whole draw. Repeats are no part
    /// of the source, nor is the part of a texel they fill.
    fn stands_for(&self, source: &Self) -> bool {
        (0..2).all(|axis| {
            let scale = f64::from(self.size[axis]) / f64::from(source.size[axis]);
            let span = f64::from(source.own_end[axis] - source.first[axis]) * scale;
            let end = if source.own_end[axis] < source.end[axis] {
                f64::from(self.end[axis]).min(f64::from(source.own_end[axis]) * scale)
            } else {
                f64::from(self.end[axis])
            };
            end - f64::from(self.first[axis]) >= (span * 0.75).clamp(1.0, 2.0).min(span)
        })
    }

    /// The UV of the first and the last texel's centre, between which an interpolated read
    /// takes nothing from a texel past the window.
    fn centres(&self) -> [f32; 4] {
        let at = |texel: f64, axis: usize| (texel / f64::from(self.size[axis])) as f32;
        [
            at(f64::from(self.first[0]) + 0.5, 0),
            at(f64::from(self.first[1]) + 0.5, 1),
            at(f64::from(self.end[0]) - 0.5, 0),
            at(f64::from(self.end[1]) - 0.5, 1),
        ]
    }
}

/// The step in texels of level zero from a pixel of a draw to the next one, along a row of
/// the target and down a column.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Footprint {
    across: [f64; 2],
    down: [f64; 2],
}

impl Footprint {
    /// The footprint of a quad with the edges `x` and `y` in device pixels, over which a
    /// texture shows `texels` of its texels along each edge.
    pub(crate) fn new<Edge: Into<f64>>(x: [Edge; 2], y: [Edge; 2], texels: [f64; 2]) -> Self {
        let [xx, xy] = x.map(Into::into);
        let [yx, yy] = y.map(Into::into);
        let area = xx * yy - xy * yx;
        let step = |along: f64| {
            let step = along / area;
            if step.is_finite() { step } else { 0.0 }
        };
        Self {
            across: [step(yy * texels[0]), step(-xy * texels[1])],
            down: [step(-yx * texels[0]), step(xx * texels[1])],
        }
    }

    /// How many texels apart the pixels are in the direction they are closest in, however the draw
    /// is turned. An infinite step where the draw covers no pixels.
    pub(crate) fn finer_step(&self) -> f64 {
        let area = self.across[0] * self.down[1] - self.across[1] * self.down[0];
        let finer = area.abs() / self.largest();
        if finer > 0.0 { finer } else { f64::INFINITY }
    }

    /// The most texels a pixel's step covers in any direction.
    fn largest(&self) -> f64 {
        let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
        let xx = dot(self.across, self.across);
        let yy = dot(self.down, self.down);
        let xy = dot(self.across, self.down);
        (0.5 * (xx + yy + (xx - yy).hypot(2.0 * xy))).sqrt()
    }
}

/// The reads one pixel of a draw takes: up to four points along its footprint, at each one
/// level of the texture or two, and the texels it may take of each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TexelRead {
    /// The `READ_*` bits of `texture_image.wgsl`.
    pub(crate) bits: u32,
    /// The UV of the first and the last texel centre read of the nearer level.
    pub(crate) near: [f32; 4],
    /// The same of the level after it, read where [`Self::bits`] gives it a share.
    pub(crate) far: [f32; 4],
}

// The constants of the same names in `texture_image.wgsl`.
const READ_LEVEL_MASK: u32 = 15;
const READ_POINTS_SHIFT: u32 = 4;
const READ_ALONG_Y: u32 = 64;
const READ_KERNEL_SHIFT: u32 = 7;
const READ_OPAQUE: u32 = 512;
const READ_RANGED: u32 = 1024;
const READ_MODE_SHIFT: u32 = 11;
const READ_SIDES_SHIFT: u32 = 16;
const READ_ALPHA_ONLY: u32 = 1 << 20;
const READ_SHARE_SHIFT: u32 = 21;
/// The steps a share is told in: those of the bits from `READ_SHARE_SHIFT` up.
const SHARE_STEPS: f64 = 2048.0;
const KERNEL_NEAREST: u32 = 1;
const KERNEL_CUBIC: u32 = 2;

/// A share of a level under this one, or as near to the whole, reads one level: it moves a
/// colour by less than half a step of eight bits.
const LEAST_SHARE: f64 = 1.0 / 512.0;

impl TexelRead {
    /// Every texel of level zero, one point a pixel, as the texture's own sampler reads it.
    pub(crate) const WHOLE: Self = Self {
        bits: 0,
        near: [0.0, 0.0, 1.0, 1.0],
        far: [0.0; 4],
    };

    /// One point a pixel of level zero, inside `window`.
    pub(crate) fn within(window: TexelWindow) -> Self {
        Self {
            near: window.centres(),
            ..Self::WHOLE
        }
    }

    /// This read of the one texel nearest each point.
    #[must_use]
    pub(crate) const fn nearest(self) -> Self {
        Self {
            bits: self.bits | (KERNEL_NEAREST << READ_KERNEL_SHIFT),
            ..self
        }
    }

    /// This read of a texture whose alpha channel holds no alpha.
    #[must_use]
    pub(crate) const fn opaque(self) -> Self {
        Self {
            bits: self.bits | READ_OPAQUE,
            ..self
        }
    }

    /// This read of an image whose sample passes through its range where `ranged`
    /// (ADR-0477 §2).
    #[must_use]
    pub(crate) const fn through_range(self, ranged: bool) -> Self {
        Self {
            bits: self.bits | if ranged { READ_RANGED } else { 0 },
            ..self
        }
    }

    /// This read of the alpha alone, in all four channels, where `alpha_only`. The shader
    /// takes it on the way of an image with a range, so that no other image pays for the test.
    #[must_use]
    pub(crate) const fn of_alpha(self, alpha_only: bool) -> Self {
        Self {
            bits: self.bits
                | if alpha_only {
                    READ_RANGED | READ_ALPHA_ONLY
                } else {
                    0
                },
            ..self
        }
    }

    /// This read by a quad whose `sides`, one bit each, leave parts of pixels uncovered
    /// (ADR-0559 §1).
    #[must_use]
    pub(crate) const fn within_sides(self, sides: u32) -> Self {
        Self {
            bits: self.bits | (sides << READ_SIDES_SHIFT),
            ..self
        }
    }

    /// Whether a read packed in `bits` is by a quad with such a side ([`Self::within_sides`]).
    pub(crate) const fn has_smooth_sides(bits: u32) -> bool {
        bits & (15 << READ_SIDES_SHIFT) != 0
    }

    /// This read in a draw under `mode`, which a pipeline of two blend sources asks the draw for
    /// (ADR-0527 §2).
    #[must_use]
    pub(crate) fn blended(self, mode: BlendMode) -> Self {
        Self {
            bits: self.bits | (crate::shaders::keys::weighted_mode_number(mode) << READ_MODE_SHIFT),
            ..self
        }
    }

    /// This read in a quad that its own shader mixes by `mode` with a copy of what is under it
    /// (`texture_reading.wgsl`). The alpha of the texels chooses between what is there and the mixture
    /// where it `is_coverage`; the quad says so where another says what the level after its own holds.
    #[must_use]
    pub(crate) const fn mixed_with_a_copy(self, mode: BlendMode, is_coverage: bool) -> Self {
        Self {
            bits: self.bits | (crate::shaders::blend_mode_number(mode) << READ_MODE_SHIFT),
            far: [0.0, 0.0, if is_coverage { 1.0 } else { 0.0 }, 0.0],
            ..self
        }
    }

    /// How a draw of `footprint` reads the texels of `window` at `sampling`.
    pub(crate) fn new(sampling: ImageSampling, footprint: Footprint, window: TexelWindow) -> Self {
        let level_zero = Self::within(window);
        if sampling.cubic && footprint.largest() < 0.999 {
            return Self {
                bits: KERNEL_CUBIC << READ_KERNEL_SHIFT,
                ..level_zero
            };
        }
        let levels = match sampling.minify_filter {
            MinifyFilter::Nearest => {
                return Self {
                    bits: KERNEL_NEAREST << READ_KERNEL_SHIFT,
                    ..level_zero
                };
            }
            MinifyFilter::Bilinear => return level_zero,
            MinifyFilter::Trilinear { levels } => levels,
        };
        let across = footprint.across[0].hypot(footprint.across[1]);
        let down = footprint.down[0].hypot(footprint.down[1]);
        let longer = across.max(down);
        // A pixel over a texel or less reads one point of level zero. The margin is the
        // rounding of an edge to `f32`.
        if longer < 1.0 + 1e-4 {
            return level_zero;
        }
        let points = (longer / across.min(down).max(1e-6) - 0.05)
            .ceil()
            .clamp(1.0, 4.0);
        let lod = (longer / points).log2().max(0.0);
        // The levels up to the one after `lod` that hold texels of the source alone: past
        // the last of them a crop, a sprite or a nine-slice part would read its neighbours.
        let last = levels.clamp(1, READ_LEVEL_MASK + 1) - 1;
        let after = |level: u32, texels: TexelWindow| {
            (level < last)
                .then(|| texels.halved())
                .flatten()
                .filter(|next| next.stands_for(&window))
        };
        let (mut level, mut near) = (0, window);
        while f64::from(level + 1) <= lod
            && let Some(next) = after(level, near)
        {
            (level, near) = (level + 1, next);
        }
        let mut share = lod - f64::from(level);
        let mut far = (share >= LEAST_SHARE).then(|| after(level, near)).flatten();
        if let Some(next) = far
            && share > 1.0 - LEAST_SHARE
        {
            (level, near, far) = (level + 1, next, None);
        }
        if far.is_none() {
            share = 0.0;
        }
        let along = if across >= down { 0 } else { READ_ALONG_Y };
        Self {
            bits: level
                | ((points as u32 - 1) << READ_POINTS_SHIFT)
                | along
                | (((share * SHARE_STEPS) as u32) << READ_SHARE_SHIFT),
            near: near.centres(),
            far: far.map_or([0.0; 4], |far| far.centres()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The constants the host packs a read with are the ones the shader unpacks it with.
    #[test]
    fn a_read_is_packed_as_the_shader_unpacks_it() {
        let shader = crate::shaders::TEXTURE_SAMPLED.weighted;
        for (name, value) in [
            ("READ_LEVEL_MASK", READ_LEVEL_MASK),
            ("READ_POINTS_SHIFT", READ_POINTS_SHIFT),
            ("READ_ALONG_Y", READ_ALONG_Y),
            ("READ_KERNEL_SHIFT", READ_KERNEL_SHIFT),
            ("READ_OPAQUE", READ_OPAQUE),
            ("READ_RANGED", READ_RANGED),
            ("READ_MODE_SHIFT", READ_MODE_SHIFT),
            ("READ_SIDES_SHIFT", READ_SIDES_SHIFT),
            ("READ_ALPHA_ONLY", READ_ALPHA_ONLY),
            ("READ_SHARE_SHIFT", READ_SHARE_SHIFT),
            ("KERNEL_BILINEAR", 0),
            ("KERNEL_NEAREST", KERNEL_NEAREST),
            ("KERNEL_CUBIC", KERNEL_CUBIC),
        ] {
            assert_eq!(
                crate::shaders::wgsl_u32_const(shader, name),
                value,
                "{name}"
            );
        }
    }

    /// A [`TexelRead`] taken apart: its level, the share of the next one, its points, the
    /// axis they lie along and its kernel.
    #[derive(Debug, PartialEq)]
    struct Unpacked {
        level: u32,
        share: f64,
        points: u32,
        along_y: bool,
        kernel: u32,
    }

    fn unpacked(read: TexelRead) -> Unpacked {
        Unpacked {
            level: read.bits & READ_LEVEL_MASK,
            share: f64::from(read.bits >> READ_SHARE_SHIFT) / SHARE_STEPS,
            points: ((read.bits >> READ_POINTS_SHIFT) & 3) + 1,
            along_y: read.bits & READ_ALONG_Y != 0,
            kernel: (read.bits >> READ_KERNEL_SHIFT) & 3,
        }
    }

    const ONE_POINT_OF_LEVEL_ZERO: Unpacked = Unpacked {
        level: 0,
        share: 0.0,
        points: 1,
        along_y: false,
        kernel: 0,
    };

    /// The read of `texels` of a whole `size` image over a quad of `quad` device pixels.
    fn scaled(
        quality: FilterQuality,
        size: [u32; 2],
        texels: [f64; 4],
        quad: [f32; 2],
    ) -> TexelRead {
        let levels = size[0].max(size[1]).ilog2() + 1;
        TexelRead::new(
            ImageSampling::new(quality, Some(levels)),
            Footprint::new(
                [quad[0], 0.0],
                [0.0, quad[1]],
                [texels[2] - texels[0], texels[3] - texels[1]],
            ),
            TexelWindow::new(size, texels),
        )
    }

    /// An image at one texel a pixel, whole or cropped and of any size, reads one point of
    /// level zero at every quality: its own texels, through no coarser level. The quads are
    /// the ones whose edges round to `f32` past the source's own size.
    /// One axis magnified leaves the other's texels alone: no point is added along it.
    ///
    /// Red-check: compare the longer step with `1.0` in `TexelRead::new`.
    /// ```diff
    /// src/record/texel_read.rs
    /// -        if longer < 1.0 + 1e-4 {
    /// +        if longer < 1.0 {
    /// ```
    #[test]
    fn an_image_at_its_own_size_reads_its_own_texels() {
        for side in 1..=512_u32 {
            for start in [0.0, 3.0] {
                let texels = [start, start, f64::from(side), f64::from(side)];
                let extent = f64::from(side) - start;
                if extent <= 0.0 {
                    continue;
                }
                // The width of a quad placed far from the origin, as `f32` keeps it.
                let placed = |at: f64| ((at + extent) as f32) - (at as f32);
                for (quad, other) in [
                    (placed(0.0), 1.0),
                    (placed(1003.3), 1.0),
                    (placed(60000.7), 1.0),
                    // Past this the rounding of a small quad is a hundredth of a percent.
                    (placed(if side < 16 { 0.0 } else { 7000.7 }), 3.0),
                ] {
                    for quality in [FilterQuality::Medium, FilterQuality::High] {
                        let read = scaled(quality, [side, side], texels, [quad, quad * other]);
                        assert_eq!(
                            unpacked(read),
                            ONE_POINT_OF_LEVEL_ZERO,
                            "{side} from {start} at {quad} by {other}, {quality:?}"
                        );
                    }
                }
            }
        }
    }

    /// Halving an image reads its second level alone, and a scale between two levels both,
    /// each by its share.
    ///
    /// Red-check: read the next level for a share under `LEAST_SHARE`.
    /// ```diff
    /// src/record/texel_read.rs
    /// -        let mut far = (share >= LEAST_SHARE).then(|| after(level, near)).flatten();
    /// +        let mut far = (share > 0.0).then(|| after(level, near)).flatten();
    /// ```
    /// Red-check: keep the nearer level for a share that close to the whole.
    /// ```diff
    /// src/record/texel_read.rs
    /// -            && share > 1.0 - LEAST_SHARE
    /// +            && share > 1.0
    /// ```
    #[test]
    fn a_minified_image_reads_the_two_levels_about_its_scale() {
        let whole = [0.0, 0.0, 256.0, 256.0];
        let at = |quad| {
            unpacked(scaled(
                FilterQuality::Medium,
                [256, 256],
                whole,
                [quad, quad],
            ))
        };
        // The last two stand off a level by less than `LEAST_SHARE` and more than a step of a share,
        // as the rounding of a quad drawn far from the origin leaves them.
        for (quad, level) in [(128.0, 1), (64.0, 2), (32.0, 3), (128.05, 1), (127.95, 1)] {
            assert_eq!(
                at(quad),
                Unpacked {
                    level,
                    ..ONE_POINT_OF_LEVEL_ZERO
                }
            );
        }
        let between = at(100.0);
        assert_eq!((between.level, between.points), (1, 1));
        assert!((between.share - 2.56_f64.log2().fract()).abs() < 1.0 / SHARE_STEPS);
        // `Low` and `None` keep to level zero, whatever the scale.
        for (quality, kernel) in [(FilterQuality::Low, 0), (FilterQuality::None, 1)] {
            let read = scaled(quality, [256, 256], whole, [32.0, 32.0]);
            assert_eq!(
                unpacked(read),
                Unpacked {
                    kernel,
                    ..ONE_POINT_OF_LEVEL_ZERO
                }
            );
        }
    }

    /// A footprint stretched along one axis takes up to four points along it, at the level
    /// of its shorter one, and `High` takes the cubic only where both axes magnify.
    #[test]
    fn a_stretched_footprint_takes_points_along_its_longer_axis() {
        let whole = [0.0, 0.0, 256.0, 256.0];
        let read = |quad| unpacked(scaled(FilterQuality::High, [256, 256], whole, quad));
        for (quad, along_y) in [([64.0, 256.0], false), ([256.0, 64.0], true)] {
            assert_eq!(
                read(quad),
                Unpacked {
                    points: 4,
                    along_y,
                    ..ONE_POINT_OF_LEVEL_ZERO
                }
            );
        }
        assert_eq!(read([512.0, 512.0]).kernel, KERNEL_CUBIC);
        assert_eq!(read([512.0, 256.0]).kernel, 0);
        assert_eq!(read([512.0, 128.0]).kernel, 0);
    }

    /// The first and the last texel of level `level + 1` that depend on level `level`'s texels
    /// `first..end` alone, found by following what the generator reads for each.
    fn halved_by_hand(size: u32, first: u32, end: u32) -> Option<(u32, u32)> {
        let half = (size / 2).max(1);
        let inside: Vec<u32> = (0..half)
            .filter(|&texel| {
                // The part of the side texel `texel` covers, in fractions of `half`.
                let (from, to) = (texel * size, (texel + 1) * size);
                (0..size)
                    .filter(|other| other * half < to && (other + 1) * half > from)
                    .all(|other| (first..end).contains(&other))
            })
            .collect();
        Some((*inside.first()?, inside.last()? + 1))
    }

    /// The texels of the next level a crop may read are the ones the generator averages from
    /// the crop alone, for every crop of every size.
    ///
    /// Red-check: halve the bounds of `TexelWindow::halved` instead, and an odd size fails.
    /// ```diff
    /// src/record/texel_read.rs
    /// -            let start = first.div_ceil(2);
    /// -            let past = (end + 2).saturating_sub(reach) / 2;
    /// +            let start = first / 2;
    /// +            let past = end / 2;
    /// ```
    #[test]
    fn a_crop_of_the_next_level_holds_only_what_the_crop_holds() {
        for size in 1..=40 {
            for first in 0..size {
                for end in first + 1..=size {
                    let window = TexelWindow {
                        size: [size, 1],
                        first: [first, 0],
                        end: [end, 1],
                        own_end: [end, 1],
                    };
                    let halved = window.halved().map(|next| (next.first[0], next.end[0]));
                    assert_eq!(
                        halved,
                        halved_by_hand(size, first, end),
                        "{first}..{end} of {size}"
                    );
                }
            }
        }
    }

    /// A small crop reads no level deeper than the last that holds three quarters of its span
    /// there, or two texels, averaged from it alone: a sprite does not read its neighbours, and
    /// does not turn into one colour sooner than an image of its size would.
    #[test]
    fn a_crop_stops_at_the_last_level_that_stands_for_it() {
        let sprite = |texels, quad| {
            unpacked(scaled(
                FilterQuality::Medium,
                [256, 256],
                texels,
                [quad, quad],
            ))
        };
        // Sixteen texels on the grid of the chain are one texel of level four.
        assert_eq!(sprite([16.0, 16.0, 32.0, 32.0], 1.0).level, 4);
        // Off the grid by one texel, level two holds three of its four, and level three one
        // of its two.
        assert_eq!(sprite([17.0, 17.0, 33.0, 33.0], 1.0).level, 2);
        // A crop of one texel has no coarser level.
        assert_eq!(sprite([7.0, 7.0, 8.0, 8.0], 0.25).level, 0);
        // The whole image goes down to its last level.
        assert_eq!(sprite([0.0, 0.0, 256.0, 256.0], 1.0).level, 8);
    }

    /// The clamps of a read are the centres of the outermost texels it may take, at each of
    /// its levels.
    #[test]
    fn a_read_is_clamped_to_texel_centres_at_each_level() {
        let read = scaled(
            FilterQuality::Medium,
            [100, 100],
            [0.0, 0.0, 75.0, 75.0],
            [25.0, 25.0],
        );
        assert_eq!(unpacked(read).level, 1);
        // Level one of a side of 100 has 50 texels: 0..37 hold the crop alone.
        assert_eq!(read.near[0..2], [0.5 / 50.0; 2]);
        assert!((read.near[2] - 36.5 / 50.0).abs() < 1e-6);
        // Level two has 25, of which 18 do.
        assert!((read.far[2] - 17.5 / 25.0).abs() < 1e-6);
    }

    /// A quad without an area has no footprint to follow, and reads one point of level zero.
    #[test]
    fn a_quad_without_an_area_reads_level_zero() {
        let read = scaled(
            FilterQuality::Medium,
            [16, 16],
            [0.0, 0.0, 16.0, 16.0],
            [0.0, 4.0],
        );
        assert_eq!(unpacked(read), ONE_POINT_OF_LEVEL_ZERO);
    }
}
