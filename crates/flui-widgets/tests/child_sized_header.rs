//! `PinnedHeaderSliver` and `SliverResizingHeader`: what their child reads
//! through `HeaderFrame`, when it is rebuilt to read it, and where a pinned
//! header sits in the reading order.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_objects::RenderSliverResizingHeader;
use flui_rendering::context::{BoxIntrinsicsContext, BoxLayoutContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::traits::RenderBox;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{HeldPointer, Tester, find, matcher};
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    CustomScrollView, HeaderFrame, HeaderLayout, PinnedHeaderSliver, RawButton, ScrollController,
    ScrollView, SizedBox, SliverFloatingHeader, SliverMainAxisGroup, SliverResizingHeader,
    SliverToBoxAdapter, Text, TickerMode,
};

/// The window the scroll views fill.
const WINDOW: Size = Size::new(300.0, 400.0);

/// The extent of each item after the header.
const ITEM: f64 = 50.0;

/// What a [`FrameReader`] saw: one entry per build.
type Seen = Rc<RefCell<Vec<Option<HeaderLayout>>>>;

/// A header child that reads [`HeaderFrame::of`] at each build, recording
/// what it read, over a leaf `extent` long that counts its layouts.
#[derive(Clone, StatelessView)]
struct FrameReader {
    extent: f64,
    seen: Seen,
    laid_out: Rc<Cell<u32>>,
}

impl std::fmt::Debug for FrameReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameReader")
            .field("extent", &self.extent)
            .finish_non_exhaustive()
    }
}

impl FrameReader {
    fn new(extent: f64) -> Self {
        Self {
            extent,
            seen: Seen::default(),
            laid_out: Rc::new(Cell::new(0)),
        }
    }

    /// What the reader read at its last build.
    fn last(&self) -> Option<HeaderLayout> {
        self.seen
            .borrow()
            .last()
            .copied()
            .expect("the reader was built")
    }

    fn builds(&self) -> usize {
        self.seen.borrow().len()
    }
}

impl StatelessView for FrameReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.seen.borrow_mut().push(HeaderFrame::of(ctx));
        CountedLeaf {
            extent: self.extent,
            laid_out: Rc::clone(&self.laid_out),
        }
    }
}

/// A leaf as wide as it may be and `extent` long, constrained, whose maximum
/// intrinsic height is `extent`, and that counts
/// its layouts.
#[derive(Clone)]
struct CountedLeaf {
    extent: f64,
    laid_out: Rc<Cell<u32>>,
}

struct CountedLeafBox {
    config: CountedLeaf,
}

impl std::fmt::Debug for CountedLeafBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CountedLeafBox")
            .field("extent", &self.config.extent)
            .finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for CountedLeafBox {
    fn kind(&self) -> &'static str {
        "CountedLeafBox"
    }

    fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for CountedLeafBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        self.config.laid_out.set(self.config.laid_out.get() + 1);
        let constraints = ctx.constraints();
        Ok(constraints.constrain(Size::new(constraints.max_width, self.config.extent)))
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.config.extent)
    }
}

impl RenderView for CountedLeaf {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = CountedLeafBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        CountedLeafBox {
            config: self.clone(),
        }
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        if render_object.config.extent == self.extent {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        render_object.config = self.clone();
        flui_rendering::RenderUpdateImpact::LAYOUT
    }
}

impl View for CountedLeaf {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A sliver of a box [`ITEM`] long labelled `label`.
fn item(label: &str) -> BoxedView {
    SliverToBoxAdapter::new()
        .child(SizedBox::new(WINDOW.width, ITEM).child(Text::new(label.to_owned())))
        .into_view()
        .boxed()
}

/// `header`, then an item `Item n` for each `n` of `items`, in a scroll view
/// driven by `controller`.
fn scroll_view(
    controller: &ScrollController,
    header: BoxedView,
    items: std::ops::Range<usize>,
) -> impl IntoView {
    let mut slivers = vec![header];
    slivers.extend(items.map(|index| item(&format!("Item {index}"))));
    Constrain::tight(WINDOW).child(CustomScrollView::new(slivers).controller(controller.clone()))
}

/// A child-sized header under test.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Header {
    Pinned,
    /// With a 20-pixel minimum prototype, taking its maximum from its child.
    Resizing,
}

const HEADERS: [Header; 2] = [Header::Pinned, Header::Resizing];

impl Header {
    /// The header over `reader`.
    fn over(self, reader: &FrameReader) -> BoxedView {
        self.over_view(reader.clone().into_view().boxed())
    }

    /// The header over the view `child`, which a rebuild can hand down again.
    fn over_view(self, child: BoxedView) -> BoxedView {
        match self {
            Self::Pinned => PinnedHeaderSliver::new(child).into_view().boxed(),
            Self::Resizing => SliverResizingHeader::new(child)
                .min_extent_prototype(SizedBox::new(WINDOW.width, 20.0))
                .into_view()
                .boxed(),
        }
    }
}

/// Scrolls to `pixels` and runs the frame that lays the scroll out.
fn scroll_to(t: &mut Tester, controller: &ScrollController, pixels: f64) {
    controller.jump_to(pixels).expect("not during a build");
    t.pump();
}

/// Content scrolling under a header changes whether it is scrolled under,
/// a change that lays out neither the pinned header's child nor anything
/// above it: the child is rebuilt in the next frame with the new value, and
/// again when the content scrolls back. Before the header's first layout has
/// reached it the child reads nothing.
#[test]
fn a_header_child_rebuilds_when_content_scrolls_under_it() {
    for header in HEADERS {
        let reader = FrameReader::new(60.0);
        let controller = ScrollController::new();
        let mut t = Tester::mount(scroll_view(&controller, header.over(&reader), 0..20));
        assert_eq!(
            reader.seen.borrow().first().copied(),
            Some(None),
            "{header:?}: the first build precedes the header's first layout"
        );
        t.pump();
        let at_rest = reader.last().expect("the first layout reached the child");
        let min = if header == Header::Pinned { 60.0 } else { 20.0 };
        assert_eq!(
            (
                at_rest.min_extent(),
                at_rest.max_extent(),
                at_rest.is_scrolled_under()
            ),
            (min, 60.0, false),
            "{header:?}: the extents at rest"
        );

        let laid_out = reader.laid_out.get();
        let builds = reader.builds();
        // The pinned header's child keeps its unbounded constraints; the
        // resizing header's shrinks from 60 to 50, which is a layout.
        scroll_to(&mut t, &controller, 10.0);
        if header == Header::Pinned {
            assert_eq!(
                reader.laid_out.get(),
                laid_out,
                "{header:?}: premise: the scroll does not lay the child out"
            );
        }
        assert_eq!(reader.builds(), builds, "{header:?}: one frame late");
        t.pump();
        assert_eq!(reader.builds(), builds + 1, "{header:?}: rebuilt once");
        assert!(
            t.frame()
                .report()
                .build
                .by_reason
                .contains(&(RebuildReason::StateChange, 1)),
            "{header:?}: the header's state asked for the rebuild: {:?}",
            t.frame().report().build.by_reason
        );
        assert!(
            reader.last().expect("still read").is_scrolled_under(),
            "{header:?}: content is scrolled under the header"
        );
        if header == Header::Pinned {
            assert_eq!(
                reader.laid_out.get(),
                laid_out,
                "{header:?}: the rebuild changes nothing the child lays out by"
            );
        }

        scroll_to(&mut t, &controller, 0.0);
        t.pump();
        assert_eq!(reader.builds(), builds + 2, "{header:?}: rebuilt once more");
        assert!(
            !reader.last().expect("still read").is_scrolled_under(),
            "{header:?}: scrolled back"
        );
        t.finish();
    }
}

/// The elements each frame of a scroll to each of `steps` rebuilds, the
/// frame of the scroll and the next, over `first` scrolled to 5 first.
/// The tree is still up: its end may build it again.
fn rebuilds_over(first: BoxedView, steps: &[f64]) -> (Tester, Vec<(usize, usize)>) {
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(&controller, first, 0..20));
    scroll_to(&mut t, &controller, 5.0);
    t.pump();
    let rebuilds: Vec<(usize, usize)> = steps
        .iter()
        .map(|pixels| {
            scroll_to(&mut t, &controller, *pixels);
            let scrolled = t.frame().report().build.elements_built;
            t.pump();
            (scrolled, t.frame().report().build.elements_built)
        })
        .collect();
    (t, rebuilds)
}

/// Once content is scrolled under a header, a further scroll changes none of
/// its values, the resizing header's shrink included, since its current
/// extent is not one of them: the child is not rebuilt, and the frame of
/// each scroll and the next rebuild what they rebuild over a plain sliver of
/// the same extent, so the header rebuilds nothing either.
#[test]
fn a_scroll_that_changes_no_header_value_rebuilds_nothing() {
    let steps = [15.0, 25.0, 300.0];
    let plain = SliverToBoxAdapter::new()
        .child(SizedBox::new(WINDOW.width, 60.0))
        .into_view()
        .boxed();
    let (t, expected) = rebuilds_over(plain, &steps);
    t.finish();
    for header in HEADERS {
        let reader = FrameReader::new(60.0);
        let (t, rebuilds) = rebuilds_over(header.over(&reader), &steps);
        assert_eq!(rebuilds, expected, "{header:?}: the header adds no rebuild");
        assert_eq!(
            reader.builds(),
            3,
            "{header:?}: the child read the frame before the first layout, at rest and \
             scrolled under, and not again"
        );
        t.finish();
    }
}

/// A header its parent rebuilds over the same child, with its frame
/// unchanged, does not rebuild the child. A header rebuilt over another
/// child delivers its later changes to that child, rebuilding it once.
#[test]
fn a_rebuilt_header_delivers_to_its_current_child() {
    for header in HEADERS {
        let first = FrameReader::new(60.0);
        let child = first.clone().into_view().boxed();
        let controller = ScrollController::new();
        let mut t = Tester::mount(scroll_view(
            &controller,
            header.over_view(child.clone()),
            0..20,
        ));
        t.pump();
        let at_rest = first.builds();
        t.replace_root(scroll_view(&controller, header.over_view(child), 0..20));
        assert_eq!(
            first.builds(),
            at_rest,
            "{header:?}: the same child under an unchanged frame is not rebuilt"
        );

        let current = FrameReader::new(60.0);
        t.replace_root(scroll_view(&controller, header.over(&current), 0..20));
        let current_builds = current.builds();
        assert_eq!(
            current.last().map(HeaderLayout::is_scrolled_under),
            Some(false),
            "{header:?}: the new child reads the header's frame at once"
        );

        scroll_to(&mut t, &controller, 10.0);
        t.pump();
        assert!(
            current.last().expect("read").is_scrolled_under(),
            "{header:?}: the change reaches the current child"
        );
        assert_eq!(
            current.builds(),
            current_builds + 1,
            "{header:?}: in one rebuild"
        );
        t.finish();
    }
}

/// The resizing header's flags follow its prototypes through a rebuild: a
/// minimum prototype added later sets the minimum and the obstruction, a
/// maximum prototype the maximum, and removing both falls back to zero and
/// the child's intrinsic extent. No prototype is published.
#[test]
fn a_resizing_header_follows_its_prototypes_through_a_rebuild() {
    let reader = FrameReader::new(60.0);
    let min = || SizedBox::new(WINDOW.width, 20.0).child(Text::new("Minimum"));
    let max = || SizedBox::new(WINDOW.width, 90.0).child(Text::new("Maximum"));
    let controller = ScrollController::new();
    let view =
        |header: SliverResizingHeader| scroll_view(&controller, header.into_view().boxed(), 0..20);
    let mut t = Tester::mount(view(
        SliverResizingHeader::new(reader.clone()).max_extent_prototype(max()),
    ));
    t.pump();

    let extents = |t: &mut Tester| {
        let geometry = t
            .frame()
            .only::<RenderSliverResizingHeader>()
            .expect("one resizing header")
            .sliver
            .expect("laid out");
        let read = reader.last().expect("read");
        (
            read.min_extent(),
            read.max_extent(),
            geometry.max_scroll_obstruction_extent,
        )
    };
    assert_eq!(
        extents(&mut t),
        (0.0, 90.0, 0.0),
        "built with a maximum prototype"
    );

    for (header, expected, case) in [
        (
            SliverResizingHeader::new(reader.clone())
                .min_extent_prototype(min())
                .max_extent_prototype(max()),
            (20.0, 90.0, 20.0),
            "a minimum prototype added",
        ),
        (
            SliverResizingHeader::new(reader.clone()).min_extent_prototype(min()),
            (20.0, 60.0, 20.0),
            "the maximum prototype removed",
        ),
        (
            SliverResizingHeader::new(reader.clone()),
            (0.0, 60.0, 0.0),
            "both removed",
        ),
    ] {
        t.replace_root(view(header));
        t.pump();
        assert_eq!(extents(&mut t), expected, "{case}");
        let snapshot = t.snapshot();
        let names: Vec<&str> = nodes_below_window(&snapshot)
            .into_iter()
            .filter_map(|node| node.name.as_deref())
            .collect();
        assert!(
            !names.contains(&"Minimum") && !names.contains(&"Maximum"),
            "{case}: no prototype is published: {names:?}"
        );
    }
    t.finish();
}

/// A pinned header painted over the item it overlaps is read before that
/// item, which is still read, and then the items after it, in the order
/// they are painted from the leading edge; inside a group too.
#[test]
fn a_pinned_header_is_read_where_it_is_painted() {
    let header =
        || PinnedHeaderSliver::new(SizedBox::new(WINDOW.width, 40.0).child(Text::new("Header")));
    let grouped = SliverMainAxisGroup::new(vec![
        header().into_view().boxed(),
        item("Item 0"),
        item("Item 1"),
        item("Item 2"),
    ])
    .into_view()
    .boxed();
    for (case, sliver, items) in [
        ("alone", header().into_view().boxed(), 0..12),
        ("in a group", grouped, 3..12),
    ] {
        let controller = ScrollController::new();
        let mut t = Tester::mount(scroll_view(&controller, sliver, items));
        scroll_to(&mut t, &controller, 25.0);
        // Item 0 lies from 15 to 65 and the 40-pixel header covers it to 40.
        // Both the viewport and a main-axis group clip Item 0's leading edge
        // to the header's bottom edge at 40.
        let item = t.rect(&find::text("Item 0"));
        assert_eq!(
            (
                t.rect(&find::text("Header")).y,
                item.y,
                item.y + item.height
            ),
            (0.0, 40.0, 65.0),
            "{case}: the header covers Item 0 down to 40 and clips its published top edge"
        );
        let snapshot = t.snapshot();
        let names: Vec<&str> = nodes_below_window(&snapshot)
            .into_iter()
            .filter_map(|node| node.name.as_deref())
            .filter(|name| *name == "Header" || name.starts_with("Item "))
            .collect();
        assert_eq!(
            names.get(..4),
            Some(&["Header", "Item 0", "Item 1", "Item 2"][..]),
            "{case}: the reading order"
        );
        t.finish();
    }
}

/// A returning `SliverFloatingHeader` inside a `SliverMainAxisGroup` clips the
/// published top edge of the item it covers to the returning header's bottom.
#[test]
fn a_floating_header_in_a_group_clips_the_covered_item_where_it_returns() {
    let header = SliverFloatingHeader::new(
        SizedBox::new(WINDOW.width, 40.0).child(Text::new("FloatHeader")),
    );
    let mut group_children = vec![header.into_view().boxed()];
    for i in 0..12 {
        group_children.push(item(&format!("Item {i}")));
    }
    let grouped = SliverMainAxisGroup::new(group_children).into_view().boxed();
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(&controller, grouped, 12..12));

    // Jump to 200 so the floating header is fully scrolled away, then drag
    // toward the start by 30 px so 30 px of the 40-tall header returns over
    // the content at y = 0..30.
    // At offset 170 (200 - 30): Header is 40 tall, Item 0 is 40..90, Item 1 is
    // 90..140, Item 2 is 140..190 (so in viewport coords Item 2 lies at -30..20,
    // fully covered by the 30 px header) and Item 3 is 190..240 (viewport
    // coords 20..70, covered from 20..30 by the returning header).
    scroll_to(&mut t, &controller, 200.0);
    let finger = HeldPointer::touch();
    finger.press(
        &mut t,
        flui_protocol::geometry::LogicalPoint::new(150.0, 200.0),
    );
    finger.move_to(
        &mut t,
        flui_protocol::geometry::LogicalPoint::new(150.0, 230.0),
    );
    t.pump();

    let header_rect = t.rect(&find::text("FloatHeader"));
    let covered = t.rect(&find::text("Item 3"));
    let header_bottom = header_rect.y + header_rect.height;
    assert!(
        (header_bottom - 30.0).abs() < 1.0,
        "premise: 30 px of the floating header returned: {header_rect:?}"
    );
    assert!(
        (covered.y - header_bottom).abs() < 1.0,
        "covered item's published top edge must start at the returning header's bottom ({header_bottom}), got {covered:?}"
    );
    assert!(
        ((covered.y + covered.height) - 70.0).abs() < 1.0,
        "covered item's bottom edge stays at 70: {covered:?}"
    );
    finger.release(&mut t);
    t.finish();
}

/// Records whether the ticker modes above it let animations run, at each
/// build, over a box 20 long.
#[derive(Clone, StatelessView)]
struct TickerReader(Rc<Cell<Option<bool>>>);

impl StatelessView for TickerReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.set(Some(TickerMode::is_enabled(ctx)));
        SizedBox::new(WINDOW.width, 20.0)
    }
}

/// A resizing header's prototypes are measured and never shown: a button in
/// one takes no focus, so Tab moves from the header's child to the item after
/// the header and Enter never presses it, and its tickers do not run.
#[test]
fn a_resizing_header_prototype_takes_no_focus_and_runs_no_ticker() {
    let button = |name: &'static str, presses: &Rc<Cell<u32>>| {
        let presses = Rc::clone(presses);
        SizedBox::new(WINDOW.width, 60.0).child(
            RawButton::new(Text::new(name)).on_pressed(move |_ctx| presses.set(presses.get() + 1)),
        )
    };
    let prototype_presses = Rc::new(Cell::new(0));
    let after_presses = Rc::new(Cell::new(0));
    let ticking = Rc::new(Cell::new(None));
    let header = SliverResizingHeader::new(button("Header", &Rc::new(Cell::new(0))))
        .min_extent_prototype(TickerReader(Rc::clone(&ticking)))
        .max_extent_prototype(button("Prototype", &prototype_presses));
    let mut t = Tester::mount(Constrain::tight(WINDOW).child(CustomScrollView::new((
        header,
        SliverToBoxAdapter::new().child(button("After", &after_presses)),
    ))));
    t.pump();
    assert_eq!(
        ticking.get(),
        Some(false),
        "a prototype's tickers do not run"
    );

    t.press_keys(&["Tab"]);
    t.expect(&find::button("Header"), matcher::focused());
    t.press_keys(&["Tab"]);
    t.expect(&find::button("After"), matcher::focused());
    t.press_keys(&["Enter"]);
    assert_eq!(
        (prototype_presses.get(), after_presses.get()),
        (0, 1),
        "the key reaches the item after the header"
    );
    t.finish();
}

/// A resizing header's prototype sits in its header's frame, as the child it
/// stands for does: a prototype that reads `HeaderFrame::of` reads this
/// header's extents, not those of a header around it, and follows them.
#[test]
fn a_resizing_header_prototype_reads_the_frame_of_its_header() {
    let child = FrameReader::new(60.0);
    let prototype = FrameReader::new(20.0);
    let inner = SliverResizingHeader::new(child.clone()).min_extent_prototype(prototype.clone());
    // The resizing header in a scroll view 100 long, the child of a pinned
    // header.
    let outer = PinnedHeaderSliver::new(
        SizedBox::new(WINDOW.width, 100.0).child(CustomScrollView::new((inner,))),
    );
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(&controller, outer.into_view().boxed(), 0..20));
    t.pump();
    let read = prototype
        .last()
        .expect("the prototype reads its header's frame");
    assert_eq!(read, child.last().expect("the child reads it too"));
    assert_eq!(
        (read.min_extent(), read.max_extent()),
        (20.0, 60.0),
        "the inner header's extents, not the outer one's 100"
    );
    t.finish();
}

/// A header whose rebuild a change asked for, removed before the frame that
/// would rebuild it, rebuilds nothing and fails nothing.
#[test]
fn a_header_removed_before_its_rebuild_rebuilds_nothing() {
    for header in HEADERS {
        let reader = FrameReader::new(60.0);
        let controller = ScrollController::new();
        let mut t = Tester::mount(scroll_view(&controller, header.over(&reader), 0..20));
        t.pump();
        // The scroll's layout changes the frame and asks for the rebuild.
        scroll_to(&mut t, &controller, 10.0);
        let builds = reader.builds();
        t.replace_root(scroll_view(&controller, item("Plain"), 0..20));
        t.pump();
        assert_eq!(reader.builds(), builds, "{header:?}: the reader is gone");
        t.finish();
    }
}
