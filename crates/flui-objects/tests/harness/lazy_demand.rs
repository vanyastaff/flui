//! What a lazy sliver asks of the host that builds its children, taken from the object as that
//! host takes it. The render tester mounts no host, so a row reads the demand itself.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, RenderId};
use flui_objects::{
    Placement, PlacementSlot, RenderSliverCarousel, RenderSliverFixedExtentList, RenderSliverGrid,
    RenderSliverList, RenderSliverVariedExtentList, RenderSliverWheel, RenderTreeSliver,
    RenderViewport,
};
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::lazy::{IndexBand, KeyRegion, LazyDemand, MAX_BUILT_PER_SERVICE};
use flui_rendering::parent_data::{BoxParentData, SliverMultiBoxAdaptorParentData};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, update_render_object};
use flui_rendering::traits::{RenderBox, RenderObject};
use flui_rendering::view::{CacheExtentStyle, ScrollPosition};
use flui_rendering::{RenderResult, RenderUpdateImpact};

use super::{LazySliver, viewport_with_scroll};

/// A lazy sliver, whose children a host builds from its demand.
pub(crate) trait LazySliverObject: 'static {
    /// The demand the sliver's passes state.
    fn demand_mut(&mut self) -> &mut LazyDemand<usize>;

    /// Names the residents kept outside the band for what they hold.
    fn set_pinned(&mut self, indices: &[usize]) -> RenderUpdateImpact;
}

macro_rules! lazy_sliver_objects {
    ($($object:ty),+ $(,)?) => {$(
        impl LazySliverObject for $object {
            fn demand_mut(&mut self) -> &mut LazyDemand<usize> {
                self.demand_mut()
            }

            fn set_pinned(&mut self, indices: &[usize]) -> RenderUpdateImpact {
                self.set_pinned(indices)
            }
        }
    )+};
}

lazy_sliver_objects!(
    RenderSliverCarousel,
    RenderSliverFixedExtentList,
    RenderSliverGrid,
    RenderSliverList,
    RenderSliverVariedExtentList,
    RenderTreeSliver,
    RenderSliverWheel,
);

/// Takes the demand of the `R` at `id`: the absent indices its last pass wanted, ascending, and
/// the band it settled. `None` when no pass committed since the last call.
pub(crate) fn take_demand<R: LazySliverObject>(
    owner: &mut PipelineOwner,
    id: RenderId,
) -> Option<(Vec<usize>, IndexBand)> {
    let mut taken = None;
    update_render_object::<R>(owner, id, |object| {
        let mut wanted = Vec::new();
        taken = object
            .demand_mut()
            .take(&mut wanted)
            .map(|band| (wanted, band));
        RenderUpdateImpact::NONE
    });
    taken
}

/// The absent indices the `R` at `id` wanted since the last call, ascending.
pub(crate) fn take_wanted<R: LazySliverObject>(
    owner: &mut PipelineOwner,
    id: RenderId,
) -> Vec<usize> {
    take_demand::<R>(owner, id).map_or_else(Vec::new, |(wanted, _)| wanted)
}

/// The extent of a row of the slivers below; a grid has six tiles in one.
const ROW: f64 = 50.0;

/// A box as large as its constraints let a row be, which counts its layouts.
#[derive(Debug)]
struct Row {
    layouts: Rc<Cell<usize>>,
}

impl Inspect for Row {
    fn kind(&self) -> &'static str {
        "Row"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for Row {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.layouts.set(self.layouts.get() + 1);
        Ok(ctx.constraints().constrain(Size::new(300.0, ROW)))
    }
}

/// Mounts the child at `index` of the sliver at `sliver`, as the host does: after every child it
/// has, stamped with its index.
fn mount_row(run: &mut FrameRun, sliver: RenderId, index: usize) -> (RenderId, Rc<Cell<usize>>) {
    let layouts = Rc::new(Cell::new(0));
    let row: Box<dyn RenderObject<BoxProtocol>> = Box::new(Row {
        layouts: Rc::clone(&layouts),
    });
    let owner = run.owner_mut();
    let id = owner
        .insert_child_render_object(sliver, row)
        .expect("the sliver is in the tree");
    let _none = owner.update_parent_data(id, |parent_data| {
        parent_data.set(Box::new(SliverMultiBoxAdaptorParentData::new(index)));
        RenderUpdateImpact::NONE
    });
    (id, layouts)
}

/// Gives the sliver `placement`, where it takes one; says whether it does.
fn place(kind: LazySliver, run: &mut FrameRun, placement: &Placement) -> bool {
    let id = run.id("sliver");
    match kind {
        LazySliver::List => run.update::<RenderSliverList>(id, |list| {
            let _impact = list.set_placement(Some(placement));
        }),
        LazySliver::VariedExtentList => {
            run.update::<RenderSliverVariedExtentList>(id, |list| {
                let _impact = list.set_placement(Some(placement));
            });
        }
        LazySliver::Grid => run.update::<RenderSliverGrid>(id, |grid| {
            let _impact = grid.set_placement(Some(placement));
        }),
        LazySliver::FixedExtentList
        | LazySliver::Carousel
        | LazySliver::Tree
        | LazySliver::Wheel => return false,
    }
    true
}

/// A pass over a window that lacks children lays out every resident, those behind an absent key
/// too, and wants every key it lacks: a host that builds a thousand a service fills the window
/// over several, and what it built is drawn meanwhile. Such a pass is not settled: a push the
/// owner makes for the generation it laid out still slides, and once no key is owed it lands.
#[test]
fn a_lazy_object_lays_out_every_resident_while_keys_are_owed() {
    const PUSH: f64 = 40.0;
    for kind in LazySliver::ALL {
        // Four objects bound their own window: a carousel to the few hundred items it shows, a wheel
        // to those in sight round its cylinder, a
        // walk over authored extents to a thousand rows.
        let window = match kind {
            LazySliver::Carousel => 200,
            LazySliver::Wheel => 40,
            LazySliver::VariedExtentList | LazySliver::Tree => 900,
            _ => MAX_BUILT_PER_SERVICE + 500,
        };
        let unbuilt = window / 3;
        // The viewport is as long as the window: a carousel builds for that and for no cache extent.
        // A wheel shows its first item at the centre and turns the far ones away, so it needs more.
        let rows = match kind {
            LazySliver::Wheel => 4 * window,
            _ => window,
        };
        let mut run = RenderTester::mount(viewport_with_scroll(0.0, kind.empty(window, &[])))
            .with_size(Size::new(300.0, rows as f64 * ROW))
            .run_frame();
        let sliver = run.id("sliver");
        let every_key: Vec<usize> = (0..window).collect();
        assert_eq!(
            kind.take_demand(&mut run).map(|(wanted, _)| wanted),
            Some(every_key),
            "{kind:?}: every absent key is wanted"
        );

        let (clock, driver, motion) = super::placement_clock();
        let slots: Rc<[Rc<PlacementSlot>]> = super::placement_slots(window).into();
        let placement = Placement::new(clock, motion, Rc::clone(&slots), 0);
        let placed = place(kind, &mut run, &placement);

        // The keys at the head stay owed, so every resident lies behind an absent key.
        let rows: Vec<_> = (unbuilt..window)
            .map(|index| mount_row(&mut run, sliver, index))
            .collect();
        run.pump();
        let unlaid = rows
            .iter()
            .filter(|(_, layouts)| layouts.get() == 0)
            .count();
        assert_eq!(unlaid, 0, "{kind:?}: residents the pass did not lay out");
        assert_eq!(
            kind.take_demand(&mut run).map(|(wanted, _)| wanted),
            Some((0..unbuilt).collect::<Vec<usize>>()),
            "{kind:?}: the keys still absent are wanted again"
        );

        let (last, _) = rows[rows.len() - 1];
        let at = run.offset(last);
        let push = |run: &mut FrameRun| {
            slots[window - 1].displace(Offset::new(0.0, PUSH), 0);
            run.owner_mut().mark_needs_layout(sliver);
            run.pump();
        };
        if placed {
            push(&mut run);
            assert_eq!(
                run.offset(last).dy,
                at.dy + PUSH,
                "{kind:?}: a pass that owes keys is not settled, so the push slides"
            );
        }

        for index in 0..unbuilt {
            let _row = mount_row(&mut run, sliver, index);
        }
        driver.set_value(1.0).expect("no build is running");
        run.pump();
        assert_eq!(
            kind.take_demand(&mut run).map(|(wanted, _)| wanted),
            Some(Vec::new()),
            "{kind:?}: a window with every child wants none"
        );
        if placed {
            push(&mut run);
            assert_eq!(
                run.offset(last),
                at,
                "{kind:?}: a pass that owes no key is settled, so the push lands"
            );
        }
    }
}

/// The region a lazy object commits holds the children of its cache extent on both sides and
/// shows those the viewport paints, which a host at its cap builds first.
#[test]
fn a_lazy_object_states_the_run_its_viewport_shows() {
    const SCROLLED: f64 = 1_000.0;
    const EXTENT: f64 = 100.0;
    const CACHE: f64 = 250.0;
    for kind in LazySliver::ALL {
        let in_a_row = match kind {
            LazySliver::Grid => 6,
            _ => 1,
        };
        let count = 40 * in_a_row;
        // A carousel builds two items ahead whatever the cache extent, a wheel none.
        let ahead = match kind {
            LazySliver::Carousel => 2.0 * ROW,
            LazySliver::Wheel => 0.0,
            _ => CACHE,
        };
        let mut run = RenderTester::mount(viewport_with_scroll(SCROLLED, kind.mount(count, &[])))
            .with_size(Size::new(300.0, EXTENT))
            .run_frame();
        let viewport = run.id("viewport");
        run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
            let _impact = viewport.set_cache_extent(CACHE, CacheExtentStyle::Pixel);
        });
        run.pump();
        let (wanted, band) = kind
            .take_demand(&mut run)
            .unwrap_or_else(|| panic!("{kind:?}: a layout settles a region"));
        assert!(
            wanted.is_empty(),
            "{kind:?}: precondition: every child is there"
        );
        let rows_from = |from: f64, to: f64| -> Vec<usize> {
            (0..count)
                .filter(|index| {
                    let start = kind.first_item_at(EXTENT) + (index / in_a_row) as f64 * ROW;
                    start + ROW > from && start < to
                })
                .collect()
        };
        assert_eq!(
            (0..count)
                .filter(|&index| band.shows(index))
                .collect::<Vec<usize>>(),
            rows_from(SCROLLED, SCROLLED + EXTENT),
            "{kind:?}: the children inside the paint extent"
        );
        assert_eq!(
            (0..count)
                .filter(|&index| band.contains(index))
                .collect::<Vec<usize>>(),
            rows_from(SCROLLED - ahead, SCROLLED + EXTENT + ahead),
            "{kind:?}: those ahead of it on both sides are kept, and not shown"
        );
    }
}
