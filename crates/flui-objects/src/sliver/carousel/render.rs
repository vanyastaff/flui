//! [`RenderSliverCarousel`]: lazily built items at one large extent, each masked to the
//! keyline it passes.

use std::cell::{Cell, RefCell};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::fmt;
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_foundation::{ChangeNotifier, Subscription, Variable};
use flui_rendering::{
    constraints::{SliverConstraints, SliverGeometry, child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    lazy::{IndexBand, LazyDemand},
    parent_data::SliverMultiBoxAdaptorParentData,
    protocol::ChildLayout,
    traits::{RenderSliver, SemanticsClip},
};

use super::geometry::{CarouselGeometry, mask_rect};
use super::layout::CarouselLayout;
use crate::shown::{PartsBuilder, SliverParts};
use crate::sliver::key_slots::KeySlots;
use crate::sliver::pinned::{PinnedChildren, PinnedPlace};

/// Where each laid-out item of a carousel was last masked, for the item's own content to
/// read: a parallax image shifts by the item's [`progress`](Self::progress), a caption fades
/// with its [`mask`](Self::mask).
///
/// The sliver writes it in layout and the values are read in paint or after, never written by
/// anyone else; a clone shares the same record. An item that is not laid out has no entry.
/// The listeners of [`listen`](Self::listen) hear each layout that changed the record, once
/// the layout is done: content that reads the record in its build has to be told to build
/// again after a layout that moved its mask, or it keeps an earlier one.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct CarouselItemFrames {
    frames: Rc<RefCell<FxHashMap<usize, ItemFrame>>>,
    initial: Rc<Cell<Option<usize>>>,
    /// Set by a layout that changed the record, taken when its listeners are told.
    changed: Rc<Cell<bool>>,
    listeners: ChangeNotifier,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ItemFrame {
    mask: Rect,
    progress: f64,
}

impl fmt::Debug for CarouselItemFrames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CarouselItemFrames")
            .field("items", &self.frames.borrow().len())
            .field("initial", &self.initial.get())
            .field("changed", &self.changed.get())
            .field("listeners", &self.listeners)
            .finish()
    }
}

impl CarouselItemFrames {
    /// A record no sliver has written yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The shown part of item `index`, in the item's own coordinates.
    #[must_use]
    pub fn mask(&self, index: usize) -> Option<Rect> {
        self.frames.borrow().get(&index).map(|frame| frame.mask)
    }

    /// How far item `index` is from the keyline before it to the one after, in `[0, 1]`.
    #[must_use]
    pub fn progress(&self, index: usize) -> Option<f64> {
        self.frames.borrow().get(&index).map(|frame| frame.progress)
    }

    /// The next layout opens the carousel on item `index` (the last item past the end), once,
    /// instead of the offset the scroll position holds: the start a controller asks for
    /// before the carousel is laid out.
    pub fn open_at(&self, index: usize) {
        self.initial.set(Some(index));
    }

    /// Calls `listener` after each layout that changes the record, until the subscription is
    /// dropped. It runs at the end of the sliver's layout: a listener is to schedule the
    /// rebuild for after the frame, not to rebuild.
    pub fn listen(&self, listener: Rc<dyn Fn()>) -> Subscription {
        self.listeners.listen(listener)
    }

    /// Writes the frames a layout placed, `frames` holding each index once, and marks the
    /// record changed when they differ from it.
    fn replace(&self, frames: &[(usize, ItemFrame)]) {
        let mut record = self.frames.borrow_mut();
        let changed = record.len() != frames.len()
            || frames
                .iter()
                .any(|(index, frame)| record.get(index) != Some(frame));
        if changed {
            record.clear();
            record.extend(frames.iter().copied());
            self.changed.set(true);
        }
    }

    /// Tells the listeners, once, that a layout changed the record since they were last told.
    fn announce(&self) {
        if self.changed.replace(false) {
            self.listeners.notify_listeners();
        }
    }
}

/// What a [`RenderSliverCarousel`] is configured with.
#[derive(Debug, Clone, PartialEq)]
pub struct CarouselConfig {
    /// How items are sized.
    pub layout: CarouselLayout,
    /// The gap between items, logical pixels; finite and not negative.
    pub spacing: f64,
}

impl CarouselConfig {
    /// `layout` with `spacing` between items; a spacing that is not finite or negative is zero.
    #[must_use]
    pub fn new(layout: CarouselLayout, spacing: f64) -> Self {
        let spacing = if spacing.is_finite() && spacing > 0.0 {
            spacing.min(super::layout::MAX_ITEM_EXTENT)
        } else {
            0.0
        };
        Self { layout, spacing }
    }
}

/// A carousel sliver: items laid out at the layout's large extent along a horizontal or
/// vertical scroll axis, each clipped to the size of the keyline it passes.
///
/// The element tree builds the items: the sliver lays out those whose centre is between the
/// first and last keylines, one more on each side, names the absent ones it wants and keeps that
/// window. A tap lands on an item only inside its mask, and the item's semantics are clipped
/// to the mask, so neither finds an item where it is not drawn. The largest masks paint in
/// front.
///
/// The keylines need a bounded viewport: under an unbounded main axis (a shrink-wrapping
/// viewport) the sliver publishes zero geometry and logs a warning once, instead of deriving
/// an infinite extent.
#[derive(Debug)]
pub struct RenderSliverCarousel {
    config: CarouselConfig,
    item_count: usize,
    frames: CarouselItemFrames,
    /// The geometry of the last pass, kept while viewport, configuration and count stay.
    geometry: Option<(f64, CarouselGeometry)>,
    slots: KeySlots<usize>,
    /// The items the last layout shows, each masked, the largest last; and its pinned
    /// residents, announced.
    shown: SliverParts,
    axis: Axis,
    warned_unbounded: bool,
    /// The accessible set the items announce, when it differs from the item count.
    collection: Option<flui_semantics::SemanticsCollection>,
    /// The collection's accessible name (`set_collection_label`).
    collection_label: Option<std::sync::Arc<str>>,
    /// The pinned residents outside the window (`set_pinned`).
    pinned: PinnedChildren<usize>,
    /// The items the last layout keeps built, and the absent ones it wants.
    demand: LazyDemand<usize>,
}

impl Clone for RenderSliverCarousel {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            item_count: self.item_count,
            frames: self.frames.clone(),
            geometry: self.geometry.clone(),
            slots: KeySlots::new(), // transient: reset each pass
            shown: self.shown.clone(),
            axis: self.axis,
            warned_unbounded: self.warned_unbounded,
            collection: self.collection,
            collection_label: self.collection_label.clone(),
            pinned: self.pinned.clone(),
            demand: LazyDemand::new(), // transient: stated by each pass
        }
    }
}

impl RenderSliverCarousel {
    /// A carousel of `item_count` items configured by `config`, recording each item's mask in
    /// `frames`.
    #[must_use]
    pub fn new(config: CarouselConfig, item_count: usize, frames: CarouselItemFrames) -> Self {
        Self {
            config,
            item_count,
            frames,
            geometry: None,
            slots: KeySlots::new(),
            shown: SliverParts::new(),
            axis: Axis::Horizontal,
            warned_unbounded: false,
            collection: None,
            collection_label: None,
            pinned: PinnedChildren::default(),
            demand: LazyDemand::new(),
        }
    }

    /// The configuration.
    #[must_use]
    pub fn config(&self) -> &CarouselConfig {
        &self.config
    }

    /// Replaces the configuration.
    pub fn set_config(&mut self, config: CarouselConfig) -> flui_rendering::RenderUpdateImpact {
        if self.config == config {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.config = config;
        self.geometry = None;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// The record each pass writes the items' masks into.
    #[must_use]
    pub fn frames(&self) -> &CarouselItemFrames {
        &self.frames
    }

    /// Records the items' masks in `frames` from the next pass on.
    pub fn set_frames(&mut self, frames: CarouselItemFrames) -> flui_rendering::RenderUpdateImpact {
        if Rc::ptr_eq(&self.frames.frames, &frames.frames) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.frames = frames;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Overrides the accessible set size rather than deriving it from the item count. `None`
    /// declares an unknown total.
    pub fn set_semantic_set_size(
        &mut self,
        count: Option<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        let collection = SemanticsCollection::new(SemanticsCollectionKind::List, count);
        if self.collection == Some(collection) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.collection = Some(collection);
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Names the collection for assistive technology: the label of the list
    /// node this sliver publishes.
    pub fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.collection_label.as_ref() == label {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.collection_label = label.cloned();
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// The indices of the pinned residents outside the window, ascending. Each is
    /// laid out where the keylines place it and announced, but neither painted
    /// nor hit-tested (ADR-0265).
    pub fn set_pinned(&mut self, indices: &[usize]) -> flui_rendering::RenderUpdateImpact {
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

    /// The number of items.
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Sets the number of items.
    pub fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.item_count == item_count {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.item_count = item_count;
        self.geometry = None;
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// The geometry for a `viewport` long main axis, reusing the last one when it fits.
    fn geometry_for(&mut self, viewport: f64) -> Option<CarouselGeometry> {
        if let Some((cached, geometry)) = &self.geometry
            && *cached == viewport
            && geometry.count() == self.item_count
        {
            return Some(geometry.clone());
        }
        let geometry = CarouselGeometry::try_new(
            &self.config.layout,
            viewport,
            self.config.spacing,
            self.item_count,
        )?;
        self.geometry = Some((viewport, geometry.clone()));
        Some(geometry)
    }

    /// The geometry of a pass that shows nothing, its record left empty.
    fn nothing(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
    ) -> SliverGeometry {
        self.frames.replace(&[]);
        let demand = ctx.demand_pass(&mut self.demand);
        ctx.retain(demand, IndexBand::default());
        SliverGeometry::new(0.0, 0.0, 0.0)
    }
}

/// The viewport extent the keylines are measured against, or `None` when the main axis is
/// unbounded.
fn bounded_viewport(constraints: &SliverConstraints) -> Option<f64> {
    let viewport = constraints.viewport_main_axis_extent;
    (viewport.is_finite()
        && viewport > 0.0
        && constraints.remaining_paint_extent.is_finite()
        && constraints.scroll_offset.is_finite())
    .then_some(viewport)
}

impl Inspect for RenderSliverCarousel {
    fn kind(&self) -> &'static str {
        "RenderSliverCarousel"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("item_count", &self.item_count);
        out.field("spacing", &self.config.spacing)
            .unit(Unit::LogicalPx);
    }
}

impl RenderSliverCarousel {
    /// Lays the window out, shows each item it places under its mask, the largest last, and
    /// announces the pinned residents it lays out.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        self.axis = constraints.axis_direction.axis();
        let Some(viewport) = bounded_viewport(&constraints) else {
            if !self.warned_unbounded {
                self.warned_unbounded = true;
                tracing::warn!(
                    viewport = constraints.viewport_main_axis_extent,
                    remaining_paint_extent = constraints.remaining_paint_extent,
                    scroll_offset = constraints.scroll_offset,
                    "a carousel needs a bounded scroll axis to place its keylines; it shows \
                     nothing under an unbounded one (a shrink-wrapping viewport)"
                );
            }
            return Ok((self.nothing(ctx), pass));
        };
        if self.item_count == 0 {
            return Ok((self.nothing(ctx), pass));
        }
        let Some(geometry) = self.geometry_for(viewport) else {
            return Ok((self.nothing(ctx), pass));
        };
        if let Some(index) = self.frames.initial.take() {
            let correction = geometry.rest_offset(index) - constraints.scroll_offset;
            if correction.abs() > flui_foundation::geometry::PRECISION_ERROR_TOLERANCE {
                return Ok((SliverGeometry::scroll_offset_correction(correction), pass));
            }
        }
        let offset = constraints.scroll_offset.max(0.0);
        let keylines = geometry.keylines_at(offset);
        let Some((first, mut last)) = geometry.window(&keylines, offset) else {
            return Ok((self.nothing(ctx), pass));
        };

        self.slots.rebuild(ctx);
        let extent = geometry.item_extent();
        let child_constraints = constraints.as_box_constraints(extent, extent, None);
        let mut placed: SmallVec<[(usize, usize, f64, super::geometry::CarouselItemPlacement); 8]> =
            SmallVec::new();
        // The run of items some of whose mask lies in the viewport.
        let mut shown: Option<Range<usize>> = None;
        let mut demand = ctx.demand_pass(&mut self.demand);
        for index in first..=last {
            let placement = geometry.place_with(&keylines, index, offset);
            let half = placement.mask_extent / 2.0;
            if half > 0.0 && placement.center + half > 0.0 && placement.center - half < viewport {
                shown = Some(shown.map_or(index, |run| run.start)..index + 1);
            }
            if let Some(slot) = self.slots.get(index) {
                ctx.layout_box_child(slot, child_constraints)?;
                let layout_offset = offset + placement.center - extent / 2.0;
                if let Some(data) = ctx.child_parent_data_mut(slot) {
                    data.layout_offset = layout_offset;
                }
                placed.push((index, slot, layout_offset, placement));
                continue;
            }
            match demand.want(index) {
                ChildLayout::NoChild => {
                    self.item_count = index;
                    last = index.saturating_sub(1);
                    break;
                }
                ChildLayout::Unwired => break,
                _ => {}
            }
        }
        ctx.retain(
            demand,
            IndexBand::new(first..last + 1).showing(shown.unwrap_or_default()),
        );

        let scroll_extent = geometry.max_offset() + viewport;
        let paint_extent = self.calculate_paint_offset(&constraints, 0.0, scroll_extent);
        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, scroll_extent);
        let sliver = SliverGeometry::new(scroll_extent, paint_extent, 0.0)
            .with_max_paint_extent(scroll_extent)
            .with_cache_extent(cache_extent)
            .with_visual_overflow(true);

        let cross = constraints.cross_axis_extent;
        let horizontal = self.axis == Axis::Horizontal;
        // Each placed item whose mask has extent: its mask's extent, its slot and the mask in
        // the sliver's coordinates. An item whose mask is empty is laid out and not shown: a
        // centred hero layout whose spacing leaves its large keyline no room gives the item on
        // it no extent (`hero` in `keylines.rs`).
        let mut masked: SmallVec<[(f64, usize, Rect); 8]> = SmallVec::with_capacity(placed.len());
        let mut frames: SmallVec<[(usize, ItemFrame); 8]> = SmallVec::with_capacity(placed.len());
        for (index, slot, layout_offset, placement) in placed {
            let paint_offset = child_paint_offset(&constraints, &sliver, layout_offset, extent);
            ctx.position_child(slot, paint_offset);
            let mask = mask_rect(extent, placement.mask_extent, cross, horizontal);
            frames.push((
                index,
                ItemFrame {
                    mask,
                    progress: placement.progress,
                },
            ));
            if placement.mask_extent > 0.0 {
                masked.push((
                    placement.mask_extent,
                    slot,
                    mask.translate_offset(paint_offset),
                ));
            }
        }
        masked.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, slot, clip) in masked {
            pass.show(slot, Some(clip));
        }
        self.frames.replace(&frames);

        // A pinned item is placed where it rests on the large keyline: the
        // keylines at the current offset park every item outside them at an
        // edge, which is no place to reveal it from.
        let item_count = self.item_count;
        self.pinned
            .lay_out(first..last + 1, ctx, &mut pass, |index| {
                (index < item_count).then(|| {
                    let rest = geometry.rest_offset(index);
                    let placement = geometry.place(index, rest);
                    let layout_offset = rest + placement.center - extent / 2.0;
                    PinnedPlace {
                        constraints: child_constraints,
                        layout_offset,
                        paint_offset: child_paint_offset(
                            &constraints,
                            &sliver,
                            layout_offset,
                            extent,
                        ),
                    }
                })
            })?;
        Ok((sliver, pass))
    }
}

impl RenderSliver for RenderSliverCarousel {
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
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        config.set_lazy_collection(self.collection.unwrap_or_else(|| {
            SemanticsCollection::new(SemanticsCollectionKind::List, Some(self.item_count))
        }));
        if let Some(label) = &self.collection_label {
            config.set_label(label.as_ref());
        }
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
        let geometry = self.shown.commit(laid_out);
        // Last, once the layout is complete: the listeners are not the sliver's code.
        self.frames.announce();
        geometry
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
