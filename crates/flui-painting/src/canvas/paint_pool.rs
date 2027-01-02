//! The paints a canvas draws with, each held once: draws with equal paints share an
//! allocation, within a recording and from one recording to the next.
//!
//! A frame's paint records a run for each render object on one canvas, and the runs of a page
//! draw with the same few dozen paints in turn, so what the canvas remembers is worth more
//! than one run's paints. A shader may hold a caller's image, whose last drop must not wait
//! for a later recording: the paints that have one are let go with theirs.

use std::hash::{BuildHasher, Hash, Hasher};
use std::mem;
use std::sync::Arc;

use flui_foundation::geometry::Offset;
use rustc_hash::FxHasher;
use smallvec::SmallVec;

use crate::display_list::{Paint, paint_finite};
use crate::paint::{ImageShader, Shader};
use crate::styling::ColorRamp;

/// How many paints a canvas remembers at most, more than a page draws with and about 15 kB of
/// them. One that has met as many when a recording ends, as a canvas that paints a colour
/// animation does in time, forgets them all and begins again.
const KEPT: usize = 64;

/// How many of the paints met last are compared before any is hashed: a run draws with a few
/// in turn.
const RECENT: usize = 4;

/// Every paint a canvas has drawn with in its recording, and those without a shader it drew
/// with before, no two of them equal.
#[derive(Debug, Default)]
pub(super) struct PaintPool {
    paints: SmallVec<[InternedPaint; RECENT]>,
    /// Where the ones met last stand, the very last first.
    recent: SmallVec<[usize; RECENT]>,
    /// All of them by their hash, once they are more than [`KEPT`].
    index: Option<PaintIndex>,
    /// Whether one of them has a shader.
    shaded: bool,
}

/// A paint and whether every value of it is finite.
#[derive(Debug)]
struct InternedPaint {
    paint: Arc<Paint>,
    /// A few bits of it, for the paints that differ to be told apart without being read.
    hash: u32,
    finite: bool,
}

impl PaintPool {
    /// The allocation that holds `paint`, made where the canvas has not met it.
    pub(super) fn intern(&mut self, paint: &Paint) -> Arc<Paint> {
        let at = self.met_last(paint).unwrap_or_else(|| {
            if let Some(index) = &self.index {
                let key = index.key_for(paint);
                let found = index.at(key).find(|&at| self.holds(at, paint));
                found.unwrap_or_else(|| self.add_indexed(paint, key))
            } else {
                let hash = quick_hash(paint);
                self.paints
                    .iter()
                    .position(|met| met.hash == hash && *met.paint == *paint)
                    .unwrap_or_else(|| self.add_unindexed(paint, hash))
            }
        });
        self.meet(at);
        Arc::clone(&self.paints[at].paint)
    }

    /// Whether every value of `paint` is finite, answered when it was interned for one of the
    /// paints met last, as those an op names are.
    #[inline]
    pub(super) fn finite(&self, paint: &Arc<Paint>) -> bool {
        (self.recent.iter())
            .map(|&at| &self.paints[at])
            .find(|met| Arc::ptr_eq(&met.paint, paint))
            .map_or_else(|| paint_finite(paint), |met| met.finite)
    }

    /// Lets go of what the recording that ends here leaves no use for: its paints with a
    /// shader, and all of them where they are as many as [`KEPT`], with the room of more.
    pub(super) fn end_recording(&mut self) {
        let shaded = mem::take(&mut self.shaded);
        if self.paints.len() > KEPT {
            *self = Self::default();
        } else if self.paints.len() == KEPT {
            self.recent.clear();
            self.paints.clear();
        } else if shaded {
            self.recent.clear();
            self.paints.retain(|met| met.paint.shader.is_none());
        }
    }

    /// How many paints it has room for.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn room(&self) -> usize {
        self.paints.capacity()
    }

    fn holds(&self, at: usize, paint: &Paint) -> bool {
        *self.paints[at].paint == *paint
    }

    /// Where `paint` stands, if it is one of those met last.
    fn met_last(&self, paint: &Paint) -> Option<usize> {
        let mut recent = self.recent.iter().copied();
        recent.find(|&at| self.holds(at, paint))
    }

    /// Holds `paint` when `self.index` is already built, reusing its computed `key`.
    fn add_indexed(&mut self, paint: &Paint, key: u64) -> usize {
        let at = self.paints.len();
        self.shaded |= paint.shader.is_some();
        self.paints.push(InternedPaint {
            paint: Arc::new(paint.clone()),
            hash: 0,
            finite: paint_finite(paint),
        });
        if let Some(index) = &mut self.index {
            index.insert(key, at);
        }
        at
    }

    /// Holds `paint`, which is none of these and whose [`quick_hash`] is `hash`.
    fn add_unindexed(&mut self, paint: &Paint, hash: u32) -> usize {
        let at = self.paints.len();
        self.shaded |= paint.shader.is_some();
        self.paints.push(InternedPaint {
            paint: Arc::new(paint.clone()),
            hash,
            finite: paint_finite(paint),
        });
        if self.paints.len() > KEPT {
            let mut index = PaintIndex::default();
            for (at, met) in self.paints.iter().enumerate() {
                index.insert(index.key_for(&met.paint), at);
            }
            self.index = Some(index);
        }
        at
    }

    #[cfg(test)]
    fn find(&self, paint: &Paint, hash: u32) -> Option<usize> {
        match &self.index {
            Some(index) => index
                .at(index.key_for(paint))
                .find(|&at| self.holds(at, paint)),
            None => self
                .paints
                .iter()
                .position(|met| met.hash == hash && *met.paint == *paint),
        }
    }

    #[cfg(test)]
    fn add(&mut self, paint: &Paint, hash: u32) -> usize {
        if let Some(index) = &self.index {
            let key = index.key_for(paint);
            self.add_indexed(paint, key)
        } else {
            self.add_unindexed(paint, hash)
        }
    }

    /// Puts the paint at `at` first among the ones met last.
    fn meet(&mut self, at: usize) {
        match self.recent.iter().position(|&met| met == at) {
            Some(0) => {}
            Some(place) => self.recent[..=place].rotate_right(1),
            None => {
                self.recent.truncate(RECENT - 1);
                self.recent.insert(0, at);
            }
        }
    }
}

/// Half of a hash without a seed, for paints few enough to be looked through one by
/// one: those chosen to have the same are compared, [`KEPT`] of them at most.
fn quick_hash(paint: &Paint) -> u32 {
    let mut hasher = FxHasher::default();
    hash_paint(paint, &mut hasher);
    hasher.finish() as u32
}

/// Where the paints of each hash stand, once a canvas holds more than [`KEPT`] of them.
#[derive(Debug, Default)]
#[expect(
    clippy::disallowed_types,
    reason = "interns Paint values an application or its content supplies, so the table keeps SipHash's random seed against chosen collisions"
)]
struct PaintIndex(std::collections::HashMap<u64, SmallVec<[usize; 2]>>);

impl PaintIndex {
    fn key_for(&self, paint: &Paint) -> u64 {
        let mut hasher = self.0.hasher().build_hasher();
        hash_paint(paint, &mut hasher);
        hasher.finish()
    }

    fn at(&self, key: u64) -> impl Iterator<Item = usize> {
        self.0.get(&key).into_iter().flatten().copied()
    }

    fn insert(&mut self, key: u64, at: usize) {
        self.0.entry(key).or_default().push(at);
    }
}

#[inline]
fn canonical_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    }
}

#[inline]
fn hash_canonical_offset<H: Hasher>(hasher: &mut H, offset: Offset<f64>) {
    hasher.write_u64(canonical_f64_bits(offset.dx));
    hasher.write_u64(canonical_f64_bits(offset.dy));
}

#[inline]
fn hash_canonical_slice<H: Hasher>(hasher: &mut H, values: &[f64]) {
    hasher.write_usize(values.len());
    for &value in values {
        hasher.write_u64(canonical_f64_bits(value));
    }
}

fn hash_ramp<H: Hasher>(hasher: &mut H, ramp: &ColorRamp) {
    hasher.write_usize(ramp.stops().len());
    for stop in ramp.stops() {
        hasher.write_u64(canonical_f64_bits(stop.at));
        stop.color.hash(hasher);
    }
    ramp.color_space().hash(hasher);
    ramp.alpha().hash(hasher);
}

fn hash_shader_bucket<H: Hasher>(hasher: &mut H, shader: &Shader) {
    mem::discriminant(shader).hash(hasher);
    match shader {
        Shader::LinearGradient {
            from,
            to,
            ramp,
            tile_mode,
        } => {
            hash_canonical_offset(hasher, *from);
            hash_canonical_offset(hasher, *to);
            hash_ramp(hasher, ramp);
            mem::discriminant(tile_mode).hash(hasher);
        }
        Shader::RadialGradient {
            center,
            radius,
            ramp,
            tile_mode,
            focal,
            focal_radius,
        } => {
            hash_canonical_offset(hasher, *center);
            hasher.write_u64(canonical_f64_bits(*radius));
            hash_ramp(hasher, ramp);
            mem::discriminant(tile_mode).hash(hasher);
            if let Some(focal) = focal {
                hasher.write_u8(1);
                hash_canonical_offset(hasher, *focal);
            } else {
                hasher.write_u8(0);
            }
            if let Some(focal_radius) = focal_radius {
                hasher.write_u8(1);
                hasher.write_u64(canonical_f64_bits(*focal_radius));
            } else {
                hasher.write_u8(0);
            }
        }
        Shader::SweepGradient {
            center,
            ramp,
            tile_mode,
            start_angle,
            end_angle,
        } => {
            hash_canonical_offset(hasher, *center);
            hash_ramp(hasher, ramp);
            mem::discriminant(tile_mode).hash(hasher);
            hasher.write_u64(canonical_f64_bits(*start_angle));
            hasher.write_u64(canonical_f64_bits(*end_angle));
        }
        Shader::Solid { color } => color.hash(hasher),
        Shader::Image(img) => hash_image_shader_bucket(hasher, img),
        Shader::Fragment(fragment) => {
            hasher.write_usize(fragment.program().uniform_bytes());
            hasher.write_usize(fragment.program().wgsl_source().len());
            hasher.write_u64(fragment.program().source_hash());
            fragment.uniform_bytes().hash(hasher);
            for slot in fragment.images() {
                if let Some(img) = slot {
                    hasher.write_u8(1);
                    hash_image_shader_bucket(hasher, img);
                } else {
                    hasher.write_u8(0);
                }
            }
        }
    }
}

fn hash_image_shader_bucket<H: Hasher>(hasher: &mut H, img: &ImageShader) {
    if let Some(ref image) = img.image {
        hasher.write_u8(1);
        hasher.write_u32(image.width());
        hasher.write_u32(image.height());
        hasher.write_usize(image.data_ptr());
    } else {
        hasher.write_u8(0);
    }
    mem::discriminant(&img.tile_mode_x).hash(hasher);
    mem::discriminant(&img.tile_mode_y).hash(hasher);
    if let Some(ref rows) = img.transform {
        hasher.write_u8(1);
        for row in rows {
            for &cell in row {
                hasher.write_u64(canonical_f64_bits(cell));
            }
        }
    } else {
        hasher.write_u8(0);
    }
    mem::discriminant(&img.filter_quality).hash(hasher);
}

/// Feeds an equality-compatible hash of `paint` into `hasher`
/// (`*a == *b` implies identical hash output, canonicalizing `-0.0` to `+0.0`).
fn hash_paint<H: Hasher>(paint: &Paint, hasher: &mut H) {
    let Paint {
        style,
        color,
        stroke_width,
        stroke_cap,
        stroke_join,
        stroke_miter_limit,
        blend_mode,
        anti_alias,
        shares_edges,
        filter_quality,
        shader,
        mask_filter,
        dash_pattern,
    } = paint;
    mem::discriminant(style).hash(hasher);
    color.hash(hasher);
    hasher.write_u64(canonical_f64_bits(*stroke_width));
    mem::discriminant(stroke_cap).hash(hasher);
    mem::discriminant(stroke_join).hash(hasher);
    hasher.write_u64(canonical_f64_bits(*stroke_miter_limit));
    mem::discriminant(blend_mode).hash(hasher);
    hasher.write_u8(u8::from(*anti_alias));
    hasher.write_u8(u8::from(*shares_edges));
    mem::discriminant(filter_quality).hash(hasher);
    if let Some(shader) = shader {
        hasher.write_u8(1);
        hash_shader_bucket(hasher, shader);
    } else {
        hasher.write_u8(0);
    }
    if let Some(mask_filter) = mask_filter {
        hasher.write_u8(1);
        mem::discriminant(&mask_filter.style()).hash(hasher);
        hasher.write_u64(canonical_f64_bits(mask_filter.sigma()));
    } else {
        hasher.write_u8(0);
    }
    if let Some(dash) = dash_pattern {
        hasher.write_u8(1);
        hash_canonical_slice(hasher, &dash.intervals);
        hasher.write_u64(canonical_f64_bits(dash.phase));
    } else {
        hasher.write_u8(0);
    }
}

#[cfg(test)]
mod tests {
    use super::{KEPT, PaintPool, quick_hash};
    use crate::paint::Paint;
    use crate::styling::Color;

    fn shade(at: usize) -> Paint {
        Paint::fill(Color::rgb((at >> 8) as u8, at as u8, 0))
    }

    /// Paints of one hash are told apart by their values, looked through one by one or found
    /// by their key.
    #[test]
    fn paints_whose_hashes_collide_stay_apart() {
        let missing = shade(500);
        let same = quick_hash(&missing);
        for held in [3, KEPT + 1] {
            let mut pool = PaintPool::default();
            for at in 0..held {
                pool.add(&shade(at), same);
            }
            assert_eq!(pool.index.is_some(), held > KEPT);
            if let Some(index) = &mut pool.index {
                let key = index.key_for(&missing);
                for at in 0..held {
                    index.insert(key, at);
                }
            }
            assert_eq!(pool.find(&missing, same), None, "among {held}");
            assert_eq!(pool.find(&shade(2), same), Some(2), "among {held}");
        }
    }
}
