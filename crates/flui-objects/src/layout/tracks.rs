//! Track sizing: how the extents of a row of tracks (a table's columns, a grid's columns or
//! rows) are decided from [`TrackSize`]s, the room the parent offers, the gap between tracks and
//! the intrinsic sizes of each track's content.
//!
//! [`resolve`] takes the gaps out of the room first, then runs in three passes. The first asks
//! each track for its ideal extent (the content's maximum intrinsic extent for a content track),
//! its floor (the minimum intrinsic extent) and its flex factor. The second grows the flexible
//! tracks to fill the target extent (the maximum when it is finite, else the minimum), or, when
//! no track flexes, grows every track by the same amount up to the minimum. The third shrinks
//! the tracks that exceed the maximum in two rounds: the flexible tracks in proportion to their
//! flex down to their floors, then every track still above its floor by an equal amount. A
//! table has no gap and passes zero.
//!
//! - **`Fraction` clamps to `0.0..=1.0`** and is a share of the maximum less the gaps, as its
//!   doc says: a fraction above one would make a track wider than its container. Against an
//!   unbounded maximum a fraction resolves to zero.
//! - **A negative or NaN `Fixed` length or `Fraction` is zero, and so is a flex factor that is
//!   negative or not finite**, so no track resolves to a negative extent and no child of a
//!   grid or a table is laid out in a negative cell.
//! - **`Max` and `Min`** evaluate both operands against the same content and room and fold
//!   the extents by `max`/`min` and the flex factors by [`combine_flex`]; they nest.
//! - **`Intrinsic { flex }`**: the content's intrinsic extent is the track's floor, and a
//!   `Some(flex)` also claims leftover room in the grow pass.

use smallvec::SmallVec;

/// Inline track capacity for stack-resident track resolution buffers.
pub(crate) const INLINE_TRACKS: usize = 8;

/// Resolved per-track extents stored inline up to [`INLINE_TRACKS`].
pub(crate) type TrackExtents = SmallVec<[f64; INLINE_TRACKS]>;

/// How one track's extent (a table column's width) is decided.
///
/// The leaf variants (`Fixed`/`Flex`/`Intrinsic`/`Fraction`) are cheap value
/// specs; [`Max`](Self::Max)/[`Min`](Self::Min) are *combinators* that wrap
/// two other specs, which is why this enum owns them behind [`Box`] and is
/// therefore [`Clone`] but not `Copy` (a recursive type cannot be `Copy`).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum TrackSize {
    /// Fixed extent in logical pixels.
    ///
    /// The track is always exactly this extent regardless of content. A negative or NaN
    /// extent is zero.
    Fixed(f64),

    /// Flexible extent with a flex factor.
    ///
    /// Similar to the `Flex` widget: distributes remaining space proportionally.
    /// A track with `Flex(2.0)` is twice as wide as one with `Flex(1.0)`. The
    /// content sets no floor: a cell wider than its share overflows it. A factor that is
    /// negative or not finite is zero, here and in `Intrinsic`.
    Flex(f64),

    /// Extent of the widest content, with an optional flex factor.
    ///
    /// The track is sized to fit its widest cell (this asks every cell of the
    /// track for its intrinsic extent). When `flex` is `Some`, the track ALSO
    /// takes part in the leftover-space distribution once the non-flexible
    /// tracks are sized, its content extent acting as a floor. `None` means it
    /// never takes extra space.
    Intrinsic {
        /// Optional flex factor for distributing leftover space;
        /// `None` means the track never takes extra space.
        flex: Option<f64>,
    },

    /// Fraction of the available extent (0.0-1.0), the gaps between the tracks left out.
    ///
    /// For example, `Fraction(0.25)` means 25% of the parent's maximum extent less the gaps
    /// between the tracks (a table has none), so fractions that sum to one fill it.
    /// Values are clamped to the 0.0-1.0 range, and NaN is zero.
    Fraction(f64),

    /// The larger of two track sizes, evaluated independently.
    ///
    /// For "10% of the container width or 100px, whichever is bigger", use
    /// `TrackSize::max(Fixed(100.0), Fraction(0.1))`. Both `a` and `b`
    /// are evaluated (so if either is expensive, so is this).
    Max(Box<TrackSize>, Box<TrackSize>),

    /// The smaller of two track sizes, evaluated independently.
    ///
    /// For "10% of the container width but never bigger than 100px", use
    /// `TrackSize::min(Fixed(100.0), Fraction(0.1))`. Both `a` and `b`
    /// are evaluated.
    Min(Box<TrackSize>, Box<TrackSize>),
}

impl TrackSize {
    /// The larger of `a` and `b` (see [`TrackSize::Max`]).
    #[must_use]
    pub fn max(a: TrackSize, b: TrackSize) -> Self {
        TrackSize::Max(Box::new(a), Box::new(b))
    }

    /// The smaller of `a` and `b` (see [`TrackSize::Min`]).
    #[must_use]
    pub fn min(a: TrackSize, b: TrackSize) -> Self {
        TrackSize::Min(Box::new(a), Box::new(b))
    }

    /// This track's extent for `query_kind` and its flex factor, against a
    /// parent whose maximum extent is `available` (only `Fraction` reads it).
    ///
    /// Only `Intrinsic` asks for the content, through `query(track,
    /// query_kind)`; the other leaves are a pure function of `available`.
    /// Recursion depth equals the nesting depth of the combinators.
    pub(crate) fn extent(
        &self,
        track: usize,
        available: f64,
        query_kind: IntrinsicQuery,
        query: &mut impl FnMut(usize, IntrinsicQuery) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<(f64, Option<f64>)> {
        Ok(match self {
            TrackSize::Fixed(value) => (at_least_zero(*value), None),
            TrackSize::Flex(flex) => (0.0, Some(flex_factor(*flex))),
            TrackSize::Fraction(fraction) => {
                let fraction = at_least_zero(*fraction).min(1.0);
                let extent = if available.is_finite() {
                    fraction * available
                } else {
                    0.0
                };
                (extent, None)
            }
            TrackSize::Intrinsic { flex } => (query(track, query_kind)?, flex.map(flex_factor)),
            TrackSize::Max(a, b) => {
                let (ea, fa) = a.extent(track, available, query_kind, query)?;
                let (eb, fb) = b.extent(track, available, query_kind, query)?;
                (ea.max(eb), combine_flex(fa, fb, f64::max))
            }
            TrackSize::Min(a, b) => {
                let (ea, fa) = a.extent(track, available, query_kind, query)?;
                let (eb, fb) = b.extent(track, available, query_kind, query)?;
                (ea.min(eb), combine_flex(fa, fb, f64::min))
            }
        })
    }

    /// Whether this track's extent reads its content: it is `Intrinsic`, or a combinator with
    /// an `Intrinsic` operand.
    pub(crate) fn reads_content(&self) -> bool {
        match self {
            TrackSize::Intrinsic { .. } => true,
            TrackSize::Max(a, b) | TrackSize::Min(a, b) => a.reads_content() || b.reads_content(),
            TrackSize::Fixed(_) | TrackSize::Flex(_) | TrackSize::Fraction(_) => false,
        }
    }

    /// Whether this track has a flex factor, which [`resolve`] grows into free room: `Flex`, an
    /// `Intrinsic` with a flex, or a combinator with such an operand.
    pub(crate) fn flexes(&self) -> bool {
        match self {
            TrackSize::Flex(_) => true,
            TrackSize::Intrinsic { flex } => flex.is_some(),
            TrackSize::Max(a, b) | TrackSize::Min(a, b) => a.flexes() || b.flexes(),
            TrackSize::Fixed(_) | TrackSize::Fraction(_) => false,
        }
    }
}

impl Default for TrackSize {
    #[inline]
    fn default() -> Self {
        TrackSize::Flex(1.0)
    }
}

/// Which intrinsic extent a content track asks of its cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntrinsicQuery {
    /// Each cell's minimum intrinsic extent.
    Min,
    /// Each cell's maximum intrinsic extent.
    Max,
}

/// Folds two operands' flex factors for a `Max`/`Min` combinator.
///
/// A `None` operand contributes no flex, so the other operand's flex passes
/// through unchanged; when both carry flex, `fold` (`f64::max` for `Max`,
/// `f64::min` for `Min`) picks between them.
fn combine_flex(a: Option<f64>, b: Option<f64>, fold: impl Fn(f64, f64) -> f64) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(fold(a, b)),
        (a, b) => a.or(b),
    }
}

/// Convergence tolerance of the two-round shrink in [`resolve`]: a millionth of a logical pixel,
/// below what a column width can show, so a deficit smaller than it ends the rounds.
const EPSILON: f64 = 1e-6;

/// The extents of `tracks`, in order, for a parent that allows between `min_extent` and
/// `max_extent` (either may be unbounded: `0.0` and `f64::INFINITY`), with `gap` logical pixels
/// between each two neighbouring tracks.
///
/// The gaps take their room first: the tracks share what is left of `min_extent` and
/// `max_extent` once the gaps are taken out ([`room`]), so the extents returned plus the gaps
/// fill the same bounds the tracks alone would without gaps. A `Fraction` is a share of that
/// room too, so fractions that sum to one fill the maximum with their gaps. `gap` is finite and
/// at least zero.
///
/// `query(track, kind)` answers the largest intrinsic extent, of the `kind` asked, of the
/// content of the track at that index; only content tracks call it, each asking for its
/// maximum and then its minimum. The first error it returns is returned unchanged. The
/// passes are the module's.
pub(crate) fn resolve<'t>(
    tracks: impl IntoIterator<Item = &'t TrackSize>,
    gap: f64,
    min_extent: f64,
    max_extent: f64,
    mut query: impl FnMut(usize, IntrinsicQuery) -> flui_rendering::RenderResult<f64>,
) -> flui_rendering::RenderResult<TrackExtents> {
    debug_assert!(gap.is_finite() && gap >= 0.0, "a gap of {gap}");
    let tracks: SmallVec<[&TrackSize; INLINE_TRACKS]> = tracks.into_iter().collect();
    let min_room = room(tracks.len(), gap, min_extent);
    let max_room = room(tracks.len(), gap, max_extent);
    let mut extents = TrackExtents::with_capacity(tracks.len());
    let mut floors = TrackExtents::with_capacity(tracks.len());
    let mut flexes: SmallVec<[Option<f64>; INLINE_TRACKS]> = SmallVec::with_capacity(tracks.len());

    // Pass 1: ideal extents, floors, flex.
    for (track, size) in tracks.into_iter().enumerate() {
        let (ideal, flex) = size.extent(track, max_room, IntrinsicQuery::Max, &mut query)?;
        let (floor, _) = size.extent(track, max_room, IntrinsicQuery::Min, &mut query)?;
        extents.push(ideal);
        floors.push(floor);
        flexes.push(flex);
    }

    grow_and_shrink(&mut extents, &floors, &mut flexes, min_room, max_room);
    Ok(extents)
}

/// The sum of the extents of `tracks` for `query_kind` when the parent offers unbounded room,
/// with `gap` between each two neighbouring tracks: a fraction is zero there, a flexible track
/// contributes nothing and a content track its content's intrinsic extent. `query` is
/// [`resolve`]'s.
pub(crate) fn intrinsic_extent<'t>(
    tracks: impl IntoIterator<Item = &'t TrackSize>,
    gap: f64,
    query_kind: IntrinsicQuery,
    mut query: impl FnMut(usize, IntrinsicQuery) -> flui_rendering::RenderResult<f64>,
) -> flui_rendering::RenderResult<f64> {
    let mut total = 0.0_f64;
    let mut count = 0_usize;
    for (track, size) in tracks.into_iter().enumerate() {
        let (extent, _) = size.extent(track, f64::INFINITY, query_kind, &mut query)?;
        total += extent;
        count += 1;
    }
    Ok(total + gaps_between(count, gap))
}

/// `value` when it is above zero, else zero: a negative or NaN length or fraction a caller
/// wrote is no extent, so no track resolves to a negative or NaN extent. An infinite length
/// stays infinite; a grid refuses the total it makes.
fn at_least_zero(value: f64) -> f64 {
    // `f64::max` returns the other operand when one is NaN.
    value.max(0.0)
}

/// `flex` when it is a finite factor above zero, else zero: a negative factor would shrink a
/// track as the others grow, and an infinite one makes every share `inf / inf`.
fn flex_factor(flex: f64) -> f64 {
    if flex.is_finite() && flex > 0.0 {
        flex
    } else {
        0.0
    }
}

/// The room `gap` takes between `count` tracks: one gap fewer than the tracks.
pub(crate) fn gaps_between(count: usize, gap: f64) -> f64 {
    gap * count.saturating_sub(1) as f64
}

/// What `count` tracks with `gap` between neighbours have of `extent` once the gaps are taken
/// out, at least zero; an unbounded `extent` stays unbounded.
pub(crate) fn room(count: usize, gap: f64, extent: f64) -> f64 {
    (extent - gaps_between(count, gap)).max(0.0)
}

/// Passes 2 and 3 of [`resolve`], over the ideal `extents`, their `floors` and `flexes`.
fn grow_and_shrink(
    extents: &mut [f64],
    floors: &[f64],
    flexes: &mut [Option<f64>],
    min_extent: f64,
    max_extent: f64,
) {
    let track_count = extents.len();
    debug_assert_eq!(floors.len(), track_count);
    debug_assert_eq!(flexes.len(), track_count);
    if track_count == 0 {
        return;
    }

    let mut total: f64 = extents.iter().sum();
    let unflexed_total: f64 = extents
        .iter()
        .zip(flexes.iter())
        .filter_map(|(e, f)| f.is_none().then_some(*e))
        .sum();
    let mut total_flex: f64 = flexes.iter().flatten().sum();

    // Pass 2: grow toward the target extent.
    if total_flex > 0.0 {
        // This can only grow the tracks, but it grows them to at least the target.
        let target = if max_extent.is_finite() {
            max_extent
        } else {
            min_extent
        };
        if total < target {
            let remaining = target - unflexed_total;
            for x in 0..track_count {
                if let Some(flex) = flexes[x] {
                    let flexed = remaining * flex / total_flex;
                    if extents[x] < flexed {
                        total += flexed - extents[x];
                        extents[x] = flexed;
                    }
                }
            }
        }
    } else if total < min_extent {
        // The flex grow above and this equal grow are the two exclusive branches of pass 2.
        let delta = (min_extent - total) / track_count as f64;
        for e in extents.iter_mut() {
            *e += delta;
        }
        total = min_extent;
    }

    // Pass 3: shrink to fit the maximum extent.
    if total > max_extent {
        let mut deficit = total - max_extent;
        let mut available_tracks = track_count;

        // Round 1: shrink the flexible tracks in proportion toward their
        // floors, re-accumulating `total_flex` as tracks reach theirs.
        while deficit > EPSILON && total_flex > EPSILON {
            let mut new_total_flex = 0.0_f64;
            for x in 0..track_count {
                if let Some(flex) = flexes[x] {
                    let shrunk = extents[x] - deficit * flex / total_flex;
                    if shrunk <= floors[x] {
                        deficit -= extents[x] - floors[x];
                        extents[x] = floors[x];
                        flexes[x] = None;
                        available_tracks -= 1;
                    } else {
                        deficit -= extents[x] - shrunk;
                        extents[x] = shrunk;
                        new_total_flex += flex;
                    }
                    debug_assert!(extents[x] >= 0.0, "track {x} extent went negative");
                }
            }
            total_flex = new_total_flex;
        }

        // Round 2: an equal shrink of every track not at its floor yet.
        while deficit > EPSILON && available_tracks > 0 {
            let delta = deficit / available_tracks as f64;
            let mut new_available_tracks = 0;
            for x in 0..track_count {
                let room = extents[x] - floors[x];
                if room > 0.0 {
                    if room <= delta {
                        deficit -= extents[x] - floors[x];
                        extents[x] = floors[x];
                    } else {
                        deficit -= delta;
                        extents[x] -= delta;
                        new_available_tracks += 1;
                    }
                }
            }
            available_tracks = new_available_tracks;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A query that panics if called: `Fixed`/`Flex`/`Fraction` tracks never
    /// ask for their content.
    fn deny_query() -> impl FnMut(usize, IntrinsicQuery) -> flui_rendering::RenderResult<f64> {
        |track, kind| panic!("non-Intrinsic track {track} asked for its content ({kind:?})")
    }

    #[test]
    fn fractions_are_clamped_to_zero_and_one() {
        // `TrackSize::Fraction`'s doc promises a 0.0..=1.0 clamp: 1.5 behaves as
        // 1.0 and does not make a 150px track of a 100px container, and -0.5
        // behaves as 0.0 and does not make a negative track. The fixed track
        // beside it keeps the total at the minimum, so no grow hides the sign.
        let cases: [(&[TrackSize], f64, f64, Vec<f64>); 2] = [
            (&[TrackSize::Fraction(1.5)], 0.0, 100.0, vec![100.0]),
            (
                &[TrackSize::Fraction(-0.5), TrackSize::Fixed(100.0)],
                0.0,
                200.0,
                vec![0.0, 100.0],
            ),
        ];
        for (tracks, min_extent, max_extent, expected) in cases {
            let widths = resolve(tracks, 0.0, min_extent, max_extent, deny_query())
                .expect("fraction tracks ask for no content");
            assert_eq!(widths.as_slice(), expected.as_slice(), "{tracks:?}");
        }
    }

    #[test]
    fn invalid_lengths_and_flex_factors_are_zero() {
        // With no gap, as a table resolves its columns: a negative or NaN length or fraction
        // makes no negative or NaN track, and a factor that is negative or not finite takes no
        // share, so the valid flex takes the room.
        let tracks = [
            TrackSize::Fixed(-10.0),
            TrackSize::Fixed(f64::NAN),
            TrackSize::Fraction(f64::NAN),
            TrackSize::Flex(-1.0),
            TrackSize::Flex(f64::INFINITY),
            TrackSize::Flex(f64::NAN),
            TrackSize::Flex(2.0),
        ];
        let widths = resolve(&tracks, 0.0, 0.0, 100.0, deny_query())
            .expect("these tracks ask for no content");
        assert_eq!(widths.as_slice(), &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 100.0]);
    }
}
