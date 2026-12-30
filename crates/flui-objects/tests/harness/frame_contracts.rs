//! What holds of a frame of every render object type, asked of each row of the configuration
//! table under each of its two constraints: the geometry a layout commits and the commands a
//! paint records are finite, a frame of an unchanged tree does no work, a layout depends on the
//! constraints and not on the layouts before it, and a hit names only boxes that stand under the
//! point.
//!
//! A type gets these by having its row in the table, so a row a family writes by hand holds what
//! the type alone does. A type a contract cannot hold of is listed beside the contract with the
//! reason, and the test fails when a listed type starts to hold it.

use std::cell::RefCell;
use std::collections::BTreeSet;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_objects::{
    RenderColoredBox, RenderConstrainedBox, RenderContainer, RenderFlex, RenderSingleChildViewport,
    RenderTable, TrackSize,
};
use flui_painting::styling::{BoxDecoration, Color};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::frame::subtree;
use flui_rendering::testing::strategy::bounded_constraints;
use flui_rendering::testing::{
    FrameRun, Probe, RenderGeometry, RenderTester, TreeNode, box_node, seam,
};
use flui_rendering::view::{OffsetWriteCause, ScrollOffsetWriter, ScrollPosition};

use super::any_constraints::each_row;
use super::configuration::{BuildTree, ROWS, constraints};

/// Each row under each of the table's constraints.
fn cases() -> impl Iterator<Item = (&'static str, BuildTree, BoxConstraints)> {
    ROWS.iter()
        .flat_map(|(name, tree)| constraints().map(|constraints| (*name, *tree, constraints)))
}

/// The geometry of every render object of `run`'s tree, ordered by id.
fn geometries(run: &impl Probe) -> Vec<RenderGeometry> {
    let owner = run.pipeline();
    let root = owner.root_id().expect("BUG: a mounted run has a root");
    let mut ids = subtree(owner, root).into_iter().collect::<Vec<RenderId>>();
    ids.sort_unstable();
    ids.into_iter()
        .map(|id| RenderGeometry::of(owner, id))
        .collect()
}

/// What of `geometry` is not a finite length that is not negative, as one line; `None` when
/// all of it is. A sliver's `max_paint_extent` may be infinite, which is how a sliver says it
/// has no bound.
fn unsound(geometry: &RenderGeometry) -> Option<String> {
    let length = |value: f64| value.is_finite() && value >= 0.0;
    let size = geometry
        .size
        .is_some_and(|size| !(length(size.width) && length(size.height)));
    let sliver = geometry.sliver.is_some_and(|sliver| {
        !(length(sliver.scroll_extent)
            && length(sliver.paint_extent)
            && sliver.paint_origin.is_finite()
            && length(sliver.layout_extent)
            && length(sliver.hit_test_extent)
            && sliver.max_paint_extent >= 0.0
            && sliver.cross_axis_extent.is_none_or(length))
    });
    let placed = !geometry.offset.is_finite()
        || geometry
            .size
            .zip(geometry.to_window)
            .is_some_and(|(size, to_window)| {
                !to_window
                    .transform_rect(&Rect::from_origin_size(Point::ZERO, size))
                    .is_finite()
            });
    (size || sliver || placed).then(|| format!("{geometry:?}"))
}

/// What the frame of row `name` under `constraints` gets wrong, and what the frame after it does.
fn wrong_in_a_frame(name: &str, tree: BuildTree, constraints: BoxConstraints) -> Vec<String> {
    let mut failures = Vec::new();
    let mut run = RenderTester::mount(tree())
        .with_constraints(constraints)
        .run_frame();
    for line in geometries(&run).iter().filter_map(unsound) {
        failures.push(format!("{name} under {constraints:?} committed {line}"));
    }
    for command in &run.draw_list() {
        let corner = command
            .transform
            .transform_rect(&Rect::from_origin_size(Point::ZERO, Size::new(1.0, 1.0)));
        if !corner.is_finite() {
            failures.push(format!(
                "{name} under {constraints:?} placed {:?} by {:?}",
                command.op, command.transform
            ));
        }
    }
    let next = run.pump();
    if next.painted || next.dirty {
        failures.push(format!(
            "{name} under {constraints:?} did work in a frame nothing changed before: painted {}, \
             dirty {}",
            next.painted, next.dirty
        ));
    }
    failures
}

/// One tree's geometry after three layouts: under one pair of constraints, under another, and under
/// the first again.
struct Layouts {
    first: Vec<RenderGeometry>,
    second: Vec<RenderGeometry>,
    again: Vec<RenderGeometry>,
}

impl Layouts {
    fn of(tree: BuildTree, [first, second]: [BoxConstraints; 2]) -> Self {
        let mut run = RenderTester::mount(tree())
            .with_constraints(first)
            .run_layout();
        let mut under = |constraints| {
            run.owner_mut().set_root_constraints(Some(constraints));
            run.relayout();
            geometries(&run)
        };
        Self {
            first: under(first),
            second: under(second),
            again: under(first),
        }
    }

    /// The nodes of which `read` says something else after the third layout than after the first,
    /// without those the first left out.
    fn changed<T: PartialEq>(&self, read: impl Fn(&RenderGeometry) -> T) -> Vec<String> {
        assert_eq!(
            self.first.len(),
            self.again.len(),
            "a layout adds no node: {:?}",
            self.first
        );
        self.first
            .iter()
            .zip(&self.again)
            .filter(|(before, after)| {
                (before.size.is_some() || before.sliver.is_some()) && read(before) != read(after)
            })
            .map(|(before, after)| format!("  {before:?}\n  then {after:?}"))
            .collect()
    }
}

/// Every type's frame commits finite geometry and records commands placed finitely, and the
/// frame after it, of a tree nothing changed, paints nothing and leaves nothing dirty.
///
/// Fails if a type commits a size, a sliver extent or an offset that is negative or not finite
/// under either constraints, records a command under a transform that is not finite, or marks
/// itself for layout or paint from its own layout or paint, so that every frame does work.
#[test]
fn every_frame_is_finite_and_the_next_one_is_idle() {
    let mut failures = Vec::new();
    for (name, tree, constraints) in cases() {
        failures.extend(wrong_in_a_frame(name, tree, constraints));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A layout under constraints a tree was laid out under before commits the geometry it committed
/// then, with a layout under other constraints between the two. A node the first layout left
/// out is not compared: a lazy sliver lays out the children its window shows, and a child it
/// laid out under the other constraints keeps that geometry until it is laid out again.
///
/// Fails if a type keeps from one layout a value its next layout reads (a size it animates
/// from, a count of children shown, a correction it owes), so that its geometry depends on the
/// order of the layouts and not on the constraints.
#[test]
fn a_layout_depends_on_its_constraints_and_not_on_the_layouts_before_it() {
    let mut failures = Vec::new();
    for (name, tree) in ROWS {
        let layouts = Layouts::of(*tree, constraints());
        let differing = layouts.changed(Clone::clone);
        if !differing.is_empty() {
            failures.push(format!("{name}:\n{}", differing.join("\n")));
        }
        assert!(
            layouts.first != layouts.second,
            "{name}: the second constraints lay the row's tree out otherwise"
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Fails if a type breaks the contract of [`every_frame_is_finite_and_the_next_one_is_idle`] under
/// constraints within a window of 400 by 300 logical pixels, printing the smallest ones found.
#[test]
fn every_frame_is_finite_and_the_next_one_is_idle_under_any_constraints() {
    let window = bounded_constraints(Size::new(400.0, 300.0));
    each_row(&window, |name, tree, constraints| {
        let failures = wrong_in_a_frame(name, tree, constraints);
        failures
            .is_empty()
            .then_some(())
            .ok_or_else(|| failures.join("\n"))
    });
}

/// The types that keep a place from an earlier layout, each with two sizes of the window between
/// which it does, and the reason.
const KEEPS_A_PLACE: &[(&str, [Size; 2], &str)] = &[
    ("RenderViewport", ROOMY, SCROLLED),
    ("RenderShrinkWrappingViewport", ROOMY, SCROLLED),
    ("RenderSingleChildViewport", ROOMY, SCROLLED),
    (
        "RenderToolbarItems",
        [Size::new(24.0, 0.0), Size::new(0.0, 300.0)],
        "a child it hides keeps the place it was last shown at, which no paint, hit test or \
         semantics reads",
    ),
];

/// A window with no room for the content, and one with room for all of it.
const ROOMY: [Size; 2] = [Size::new(60.0, 0.0), Size::new(60.0, 300.0)];

const SCROLLED: &str = "its offset is the scroll's state, which a window with room for all the \
                        content sets back to the start and no later layout restores";

/// Fails if a type breaks the contract of
/// [`a_layout_depends_on_its_constraints_and_not_on_the_layouts_before_it`] under two constraints
/// within a window of 400 by 300 logical pixels, printing the smallest ones found; if a type of
/// [`KEEPS_A_PLACE`] lays a box out at another size, or keeps no place between its two windows; or
/// if no second constraints laid a row's tree out otherwise, so that its contract was not tried.
#[test]
fn a_layout_depends_on_its_constraints_alone_under_any_constraints() {
    let window = bounded_constraints(Size::new(400.0, 300.0));
    let tried = RefCell::new(BTreeSet::new());
    each_row(&(window.clone(), window), |name, tree, (first, second)| {
        let layouts = Layouts::of(tree, [first, second]);
        if layouts.first != layouts.second {
            tried.borrow_mut().insert(name);
        }
        let keeps_a_place = KEEPS_A_PLACE.iter().any(|(kind, ..)| *kind == name);
        let differing = if keeps_a_place {
            layouts.changed(|geometry| geometry.size)
        } else {
            layouts.changed(Clone::clone)
        };
        differing
            .is_empty()
            .then_some(())
            .ok_or_else(|| differing.join("\n"))
    });
    let untried: Vec<&str> = ROWS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !tried.borrow().contains(name))
        .collect();
    assert!(untried.is_empty(), "never laid out otherwise: {untried:?}");
    for (kind, windows, reason) in KEEPS_A_PLACE {
        let (_, tree) = ROWS
            .iter()
            .find(|(name, _)| name == kind)
            .expect("a listed type has a row");
        assert!(
            !Layouts::of(*tree, windows.map(BoxConstraints::tight))
                .changed(Clone::clone)
                .is_empty(),
            "{kind} keeps no place now, so it leaves the list ({reason})"
        );
    }
}

/// The points a row is probed at: a grid over the root's box, and one point past each edge.
fn probes(root: Size) -> Vec<(f64, f64)> {
    let steps = [0.1, 0.3, 0.5, 0.7, 0.9];
    let mut points = steps
        .iter()
        .flat_map(|x| steps.iter().map(move |y| (root.width * x, root.height * y)))
        .collect::<Vec<(f64, f64)>>();
    points.extend([
        (-1.0, root.height / 2.0),
        (root.width + 1.0, root.height / 2.0),
        (root.width / 2.0, -1.0),
        (root.width / 2.0, root.height + 1.0),
    ]);
    points
}

/// The types that answer a hit no box of theirs stands under, each with the reason.
const HIT_PAST_ITS_BOX: &[(&str, &str)] = &[(
    "RenderHitSlop",
    "it widens the region its child is hit in past the child's box, which is what it is for",
)];

/// Whether `hit` or a box of `hits` below it stands under the point: its bounds in the window
/// hold `(x, y)`, to half a pixel.
fn stands_under(run: &impl Probe, hits: &[RenderId], hit: RenderId, (x, y): (f64, f64)) -> bool {
    let owner = run.pipeline();
    let holds = |id: RenderId| {
        RenderGeometry::of(owner, id).rect().is_none_or(|bounds| {
            (bounds.left() - 0.5..=bounds.right() + 0.5).contains(&x)
                && (bounds.top() - 0.5..=bounds.bottom() + 0.5).contains(&y)
        })
    };
    let below = |id: RenderId| {
        std::iter::successors(owner.render_tree().parent(id), |&above| {
            owner.render_tree().parent(above)
        })
        .any(|above| above == hit)
    };
    holds(hit) || hits.iter().any(|&other| below(other) && holds(other))
}

/// Every box a hit names stands under the point, by its bounds in the window, or holds a box
/// the hit names that does: a transform, a translation and a follower answer for a child they
/// draw outside their own box. A type that answers past every box of its own is listed with the
/// reason, and is held to answering so.
///
/// Fails if a type answers a hit where neither it nor a child it hit stands, hands a child a
/// position it did not map into the child's space, maps a box into the window otherwise than
/// its hit test does, or if a listed type no longer answers past its box.
#[test]
fn a_hit_names_only_boxes_under_the_point() {
    let mut failures = Vec::new();
    let mut past = Vec::new();
    for (name, tree, constraints) in cases() {
        let run = RenderTester::mount(tree())
            .with_constraints(constraints)
            .run_frame();
        let root = run.box_geometry(run.root());
        for point in probes(root) {
            let hits = run.hit(point.0, point.1);
            for &hit in &hits {
                if stands_under(&run, &hits, hit, point) {
                    continue;
                }
                if HIT_PAST_ITS_BOX.iter().any(|(kind, _)| *kind == name) {
                    past.push(name);
                } else {
                    failures.push(format!(
                        "{name} under {constraints:?}: a hit at {point:?} names {hit:?}, at \
                         {:?}",
                        RenderGeometry::of(run.pipeline(), hit).rect()
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    for (kind, reason) in HIT_PAST_ITS_BOX {
        assert!(
            past.contains(kind),
            "{kind} is listed as answering past its box ({reason}) and no longer does"
        );
    }
}

/// How far above the row [`page`] holds its spacer is, and how tall the window over both.
const ABOVE: f64 = 500.0;
const WINDOW: Size = Size::new(400.0, 300.0);

/// `tree` as a row [`ABOVE`] px down a scrolled page, laid out under `constraints`, with the
/// writer that scrolls it.
fn page(
    tree: TreeNode,
    constraints: BoxConstraints,
    scroll: f64,
) -> (FrameRun, ScrollOffsetWriter) {
    let (position, writer) = ScrollPosition::with_writer(scroll);
    let column = box_node(Mounted::new(RenderFlex::column()))
        .child(box_node(RenderColoredBox::red(10.0, ABOVE)))
        .child(box_node(Mounted::new(RenderConstrainedBox::new(constraints))).child(tree))
        .child(box_node(RenderColoredBox::red(10.0, ABOVE)));
    let viewport = RenderSingleChildViewport::with_offset(AxisDirection::TopToBottom, position);
    let run = RenderTester::mount(box_node(viewport).child(column))
        .with_size(WINDOW)
        .run_frame();
    (run, writer)
}

/// Whether a repaint boundary lies below the page of `run`, which its viewport is not.
fn holds_a_boundary(run: &FrameRun) -> bool {
    let owner = run.owner();
    let root = owner.root_id().expect("BUG: a mounted run has a root");
    subtree(owner, root).into_iter().any(|id| {
        id != root
            && owner
                .render_tree()
                .get(id)
                .is_some_and(flui_rendering::storage::RenderNode::is_repaint_boundary)
    })
}

/// The types whose row is drawn wherever it is, each with what of it only a paint answers for.
/// A row that holds a repaint boundary is another: its content is served to be bounded.
const PAINTED_OUT_OF_VIEW: &[(&str, &str)] = &[
    (
        "RenderAnimatedBackdropBlur",
        "it filters what others drew, past any ink of its own",
    ),
    (
        "RenderAnimatedMatrix",
        "a paint keeps no box of what it draws under a matrix",
    ),
    (
        "RenderAnimatedTransform",
        "a paint keeps no box of what it draws under a matrix",
    ),
    ("RenderOverPopups", "a popup may show it past the window"),
    (
        "RenderSkeleton",
        "its band is laid over the anchor, which a paint alone reads",
    ),
    (
        "RenderShimmerMask",
        "a mask stays in the scene whatever it covers",
    ),
    (
        "RenderFittedBox",
        "a paint keeps no box of what it draws under a matrix",
    ),
    (
        "RenderShaderMask",
        "a mask stays in the scene whatever it covers",
    ),
    (
        "RenderBackdropFilter",
        "it filters what others drew, past any ink of its own",
    ),
    (
        "RenderAnnotatedRegion",
        "the scene is asked for its value where nothing of it shows",
    ),
    (
        "RenderLeaderLayer",
        "a follower stands by it wherever it is",
    ),
    (
        "RenderSpace3d",
        "a paint keeps no box of what it draws under a matrix",
    ),
    (
        "RenderRotatedBox",
        "a paint keeps no box of what it draws under a matrix",
    ),
];

/// A row that owes its first paint while its page's window hides it draws what the row draws there
/// once it was painted in view: how far a hidden subtree reaches is learned without drawing it
/// (ADR-0490 §4), and the rows around the window's edge come and go by it. One a measure alone
/// answered for shows once a scroll brings it in.
///
/// Fails if a type records other ink when it is measured than when it is painted, or if one
/// that is not listed is drawn though the window hides it.
#[test]
fn a_row_measured_out_of_view_shows_where_a_painted_one_does() {
    // The row's box meets the window from 200 on.
    const IN_VIEW: f64 = 350.0;
    const OFFSETS: [f64; 7] = [199.5, 198.5, 197.0, 194.0, 188.0, 170.0, 0.0];
    let mut failures = Vec::new();
    let mut drawn = Vec::new();
    let nodes_drawn = |run: &FrameRun| run.owner().counters().nodes_painted;
    for (name, tree, constraints) in cases() {
        let (mut painted, writer) = page(tree(), constraints, IN_VIEW);
        let in_view = seam::paint(painted.owner());
        // What a frame of the page draws where the row draws nothing.
        let (empty, _) = page(box_node(RenderColoredBox::red(0.0, 0.0)), constraints, 0.0);
        for offset in OFFSETS {
            writer.set_pixels(offset, OffsetWriteCause::Programmatic);
            writer.notify();
            painted.pump();
            let (mut measured, scroll) = page(tree(), constraints, offset);
            let [after, first] = [&painted, &measured].map(|run| seam::paint(run.owner()));
            if after != first {
                failures.push(format!(
                    "{name} under {constraints:?} at {offset}, painted in view before:\n{after}\n\
                     and first painted there:\n{first}"
                ));
            }
            if offset == 0.0
                && nodes_drawn(&measured) > nodes_drawn(&empty)
                && !holds_a_boundary(&measured)
            {
                drawn.push(name);
            }
            scroll.set_pixels(IN_VIEW, OffsetWriteCause::Programmatic);
            scroll.notify();
            measured.pump();
            let after = seam::paint(measured.owner());
            if after != in_view {
                failures.push(format!(
                    "{name} under {constraints:?}, first painted at {offset} and scrolled in:\n\
                     {after}\nand first painted in view:\n{in_view}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    drawn.dedup();
    let listed = PAINTED_OUT_OF_VIEW
        .iter()
        .map(|(kind, _)| *kind)
        .collect::<Vec<_>>();
    assert_eq!(drawn, listed, "the types drawn out of view");
}

/// The types that draw on a canvas to learn how far they reach out of view, each with why it
/// states no bound. The others, as their rows configure them, bound all they draw or draw nothing
/// of their own: a `RenderImage` row holds no image, a `RenderTable` one no border.
const DRAWN_TO_BE_MEASURED: &[(&str, &str)] = &[
    ("RenderErrorBox", "it stands in for a view that failed"),
    ("RenderCustomPaint", "the painter of its row states none"),
    ("RenderTexture", "it draws one command, whose box is known"),
    (
        "RenderScene3dView",
        "it draws one command, whose box is known",
    ),
    ("RenderIcon", "it draws one glyph"),
    ("RenderEditable", "a field draws in many parts"),
    (
        "RenderNativeView",
        "it draws one command, whose box is known",
    ),
    ("RenderVideo", "it draws one command, whose box is known"),
    (
        "RenderSkeleton",
        "its band is laid over the anchor, which a paint alone reads",
    ),
    ("RenderPhysicalModel", "its shadow leaves the box"),
    ("RenderPhysicalShape", "its shadow leaves the box"),
];

/// A type out of view that states how far it draws is not drawn: no canvas is lent for it.
///
/// Fails if a type that bounds its drawing stops, which no picture shows.
#[test]
fn a_type_that_bounds_all_it_draws_is_lent_no_canvas_out_of_view() {
    // The table's rows leave these undecorated.
    let decorated: [(&str, BuildTree); 2] = [
        ("RenderTable, a row of it striped", || {
            let red = BoxDecoration::with_color(Color::RED);
            box_node(Mounted::new(
                RenderTable::new([TrackSize::Flex(1.0)]).with_row_decorations(vec![Some(red)]),
            ))
            .child(box_node(RenderColoredBox::red(20.0, 20.0)))
        }),
        ("RenderContainer, decorated", || {
            let red = BoxDecoration::with_color(Color::RED);
            box_node(Mounted::new(RenderContainer::new().with_decoration(red)))
                .child(box_node(RenderColoredBox::red(20.0, 20.0)))
        }),
    ];
    let decorated = decorated.map(|(name, tree)| (name, tree, BoxConstraints::loose(WINDOW)));
    let mut drawn = Vec::new();
    for (name, tree, constraints) in cases().chain(decorated) {
        let (hidden, _) = page(tree(), constraints, 0.0);
        if hidden.owner().counters().canvases_measured > 0 {
            drawn.push(name);
        }
    }
    drawn.dedup();
    let listed = DRAWN_TO_BE_MEASURED
        .iter()
        .map(|(kind, _)| *kind)
        .collect::<Vec<_>>();
    assert_eq!(drawn, listed, "the types drawn to be measured");
}
