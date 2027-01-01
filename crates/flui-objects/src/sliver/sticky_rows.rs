//! Sticky rows of a lazy list: the indices that head a section, and where the header of the
//! section at the leading edge is painted.
//!
//! A list with sticky rows paints the header of the section its first visible row belongs to at
//! the leading edge of the viewport, over the rows, until the next header arrives and pushes it
//! off. `RenderSliverList` and `RenderSliverVariedExtentList` take the mode; the pass that lays
//! the stuck header out, shows it last and keeps it built outside the band is
//! `super::band_parts`.
//!
//! One level pins: a header is a row, and sections do not nest. The fixed-extent list and the
//! grid keep walks of their own and have no sticky rows.

use std::rc::Rc;

use flui_layer::StaysWithin;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::SliverConstraints;
use flui_rendering::virtualization::Virtualizer;

use super::kept_place;
use super::virtualized_band::{point, stored_extent};

/// The indices of a list's rows that head a section, strictly increasing.
///
/// Built once by [`try_new`](Self::try_new) and shared by `Rc` between the view that configures
/// the list and its render object. The header of the section that holds a row is a binary
/// search: `O(log n)` in the number of headers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StickyRows {
    headers: Box<[usize]>,
}

/// [`StickyRows::try_new`] refused a header index that is not above the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("sticky row {index} follows {previous}: header indices must be strictly increasing")]
pub struct StickyRowsError {
    /// The index before the one refused.
    pub previous: usize,
    /// The index refused.
    pub index: usize,
}

impl StickyRows {
    /// The headers at `headers`, which must be strictly increasing.
    ///
    /// # Errors
    ///
    /// [`StickyRowsError`] names the first index that is not above the one before it.
    pub fn try_new(headers: impl IntoIterator<Item = usize>) -> Result<Self, StickyRowsError> {
        let headers: Box<[usize]> = headers.into_iter().collect();
        if let Some(pair) = headers.windows(2).find(|pair| pair[1] <= pair[0]) {
            return Err(StickyRowsError {
                previous: pair[0],
                index: pair[1],
            });
        }
        Ok(Self { headers })
    }

    /// The header of the section that holds row `index`: the last header at or before it, or
    /// `None` for a row above the first header.
    ///
    /// Complexity: `O(log n)` in the number of headers.
    #[must_use]
    pub fn header_of(&self, index: usize) -> Option<usize> {
        let after = self.headers.partition_point(|&header| header <= index);
        after.checked_sub(1).map(|at| self.headers[at])
    }

    /// The first header after row `index`, which ends the section that holds it.
    ///
    /// Complexity: `O(log n)` in the number of headers.
    #[must_use]
    pub fn header_after(&self, index: usize) -> Option<usize> {
        let after = self.headers.partition_point(|&header| header <= index);
        self.headers.get(after).copied()
    }

    /// The header the pass under `constraints` sticks: the header of the row at the leading
    /// edge, after any overlap. `None` when no row lies there (the list is scrolled past, or
    /// not reached) or that row precedes the first header.
    ///
    /// Complexity: `O(log n)` in the item count and in the number of headers.
    pub(super) fn stuck(
        &self,
        virtualizer: &Virtualizer,
        constraints: &SliverConstraints,
    ) -> Option<usize> {
        let leading = leading_edge(constraints);
        if constraints.remaining_paint_extent <= 0.0
            || virtualizer.is_empty()
            || leading >= virtualizer.total_extent().value()
        {
            return None;
        }
        let first = virtualizer.query(&point(leading)).first;
        self.header_of(first)
            .filter(|&header| header < virtualizer.len())
    }

    /// Where `header` is laid out along the main axis while stuck: its own offset, raised to
    /// the leading edge, and lowered so that it ends where the next header begins, or where the
    /// list ends.
    pub(super) fn stuck_offset(
        &self,
        header: usize,
        virtualizer: &Virtualizer,
        constraints: &SliverConstraints,
    ) -> f64 {
        let natural = virtualizer.offset_of(header);
        natural
            .max(leading_edge(constraints))
            .min(self.last_offset(header, virtualizer))
            .max(natural)
    }

    /// Where `header` ends where the next one begins, or where the list ends.
    fn last_offset(&self, header: usize, virtualizer: &Virtualizer) -> f64 {
        let end = match self.header_after(header) {
            Some(next) if next < virtualizer.len() => virtualizer.offset_of(next),
            _ => virtualizer.total_extent().value(),
        };
        end - stored_extent(virtualizer, header)
    }

    /// Where `header` keeps its place at the leading edge while the rows scroll on from under
    /// `constraints`.
    pub(super) fn stays(
        &self,
        header: usize,
        virtualizer: &Virtualizer,
        constraints: &SliverConstraints,
    ) -> StaysWithin {
        let hold = kept_place::distance_to_hold(constraints);
        let within = StaysWithin::new(
            virtualizer.offset_of(header) + hold,
            self.last_offset(header, virtualizer) + hold,
        );
        kept_place::along(constraints, within)
    }
}

/// The scroll obstruction, in logical pixels, that the sticky header of `index`'s section paints
/// over `index`: `0.0` when the list has no sticky rows, `index` precedes the first header, or
/// `index` is itself the header.
pub(super) fn sticky_obstruction_before(
    sticky: Option<&StickyRows>,
    virtualizer: &Virtualizer,
    index: usize,
) -> f64 {
    sticky
        .and_then(|rows| rows.header_of(index))
        .filter(|&header| header != index)
        .map_or(0.0, |header| stored_extent(virtualizer, header))
}

/// Replaces the sticky rows `held` with `sticky`: no change for equal headers, shared or not;
/// otherwise a relayout, and a semantics update since the stuck header joins the tree.
pub(super) fn replace_sticky_rows(
    held: &mut Option<Rc<StickyRows>>,
    sticky: Option<&Rc<StickyRows>>,
) -> RenderUpdateImpact {
    let same = match (&*held, sticky) {
        (None, None) => true,
        (Some(held), Some(sticky)) => Rc::ptr_eq(held, sticky) || **held == **sticky,
        _ => false,
    };
    if same {
        return RenderUpdateImpact::NONE;
    }
    *held = sticky.cloned();
    RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
}

/// The leading edge of what `constraints` show, in the sliver's scroll coordinates: the scroll
/// offset past the part an earlier sliver paints over.
pub(super) fn leading_edge(constraints: &SliverConstraints) -> f64 {
    constraints.scroll_offset + constraints.overlap.max(0.0)
}

#[cfg(test)]
mod tests {
    use super::{StickyRows, StickyRowsError};

    #[test]
    fn try_new_refuses_an_index_that_is_not_above_the_one_before() {
        assert_eq!(
            StickyRows::try_new([0, 5, 5]),
            Err(StickyRowsError {
                previous: 5,
                index: 5
            })
        );
        assert_eq!(
            StickyRows::try_new([3, 1]),
            Err(StickyRowsError {
                previous: 3,
                index: 1
            })
        );
        assert!(StickyRows::try_new([]).is_ok());
    }

    #[test]
    fn a_row_belongs_to_the_last_header_at_or_before_it() {
        let rows = StickyRows::try_new([2, 10, 11]).expect("increasing");
        assert_eq!(rows.header_of(0), None);
        assert_eq!(rows.header_of(2), Some(2));
        assert_eq!(rows.header_of(9), Some(2));
        assert_eq!(rows.header_of(10), Some(10));
        assert_eq!(rows.header_of(500), Some(11));
        assert_eq!(rows.header_after(0), Some(2));
        assert_eq!(rows.header_after(2), Some(10));
        assert_eq!(rows.header_after(11), None);
    }
}
