//! `Canvas` — records drawing commands into a [`DisplayList`].
//!
//! This is the surface a `CustomPaint` painter is written against: every
//! command is recorded with the current
//! transform baked in, clips are scoped by `save`/`restore`, and nothing is
//! rasterised here — `flui-engine` replays the list.
//!
//! - `state`     — save/restore/save_layer.
//! - `transform` — translate/scale/rotate/skew/transform.
//! - `clipping`  — clip_rect/clip_rrect/clip_rsuperellipse/clip_path.
//! - `drawing`   — the `draw_*` methods, one per `DrawOp` variant.
//! - `scoped`    — `with_*` helpers that pair a `save` with its `restore`.
//! - `bounded`: [`Canvas::draw_within`], a drawing whose painter states how far it reaches.
//! - `recording`: [`RecordingCanvas`], which lends a painter a canvas and keeps what it draws.
//! - `measuring`: [`MeasuringCanvas`], which lends one and keeps only how far the drawing reaches.

use std::cell::Cell;
use std::hash::{BuildHasher, Hash, Hasher};
use std::mem;
use std::sync::Arc;

use smallvec::SmallVec;

use flui_foundation::geometry::{Matrix4, Offset, Rect};

use crate::display_list::{
    ClipBox, DisplayList, DrawOp, Paint, PaintVerdict, Payload, PayloadId, TransformRefusal,
};
use crate::paint::Shader;

#[cfg(debug_assertions)]
mod bound_check;
mod bounded;
mod clipping;
mod drawing;
mod measuring;
mod recording;
mod scoped;
mod state;
mod transform;

use measuring::Mode;
pub(crate) use measuring::Outline;
pub use measuring::{Measured, MeasuringCanvas};
pub use recording::{Recorded, RecordingCanvas};
pub(crate) use state::CanvasState;

/// Records drawing commands into a [`DisplayList`]; `flui-engine` replays
/// them.
///
/// ```rust
/// use flui_painting::{Canvas, paint::Paint};
/// use flui_foundation::geometry::Rect;
/// use flui_painting::styling::Color;
///
/// let mut canvas = Canvas::new();
/// canvas.save();
/// canvas.translate(50.0, 50.0);
/// canvas.rotate(std::f64::consts::FRAC_PI_4);
/// canvas.draw_rect(
///     Rect::from_ltrb(10.0, 10.0, 100.0, 100.0),
///     &Paint::fill(Color::RED),
/// );
/// canvas.restore();
/// let display_list = canvas.finish();
/// assert_eq!(display_list.len(), 3);
/// ```
#[derive(Debug)]
pub struct Canvas {
    /// Commands being recorded.
    pub(crate) display_list: DisplayList,

    /// Current transform matrix.
    pub(crate) transform: Matrix4,

    /// Why every op recorded under `transform` is refused, `None` when ops
    /// record: `TransformRefusal::of(&transform)`, set wherever `transform` is.
    pub(crate) transform_refusal: Option<TransformRefusal>,

    /// The box the clips open now leave open, which cuts what each draw is said to reach.
    pub(crate) clip: ClipBox,

    /// Save/restore stack (stores previous states).
    pub(crate) save_stack: Vec<CanvasState>,

    /// While a bounded drawing of this recording is made ([`Canvas::draw_within`]), how many
    /// saves were open when it began: a `restore` in it reaches none of them.
    bounded_from: Option<usize>,

    /// Per-recording paint interning pool, each paint with whether its values
    /// are finite, checked once when it was interned.
    ///
    /// Equal paints share an allocation. Recordings up to
    /// [`PAINT_INDEX_THRESHOLD`] distinct paints scan this pool directly;
    /// recordings that intern more than [`PAINT_INDEX_THRESHOLD`] distinct
    /// paints populate `paint_index` for `O(1)` bucketed lookups. `reset()`
    /// clears both; [`Canvas::take_recording`] drops `paint_index` and keeps up
    /// to [`KEPT_PAINTS`] shader-free paints for the next recording.
    pub(crate) paint_pool: SmallVec<[InternedPaint; KEPT_PAINTS]>,

    /// Index into `paint_pool` of the paint returned by the last
    /// `intern_paint` call, giving `O(1)` hits on repeated draws and on the
    /// finiteness check recorded right after interning.
    pub(crate) last_paint_index: usize,

    /// SipHash-seeded hash buckets into `paint_pool`, populated only once a
    /// recording interns more than [`PAINT_INDEX_THRESHOLD`] distinct paints.
    pub(crate) paint_index: Option<PaintIndex>,

    /// Whether a draw is recorded or only measured. A [`MeasuringCanvas`] sets it as it lends
    /// the canvas, and every start of a recording of the painter's own
    /// ([`Canvas::take_recording`], [`Canvas::reset`]) sets it back to draw.
    mode: Mode,

    /// Whether the recording being made is a lent one ([`Canvas::lend_at`]) that a start at
    /// another origin would have made the same, moved: outside a bounded drawing
    /// ([`Canvas::draw_within`]) its painter neither set the transform outright nor read where the
    /// canvas is or what is on it.
    moves_with_start: Cell<bool>,

    /// Whether the recording being made is a lent one whose painter has not read back, outside a
    /// bounded drawing, the commands it drew.
    drawn_blind: Cell<bool>,

    /// Whether the recording holds a draw a canvas that only measures cannot count: one that may
    /// have recorded nothing ([`Self::draw_or_measure_in_doubt`]), or a bounded drawing
    /// ([`Self::draw_within`]).
    count_in_doubt: bool,
}

/// Maximum distinct paint count scanned directly in `paint_pool` before
/// [`Canvas::intern_paint`] allocates `paint_index` on the next cache miss.
const PAINT_INDEX_THRESHOLD: usize = 8;

/// How many interned paints [`Canvas::take_recording`] keeps for the next
/// recording: the ones interned last, so a canvas that records many runs in
/// turn (one per render object of a pass) allocates each paint it repeats
/// once, and the scan an intern costs stays short.
const KEPT_PAINTS: usize = 4;

/// The most saved states whose room [`Canvas::take_recording`] keeps for the
/// next recording.
const KEPT_SAVES: usize = 32;

/// SipHash-seeded bucket index into [`Canvas::paint_pool`] for paint-heavy
/// recordings (`> PAINT_INDEX_THRESHOLD` distinct paints).
#[derive(Debug)]
#[expect(
    clippy::disallowed_types,
    reason = "interns Paint values an application or its content supplies, so the bucket table keeps SipHash's random seed against chosen collisions"
)]
pub(crate) struct PaintIndex {
    buckets: std::collections::HashMap<u64, SmallVec<[u32; 2]>>,
}

impl PaintIndex {
    #[expect(
        clippy::disallowed_types,
        reason = "constructs the SipHash-seeded bucket table documented on PaintIndex"
    )]
    fn with_capacity(capacity: usize) -> Self {
        Self {
            buckets: std::collections::HashMap::with_capacity(capacity),
        }
    }

    fn key_for(&self, paint: &Paint) -> u64 {
        let mut hasher = self.buckets.hasher().build_hasher();
        hash_paint(paint, &mut hasher);
        hasher.finish()
    }

    fn find(&self, key: u64, pool: &[InternedPaint], paint: &Paint) -> Option<usize> {
        let bucket = self.buckets.get(&key)?;
        for &slot in bucket {
            let index = slot as usize;
            if *pool[index].paint == *paint {
                return Some(index);
            }
        }
        None
    }

    fn insert(&mut self, key: u64, slot: u32) {
        self.buckets.entry(key).or_default().push(slot);
    }
}
/// A paint of the canvas's pool and the list's verdict on it.
#[derive(Debug)]
pub(crate) struct InternedPaint {
    paint: Arc<Paint>,
    verdict: PaintVerdict,
}

impl Canvas {
    /// Creates a new empty canvas.
    #[must_use]
    pub fn new() -> Self {
        Self {
            display_list: DisplayList::new(),
            transform: Matrix4::identity(),
            transform_refusal: None,
            clip: ClipBox::default(),
            save_stack: Vec::new(),
            bounded_from: None,
            paint_pool: SmallVec::new(),
            last_paint_index: 0,
            paint_index: None,
            mode: Mode::Draws,
            moves_with_start: Cell::new(false),
            drawn_blind: Cell::new(false),
            count_in_doubt: false,
        }
    }

    /// Records `op` under the current transform; an op that is not finite or
    /// whose paint's gradient breaks its stops' rule, or one under a
    /// transform that is not finite or has a perspective row, is refused by
    /// the list (ADR-0306 §4, ADR-0465 §2).
    #[inline]
    pub(crate) fn record(&mut self, op: DrawOp) {
        let pool = &self.paint_pool;
        let last_index = self.last_paint_index;
        self.display_list.record(
            &self.transform,
            self.transform_refusal,
            &mut self.clip,
            op,
            |paint| pooled_paint_verdict(pool, last_index, paint),
        );
    }

    /// Records the op `op` builds around the id of `payload`, which the list
    /// keeps beside its commands (ADR-0333).
    pub(crate) fn record_with<T: Payload>(
        &mut self,
        payload: T,
        op: impl FnOnce(PayloadId<T>) -> DrawOp,
    ) {
        let pool = &self.paint_pool;
        let last_index = self.last_paint_index;
        self.display_list.record_with(
            &self.transform,
            self.transform_refusal,
            &mut self.clip,
            payload,
            op,
            |paint| pooled_paint_verdict(pool, last_index, paint),
        );
    }

    /// Counts a draw refused before constructing its [`DrawOp`], under the
    /// transform's refusal when it has one, as [`Self::record`] counts it.
    #[inline]
    pub(crate) fn refuse_non_finite_draw(&mut self) {
        self.display_list
            .refuse_non_finite_draw(self.transform_refusal);
    }

    /// Returns an `Arc<Paint>` from the per-canvas interning pool,
    /// inserting a fresh allocation only on a cache miss.
    pub(crate) fn intern_paint(&mut self, paint: &Paint) -> Arc<Paint> {
        if let Some(last) = self.paint_pool.get(self.last_paint_index)
            && *last.paint == *paint
        {
            return Arc::clone(&last.paint);
        }

        if let Some(ref mut index_table) = self.paint_index {
            let key = index_table.key_for(paint);
            if let Some(found) = index_table.find(key, &self.paint_pool, paint) {
                self.last_paint_index = found;
                return Arc::clone(&self.paint_pool[found].paint);
            }
            let index = self.paint_pool.len();
            let arc = Arc::new(paint.clone());
            self.paint_pool.push(InternedPaint {
                paint: Arc::clone(&arc),
                verdict: PaintVerdict::of(paint),
            });
            if let Ok(slot) = u32::try_from(index) {
                index_table.insert(key, slot);
            }
            self.last_paint_index = index;
            return arc;
        }

        for (index, existing) in self.paint_pool.iter().enumerate() {
            if index != self.last_paint_index && *existing.paint == *paint {
                self.last_paint_index = index;
                return Arc::clone(&existing.paint);
            }
        }

        let index = self.paint_pool.len();
        let arc = Arc::new(paint.clone());
        self.paint_pool.push(InternedPaint {
            paint: Arc::clone(&arc),
            verdict: PaintVerdict::of(paint),
        });
        if index >= PAINT_INDEX_THRESHOLD {
            let mut index_table = PaintIndex::with_capacity(PAINT_INDEX_THRESHOLD * 2);
            for (existing_idx, existing) in self.paint_pool.iter().enumerate() {
                if let Ok(slot) = u32::try_from(existing_idx) {
                    let key = index_table.key_for(&existing.paint);
                    index_table.insert(key, slot);
                }
            }
            self.paint_index = Some(index_table);
        }
        self.last_paint_index = index;
        arc
    }

    /// Returns an `Option<Arc<Paint>>` interned through the canvas
    /// pool, mirroring the `Option<&Paint>` shape used by the
    /// image-family `draw_*` APIs.
    #[inline]
    pub(crate) fn intern_optional_paint(&mut self, paint: Option<&Paint>) -> Option<Arc<Paint>> {
        paint.map(|p| self.intern_paint(p))
    }

    // ===== Finalization =====

    /// Finishes recording and returns the [`DisplayList`].
    ///
    /// Consumes the canvas. On unrestored save() calls, fires
    /// `debug_assert!` (caught during tests) and `tracing::warn!`
    /// (release-build observability); release builds finalise silently.
    pub fn finish(self) -> DisplayList {
        self.report_finished();
        self.display_list
    }

    /// Finishes the recording made so far, as [`Self::finish`] does, and
    /// leaves the canvas empty at the identity transform to record the next
    /// one.
    ///
    /// The last few paints it interned that hold no shader stay interned: a
    /// next recording drawing with an equal paint shares its allocation. A
    /// paint with a shader is let go, since a shader can hold a caller's
    /// image whose last drop must not wait for a later recording.
    #[must_use = "the recording is returned; dropping it discards what was drawn"]
    pub fn take_recording(&mut self) -> DisplayList {
        self.report_finished();
        let recording = std::mem::take(&mut self.display_list);
        self.start_anew();
        recording
    }

    /// Leaves everything but the list as a new recording starts with it. No caller's code runs:
    /// a paint and the shader in it are the framework's own data.
    fn start_anew(&mut self) {
        self.transform = Matrix4::identity();
        self.transform_refusal = None;
        self.mode = Mode::Draws;
        self.clip = ClipBox::default();
        self.moves_with_start.set(false);
        self.drawn_blind.set(false);
        self.count_in_doubt = false;
        self.bounded_from = None;
        self.save_stack.clear();
        self.paint_pool
            .retain(|interned| interned.paint.shader.is_none());
        let surplus = self.paint_pool.len().saturating_sub(KEPT_PAINTS);
        self.paint_pool.drain(..surplus);
        self.last_paint_index = 0;
        self.paint_index = None;
        // The canvas lives on between recordings: one that interned or saved
        // far more than the next needs keeps none of that room.
        if self.paint_pool.spilled() {
            self.paint_pool.shrink_to_fit();
        }
        if self.save_stack.capacity() > KEPT_SAVES {
            self.save_stack = Vec::new();
        }
    }

    /// Starts the recording a lender lends its painter, at `origin`.
    fn lend_at(&mut self, origin: Offset, mode: Mode) -> &mut Self {
        if origin != Offset::ZERO {
            self.translate(origin.dx, origin.dy);
        }
        self.mode = mode;
        self.moves_with_start.set(true);
        self.drawn_blind.set(true);
        self
    }

    /// The list recorded so far, for a painter to read. It lies where the canvas is, and on a
    /// canvas that only measures it lacks the commands it left unbuilt, so what the painter makes
    /// of it neither moves with the canvas ([`Recorded::moves_with_start`]) nor is what a measure
    /// answers for ([`Recorded::drawn_blind`]).
    fn read_back(&self) -> &DisplayList {
        self.moves_with_start.set(false);
        self.drawn_blind.set(false);
        &self.display_list
    }

    /// Before an answer that counts what is drawn: where a draw may have recorded nothing, or any
    /// number of commands, what a canvas that only measures answers is not what a drawing does, so
    /// the painter is one that read back. A canvas that draws tells of it too, or a paint would say
    /// of the painter that a measure answers for it.
    fn tell_of_doubt(&self) {
        if self.count_in_doubt {
            self.drawn_blind.set(false);
        }
    }

    /// Gives the canvas `buffer`'s room for its next recording: a list a
    /// scene let go of is recorded into again instead of a new one growing
    /// from nothing. It takes the buffer only while it has recorded nothing
    /// (no command, no refused op, no measured extent) and holds less room;
    /// otherwise `buffer` drops.
    pub fn record_into(&mut self, mut buffer: DisplayList) {
        let untouched = self.display_list.is_empty()
            && self.display_list.refused().is_empty()
            && self.display_list.damage_extent().is_none();
        if untouched && self.display_list.room() < buffer.room() {
            buffer.clear();
            self.display_list = buffer;
        }
    }

    /// What [`Self::finish`] and [`Self::take_recording`] report about the
    /// recording they end.
    fn report_finished(&self) {
        debug_assert!(
            self.save_stack.is_empty(),
            "Canvas finished with {} unrestored save() calls",
            self.save_stack.len()
        );

        if !self.save_stack.is_empty() {
            tracing::warn!(
                unrestored_saves = self.save_stack.len(),
                "Canvas finished with unrestored save() calls"
            );
        }

        let refused = self.display_list.refused();
        if !refused.is_empty() {
            tracing::warn!(
                transform = refused.transform,
                geometry = refused.geometry,
                perspective = refused.perspective,
                gradients = refused.gradients,
                dropped_mask_filters = refused.dropped_mask_filters,
                "Canvas refused ops for non-finite values, a gradient whose stops break their rule or a perspective row (which a Transform3d layer draws), or kept draws without their mask filter: an image, an atlas, a vertex mesh, an arc or a double rounded rectangle draws sharp"
            );
        }

        tracing::trace!(
            commands = self.display_list.len(),
            bounds = ?self.display_list.bounds(),
            "Canvas finalized"
        );
    }

    /// Returns a reference to the inner display list without consuming
    /// the canvas.
    ///
    /// A render object out of view may be painted only to learn how far it draws. The list then
    /// lacks the texts it drew, though [`Self::len`] and [`Self::bounds`] count them, and the
    /// commands of its bounded drawings ([`Self::draw_within`]), which neither counts.
    pub fn display_list(&self) -> &DisplayList {
        self.read_back()
    }

    /// Resets the canvas to its initial state, clearing all commands and
    /// state. More efficient than `Canvas::new()` when reusing.
    ///
    /// Every field is reset before the recorded ops are dropped: an op's
    /// destructor can run user code (a paragraph's font bytes are a caller's
    /// `Arc<dyn AsRef<[u8]>>`), and one that panics leaves an empty canvas
    /// with no cached extent (ADR-0306 §7).
    pub fn reset(&mut self) {
        let commands = std::mem::take(&mut self.display_list);
        let paints = std::mem::take(&mut self.paint_pool);
        let paint_index = self.paint_index.take();
        self.last_paint_index = 0;
        self.transform = Matrix4::identity();
        self.transform_refusal = None;
        self.mode = Mode::Draws;
        self.clip = ClipBox::default();
        self.moves_with_start.set(false);
        self.drawn_blind.set(false);
        self.count_in_doubt = false;
        self.bounded_from = None;
        self.save_stack.clear();
        drop(paint_index);
        drop(paints);
        drop(commands);
    }

    // ===== Query Methods =====

    /// The room, in paints and in saved states, the canvas holds for its next
    /// recording: a probe for the crate's tests, outside the public API.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    #[doc(hidden)]
    pub fn kept_room(&self) -> (usize, usize) {
        (self.paint_pool.capacity(), self.save_stack.capacity())
    }

    /// Whether nothing was drawn or clipped so far.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The number of drawing commands recorded so far, the ones a canvas that only measures left
    /// unbuilt included.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.tell_of_doubt();
        self.draws()
    }

    /// The union of every recorded command that contributes bounds, or
    /// `None` when none has yet. It lies where the canvas is, so what is drawn by it does not
    /// move with the canvas ([`Recorded::moves_with_start`]).
    #[inline]
    #[must_use]
    pub fn bounds(&self) -> Option<Rect<f64>> {
        self.moves_with_start.set(false);
        self.tell_of_doubt();
        self.display_list.bounds()
    }
}

impl Default for Canvas {
    fn default() -> Self {
        Self::new()
    }
}

/// Allow zero-cost conversion from Canvas to DisplayList reference.
///
/// This enables generic functions that accept `impl AsRef<DisplayList>`
/// to work with Canvas.
impl AsRef<DisplayList> for Canvas {
    fn as_ref(&self) -> &DisplayList {
        self.read_back()
    }
}

/// The list's verdict on `paint`: every paint an op holds came from `pool`,
/// so the verdict taken when it was interned answers in `O(1)` at
/// `last_index` (or by reverse pointer scan if another entry was reused); a
/// miss is checked as it stands.
#[inline]
fn pooled_paint_verdict(
    pool: &[InternedPaint],
    last_index: usize,
    paint: &Arc<Paint>,
) -> PaintVerdict {
    if let Some(last) = pool.get(last_index)
        && Arc::ptr_eq(&last.paint, paint)
    {
        return last.verdict;
    }
    pool.iter()
        .rev()
        .find(|interned| Arc::ptr_eq(&interned.paint, paint))
        .map_or_else(|| PaintVerdict::of(paint), |interned| interned.verdict)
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

fn hash_shader_bucket<H: Hasher>(hasher: &mut H, shader: &Shader) {
    mem::discriminant(shader).hash(hasher);
    match shader {
        Shader::LinearGradient {
            from,
            to,
            colors,
            stops,
            tile_mode,
        } => {
            hash_canonical_offset(hasher, *from);
            hash_canonical_offset(hasher, *to);
            colors.hash(hasher);
            if let Some(stops) = stops {
                hasher.write_u8(1);
                hash_canonical_slice(hasher, stops);
            } else {
                hasher.write_u8(0);
            }
            mem::discriminant(tile_mode).hash(hasher);
        }
        Shader::RadialGradient {
            center,
            radius,
            colors,
            stops,
            tile_mode,
            focal,
            focal_radius,
        } => {
            hash_canonical_offset(hasher, *center);
            hasher.write_u64(canonical_f64_bits(*radius));
            colors.hash(hasher);
            if let Some(stops) = stops {
                hasher.write_u8(1);
                hash_canonical_slice(hasher, stops);
            } else {
                hasher.write_u8(0);
            }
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
            colors,
            stops,
            tile_mode,
            start_angle,
            end_angle,
        } => {
            hash_canonical_offset(hasher, *center);
            colors.hash(hasher);
            if let Some(stops) = stops {
                hasher.write_u8(1);
                hash_canonical_slice(hasher, stops);
            } else {
                hasher.write_u8(0);
            }
            mem::discriminant(tile_mode).hash(hasher);
            hasher.write_u64(canonical_f64_bits(*start_angle));
            hasher.write_u64(canonical_f64_bits(*end_angle));
        }
        Shader::Solid { color } => color.hash(hasher),
        Shader::Image(img) => hash_image_shader_bucket(hasher, img),
        Shader::InColorSpace {
            shader,
            color_space,
        } => {
            color_space.hash(hasher);
            hash_shader_bucket(hasher, shader);
        }
        Shader::Fragment(fragment) => {
            hasher.write_usize(fragment.program().uniform_bytes());
            fragment.program().wgsl_source().hash(hasher);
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

fn hash_image_shader_bucket<H: Hasher>(hasher: &mut H, img: &crate::paint::ImageShader) {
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
    use std::sync::Arc;

    use super::{Canvas, InternedPaint, PAINT_INDEX_THRESHOLD, PaintIndex, PaintVerdict};
    use crate::{DrawOp, paint::Paint, styling::Color};
    use flui_foundation::geometry::Rect;

    #[test]
    fn paint_index_activates_past_threshold_and_releases_on_take_and_reset() {
        let rect = Rect::from_xywh(0.0, 0.0, 4.0, 4.0);
        let mut canvas = Canvas::new();

        // Insert exactly PAINT_INDEX_THRESHOLD (8) distinct paints and cycle through all 8 again:
        // must NOT allocate `paint_index`.
        for pass in 0..2 {
            for shade in 0..(PAINT_INDEX_THRESHOLD as u8) {
                canvas.draw_rect(rect, &Paint::fill(Color::rgb(shade, 0, 0)));
            }
            assert!(
                canvas.paint_index.is_none(),
                "pass {pass}: recordings with at most {PAINT_INDEX_THRESHOLD} distinct paints allocate no hash index"
            );
        }

        // The 9th distinct paint (`shade == 8`) triggers `paint_index` creation on miss.
        canvas.draw_rect(
            rect,
            &Paint::fill(Color::rgb(PAINT_INDEX_THRESHOLD as u8, 0, 0)),
        );
        assert!(canvas.paint_index.is_some());
        assert_eq!(canvas.last_paint_index, PAINT_INDEX_THRESHOLD);

        for shade in (PAINT_INDEX_THRESHOLD as u8 + 1)..16 {
            canvas.draw_rect(rect, &Paint::fill(Color::rgb(shade, 0, 0)));
        }
        assert_eq!(canvas.last_paint_index, 15);

        // Reusing an early paint updates `last_paint_index` in O(1) via `paint_index`.
        canvas.draw_rect(rect, &Paint::fill(Color::rgb(2, 0, 0)));
        assert_eq!(canvas.last_paint_index, 2);

        // Remember the last plain paint (`shade == 15`, kept among the trailing KEPT_PAINTS = 4).
        let first_list = canvas.take_recording();
        let kept_arc = first_list
            .iter()
            .find_map(|cmd| match cmd.op {
                DrawOp::Rect { paint, .. } if paint.color == Color::rgb(15, 0, 0) => {
                    Some(Arc::clone(paint))
                }
                _ => None,
            })
            .expect("shade 15 was recorded");
        assert!(canvas.paint_index.is_none());
        assert_eq!(canvas.last_paint_index, 0);

        // Next recording starts with 4 kept paints; adding 5 new paints crosses 8 -> 9 and re-indexes the kept slots.
        for shade in 0..5_u8 {
            canvas.draw_rect(rect, &Paint::fill(Color::rgb(0, shade + 1, 0)));
        }
        assert!(canvas.paint_index.is_some());
        canvas.draw_rect(rect, &Paint::fill(Color::rgb(15, 0, 0)));
        let second_list = canvas.take_recording();
        let reused_arc = second_list
            .iter()
            .next_back()
            .and_then(|cmd| match cmd.op {
                DrawOp::Rect { paint, .. } => Some(Arc::clone(paint)),
                _ => None,
            })
            .expect("reused shade 15 recorded");
        assert!(
            Arc::ptr_eq(&kept_arc, &reused_arc),
            "kept paint from previous recording must be re-indexed when crossing PAINT_INDEX_THRESHOLD again"
        );

        for shade in 0..16_u8 {
            canvas.draw_rect(rect, &Paint::fill(Color::rgb(0, 0, shade)));
        }
        assert!(canvas.paint_index.is_some());
        canvas.reset();
        assert!(canvas.paint_index.is_none());
        assert_eq!(canvas.last_paint_index, 0);
    }

    #[test]
    fn paint_index_resolves_hash_bucket_collisions_by_value_equality() {
        let p0 = Paint::fill(Color::RED);
        let p1 = Paint::fill(Color::BLUE);
        let p2 = Paint::fill(Color::GREEN);
        let pool = [
            InternedPaint {
                verdict: PaintVerdict::of(&p0),
                paint: Arc::new(p0.clone()),
            },
            InternedPaint {
                verdict: PaintVerdict::of(&p1),
                paint: Arc::new(p1.clone()),
            },
        ];
        let mut index = PaintIndex::with_capacity(2);
        let colliding_key = 0xDEAD_BEEF_u64;
        index.insert(colliding_key, 0);
        index.insert(colliding_key, 1);

        assert_eq!(index.find(colliding_key, &pool, &p0), Some(0));
        assert_eq!(index.find(colliding_key, &pool, &p1), Some(1));
        assert_eq!(index.find(colliding_key, &pool, &p2), None);
    }
}
