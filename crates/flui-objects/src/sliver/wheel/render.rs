//! [`RenderSliverWheel`]: lazily built items around a cylinder, each placed under its pose.

use flui_foundation::Variable;
use flui_foundation::geometry::{Axis, Matrix4, Offset, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::{
    RenderError, RenderUpdateImpact,
    constraints::{SliverConstraints, SliverGeometry, right_way_up},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    lazy::{IndexBand, LazyDemand},
    parent_data::SliverMultiBoxAdaptorParentData,
    protocol::ChildLayout,
    traits::{RenderSliver, SemanticsClip},
};

use super::geometry::WheelGeometry;
use super::parameters::{WheelItemExtent, WheelOpacity, WheelShape};
use crate::shown::{PartsBuilder, SliverParts};
use crate::sliver::announced_set::AnnouncedSet;
use crate::sliver::key_slots::KeySlots;
use crate::sliver::pinned::{PinnedChildren, PinnedPlace};

const NAME: &str = "RenderSliverWheel";

/// What a [`RenderSliverWheel`] is configured with.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct WheelConfig {
    /// The extent of every item along the scroll axis.
    pub item_extent: WheelItemExtent,
    /// The cylinder and the magnifier.
    pub shape: WheelShape,
    /// How opaque the items away from the centre are.
    pub off_center_opacity: WheelOpacity,
}

impl WheelConfig {
    /// Items of `item_extent` around the default cylinder, all opaque.
    #[must_use]
    pub fn new(item_extent: WheelItemExtent) -> Self {
        Self {
            item_extent,
            shape: WheelShape::default(),
            off_center_opacity: WheelOpacity::OPAQUE,
        }
    }
}

/// A wheel: items of one extent around a cylinder, the one at the centre selected.
///
/// It stands alone in an ordinary viewport and fills it. Its range runs from the first slot at the
/// centre to the last, `0 ..= (slots - 1) · item extent`, whatever the viewport's extent. The layout
/// places each item under its pose, so paint, hits, semantics and regions find it in one place, and an
/// item turned out of sight is not built. The items paint from the outside in: the one
/// at the centre lies on top and is hit first.
///
/// An unbounded viewport or cross axis is a layout error.
#[derive(Debug)]
pub struct RenderSliverWheel {
    config: WheelConfig,
    item_count: usize,
    slots: KeySlots<usize>,
    /// The items the last layout shows, the one at the centre last; and its pinned residents out of
    /// sight, announced.
    shown: SliverParts,
    /// What the children are announced as.
    announced: AnnouncedSet,
    /// The pinned residents outside the window (`set_pinned`).
    pinned: PinnedChildren<usize>,
    /// The items the last layout keeps built, and the absent ones it wants.
    demand: LazyDemand<usize>,
}

impl Clone for RenderSliverWheel {
    fn clone(&self) -> Self {
        Self {
            config: self.config,
            item_count: self.item_count,
            slots: KeySlots::new(), // transient: reset each pass
            shown: self.shown.clone(),
            announced: self.announced.clone(),
            pinned: self.pinned.clone(),
            demand: LazyDemand::new(), // transient: stated by each pass
        }
    }
}

impl RenderSliverWheel {
    /// A wheel of `item_count` items configured by `config`.
    #[must_use]
    pub fn new(config: WheelConfig, item_count: usize) -> Self {
        Self {
            config,
            item_count,
            slots: KeySlots::new(),
            shown: SliverParts::new(),
            announced: AnnouncedSet::of_items(flui_semantics::SemanticsCollectionKind::List),
            pinned: PinnedChildren::default(),
            demand: LazyDemand::new(),
        }
    }

    /// The configuration.
    #[must_use]
    pub const fn config(&self) -> &WheelConfig {
        &self.config
    }

    /// Replaces the configuration.
    pub fn set_config(&mut self, config: WheelConfig) -> RenderUpdateImpact {
        if self.config == config {
            return RenderUpdateImpact::NONE;
        }
        self.config = config;
        RenderUpdateImpact::LAYOUT
    }

    /// The number of items.
    #[must_use]
    pub const fn item_count(&self) -> usize {
        self.item_count
    }

    /// Sets the number of items.
    pub fn set_item_count(&mut self, item_count: usize) -> RenderUpdateImpact {
        if self.item_count == item_count {
            return RenderUpdateImpact::NONE;
        }
        self.item_count = item_count;
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }

    /// Declares how many members the set of this sliver's children has, in place of the count of its
    /// items. `None` declares no set: the sliver has no node, and one above it says what the
    /// children are.
    pub fn set_semantic_set(&mut self, set: Option<flui_semantics::SetSize>) -> RenderUpdateImpact {
        self.announced.declare(set)
    }

    /// Names the collection for assistive technology: the label of the list
    /// node this sliver publishes.
    pub fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> RenderUpdateImpact {
        self.announced.set_label(label)
    }

    /// The indices of the pinned residents outside the window, ascending. Each is laid out where a
    /// flat list has it and announced, but neither painted nor hit-tested (ADR-0265).
    pub fn set_pinned(&mut self, indices: &[usize]) -> RenderUpdateImpact {
        self.pinned.set(indices)
    }

    /// What the last layout asked of the host that builds this sliver's children. It is the
    /// host's to read: a second reader takes the host's keys, and the next layout names them
    /// again.
    pub fn demand_mut(&mut self) -> &mut LazyDemand<usize> {
        &mut self.demand
    }

    /// What the last layout asked of the host, to read: the region it keeps.
    #[must_use]
    pub const fn demand(&self) -> &LazyDemand<usize> {
        &self.demand
    }

    /// How opaque an item `distance` items from the centre is.
    fn opacity_at(&self, distance: f64) -> f64 {
        let authored = self.config.off_center_opacity.get();
        1.0 + (authored - 1.0) * distance.abs().min(1.0)
    }

    /// The geometry of the wheel in a viewport of `viewport`: its range follows from its items
    /// alone, so that it is kept where nothing is painted.
    fn geometry(&self, viewport: f64, remaining: f64, pulled: f64) -> SliverGeometry {
        let Some(last) = self.item_count.checked_sub(1) else {
            return SliverGeometry::new(0.0, 0.0, 0.0);
        };
        let paint_extent = viewport.min(remaining - pulled);
        let scroll_extent = last as f64 * self.config.item_extent.get() + viewport;
        SliverGeometry::new(scroll_extent, paint_extent, pulled)
            .with_layout_extent(paint_extent.min(remaining))
            .with_max_paint_extent(scroll_extent)
            .with_visual_overflow(true)
    }

    /// Lays the window out, places each item in sight under its pose, and shows them from the
    /// outside in.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        let viewport = constraints.viewport_main_axis_extent;
        let cross = constraints.cross_axis_extent;
        if !(viewport.is_finite() && cross.is_finite()) {
            return Err(RenderError::unbounded_constraint(NAME));
        }
        let item_extent = self.config.item_extent.get();
        let child_constraints = constraints.as_box_constraints(item_extent, item_extent, None);
        let wheel =
            WheelGeometry::try_new(&self.config.shape, self.config.item_extent, viewport, cross);
        let (Some(wheel), true) = (wheel, self.item_count > 0) else {
            let demand = ctx.demand_pass(&mut self.demand);
            ctx.retain(demand, IndexBand::default());
            // A pinned item keeps its place in the content where nothing is shown.
            let item_count = self.item_count;
            let middle = viewport / 2.0 - constraints.scroll_offset;
            let axes = PaintAxes::of(&constraints, 0.0);
            self.pinned.lay_out(0..0, ctx, &mut pass, |index| {
                (index < item_count).then(|| {
                    let flat = (index as f64 - 0.5) * item_extent;
                    PinnedPlace {
                        constraints: child_constraints,
                        layout_offset: flat,
                        paint_offset: axes.place(middle + flat, item_extent, 0.0),
                    }
                })
            })?;
            // The range outlives a viewport of no extent, and so does the place in it.
            return Ok((self.geometry(viewport, 0.0, 0.0), pass));
        };
        // Pulled past its first item, the viewport hands the offset 0 and how far as a negative
        // overlap; the wheel paints from its leading edge all the same.
        let pulled = constraints.overlap.min(0.0);
        let half_device_pixel = 0.5 / ctx.device_pixel_ratio().get();
        let offset = wheel.settled(constraints.scroll_offset + pulled, half_device_pixel);
        let remaining = constraints.remaining_paint_extent.max(0.0);
        let paint_extent = viewport.min(remaining - pulled);
        let axes = PaintAxes::of(&constraints, paint_extent);

        self.slots.rebuild(ctx);
        let mut window = wheel.window(offset, self.item_count);
        let mut demand = ctx.demand_pass(&mut self.demand);
        for index in window.clone() {
            if let Some(slot) = self.slots.get(index) {
                ctx.layout_box_child(slot, child_constraints)?;
                if let Some(data) = ctx.child_parent_data_mut(slot) {
                    data.layout_offset = wheel.flat(index, 0.0);
                }
                // Every slot of the window has a pose.
                let Some(pose) = wheel.pose(index, offset) else {
                    continue;
                };
                let at = axes.place(pose.main, pose.main_scale * item_extent, pose.cross);
                if pose.main_scale == 1.0 && pose.cross_scale == 1.0 {
                    ctx.position_child(slot, at);
                } else {
                    let scale = axes.scaling(pose.main_scale, pose.cross_scale);
                    ctx.place_child_under(slot, at, scale)
                        .map_err(|_| RenderError::invalid_geometry(NAME, "a pose is not finite"))?;
                }
                continue;
            }
            match demand.want(index) {
                ChildLayout::NoChild => {
                    self.item_count = index;
                    window.end = index;
                    break;
                }
                ChildLayout::Unwired => {
                    window.end = index;
                    break;
                }
                _ => {}
            }
        }
        ctx.retain(demand, IndexBand::new(window.clone()));

        // The two ends are the farthest from the centre, so taking the farther of them each time
        // orders the items from the outside in.
        let mut rest = window.clone();
        while !rest.is_empty() {
            let (first, last) = (rest.start, rest.end - 1);
            let index = if wheel.distance(first, offset).abs() >= wheel.distance(last, offset).abs()
            {
                rest.start += 1;
                first
            } else {
                rest.end = last;
                last
            };
            if let Some(slot) = self.slots.get(index) {
                pass.show_faded(slot, self.opacity_at(wheel.distance(index, offset)));
            }
        }

        let item_count = self.item_count;
        self.pinned.lay_out(window, ctx, &mut pass, |index| {
            (index < item_count).then(|| PinnedPlace {
                constraints: child_constraints,
                layout_offset: wheel.flat(index, 0.0),
                paint_offset: axes.place(wheel.flat(index, offset), item_extent, 0.0),
            })
        })?;
        Ok((self.geometry(viewport, remaining, pulled), pass))
    }
}

/// How the wheel's main and cross axes lie in the sliver's paint coordinates.
#[derive(Clone, Copy)]
struct PaintAxes {
    horizontal: bool,
    /// The paint extent when the main axis runs back from the far edge.
    back_from: Option<f64>,
}

impl PaintAxes {
    fn of(constraints: &SliverConstraints, paint_extent: f64) -> Self {
        let up = right_way_up(constraints.axis_direction, constraints.growth_direction);
        Self {
            horizontal: constraints.axis() == Axis::Horizontal,
            back_from: (!up).then_some(paint_extent),
        }
    }

    /// The paint offset of what stands `extent` long at `main` along the scroll axis and at `cross`
    /// across it.
    fn place(self, main: f64, extent: f64, cross: f64) -> Offset {
        let main = self
            .back_from
            .map_or(main, |paint_extent| paint_extent - extent - main);
        if self.horizontal {
            Offset::new(main, cross)
        } else {
            Offset::new(cross, main)
        }
    }

    fn scaling(self, main: f64, cross: f64) -> Matrix4 {
        if self.horizontal {
            Matrix4::scaling(main, cross, 1.0)
        } else {
            Matrix4::scaling(cross, main, 1.0)
        }
    }
}

impl Inspect for RenderSliverWheel {
    fn kind(&self) -> &'static str {
        NAME
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("item_count", &self.item_count);
        out.field("item_extent", &self.config.item_extent.get())
            .unit(Unit::LogicalPx);
    }
}

impl RenderSliver for RenderSliverWheel {
    type Arity = Variable;
    type ParentData = SliverMultiBoxAdaptorParentData;

    /// What the last layout shows: the number of children it shows.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        self.announced.describe(self.item_count, config);
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
        self.shown.commit(laid_out)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.shown.paint(ctx);
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        self.shown.hit_test(ctx)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.shown.publishes(child_slot)
    }

    fn describe_approximate_paint_clip(&self, child_slot: usize, _size: Size) -> Option<Rect> {
        self.shown.clip_of(child_slot)
    }

    fn describe_semantics_clip(&self, child_slot: usize, _size: Size) -> Option<SemanticsClip> {
        self.shown.clip_of(child_slot).map(SemanticsClip::Bounds)
    }
}
