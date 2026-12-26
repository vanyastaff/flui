//! A lazy sliver whose region a test states, so what its host builds, keeps and evicts is read
//! without the window arithmetic of a list.

use std::ops::Range;

use flui_foundation::geometry::Offset;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{RenderId, Variable};
use flui_rendering::constraints::SliverGeometry;
use flui_rendering::context::SliverLayoutContext;
use flui_rendering::lazy::{IndexBand, LazyDemand};
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::pipeline::PipelineCell;
use flui_rendering::traits::RenderSliver;
use flui_rendering::{RenderResult, RenderUpdateImpact};
use flui_semantics::SetSize;

use crate::element::{ItemBuilder, LazyMultiBoxRender, LazyRender, SliverMultiBoxAdaptor};

/// The main extent of a row of a [`RenderLazyWindow`].
pub const ROW_EXTENT: f64 = 1.0;

/// The region a [`RenderLazyWindow`] commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LazyWindow {
    built: Range<usize>,
    shown: Range<usize>,
    kept: Option<usize>,
}

impl LazyWindow {
    /// A region of the rows of `built`, all of them shown.
    #[must_use]
    pub const fn new(built: Range<usize>) -> Self {
        Self {
            shown: built.start..built.end,
            built,
            kept: None,
        }
    }

    /// The same region, of which the viewport shows `rows`.
    #[must_use]
    pub const fn showing(mut self, rows: Range<usize>) -> Self {
        self.shown = rows;
        self
    }

    /// The same region, which also keeps `row`.
    #[must_use]
    pub const fn keeping(mut self, row: usize) -> Self {
        self.kept = Some(row);
        self
    }

    fn band(&self) -> IndexBand {
        IndexBand::new(self.built.clone())
            .showing(self.shown.clone())
            .keeping(self.kept)
    }
}

/// The view over a [`RenderLazyWindow`], whose host is the one every lazy sliver has.
pub type LazyWindowSliver = SliverMultiBoxAdaptor<RenderLazyWindow>;

/// A sliver of `item_count` rows built by `builder`, which commits `window`.
#[must_use]
pub fn lazy_window(
    window: LazyWindow,
    item_count: usize,
    builder: ItemBuilder<usize>,
) -> LazyWindowSliver {
    LazyWindowSliver::with_config(window, item_count, builder)
}

/// A lazy sliver that commits the region its view states, lays out the rows it has of it and wants
/// the others.
///
/// A declined row is a hole: the rows past it are still asked for
/// ([`LazyRender::ENDS_AT_DECLINE`]), and the demand holds it as declined.
#[derive(Debug)]
pub struct RenderLazyWindow {
    window: LazyWindow,
    item_count: usize,
    demand: LazyDemand<usize>,
    pinned: Vec<usize>,
    /// The rows of the pass under way, kept for its buffer.
    rows: Vec<usize>,
    layouts: usize,
}

impl RenderLazyWindow {
    /// What the last layout asked of the host, which is the host's to take.
    pub const fn demand_mut(&mut self) -> &mut LazyDemand<usize> {
        &mut self.demand
    }

    /// The rows a pin holds outside the region, as the host last named them.
    #[must_use]
    pub fn pinned(&self) -> &[usize] {
        &self.pinned
    }

    /// How many times it was laid out.
    #[must_use]
    pub const fn layouts(&self) -> usize {
        self.layouts
    }
}

impl Inspect for RenderLazyWindow {
    fn kind(&self) -> &'static str {
        "RenderLazyWindow"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for RenderLazyWindow {
    type Arity = Variable;
    type ParentData = SliverMultiBoxAdaptorParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> RenderResult<SliverGeometry> {
        self.layouts += 1;
        let constraints = *ctx.constraints();
        let row = constraints.as_box_constraints(ROW_EXTENT, ROW_EXTENT, None);
        let band = self.window.band();
        // The host orders its children by row, so the slots are ascending by row.
        let mut rows = std::mem::take(&mut self.rows);
        rows.clear();
        rows.extend((0..ctx.child_count()).map(|slot| {
            ctx.child_parent_data(slot)
                .expect("BUG: a host stamps every row it attaches")
                .index
        }));
        assert!(rows.is_sorted_by(|a, b| a < b), "one child a row, in order");

        let mut pass = ctx.demand_pass(&mut self.demand);
        let kept = self
            .window
            .kept
            .filter(|row| !self.window.built.contains(row));
        for index in self.window.built.clone().chain(kept) {
            match rows.binary_search(&index) {
                Ok(slot) => {
                    ctx.layout_box_child(slot, row)?;
                    ctx.position_child(slot, Offset::new(0.0, index as f64 * ROW_EXTENT));
                }
                Err(_) => {
                    let _answer = pass.want(index);
                }
            }
        }
        ctx.retain(pass, band);
        for &index in &self.pinned {
            if let Ok(slot) = rows.binary_search(&index) {
                ctx.layout_box_child(slot, row)?;
                ctx.position_child(slot, Offset::new(0.0, index as f64 * ROW_EXTENT));
            }
        }

        self.rows = rows;

        let extent = self.item_count as f64 * ROW_EXTENT;
        let painted = extent.min(constraints.remaining_paint_extent);
        Ok(SliverGeometry::new(extent, painted, 0.0).with_max_paint_extent(extent))
    }
}

impl LazyRender for RenderLazyWindow {
    type Key = usize;

    const ENDS_AT_DECLINE: bool = false;

    fn region(&self) -> Option<IndexBand> {
        self.demand.region()
    }

    fn take_demand(&mut self, wanted: &mut Vec<usize>) -> Option<IndexBand> {
        self.demand.take(wanted)
    }

    fn restore_demand(&mut self, unbuilt: &mut Vec<usize>) {
        self.demand.restore(unbuilt);
    }

    fn decline(&mut self, keys: &[usize]) -> RenderUpdateImpact {
        layout_if(self.demand.decline(keys))
    }

    fn forget_declined(&mut self) -> RenderUpdateImpact {
        layout_if(self.demand.forget_declined())
    }

    fn set_pinned(&mut self, keys: &[usize]) -> RenderUpdateImpact {
        if self.pinned == keys {
            return RenderUpdateImpact::NONE;
        }
        self.pinned.clear();
        self.pinned.extend_from_slice(keys);
        RenderUpdateImpact::LAYOUT
    }
}

impl LazyMultiBoxRender for RenderLazyWindow {
    type Config = LazyWindow;

    const KIND: &'static str = "LazyWindow";

    fn create(config: &LazyWindow, item_count: usize) -> Self {
        Self {
            window: config.clone(),
            item_count,
            demand: LazyDemand::new(),
            pinned: Vec::new(),
            rows: Vec::new(),
            layouts: 0,
        }
    }

    fn update(&mut self, config: &LazyWindow) -> RenderUpdateImpact {
        let changed = self.window != *config;
        self.window.clone_from(config);
        layout_if(changed)
    }

    fn item_count(&self) -> usize {
        self.item_count
    }

    fn set_item_count(&mut self, item_count: usize) -> RenderUpdateImpact {
        let changed = self.item_count != item_count;
        self.item_count = item_count;
        layout_if(changed)
    }

    fn set_semantic_set(&mut self, _set: Option<SetSize>) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn set_collection_label(&mut self, _label: Option<&std::sync::Arc<str>>) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

const fn layout_if(changed: bool) -> RenderUpdateImpact {
    if changed {
        RenderUpdateImpact::LAYOUT
    } else {
        RenderUpdateImpact::NONE
    }
}

/// Reads the [`RenderLazyWindow`] at `id`, or edits what is its host's: nothing is marked.
pub fn with_lazy_window<T>(
    pipeline: &PipelineCell,
    id: RenderId,
    read: impl FnOnce(&mut RenderLazyWindow) -> T,
) -> T {
    let mut answer = None;
    pipeline.with_mut(|owner| {
        flui_rendering::testing::update_render_object::<RenderLazyWindow>(owner, id, |window| {
            answer = Some(read(window));
            RenderUpdateImpact::NONE
        });
    });
    answer.expect("BUG: the edit ran")
}
