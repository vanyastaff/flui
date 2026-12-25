//! `RenderToolbarPages`: a toolbar's commands in pages of one row, a back
//! and a next button stepping between them, a thin divider between each
//! two buttons that stand side by side.
//!
//! # Layout
//!
//! The children are the back button, then the items, then the next button,
//! so assistive technology meets them in the order they stand.
//!
//! Every child is first laid out loosely at the incoming maximum width. The
//! tallest of them, the buttons a page hides included, raised to the minimum
//! height and capped by the maximum, is the row's height on every page, so
//! paging never changes the height. Every child is then laid out again at
//! that height exactly, so a button answers a touch over the whole row.
//!
//! Items fill pages in reading order, each at its loose width or the room
//! left on its page, whichever is less. A later page starts after the back
//! button. An item keeps room at its end for the next button unless it is
//! the last or every item from it on fits there without one, in which case
//! they all close the last page. Widths are compared with a tolerance of a
//! millionth of a logical pixel, so a toolbar given its maximum intrinsic width shows
//! one page. An item that would pass the maximum width beside the room it
//! keeps starts the next page, unless it is the first on its page. The page
//! shown is the page asked for, or the last page when fewer pages hold the
//! items. The back button shows on every page but the first, the next button
//! on every page but the last.
//!
//! Flutter 3.50.2 lays its Cupertino toolbar out the same way
//! (`_RenderCupertinoTextSelectionToolbarItems.performLayout`,
//! `cupertino/text_selection_toolbar.dart:1039`), with three weaknesses this
//! layout does not keep. On a later page it counts the back button's width
//! twice, once as the page's start and once in the room it keeps, so a later
//! page breaks earlier than its room requires; here the room kept is the next
//! button's alone. Only the very last item skips the room for the next
//! button, and only on the first page, so a toolbar whose last item is
//! narrower than the next button pages at a width its items fit in; here the
//! items that fit without a next button keep no room for one, on any page.
//! And it lays its pages out left to right whatever the reading direction;
//! here a right-to-left toolbar mirrors them, its back button on the right.
//!
//! # Hidden children
//!
//! A child the page does not show is not painted, not hit-tested and not
//! visited for semantics, as in [`RenderToolbarItems`](super::RenderToolbarItems).
//!
//! # Report
//!
//! Each layout writes how many pages hold the items and which one shows to
//! the [`ToolbarPagesReport`] it was given, so the widget above steps only
//! to a page that exists.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use crate::shown::OverflowClip;
use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext,
        PaintContext,
    },
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

/// Which page the last layout of a [`RenderToolbarPages`] showed, of how
/// many.
///
/// The render object writes it in layout and it is read after, never
/// written by anyone else; a clone shares the same record.
#[derive(Clone, Default)]
pub struct ToolbarPagesReport {
    /// The page shown and the page count of the last layout.
    record: Rc<Cell<Option<(usize, usize)>>>,
}

impl ToolbarPagesReport {
    /// A record no layout has written yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The page the last layout showed, counted from 0; `None` before the
    /// first layout.
    #[must_use]
    pub fn page(&self) -> Option<usize> {
        self.record.get().map(|(page, _)| page)
    }

    /// How many pages the last layout put the items on; `None` before the
    /// first layout.
    #[must_use]
    pub fn page_count(&self) -> Option<usize> {
        self.record.get().map(|(_, count)| count)
    }
}

impl fmt::Debug for ToolbarPagesReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolbarPagesReport")
            .field("page", &self.page())
            .field("page_count", &self.page_count())
            .finish()
    }
}

/// How far, in logical pixels, a sum of widths may pass the room it is
/// measured against and still count as fitting: the sums add the same
/// widths in different orders, which can differ in their last bits.
const FIT_TOLERANCE: f64 = 1e-6;

/// The thin line between two buttons of a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolbarDivider {
    /// The line's colour.
    pub color: Color,
    /// The line's width, in logical pixels. A width that is not a positive
    /// finite number draws no line and keeps no room for one.
    pub width: f64,
}

impl ToolbarDivider {
    /// No line and no room for one.
    pub const NONE: Self = Self {
        color: Color::TRANSPARENT,
        width: 0.0,
    };
}

/// What one layout decided, in left-to-right coordinates before a
/// right-to-left toolbar mirrors them.
struct Pages {
    size: Size,
    /// Each shown child and its rectangle.
    placed: Vec<(usize, Rect)>,
    dividers: Vec<Rect>,
    page: usize,
    page_count: usize,
    /// Whether the shown children reach past the size.
    clipped: bool,
}

/// A toolbar's items in pages of one row: see the module docs.
#[derive(Debug, Clone)]
pub struct RenderToolbarPages {
    page: usize,
    divider: ToolbarDivider,
    text_direction: TextDirection,
    report: ToolbarPagesReport,
    /// The children the last layout counted.
    child_count: usize,
    /// The shown children of the last layout, by slot.
    shown: Vec<bool>,
    /// The dividers of the last layout, in the toolbar's coordinates.
    dividers: Vec<Rect>,
    /// Whether the last layout's shown children reach past the size (`crate::shown`).
    overflow: OverflowClip,
    /// The page shown and the page count of the last layout.
    laid: (usize, usize),
}

impl RenderToolbarPages {
    /// The first page, left to right, without dividers, reporting to
    /// `report`.
    #[must_use]
    pub fn new(report: ToolbarPagesReport) -> Self {
        Self {
            page: 0,
            divider: ToolbarDivider::NONE,
            text_direction: TextDirection::Ltr,
            report,
            child_count: 0,
            shown: Vec::new(),
            dividers: Vec::new(),
            overflow: OverflowClip::new(),
            laid: (0, 0),
        }
    }

    /// Builder: the page to show, counted from 0.
    #[must_use]
    pub fn with_page(mut self, page: usize) -> Self {
        self.page = page;
        self
    }

    /// Builder: the line between two buttons.
    #[must_use]
    pub fn with_divider(mut self, divider: ToolbarDivider) -> Self {
        self.divider = Self::sanitized(divider);
        self
    }

    /// Builder: the reading direction the pages follow.
    #[must_use]
    pub fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// Shows page `page`, counted from 0.
    pub fn set_page(&mut self, page: usize) -> flui_rendering::RenderUpdateImpact {
        if self.page == page {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.page = page;
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Sets the line between two buttons.
    pub fn set_divider(&mut self, divider: ToolbarDivider) -> flui_rendering::RenderUpdateImpact {
        let divider = Self::sanitized(divider);
        if self.divider == divider {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let room = self.divider.width != divider.width;
        self.divider = divider;
        if room {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::PAINT
        }
    }

    /// Sets the reading direction the pages follow.
    pub fn set_text_direction(
        &mut self,
        text_direction: TextDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.text_direction == text_direction {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.text_direction = text_direction;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// `divider` with a width that is not a positive finite number taken as
    /// none, so two such dividers compare equal.
    fn sanitized(divider: ToolbarDivider) -> ToolbarDivider {
        let width = divider.width;
        let width = if width.is_finite() && width > 0.0 {
            width
        } else {
            0.0
        };
        ToolbarDivider { width, ..divider }
    }

    /// The divider's width, which `sanitized` keeps finite and not negative.
    fn divider_width(&self) -> f64 {
        self.divider.width
    }

    /// The items, without the two buttons.
    fn item_count(child_count: usize) -> usize {
        child_count.saturating_sub(2)
    }

    /// Whether child `slot` shows after the last layout.
    fn shows(&self, slot: usize) -> bool {
        self.shown.get(slot).copied().unwrap_or(false)
    }

    /// Lays `count` children out through `layout` in `constraints` and says
    /// where the shown ones go: the one algorithm of live and dry layout.
    fn arrange(
        &self,
        constraints: BoxConstraints,
        count: usize,
        mut layout: impl FnMut(usize, BoxConstraints) -> flui_rendering::RenderResult<Size>,
    ) -> flui_rendering::RenderResult<Pages> {
        let items = Self::item_count(count);
        if items == 0 {
            return Ok(Pages {
                size: constraints.smallest(),
                placed: Vec::new(),
                dividers: Vec::new(),
                page: 0,
                page_count: 0,
                clipped: false,
            });
        }
        let (back, next) = (0, items + 1);
        let max_width = constraints.max_width;
        let divider = self.divider_width();
        let loose = BoxConstraints::new(0.0, max_width, 0.0, constraints.max_height);
        let mut tallest = 0.0_f64;
        // `rest[i]`: the loose width of items `i..` with the dividers between them.
        let mut rest = vec![0.0_f64; items + 1];
        for i in 0..count {
            let size = layout(i, loose)?;
            tallest = tallest.max(size.height);
            if (1..=items).contains(&i) {
                rest[i - 1] = size.width;
            }
        }
        for i in (0..items).rev() {
            let after = if i + 1 < items {
                divider + rest[i + 1]
            } else {
                0.0
            };
            rest[i] += after;
        }
        let height = tallest
            .max(constraints.min_height)
            .min(constraints.max_height);
        let row = |width: f64| BoxConstraints::new(0.0, width.max(0.0), height, height);
        let back_size = layout(back, row(max_width))?;
        let next_size = layout(next, row(max_width))?;
        let page_start = back_size.width + divider;
        // The room item `item` keeps at its end when it starts at `x`: none
        // when it and every item after it fit there.
        let end_room = |item: usize, x: f64| {
            if item + 1 == items || x + rest[item] <= max_width + FIT_TOLERANCE {
                0.0
            } else {
                next_size.width + divider
            }
        };

        // Each item's page, start and size.
        let mut laid: Vec<(usize, f64, Size)> = Vec::with_capacity(items);
        let (mut page, mut x) = (0, 0.0);
        for item in 0..items {
            let start = if page == 0 { 0.0 } else { page_start };
            let mut room = end_room(item, x);
            let mut size = layout(item + 1, row(max_width - start - room))?;
            let first_on_page = laid.last().is_none_or(|&(last, _, _)| last != page);
            if !first_on_page && x + size.width + room > max_width + FIT_TOLERANCE {
                page += 1;
                x = page_start;
                room = end_room(item, x);
                size = layout(item + 1, row(max_width - page_start - room))?;
            }
            laid.push((page, x, size));
            x += size.width + divider;
        }
        let page_count = page + 1;
        let shown_page = self.page.min(page);

        let mut placed = Vec::new();
        let mut dividers = Vec::new();
        let line = |x: f64| Rect::from_ltwh(x, 0.0, divider, height);
        if shown_page > 0 {
            placed.push((back, Rect::from_ltwh(0.0, 0.0, back_size.width, height)));
            dividers.push(line(back_size.width));
        }
        let on_page = laid
            .iter()
            .enumerate()
            .filter(|(_, (page, _, _))| *page == shown_page)
            .map(|(item, &(_, x, size))| (item + 1, x, size))
            .collect::<Vec<(usize, f64, Size)>>();
        let mut end = 0.0_f64;
        for (position, &(slot, x, size)) in on_page.iter().enumerate() {
            placed.push((slot, Rect::from_ltwh(x, 0.0, size.width, height)));
            end = x + size.width;
            let more = position + 1 < on_page.len() || shown_page < page;
            if more {
                dividers.push(line(end));
            }
        }
        if shown_page < page {
            let x = end + divider;
            placed.push((next, Rect::from_ltwh(x, 0.0, next_size.width, height)));
            end = x + next_size.width;
        }
        let size = constraints.constrain(Size::new(end, height));
        let clipped = end > size.width;
        Ok(Pages {
            size,
            placed,
            dividers,
            page: shown_page,
            page_count,
            clipped,
        })
    }

    /// `rect`, laid out left to right in a toolbar `width` wide, where the
    /// reading direction puts it.
    fn mirrored(&self, rect: Rect, width: f64) -> Rect {
        match self.text_direction {
            TextDirection::Ltr => rect,
            TextDirection::Rtl => Rect::from_ltwh(
                width - rect.right(),
                rect.top(),
                rect.width(),
                rect.height(),
            ),
        }
    }
}

impl flui_foundation::inspect::Inspect for RenderToolbarPages {
    fn kind(&self) -> &'static str {
        "RenderToolbarPages"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("page", &(self.page as u64));
        out.field("text_direction", &self.text_direction);
    }
}

impl RenderBox for RenderToolbarPages {
    type Arity = Variable;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("page", &(self.laid.0 as u64));
        out.field("page_count", &(self.laid.1 as u64));
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        self.overflow.begin();
        let constraints = *ctx.constraints();
        let count = ctx.child_count();
        let pages = self.arrange(constraints, count, |i, c| ctx.layout_child(i, c))?;
        let width = pages.size.width;
        self.shown = vec![false; count];
        for &(i, rect) in &pages.placed {
            let rect = self.mirrored(rect, width);
            ctx.position_child(i, Offset::new(rect.left(), rect.top()));
            self.shown[i] = true;
        }
        self.dividers = pages
            .dividers
            .iter()
            .map(|&rect| self.mirrored(rect, width))
            .collect::<Vec<Rect>>();
        self.child_count = count;
        self.laid = (pages.page, pages.page_count);
        self.report.record.set(Some((pages.page, pages.page_count)));
        self.overflow.commit(ctx, Ok((pages.size, pages.clipped)))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        let count = ctx.child_count();
        self.arrange(constraints, count, |i, c| ctx.child_dry_layout(i, c))
            .map(|pages| pages.size)
    }

    /// The widest item between the back and the next button, the room every
    /// page can need, or the width of every item on one page where that is
    /// less.
    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let items = Self::item_count(ctx.child_count());
        if items == 0 {
            return Ok(0.0);
        }
        let mut widest = 0.0_f64;
        for i in 1..=items {
            widest = widest.max(ctx.child_min_intrinsic_width(i, height)?);
        }
        let paged = ctx.child_min_intrinsic_width(0, height)?
            + widest
            + ctx.child_min_intrinsic_width(items + 1, height)?
            + 2.0 * self.divider_width();
        Ok(paged.min(self.compute_max_intrinsic_width(height, ctx)?))
    }

    /// Every item on one page, dividers between them.
    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let items = Self::item_count(ctx.child_count());
        let mut width = 0.0;
        for i in 1..=items {
            width += ctx.child_max_intrinsic_width(i, height)?;
        }
        Ok(width + self.divider_width() * items.saturating_sub(1) as f64)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let mut tallest = 0.0_f64;
        for i in 0..ctx.child_count() {
            tallest = tallest.max(ctx.child_min_intrinsic_height(i, width)?);
        }
        Ok(tallest)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let mut tallest = 0.0_f64;
        for i in 0..ctx.child_count() {
            tallest = tallest.max(ctx.child_max_intrinsic_height(i, width)?);
        }
        Ok(tallest)
    }

    /// A toolbar's buttons share no text line to align by.
    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(None)
    }

    /// Only the children the last layout shows are in the semantics tree.
    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.shows(child_slot)
    }

    /// Semantics and input-region walks clip the shown children where paint does.
    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.overflow.clip(Clip::HardEdge, size)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let paint_shown = |ctx: &mut PaintContext<'_, Variable>| {
            for i in 0..self.child_count {
                if self.shows(i) {
                    ctx.paint_child(i);
                }
            }
            if self.divider_width() > 0.0 {
                let line = Paint::fill(self.divider.color);
                for &divider in &self.dividers {
                    ctx.canvas().draw_rect(divider, &line);
                }
            }
        };
        if let Some(bounds) = self.overflow.clip(Clip::HardEdge, ctx.size()) {
            ctx.with_clip_rect(bounds, Clip::HardEdge, paint_shown);
        } else {
            paint_shown(ctx);
        }
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        for i in (0..self.child_count).rev() {
            if self.shows(i) && ctx.hit_test_child_at_layout_offset(i) {
                return true;
            }
        }
        false
    }
}
