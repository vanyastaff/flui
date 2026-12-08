//! What a tree sliver's changes owe its viewport: the row at the top of the viewport stays
//! where it is when rows above it are added, removed, revealed, hidden or answered again.
//!
//! [`TreeAnchor`] is the one owner of that state. After every layout that walked its band it
//! records the point the viewport showed: the first row whose visible part ends past the
//! scroll offset and where that row starts, or the rows' end when the viewport is scrolled past
//! them, or nothing at the sliver's start. A roster edit moves the recorded row with its index
//! (a row the edit removed lands on the row now at the edit). The next layout at the same
//! scroll offset measures how far the rows as laid out now moved that point and returns it as
//! the correction of a pass that does nothing else; the viewport then lays the sliver out
//! again at the corrected offset. A layout at another offset was moved there by a scroll and
//! owes nothing.
//!
//! The point is measured on the rows as laid out, reveals included, not on the offset index,
//! so one rule covers an edit, a reveal's progress and an answer asked again: a correction in
//! the index's coordinates would be wrong by what the blocks above hide.
//!
//! A correction is owed until it is seen applied: a layout at the offset that returned it is
//! one the viewport ran without applying it (a pass it stopped over a failed descendant, or a
//! layout that failed during or after its walk), and walks the band and returns it again on its
//! geometry, with what an edit, a reveal or an answer moved the shown row since.

use flui_rendering::virtualization::Virtualizer;

use super::reveal::RevealMap;
use super::roster::RosterEdit;

/// The point of the rows the viewport showed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shown {
    /// The leading edge of `row`, which started at `at`.
    Row { row: usize, at: f64 },
    /// The viewport scrolled past the rows' end, which lay at `total`.
    PastEnd { total: f64 },
}

impl Shown {
    /// The point the rows as `map` lays them out show at `position`, or `None` at the
    /// sliver's start.
    fn at(map: &RevealMap, virtualizer: &Virtualizer, position: f64) -> Option<Self> {
        if position <= 0.0 || !position.is_finite() {
            return None;
        }
        let total = map.total(virtualizer);
        if position >= total {
            return Some(Self::PastEnd { total });
        }
        let index_offset = map.index_offset_at(virtualizer, position);
        let row = first_row_at(virtualizer, index_offset);
        Some(Self::Row {
            row,
            at: map.row(virtualizer, row).start,
        })
    }

    /// How far the rows as `map` lays them out moved this point.
    fn shift(self, map: &RevealMap, virtualizer: &Virtualizer) -> f64 {
        match self {
            Self::Row { row, at } if row < virtualizer.len() => {
                map.row(virtualizer, row).start - at
            }
            // The rows shrank below it since: its leading edge is the rows' end.
            Self::Row { at, .. } => map.total(virtualizer) - at,
            Self::PastEnd { total } => map.total(virtualizer) - total,
        }
    }

    /// The same point after `edit`. A `removed` past the rows removes every row from `at` on, and
    /// no sum of the edit's fields is taken, so none overflows.
    fn edited(self, edit: RosterEdit) -> Self {
        match self {
            Self::Row { row, at } if row >= edit.at => {
                let row = if row - edit.at < edit.removed {
                    edit.at
                } else {
                    (row - edit.removed).saturating_add(edit.inserted)
                };
                Self::Row { row, at }
            }
            unmoved => unmoved,
        }
    }
}

/// The row of `virtualizer` that holds `index_offset`, or the last row at its end.
fn first_row_at(virtualizer: &Virtualizer, index_offset: f64) -> usize {
    let window = flui_rendering::virtualization::ScrollWindow {
        offset: index_offset,
        main_extent: 0.0,
        cache_before: 0.0,
        cache_after: 0.0,
    };
    virtualizer
        .query(&window)
        .first
        .min(virtualizer.len().saturating_sub(1))
}

/// What one layout does before it walks the band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    /// Return this correction alone, positioning nothing.
    Alone(f64),
    /// Walk the band; `owed` is a correction an earlier layout returned at this offset and the
    /// viewport did not apply, and `from` the point to measure what the walk itself moves.
    Walk { owed: f64, from: Option<Shown> },
}

/// What a tree sliver's changes owe its viewport (see the module documentation).
#[derive(Debug, Default)]
pub(super) struct TreeAnchor {
    /// The point the last walked layout recorded, and the scroll offset it is valid at.
    point: Option<(f64, Shown)>,
    /// The correction returned at the first offset, not yet seen applied.
    owing: Option<(f64, f64)>,
}

impl TreeAnchor {
    /// Moves the recorded row with `edit`.
    pub(super) fn edit(&mut self, edit: RosterEdit) {
        if let Some((scroll, shown)) = self.point {
            self.point = Some((scroll, shown.edited(edit)));
        }
    }

    /// Forgets the recorded point and what is owed: the rows were replaced, and nothing the
    /// viewport showed can be found among them.
    pub(super) fn forget(&mut self) {
        self.point = None;
        self.owing = None;
    }

    /// The correction a layout at `scroll`, over the rows `map` lays out, owes before it walks.
    ///
    /// A correction an earlier layout returned at `scroll` is still owed, and the point it
    /// recorded at `scroll` plus that correction is where the viewport's content stands: what an
    /// edit, a reveal or an answer moved that point since is owed beside it, and this layout walks
    /// the band and returns the sum on its geometry.
    pub(super) fn prepare(
        &mut self,
        scroll: f64,
        map: &RevealMap,
        virtualizer: &Virtualizer,
    ) -> Step {
        let carried = match self.owing {
            Some((at, owed)) if at == scroll => Some(owed),
            Some(_) => {
                self.owing = None;
                None
            }
            None => None,
        };
        let stands_at = scroll + carried.unwrap_or(0.0);
        let moved = match self.point {
            Some((recorded_at, shown)) if recorded_at == stands_at => shown.shift(map, virtualizer),
            _ => 0.0,
        };
        let owed = carried.unwrap_or(0.0) + moved;
        if carried.is_some() {
            return Step::Walk {
                owed,
                from: Shown::at(map, virtualizer, scroll + owed),
            };
        }
        if moves(scroll, owed) {
            self.owing = Some((scroll, owed));
            self.point =
                Shown::at(map, virtualizer, scroll + owed).map(|shown| (scroll + owed, shown));
            return Step::Alone(owed);
        }
        Step::Walk {
            owed: 0.0,
            from: Shown::at(map, virtualizer, scroll),
        }
    }

    /// Records a layout at `scroll` that walked its band and owes `correction`, over the rows
    /// `map` lays out after the walk: returned on its geometry, or left unreturned by a failure
    /// during or after the walk, which a later layout at `scroll` returns.
    pub(super) fn walked(
        &mut self,
        scroll: f64,
        correction: f64,
        map: &RevealMap,
        virtualizer: &Virtualizer,
    ) {
        let corrected = if moves(scroll, correction) {
            self.owing = Some((scroll, correction));
            scroll + correction
        } else {
            self.owing = None;
            scroll
        };
        self.point = Shown::at(map, virtualizer, corrected).map(|shown| (corrected, shown));
    }

    /// The correction returned and not yet seen applied.
    pub(super) fn owed(&self) -> f64 {
        self.owing.map_or(0.0, |(_, owed)| owed)
    }
}

/// How far the rows `map` lays out moved `from` since it was taken.
pub(super) fn moved_since(from: Option<Shown>, map: &RevealMap, virtualizer: &Virtualizer) -> f64 {
    from.map_or(0.0, |shown| shown.shift(map, virtualizer))
}

/// Whether a correction of `owed` moves a scroll offset of `offset`: one lost to rounding would
/// be returned again by every layout at the same offset.
pub(super) fn moves(offset: f64, owed: f64) -> bool {
    owed != 0.0 && offset + owed != offset
}
