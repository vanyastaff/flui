//! What an effect reads and writes, and the damage that closes over it
//! (ADR-0304 §6).
//!
//! A filter samples pixels around the ones it changes, so damage that meets
//! its input changes its whole output, and a retained target outside the
//! damage holds the previous frame's final composition, not the input the
//! filter needs. [`read_closure`] is the one answer to "what does this effect
//! read and write"; [`close_over`] grows a damage region over every footprint
//! it meets, to a fixed point. The scene owner, the differ and the engine's
//! backdrop planning collect a frame's effects into a [`Closures`] set with
//! [`Closures::push_effect`], which joins a backdrop group's members, and
//! close over it.

use flui_foundation::geometry::{Matrix4, Rect, cover};
use flui_painting::DamageExtent;
use flui_painting::paint::{ImageFilter, MAX_MORPHOLOGY_RADIUS, TileMode};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::{BackdropGroupKey, DamageRect, DamageRegion, FullReason, Layer};

/// The most rounds [`close_over`] runs before the frame is
/// `Full(Unbounded)`: a chain of filters each exposing the next cannot turn
/// planning into quadratic work.
pub const MAX_CLOSURE_ROUNDS: usize = 64;

/// What an effect reads and what it changes, in surface pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    any(test, feature = "testing"),
    expect(
        clippy::exhaustive_enums,
        reason = "an effect reaches its own pixels, a bound, or the whole surface, and the damage planner handles each"
    )
)]
pub enum Closure {
    /// It changes only the pixels its content draws, from those pixels.
    None,
    /// It changes `writes` from what lies in `reads`: damage that meets
    /// either takes both.
    Bounded {
        /// What it samples.
        reads: Rect<f64>,
        /// What it changes.
        writes: Rect<f64>,
    },
    /// It reads or changes pixels without a bound: any damage under it is
    /// the whole surface.
    Unbounded,
}

/// What `effect` reads and writes.
///
/// `ctm` maps the space the effect's children draw in to the surface, and
/// `content` is what they draw, in surface pixels. A backdrop filter reads
/// the kernel's reach around its bounds as the renderer implements it,
/// whatever its tile mode (the edge it addresses is that read's), under
/// the norm of `ctm`. A foreground image filter writes where its kernel or
/// transform sends its content and reads only what it writes: it samples its
/// children, not the surface, but the renderer composites its whole output
/// unscissored, so damage that meets it takes all of it. A colour or image
/// filter that paints transparent pixels has no bound. Every other effect
/// changes only the pixels its content draws.
#[must_use]
pub fn read_closure(effect: &Layer, ctm: &Matrix4, content: Rect<f64>) -> Closure {
    match effect {
        Layer::BackdropFilter(backdrop) => {
            let Some(writes) = DamageExtent::rect(backdrop.bounds())
                .transformed(ctm)
                .covering_rect()
                .filter(Rect::is_finite)
            else {
                return Closure::Unbounded;
            };
            let Some(filter_reach) = backdrop_reach(backdrop.filter(), backdrop.bounds(), ctm)
            else {
                return Closure::Unbounded;
            };
            // The kernel's taps land on whole pixels of a rect that is
            // not pixel-aligned.
            let reach = filter_reach + 1.0;
            if !reach.is_finite() {
                return Closure::Unbounded;
            }
            let reads = writes.expand(reach);
            if !reads.is_finite() {
                return Closure::Unbounded;
            }
            Closure::Bounded { reads, writes }
        }
        Layer::ImageFilter(filter) => filter_closure(filter.filter(), ctm, content),
        Layer::ColorFilter(filter) if filter.color_filter().modifies_transparent_black() => {
            Closure::Unbounded
        }
        _ => Closure::None,
    }
}

/// [`read_closure`] of a foreground image filter applying `filter` to
/// `content`.
pub(crate) fn filter_closure(filter: &ImageFilter, ctm: &Matrix4, content: Rect<f64>) -> Closure {
    if filter.modifies_transparent_black() {
        return Closure::Unbounded;
    }
    match footprint(filter, content, ctm) {
        Some(writes) => Closure::Bounded {
            reads: writes,
            writes,
        },
        None => Closure::Unbounded,
    }
}

/// The closures of a frame's effects, and the backdrop groups they join.
///
/// The members of one [`BackdropGroupKey`] read one backdrop, captured where
/// the first of them that writes paints. Damage that meets any member takes
/// the rect over every member's footprint, so every member lies in one rect
/// of the region: a pass that redraws one member redraws them all, and the
/// member that captures is the one that captures in a full frame.
#[derive(Debug, Default, Clone)]
pub struct Closures {
    /// Each closure, with the index in `groups` of the group it joins.
    entries: Vec<(Closure, Option<u32>)>,
    /// The groups met so far, by first appearance.
    groups: FxHashMap<BackdropGroupKey, u32>,
}

impl Closures {
    /// No closures.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a closure that no layer gives: a chunk that reads the
    /// destination, or a filter with no bound. An effect layer goes through
    /// [`Closures::push_effect`], which keeps its backdrop group.
    pub fn push(&mut self, closure: Closure) {
        self.entries.push((closure, None));
    }

    /// Adds [`read_closure`] of `effect`, joined to its backdrop group when
    /// it is a grouped backdrop filter.
    pub fn push_effect(&mut self, effect: &Layer, ctm: &Matrix4, content: Rect<f64>) {
        let closure = read_closure(effect, ctm, content);
        let group = match effect {
            Layer::BackdropFilter(backdrop) => {
                backdrop.group().map(|group| self.group_index(group))
            }
            _ => None,
        };
        self.entries.push((closure, group));
    }

    /// Replaces `self`'s entries and group table with `other`'s, reusing
    /// existing storage capacity.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn copy_from(&mut self, other: &Closures) {
        self.entries.clear();
        self.entries.extend_from_slice(&other.entries);
        self.groups.clear();
        for (key, &index) in &other.groups {
            self.groups.insert(key.clone(), index);
        }
    }

    /// Adds the grouped closures of `other`, another frame's, each joining
    /// the same group here: a member that joins or leaves a group between the
    /// two frames moves the group's capture, so the damage takes the group as
    /// either frame holds it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn extend_groups(&mut self, other: &Closures) {
        if other.groups.is_empty() {
            return;
        }
        let mut remap: SmallVec<[u32; 8]> = smallvec::smallvec![0_u32; other.groups.len()];
        for (key, &index) in &other.groups {
            remap[index as usize] = self.group_index(key);
        }
        self.entries
            .extend(other.entries.iter().filter_map(|&(closure, group)| {
                group.map(|group| (closure, Some(remap[group as usize])))
            }));
    }

    fn group_index(&mut self, group: &BackdropGroupKey) -> u32 {
        let next = u32::try_from(self.groups.len())
            .expect("BUG: a frame holds fewer than 2^32 backdrop groups");
        *self.groups.entry(group.clone()).or_insert(next)
    }

    /// Forgets every closure, keeping the storage.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.groups.clear();
    }
}

/// `damage` grown over every closure it meets, on a surface of `surface`
/// device pixels.
///
/// Damage that meets a closure's `reads ∪ writes`, unless one rect of the
/// region already contains it, takes all of it; damage that meets one
/// member of a backdrop group takes the rect over every member's ([`Closures`]). The joins
/// and the region's merges repeat to a fixed point, at most
/// [`MAX_CLOSURE_ROUNDS`] rounds, past which the answer is
/// `Full(Unbounded)`. Damage that meets a [`Closure::Unbounded`] is
/// `Full(Unbounded)`, and a closure that is not finite makes it
/// `Full(NonFinite)`. `Unchanged` and `Full` damage come back as they are.
#[must_use]
pub fn close_over(damage: DamageRegion, closures: &Closures, surface: (u32, u32)) -> DamageRegion {
    let DamageRegion::Region(mut region) = damage else {
        return damage;
    };
    // Each footprint, and what damage that meets it takes: itself, or the
    // rect over every member of its group.
    let mut footprints: SmallVec<[(DamageRect, Option<u32>); 8]> = SmallVec::new();
    let mut spans: SmallVec<[Option<DamageRect>; 8]> =
        smallvec::smallvec![None; closures.groups.len()];
    for &(closure, group) in &closures.entries {
        match closure {
            Closure::None => {}
            Closure::Unbounded => return DamageRegion::Full(FullReason::Unbounded),
            Closure::Bounded { reads, writes } => {
                match DamageRect::try_covering(reads.union(&writes), surface) {
                    Ok(Some(footprint)) => {
                        if let Some(group) = group {
                            let span = &mut spans[group as usize];
                            *span = Some(span.map_or(footprint, |span| span.union(footprint)));
                        }
                        footprints.push((footprint, group));
                    }
                    Ok(None) => {}
                    Err(_) => return DamageRegion::Full(FullReason::NonFinite),
                }
            }
        }
    }
    for _ in 0..MAX_CLOSURE_ROUNDS {
        let mut grew = false;
        for &(footprint, group) in &footprints {
            let rects = region.rects();
            if !rects.iter().any(|rect| rect.overlaps(footprint)) {
                continue;
            }
            let takes = group
                .and_then(|group| spans[group as usize])
                .unwrap_or(footprint);
            if !rects.iter().any(|rect| contains(*rect, takes)) {
                region.insert(takes);
                grew = true;
            }
        }
        if !grew {
            return DamageRegion::Region(region);
        }
    }
    DamageRegion::Full(FullReason::Unbounded)
}

fn contains(outer: DamageRect, inner: DamageRect) -> bool {
    outer.left() <= inner.left()
        && outer.top() <= inner.top()
        && outer.right() >= inner.right()
        && outer.bottom() >= inner.bottom()
}

/// How far past its input rect `filter` reads, in local units.
fn filter_reach(filter: &ImageFilter) -> f64 {
    match filter {
        ImageFilter::Blur {
            sigma_x, sigma_y, ..
        } => {
            if !sigma_x.is_finite() || !sigma_y.is_finite() {
                return f64::INFINITY;
            }
            3.0 * sigma_x.abs().max(sigma_y.abs())
        }
        ImageFilter::Dilate { radius } | ImageFilter::Erode { radius } => {
            if !radius.is_finite() {
                return f64::INFINITY;
            }
            radius.abs().min(MAX_MORPHOLOGY_RADIUS)
        }
        ImageFilter::Program { reach, .. } => reach.x().max(reach.y()),
        ImageFilter::Compose(filters) => filters.iter().map(filter_reach).sum(),
        ImageFilter::Matrix(_)
        | ImageFilter::ColorAdjust(_)
        | ImageFilter::ColorLut(_)
        | ImageFilter::Transform { .. } => 0.0,
        #[cfg(debug_assertions)]
        ImageFilter::OverflowIndicator { .. } => 0.0,
    }
}

/// How far past its input `filter` reaches in surface pixels under
/// `transform`: the larger of its local reach scaled by the transform and the
/// growth the GPU renderer gives it.
///
/// The renderer takes a filter's sigma and radius as physical pixels
/// whatever the transform, and grows its output by the kernel's reach:
/// [`ImageFilter::blur_renderer_reach`] for a blur, `ceil(radius)` up to
/// [`MAX_MORPHOLOGY_RADIUS`] for a morphology, summed through a composition.
/// Under a shrinking transform that exceeds the scaled local reach; under a
/// magnifying one the scaled reach is larger. Damage takes whichever is
/// further, so it covers either reading of the sigma.
fn device_reach(filter: &ImageFilter, transform: &Matrix4, tiled: TiledBlur) -> f64 {
    let reach = filter_reach(filter);
    let scale = max_scale(transform);
    let growth = transform_renderer_growth(filter, transform, tiled);
    if !reach.is_finite() || !scale.is_finite() || !growth.is_finite() {
        return f64::INFINITY;
    }
    let scaled = reach * scale;
    if !scaled.is_finite() {
        return f64::INFINITY;
    }
    scaled.max(growth)
}

type Quad = [(f64, f64); 4];

/// The leaves of `filter` in the order they run, each with the map its
/// lengths take to the surface: `lengths` before the first, composed with the
/// surface map of every transform leaf before it, as `flui-engine` lowers a
/// chain (ADR-0468 §1). `None` when a transform's map is not invertible.
fn leaves_with_lengths<'f>(
    filter: &'f ImageFilter,
    lengths: &mut Matrix4,
    ctm: &Matrix4,
    out: &mut SmallVec<[(&'f ImageFilter, Matrix4); 4]>,
) -> Option<()> {
    match filter {
        ImageFilter::Compose(filters) => {
            for filter in filters {
                leaves_with_lengths(filter, lengths, ctm, out)?;
            }
        }
        ImageFilter::Transform { transform: map, .. } => {
            out.push((filter, *lengths));
            *lengths = shown_map(map.inverse_coefficients(), ctm)? * *lengths;
        }
        ImageFilter::Blur { .. }
        | ImageFilter::Dilate { .. }
        | ImageFilter::Erode { .. }
        | ImageFilter::Matrix(_)
        | ImageFilter::ColorAdjust(_)
        | ImageFilter::ColorLut(_)
        | ImageFilter::Program { .. } => out.push((filter, *lengths)),
        #[cfg(debug_assertions)]
        ImageFilter::OverflowIndicator { .. } => out.push((filter, *lengths)),
    }
    Some(())
}

/// Folds one leaf `filter` of a backdrop's chain backwards from output to
/// input over `(quad, pad)`, where `quad` is the local-space quadrilateral
/// needed from the current stage and `pad` is the additional surface-pixel
/// margin around `transform(quad)`. A kernel reaches by its lengths under
/// `lengths`.
fn backdrop_step(
    filter: &ImageFilter,
    (quad, pad): (Quad, f64),
    transform: &Matrix4,
    lengths: &Matrix4,
) -> Option<(Quad, f64)> {
    if !pad.is_finite() {
        return None;
    }
    match filter {
        ImageFilter::Blur { .. }
        | ImageFilter::Dilate { .. }
        | ImageFilter::Erode { .. }
        | ImageFilter::Program { .. } => {
            let reach = device_reach(filter, lengths, TiledBlur::ReadsItsReach);
            let next_pad = pad + reach;
            next_pad.is_finite().then_some((quad, next_pad))
        }
        ImageFilter::Transform {
            transform: map,
            sampling,
        } => {
            if is_projective(transform) {
                return None;
            }
            let [xx, yx, xy, yy, x0, y0] = map.inverse_coefficients();
            let mut next_quad = [(0.0, 0.0); 4];
            for (dst, &(x, y)) in next_quad.iter_mut().zip(&quad) {
                let nx = xx * x + xy * y + x0;
                let ny = yx * x + yy * y + y0;
                if !nx.is_finite() || !ny.is_finite() {
                    return None;
                }
                *dst = (nx, ny);
            }
            let scaled_pad = if pad == 0.0 {
                0.0
            } else {
                let inv_ctm = transform.try_inverse()?;
                let mut shown_to_source = Matrix4::IDENTITY;
                shown_to_source.m[0] = xx;
                shown_to_source.m[1] = yx;
                shown_to_source.m[4] = xy;
                shown_to_source.m[5] = yy;
                shown_to_source.m[12] = x0;
                shown_to_source.m[13] = y0;
                let surface_map = *transform * shown_to_source * inv_ctm;
                if ![
                    surface_map.m[0],
                    surface_map.m[1],
                    surface_map.m[4],
                    surface_map.m[5],
                ]
                .iter()
                .all(|v| v.is_finite())
                {
                    return None;
                }
                let row_x = surface_map.m[0].abs() + surface_map.m[4].abs();
                let row_y = surface_map.m[1].abs() + surface_map.m[5].abs();
                if !row_x.is_finite() || !row_y.is_finite() {
                    return None;
                }
                let linf = row_x.max(row_y);
                pad * linf
            };
            // A resampled read takes at least one texel past the mapped edge.
            let next_pad = scaled_pad + sampling.reach().max(1.0);
            next_pad.is_finite().then_some((next_quad, next_pad))
        }
        ImageFilter::Matrix(_) | ImageFilter::ColorAdjust(_) | ImageFilter::ColorLut(_) => {
            Some((quad, pad))
        }
        #[cfg(debug_assertions)]
        ImageFilter::OverflowIndicator { .. } => Some((quad, pad)),
        ImageFilter::Compose(_) => {
            unreachable!("BUG: leaves_with_lengths flattens ImageFilter::Compose")
        }
    }
}

/// How far past `bounds` mapped under `transform` a backdrop `filter` reads,
/// in surface pixels.
///
/// Folds the chain's leaves backwards from output to input so a transform
/// followed by a kernel (or a kernel followed by a transform) accumulates both
/// the inverse-mapped quadrilateral displacement on the surface and the
/// kernel reach around it, a kernel after a transform reaching by the lengths
/// that transform maps it to. Measuring on the surface keeps a sheared
/// ancestor's mixing of the axes; a projective ancestor or non-finite
/// parameter returns `None`.
fn backdrop_reach(filter: &ImageFilter, bounds: Rect<f64>, transform: &Matrix4) -> Option<f64> {
    if !bounds.is_finite() || is_projective(transform) {
        return None;
    }
    let m = &transform.m;
    if ![m[0], m[1], m[4], m[5], m[12], m[13]]
        .iter()
        .all(|v| v.is_finite())
    {
        return None;
    }
    let initial: Quad = [
        (bounds.left(), bounds.top()),
        (bounds.right(), bounds.top()),
        (bounds.left(), bounds.bottom()),
        (bounds.right(), bounds.bottom()),
    ];
    let mut leaves = SmallVec::new();
    let mut lengths = *transform;
    leaves_with_lengths(filter, &mut lengths, transform, &mut leaves)?;
    let (read_quad, pad) = leaves
        .iter()
        .rev()
        .try_fold((initial, 0.0), |state, (leaf, lengths)| {
            backdrop_step(leaf, state, transform, lengths)
        })?;
    if read_quad == initial {
        return pad.is_finite().then_some(pad);
    }
    let to_surface = |(x, y): (f64, f64)| -> Option<(f64, f64)> {
        let sx = m[0] * x + m[4] * y + m[12];
        let sy = m[1] * x + m[5] * y + m[13];
        (sx.is_finite() && sy.is_finite()).then_some((sx, sy))
    };
    let box_of = |quad: Quad| -> Option<(f64, f64, f64, f64)> {
        let mut left = f64::INFINITY;
        let mut top = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        let mut bottom = f64::NEG_INFINITY;
        for point in quad {
            let (sx, sy) = to_surface(point)?;
            left = left.min(sx);
            top = top.min(sy);
            right = right.max(sx);
            bottom = bottom.max(sy);
        }
        Some((left, top, right, bottom))
    };
    let (left, top, right, bottom) = box_of(initial)?;
    let (read_left, read_top, read_right, read_bottom) = box_of(read_quad)?;
    let quad_reach = (left - read_left)
        .max(read_right - right)
        .max(top - read_top)
        .max(read_bottom - bottom)
        .max(0.0);
    let total = quad_reach + pad;
    total.is_finite().then_some(total)
}

/// How far, in device pixels, what `filter` draws reaches past its input
/// mapped to the surface, when that input already reaches `inner` past its
/// own mapped bounds. A kernel adds the renderer's growth, which is physical
/// pixels whatever the transform above it, scaled by the magnifiers before it
/// in a composition. A magnifier (a uniform scale)
/// scales what it takes, the source pixel its input covers in part and half
/// a source pixel of bilinear read included, and
/// draws a pixel past it. Any other transform filter stretches device
/// distances by a factor its ancestors set, so what it reaches has no bound
/// known inside its boundary. Bounds in a boundary's space carry this
/// separately, since a shrinking ancestor would shrink it with them.
pub(crate) fn device_spread(filter: &ImageFilter, inner: f64) -> f64 {
    spread_after(filter, inner, &mut 1.0)
}

/// [`device_spread`] of a step whose lengths the magnifiers before it scale
/// by `scale`, which a magnifier among its leaves multiplies (ADR-0468 §1).
fn spread_after(filter: &ImageFilter, inner: f64, scale: &mut f64) -> f64 {
    if !inner.is_finite() {
        return f64::INFINITY;
    }
    match filter {
        ImageFilter::Blur { .. } | ImageFilter::Dilate { .. } | ImageFilter::Erode { .. } => {
            let growth = transform_renderer_growth(
                filter,
                &Matrix4::scaling(*scale, *scale, 1.0),
                TiledBlur::FillsTheDemand,
            );
            if growth.is_finite() {
                inner + growth
            } else {
                f64::INFINITY
            }
        }
        ImageFilter::Transform {
            transform: map,
            sampling,
        } => match map.inverse_coefficients() {
            // The source is whole device pixels: one the input covers in part
            // is read whole, at most a pixel past it.
            [xx, 0.0, 0.0, yy, _, _] if xx.is_finite() && xx == yy && xx > 0.0 => {
                *scale /= xx;
                (inner + 1.0 + sampling.reach()) / xx + 1.0
            }
            _ => f64::INFINITY,
        },
        ImageFilter::Compose(filters) => filters
            .iter()
            .fold(inner, |inner, filter| spread_after(filter, inner, scale)),
        // A program filter restricts output to its input's content bounds
        // (ADR-0467 §2), so it adds no output spread past them.
        ImageFilter::Program { .. }
        | ImageFilter::Matrix(_)
        | ImageFilter::ColorAdjust(_)
        | ImageFilter::ColorLut(_) => inner,
        #[cfg(debug_assertions)]
        ImageFilter::OverflowIndicator { .. } => inner,
    }
}

/// What a blur whose tile mode is not `Decal` reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TiledBlur {
    /// A layer's filter: its tile mode fills the whole demand past its
    /// content, which has no bound.
    FillsTheDemand,
    /// A backdrop: it reads the backdrop its kernel's reach around its
    /// bounds and addresses the tile mode at the edge of that read, so it
    /// reaches as far as a `Decal` blur.
    ReadsItsReach,
}

/// The growth the GPU renderer gives `filter`, in physical pixels, with its
/// lengths mapped to the device by `transform`.
///
/// Shares [`ImageFilter::blur_renderer_reach`] with `flui-engine` so the
/// Gaussian and Dual Kawase pyramid blurs report identical kernel footprints,
/// accounting for `flui-engine`'s per-axis
/// scaling of `(sigma_x, sigma_y)` by `transform` before it picks a route
/// (magnifying, shrinking back into Dual Kawase's offset cap, and anisotropic
/// transforms that make unequal local sigmas isotropic in device space), with
/// a tiled blur reaching as `tiled` says.
fn transform_renderer_growth(filter: &ImageFilter, transform: &Matrix4, tiled: TiledBlur) -> f64 {
    let m = &transform.m;
    let col_x = m[0].hypot(m[1]);
    let col_y = m[4].hypot(m[5]);
    if !col_x.is_finite() || !col_y.is_finite() {
        return f64::INFINITY;
    }
    match filter {
        ImageFilter::Blur {
            sigma_x,
            sigma_y,
            tile_mode,
        } => {
            if !sigma_x.is_finite()
                || !sigma_y.is_finite()
                || (*tile_mode != TileMode::Decal && tiled == TiledBlur::FillsTheDemand)
            {
                return f64::INFINITY;
            }
            let sx = *sigma_x * col_x;
            let sy = *sigma_y * col_y;
            if !sx.is_finite() || !sy.is_finite() {
                return f64::INFINITY;
            }
            let mut reach = 0.0_f64;
            for (cand_x, cand_y) in [
                (*sigma_x, *sigma_y),
                (sx, sy),
                (sx.max(sy), sx.max(sy)),
                (sx.min(sy), sx.min(sy)),
            ] {
                let (rx, ry) = ImageFilter::blur_renderer_reach(cand_x, cand_y, *tile_mode);
                if !rx.is_finite() || !ry.is_finite() {
                    return f64::INFINITY;
                }
                reach = reach.max(rx.max(ry));
            }
            reach
        }
        ImageFilter::Dilate { radius } | ImageFilter::Erode { radius } => {
            // The engine maps the box's half side by the lengths per axis and
            // caps the device radius (ADR-0468 §1).
            let device = radius.abs() * col_x.max(col_y);
            if !device.is_finite() {
                return f64::INFINITY;
            }
            device.min(MAX_MORPHOLOGY_RADIUS).ceil()
        }
        ImageFilter::Program { reach, .. } => reach
            .mapped_device_reach(m[0], m[1], m[4], m[5])
            .map_or(f64::INFINITY, |(rx, ry)| rx.max(ry)),
        ImageFilter::Compose(filters) => filters
            .iter()
            .map(|step| transform_renderer_growth(step, transform, tiled))
            .sum(),
        ImageFilter::Matrix(_)
        | ImageFilter::ColorAdjust(_)
        | ImageFilter::ColorLut(_)
        | ImageFilter::Transform { .. } => 0.0,
        #[cfg(debug_assertions)]
        ImageFilter::OverflowIndicator { .. } => 0.0,
    }
}

/// The largest factor `transform` stretches a local length by.
fn max_scale(transform: &Matrix4) -> f64 {
    let m = &transform.m;
    let sx = m[0].hypot(m[1]);
    let sy = m[4].hypot(m[5]);
    if !sx.is_finite() || !sy.is_finite() {
        return f64::INFINITY;
    }
    sx.max(sy)
}

/// Whether `transform` maps the plane projectively; see
/// `flui_painting`'s damage extent for why a projective map is not bounded.
pub(crate) fn is_projective(transform: &Matrix4) -> bool {
    let m = &transform.m;
    !m[3].is_finite()
        || !m[7].is_finite()
        || !m[15].is_finite()
        || m[3].abs() > f64::EPSILON
        || m[7].abs() > f64::EPSILON
        || (m[15] - 1.0).abs() > f64::EPSILON
}

/// The map a transform filter whose source-from-shown map has the
/// `inverse` coefficients applies on the surface under `transform`.
fn shown_map(inverse: [f64; 6], transform: &Matrix4) -> Option<Matrix4> {
    let [xx, yx, xy, yy, x0, y0] = inverse;
    let mut shown_to_source = Matrix4::IDENTITY;
    shown_to_source.m[0] = xx;
    shown_to_source.m[1] = yx;
    shown_to_source.m[4] = xy;
    shown_to_source.m[5] = yy;
    shown_to_source.m[12] = x0;
    shown_to_source.m[13] = y0;
    Some(*transform * shown_to_source.try_inverse()? * transform.try_inverse()?)
}

/// Where `filter` moves what it takes from `input` under `transform`, its
/// spread left out: a transform filter's map, nothing for a kernel. The
/// spread is the filter's `device_spread`, which a footprint adds once on
/// the surface. `None` when the map has no bound, under a projective
/// ancestor.
pub(crate) fn moved(
    filter: &ImageFilter,
    input: Rect<f64>,
    transform: &Matrix4,
) -> Option<Rect<f64>> {
    if !input.is_finite() {
        return None;
    }
    match filter {
        ImageFilter::Transform { transform: map, .. } => {
            if is_projective(transform) {
                return None;
            }
            let moved = shown_map(map.inverse_coefficients(), transform)?;
            Some(moved.transform_rect(&input)).filter(Rect::is_finite)
        }
        ImageFilter::Compose(filters) => filters
            .iter()
            .try_fold(input, |input, filter| moved(filter, input, transform)),
        ImageFilter::Blur { .. }
        | ImageFilter::Dilate { .. }
        | ImageFilter::Erode { .. }
        | ImageFilter::Matrix(_)
        | ImageFilter::ColorAdjust(_)
        | ImageFilter::ColorLut(_)
        | ImageFilter::Program { .. } => Some(input),
        #[cfg(debug_assertions)]
        ImageFilter::OverflowIndicator { .. } => Some(input),
    }
}

/// Where `filter` draws what it takes from `input` (surface pixels) under
/// `transform`: spread by a kernel's reach, or moved where a transform
/// sends it, from the whole source pixels the input touches grown by the
/// sampling's reach, and a pixel past that once mapped. `None` when that
/// has no bound, under a projective ancestor.
pub(crate) fn footprint(
    filter: &ImageFilter,
    input: Rect<f64>,
    transform: &Matrix4,
) -> Option<Rect<f64>> {
    let mut lengths = Matrix4::IDENTITY;
    footprint_after(filter, input, transform, &mut lengths)
}

/// [`footprint`] of a step whose lengths the transforms before it map to the
/// surface by `lengths`, which a transform among its leaves composes onto
/// (ADR-0468 §1).
fn footprint_after(
    filter: &ImageFilter,
    input: Rect<f64>,
    transform: &Matrix4,
    lengths: &mut Matrix4,
) -> Option<Rect<f64>> {
    if !input.is_finite() {
        return None;
    }
    match filter {
        ImageFilter::Transform {
            transform: map,
            sampling,
        } => {
            if is_projective(transform) {
                return None;
            }
            let moved = shown_map(map.inverse_coefficients(), transform)?;
            // The source is whole device pixels, so a pixel the input covers
            // in part is read whole, and a read reaches past its sample point
            // before the map spreads it, as the renderer inflates its input
            // support (a 10× linear magnifier draws five device pixels past
            // the mapped source).
            let read = cover(input).expand(sampling.reach());
            *lengths = moved * *lengths;
            Some(moved.transform_rect(&read).expand(1.0)).filter(Rect::is_finite)
        }
        ImageFilter::Compose(filters) => filters.iter().try_fold(input, |input, filter| {
            footprint_after(filter, input, transform, lengths)
        }),
        ImageFilter::Program { reach, .. } => {
            let m = &transform.m;
            let (mut rx, mut ry) = reach.mapped_device_reach(m[0], m[1], m[4], m[5])?;
            if *lengths != Matrix4::IDENTITY {
                let lm = &lengths.m;
                let (lrx, lry) = reach.mapped_device_reach(lm[0], lm[1], lm[4], lm[5])?;
                rx = rx.max(lrx);
                ry = ry.max(lry);
            }
            Some(input.inflate(rx, ry)).filter(Rect::is_finite)
        }
        ImageFilter::Blur { .. } | ImageFilter::Dilate { .. } | ImageFilter::Erode { .. } => {
            // A layer's lengths are device pixels, which a transform before
            // the kernel scales as it scales the content.
            let mut reach = device_reach(filter, transform, TiledBlur::FillsTheDemand);
            if *lengths != Matrix4::IDENTITY {
                reach = reach.max(device_reach(filter, lengths, TiledBlur::FillsTheDemand));
            }
            reach
                .is_finite()
                .then(|| input.expand(reach))
                .filter(Rect::is_finite)
        }
        ImageFilter::Matrix(_) | ImageFilter::ColorAdjust(_) | ImageFilter::ColorLut(_) => {
            Some(input)
        }
        #[cfg(debug_assertions)]
        ImageFilter::OverflowIndicator { .. } => Some(input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BackdropFilterLayer;
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{BlendMode, TileMode};

    /// A layer kernel after a 2x magnifier blurs the magnified content by
    /// twice its sigma (ADR-0468 §1), so the footprint and the spread reach
    /// that far past the magnified input, not the stated sigma's reach.
    #[test]
    fn a_kernel_after_a_magnifier_spreads_by_the_magnified_lengths() {
        let input = Rect::from_ltrb(100.0, 100.0, 140.0, 140.0);
        let doubled = Matrix4::scaling(2.0, 2.0, 1.0);
        // The engine draws each kernel by the lengths the 2x magnifier leaves:
        // a sigma of 8, a box of half side 8.
        for kernel in [
            ImageFilter::blur(4.0),
            ImageFilter::dilate(4.0),
            ImageFilter::erode(4.0),
        ] {
            let chain = ImageFilter::Compose(vec![
                ImageFilter::try_magnify(Point::new(120.0, 120.0), 2.0).expect("valid 2x scale"),
                kernel.clone(),
            ]);
            let magnified = device_reach(&kernel, &doubled, TiledBlur::FillsTheDemand);
            let stated = device_reach(&kernel, &Matrix4::IDENTITY, TiledBlur::FillsTheDemand);
            assert!(
                magnified > stated + 3.0,
                "{kernel:?}: {magnified} against {stated}"
            );
            let shown = footprint(&chain, input, &Matrix4::IDENTITY).expect("a bounded footprint");
            assert!(
                shown.right() >= 160.0 + magnified,
                "{kernel:?}: the footprint {shown:?} reaches the magnified kernel ({magnified})"
            );
            let growth = transform_renderer_growth(&kernel, &doubled, TiledBlur::FillsTheDemand);
            let unmagnified =
                transform_renderer_growth(&kernel, &Matrix4::IDENTITY, TiledBlur::FillsTheDemand);
            assert!(
                growth >= 2.0 * unmagnified - 1.0,
                "{kernel:?}: growth {growth} under 2x against {unmagnified}"
            );
            let spread = device_spread(&chain, 0.0);
            assert!(
                spread >= growth,
                "{kernel:?}: the spread {spread} covers the magnified kernel's growth {growth}"
            );
        }
    }

    #[test]
    fn composed_and_non_finite_backdrop_filters_report_sound_closures() {
        let bounds = Rect::from_xywh(100.0, 100.0, 40.0, 40.0);
        let blur = ImageFilter::blur(20.0);
        let shift = ImageFilter::try_magnify(Point::ZERO, 0.5).expect("valid 0.5x scale");

        let Closure::Bounded {
            reads: blur_reads, ..
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                blur.clone(),
                BlendMode::SrcOver,
                bounds,
            )),
            &Matrix4::IDENTITY,
            bounds,
        )
        else {
            panic!("finite blur backdrop must be bounded");
        };
        let Closure::Bounded {
            reads: shift_reads, ..
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                shift.clone(),
                BlendMode::SrcOver,
                bounds,
            )),
            &Matrix4::IDENTITY,
            bounds,
        )
        else {
            panic!("finite transform backdrop must be bounded");
        };

        // Composed `[blur(20), magnify(0.5)]` blurs the backdrop (60 px reach) and then samples
        // `[200..280]` of that blurred backdrop, reading up to `280 + 60 = 340` (`>= blur_reach + shift_reach`).
        let composed = ImageFilter::Compose(vec![blur, shift]);
        let Closure::Bounded {
            reads: composed_reads,
            ..
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                composed,
                BlendMode::SrcOver,
                bounds,
            )),
            &Matrix4::IDENTITY,
            bounds,
        )
        else {
            panic!("finite composed backdrop must be bounded");
        };
        let blur_extra = blur_reads.right() - bounds.right();
        let shift_extra = shift_reads.right() - bounds.right();
        let composed_extra = composed_reads.right() - bounds.right();
        assert!(
            composed_extra >= blur_extra + shift_extra - 2.0,
            "composed backdrop reach ({composed_extra}) must cover both transform ({shift_extra}) and kernel ({blur_extra}) reach"
        );

        // Reverse composition `[magnify(0.5), blur(20)]` blurs the 0.5x-shrunk image by a sigma of
        // 10 device pixels (ADR-0468 §1). The reach under a shrink covers either reading of the
        // sigma, so 60 px of reach on the shrunk image maps back to `2 * 60 = 120` px around
        // `[200..280]` (`right >= 400`).
        let reverse_composed = ImageFilter::Compose(vec![
            ImageFilter::try_magnify(Point::ZERO, 0.5).expect("valid 0.5x scale"),
            ImageFilter::blur(20.0),
        ]);
        let Closure::Bounded {
            reads: reverse_reads,
            ..
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                reverse_composed,
                BlendMode::SrcOver,
                bounds,
            )),
            &Matrix4::IDENTITY,
            bounds,
        )
        else {
            panic!("finite reverse composed backdrop must be bounded");
        };
        assert!(
            reverse_reads.right() >= 400.0,
            "transform-then-blur backdrop right edge ({}) must cover 400.0",
            reverse_reads.right()
        );

        // `[magnify(2) about (300, 120), blur(4)]` blurs the doubled image by a sigma of 8 device
        // pixels, whose reach maps back at half its width around `[200..220]`, right of the
        // bounds: past the reach of a sigma of 4.
        let small_blur = ImageFilter::blur(4.0);
        let magnifier = ImageFilter::Compose(vec![
            ImageFilter::try_magnify(Point::new(300.0, 120.0), 2.0).expect("valid 2x scale"),
            small_blur.clone(),
        ]);
        let Closure::Bounded {
            reads: magnified_reads,
            ..
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                magnifier,
                BlendMode::SrcOver,
                bounds,
            )),
            &Matrix4::IDENTITY,
            bounds,
        )
        else {
            panic!("finite magnified backdrop must be bounded");
        };
        let magnified = device_reach(
            &small_blur,
            &Matrix4::scaling(2.0, 2.0, 1.0),
            TiledBlur::ReadsItsReach,
        );
        let stated = device_reach(&small_blur, &Matrix4::IDENTITY, TiledBlur::ReadsItsReach);
        assert!(magnified > stated + 4.0, "{magnified} against {stated}");
        assert!(
            magnified_reads.right() >= 220.0 + 0.5 * magnified,
            "blur-after-magnifier backdrop right edge ({}) covers the magnified reach ({magnified})",
            magnified_reads.right()
        );

        // NaN sigma on one axis (`sigma_x = NaN, sigma_y = 2.0`) must NOT be swallowed by `f64::max`!
        let nan_blur = ImageFilter::Blur {
            sigma_x: f64::NAN,
            sigma_y: 2.0,
            tile_mode: TileMode::Decal,
        };
        assert_eq!(
            read_closure(
                &Layer::from(BackdropFilterLayer::new(
                    nan_blur.clone(),
                    BlendMode::SrcOver,
                    bounds,
                )),
                &Matrix4::IDENTITY,
                bounds,
            ),
            Closure::Unbounded,
            "NaN sigma_x with finite sigma_y must produce Closure::Unbounded"
        );
        assert_eq!(
            read_closure(
                &Layer::from(crate::ImageFilterLayer::new(nan_blur)),
                &Matrix4::IDENTITY,
                bounds,
            ),
            Closure::Unbounded,
            "foreground ImageFilterLayer with NaN sigma_x must produce Closure::Unbounded"
        );

        // NaN morphology radius (`Dilate` and `Erode`) and single-edge NaN content must produce `Closure::Unbounded`.
        for nan_morph in [
            ImageFilter::Dilate { radius: f64::NAN },
            ImageFilter::Erode { radius: f64::NAN },
        ] {
            assert_eq!(
                read_closure(
                    &Layer::from(BackdropFilterLayer::new(
                        nan_morph.clone(),
                        BlendMode::SrcOver,
                        bounds,
                    )),
                    &Matrix4::IDENTITY,
                    bounds,
                ),
                Closure::Unbounded,
                "NaN morphology radius on backdrop must produce Closure::Unbounded"
            );
            assert_eq!(
                read_closure(
                    &Layer::from(crate::ImageFilterLayer::new(nan_morph)),
                    &Matrix4::IDENTITY,
                    bounds,
                ),
                Closure::Unbounded,
                "NaN morphology radius on foreground ImageFilterLayer must produce Closure::Unbounded"
            );
        }

        let nan_edge_content = Rect::from_ltrb(f64::NAN, 0.0, 10.0, 10.0);
        assert_eq!(
            read_closure(
                &Layer::from(crate::ImageFilterLayer::new(
                    ImageFilter::try_magnify(Point::ZERO, 1.0).expect("identity transform"),
                )),
                &Matrix4::IDENTITY,
                nan_edge_content,
            ),
            Closure::Unbounded,
            "single-edge NaN content under ImageFilter::Transform must produce Closure::Unbounded"
        );

        // Magnifying CTM (`2x`, e.g. `dpr = 2.0`) scales backdrop sigma from `15.0` to `30.0`
        // (4-level Dual Kawase halo = 172 px > 3 * 15 * 2 = 90 px): `reads` must cover all 172 px!
        let dpr2 = Matrix4::scaling(2.0, 2.0, 1.0);
        let Closure::Bounded {
            reads: kawase_reads,
            writes: kawase_writes,
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur(15.0),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            )),
            &dpr2,
            bounds,
        )
        else {
            panic!("2x scaled blur(15.0) backdrop must be bounded");
        };
        let (expected_kawase, _) = ImageFilter::blur_renderer_reach(30.0, 30.0, TileMode::Decal);
        assert!(
            kawase_reads.right() - kawase_writes.right() >= expected_kawase,
            "2x scaled backdrop blur reach ({}) must cover Dual Kawase halo ({expected_kawase})",
            kawase_reads.right() - kawase_writes.right()
        );

        // Shrinking CTM (`0.4x`) scales `blur(80.0)` down to `32.0`, re-entering the 4-level
        // Dual Kawase pyramid, and anisotropic CTM (`1.5125x, 1.0x`) brings `(8.0, 12.1)` to
        // isotropic `(12.1, 12.1)` (the 3-level pyramid): `reads` must cover both.
        let shrink_ctm = Matrix4::scaling(0.4, 0.4, 1.0);
        let Closure::Bounded {
            reads: shrink_reads,
            writes: shrink_writes,
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur(80.0),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            )),
            &shrink_ctm,
            bounds,
        )
        else {
            panic!("0.4x scaled blur(80.0) backdrop must be bounded");
        };
        let (expected_shrink, _) = ImageFilter::blur_renderer_reach(32.0, 32.0, TileMode::Decal);
        assert!(
            shrink_reads.right() - shrink_writes.right() >= expected_shrink,
            "0.4x scaled backdrop blur reach ({}) must cover Dual Kawase halo ({expected_shrink})",
            shrink_reads.right() - shrink_writes.right()
        );

        let aniso_ctm = Matrix4::scaling(1.5125, 1.0, 1.0);
        let Closure::Bounded {
            reads: aniso_reads,
            writes: aniso_writes,
        } = read_closure(
            &Layer::from(BackdropFilterLayer::new(
                ImageFilter::Blur {
                    sigma_x: 8.0,
                    sigma_y: 12.1,
                    tile_mode: TileMode::Decal,
                },
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            )),
            &aniso_ctm,
            bounds,
        )
        else {
            panic!("anisotropic scaled blur(8.0, 12.1) backdrop must be bounded");
        };
        let (expected_aniso, _) = ImageFilter::blur_renderer_reach(12.1, 12.1, TileMode::Decal);
        assert!(
            aniso_reads.right() - aniso_writes.right() >= expected_aniso,
            "anisotropic backdrop blur reach ({}) must cover Dual Kawase halo ({expected_aniso})",
            aniso_reads.right() - aniso_writes.right()
        );

        // Overflowing `surface_map` conjugation (`1e200 * 1e200 = INF`, `INF * 0 = NaN`) must
        // return `Closure::Unbounded` rather than letting `f64::max` drop the `NaN` row!
        let extreme_ctm = Matrix4::scaling(1e200, 1.0, 1.0);
        let extreme_composed = ImageFilter::Compose(vec![
            ImageFilter::Transform {
                transform: flui_painting::paint::ImageTransform::try_new(
                    1e-200, 0.0, 0.0, 1.0, 0.0, 0.0,
                )
                .expect("finite non-singular transform"),
                sampling: flui_painting::paint::ImageSampling::Linear,
            },
            ImageFilter::blur(1e-200),
        ]);
        assert_eq!(
            read_closure(
                &Layer::from(BackdropFilterLayer::new(
                    extreme_composed,
                    BlendMode::SrcOver,
                    Rect::from_xywh(0.0, 0.0, 0.0, 10.0),
                )),
                &extreme_ctm,
                bounds,
            ),
            Closure::Unbounded,
            "overflowing surface_map conjugation must produce Closure::Unbounded"
        );
    }

    /// `ImageFilter::Program` with reach `(8, 2)` under a scale of `2` grows
    /// damage by `(16, 4)` device px, and under anisotropic scale `(3, 2)` by
    /// `(24, 4)` device px (ADR-0467 §2 Confirmation).
    #[test]
    fn program_filter_reach_under_scale_grows_damage_per_axis() {
        use flui_painting::paint::FragmentProgram;

        let prog = FragmentProgram::try_new(
            "id",
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return flui_input(vec2<f32>(0.0)); }",
            0,
        )
        .expect("valid program");
        let filter = ImageFilter::try_program(prog.shader(), 8.0, 2.0).expect("valid reach");
        let content = Rect::from_xywh(100.0, 100.0, 40.0, 40.0);

        let Closure::Bounded { reads, writes } = read_closure(
            &Layer::from(crate::ImageFilterLayer::new(filter.clone())),
            &Matrix4::scaling(2.0, 2.0, 1.0),
            content,
        ) else {
            panic!("program filter under scale 2 must be bounded");
        };
        assert_eq!(reads, Rect::from_ltrb(84.0, 96.0, 156.0, 144.0));
        assert_eq!(writes, Rect::from_ltrb(84.0, 96.0, 156.0, 144.0));

        let Closure::Bounded { reads, writes } = read_closure(
            &Layer::from(crate::ImageFilterLayer::new(filter)),
            &Matrix4::scaling(3.0, 2.0, 1.0),
            content,
        ) else {
            panic!("program filter under anisotropic scale (3, 2) must be bounded");
        };
        assert_eq!(reads, Rect::from_ltrb(76.0, 96.0, 164.0, 144.0));
        assert_eq!(writes, Rect::from_ltrb(76.0, 96.0, 164.0, 144.0));
    }
}
