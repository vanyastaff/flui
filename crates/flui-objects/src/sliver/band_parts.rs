//! The pass of a lazy list after its band walk, built in one order and committed once.
//!
//! When more than one rule decides what a lazy list shows, the rules run here in a fixed order
//! over the one `PartsBuilder` its `SliverParts::begin` handed out:
//!
//! 1. *Band.* Every child the walk placed is shown through the list's effect ([`ItemEffects`]), in
//!    the order the walk placed it, one the effect leaves without a place excepted. The list
//!    hands over its placed children without the stuck header.
//! 2. *Pinned.* The pinned residents outside the band are laid out and announced (ADR-0265),
//!    without the index the sticky rule takes. Leaving it out is an economy: where the pass is
//!    not laid out again for a correction, the sticky step
//!    lays the header out under the same constraints, which the pipeline answers from its cache,
//!    places it last and shows it, and a slot both announced and shown is published once, so
//!    the pinned step's layout of it would change nothing a reader sees.
//! 3. *Sticky.* The header of the section at the leading edge ([`StickyRows`]) is laid out by
//!    this step alone when the band left it, stored in the offset index through the walk's own
//!    extent rule, positioned at its stuck offset and shown last: it paints over the rows, is
//!    hit before them and is read where it is painted.
//!    A walk that returns a correction is laid out again, so the header outside the band is left
//!    to that layout.
//!
//! No step commits on its own and one child is laid out by one rule: a header inside the band is
//! the walk's, which this pass only moves; one outside it is the sticky step's, even when it is
//! also pinned.

use std::ops::Range;

use flui_foundation::Variable;
use flui_rendering::constraints::{SliverGeometry, child_paint_offset};
use flui_rendering::context::SliverLayoutContext;
use flui_rendering::lazy::DemandPass;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::virtualization::Virtualizer;

use super::item_effect::{ItemEffects, ItemsLaidOut};
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::PlacedChild;
use super::sticky_rows::{StickyRows, leading_edge};
use super::virtualized_band::{BandExtents, point, stored_extent};
use crate::shown::PartsBuilder;

/// What a lazy list's band walk leaves for the rest of its pass.
pub(super) struct BandParts<'a> {
    /// What an effect shows the placed children over: the constraints of the pass, and the
    /// geometry the walk computed, which paint offsets are taken against.
    pub(super) items: ItemsLaidOut<'a>,
    pub(super) effects: &'a ItemEffects,
    /// The `[first, last)` band the walk retained.
    pub(super) band: Range<usize>,
    /// The children the walk positioned in the band, in slot order, without the stuck header:
    /// the list takes it out before its placement runs, so a header the walk placed is
    /// neither slid nor shown by the band step.
    pub(super) placed_child: &'a [PlacedChild],
    /// The list's sticky rows.
    pub(super) rows: Option<&'a StickyRows>,
    /// The list's sticky rows and the header this pass sticks
    /// ([`StickyRows::stuck`]), resolved after the walk, before the list's placement runs.
    pub(super) sticky: Option<(&'a StickyRows, usize)>,
}

/// What the sticky step leaves for the list's geometry and its element.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct StickyOutcome {
    /// The stuck header, resident or not, in the band or outside it: the list wants it built
    /// wherever it lies.
    pub(super) kept: Option<usize>,
    /// The main-axis extent of the stuck header shown, which the list reports as its scroll
    /// obstruction; `0.0` when it shows none.
    pub(super) obstruction: f64,
}

impl BandParts<'_> {
    /// Runs the band, pinned and sticky steps on `pass`. `place_pinned` gives where a pinned
    /// resident outside the band goes; `extents` and `pending_correction` are the walk's own, so
    /// a stuck header the band left is measured or asked by the rule that measured or asked the
    /// band, and its anchor correction joins the walk's.
    ///
    /// # Errors
    ///
    /// A pinned child's or the stuck header's layout error, and an authored extent that is not
    /// finite or is negative.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a distinct borrow of the list's layout state or its context"
    )]
    pub(super) fn lay_out(
        &self,
        virtualizer: &mut Virtualizer,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        pass: &mut PartsBuilder,
        demand: &mut DemandPass<'_, usize>,
        pinned: &PinnedChildren<usize>,
        mut place_pinned: impl FnMut(&Virtualizer, usize) -> Option<PinnedPlace>,
        extents: &BandExtents<'_>,
        pending_correction: &mut f64,
    ) -> flui_rendering::RenderResult<StickyOutcome> {
        let stuck = self.sticky.map(|(_, header)| header);

        // Band.
        let rows = self.rows.filter(|_| self.effects.is_empty());
        let is_header = |child: &&PlacedChild| {
            rows.is_some_and(|rows| rows.header_of(child.logical) == Some(child.logical))
        };
        for child in self.placed_child {
            if !is_header(&child) {
                self.effects.show(child, &self.items, ctx, pass);
            }
        }
        // The headers yet to come to the edge, over the rows that will scroll under them there.
        for child in self.placed_child.iter().filter(is_header) {
            if let Some(rows) = rows {
                let within = rows.stays(child.logical, virtualizer, self.items.constraints);
                pass.show_in_own_space(child.slot, within);
            }
        }

        // Pinned, without the stuck header (an economy, see the module documentation).
        let shared: &Virtualizer = virtualizer;
        pinned.lay_out(self.band.clone(), ctx, pass, |index| {
            if Some(index) == stuck {
                None
            } else {
                place_pinned(shared, index)
            }
        })?;

        // Sticky.
        let Some((rows, header)) = self.sticky else {
            return Ok(StickyOutcome::default());
        };
        let outside = !self.band.contains(&header);
        let slot = (0..ctx.child_count()).find(|&slot| {
            ctx.child_parent_data(slot)
                .is_some_and(|data| data.index == header)
        });
        let Some(slot) = slot else {
            if outside {
                // The walk did not name it; the region the list commits keeps it.
                let _owed = demand.want(header);
            }
            return Ok(StickyOutcome {
                kept: Some(header),
                obstruction: 0.0,
            });
        };
        if outside && self.items.geometry.scroll_offset_correction.is_some() {
            // The walk moved the anchor, so the viewport lays the list out again and the header is
            // settled then: a header that moved the anchor back here would leave no correction to
            // return, and the rows would stay where the walk put them before it.
            return Ok(StickyOutcome {
                kept: Some(header),
                obstruction: 0.0,
            });
        }
        if outside {
            let anchor = (
                virtualizer
                    .query(&point(self.items.constraints.scroll_offset))
                    .first,
                0.0,
            );
            let _resident = extents.settle(
                ctx,
                virtualizer,
                header,
                Some(slot),
                self.items.constraints,
                anchor,
                pending_correction,
            )?;
            let layout_offset = virtualizer.offset_of(header);
            if let Some(data) = ctx.child_parent_data_mut(slot) {
                data.layout_offset = layout_offset;
            }
        }
        let extent = stored_extent(virtualizer, header);
        let main = rows.stuck_offset(header, virtualizer, self.items.constraints);
        ctx.position_child(
            slot,
            child_paint_offset(self.items.constraints, self.items.geometry, main, extent),
        );
        // Short of the edge it scrolls with the rows; at it, a scroll on leaves it there.
        if leading_edge(self.items.constraints) >= virtualizer.offset_of(header) {
            let within = rows.stays(header, virtualizer, self.items.constraints);
            pass.show_in_own_space(slot, within);
        } else {
            pass.show(slot, None);
        }
        Ok(StickyOutcome {
            kept: Some(header),
            obstruction: extent,
        })
    }
}

/// Adds `correction` to the scroll-offset correction `geometry` returns. A sum of zero returns
/// none: the walk refuses a zero correction.
pub(super) fn add_correction(geometry: &mut SliverGeometry, correction: f64) {
    let total = geometry.scroll_offset_correction.unwrap_or(0.0) + correction;
    geometry.scroll_offset_correction = (total != 0.0).then_some(total);
}
