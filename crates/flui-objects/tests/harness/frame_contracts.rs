//! What holds of a frame of every render object type, asked of each row of the configuration
//! table under each of its two constraints: the geometry a layout commits and the commands a
//! paint records are finite, a frame of an unchanged tree does no work, a layout depends on the
//! constraints and not on the layouts before it, and a hit names only boxes that stand under the
//! point.
//!
//! A type gets these by having its row in the table, so a row a family writes by hand holds what
//! the type alone does. A type a contract cannot hold of is listed beside the contract with the
//! reason, and the test fails when a listed type starts to hold it.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::frame::subtree;
use flui_rendering::testing::{Probe, RenderGeometry, RenderTester};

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
                "{name} under {constraints:?} did work in a frame nothing changed before: \
                 painted {}, dirty {}",
                next.painted, next.dirty
            ));
        }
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
    let [first, second] = constraints();
    let mut failures = Vec::new();
    for (name, tree) in ROWS {
        let mut run = RenderTester::mount(tree())
            .with_constraints(first)
            .run_layout();
        let before = geometries(&run);
        run.owner_mut().set_root_constraints(Some(second));
        run.relayout();
        let between = geometries(&run);
        run.owner_mut().set_root_constraints(Some(first));
        run.relayout();
        let after = geometries(&run);
        let differing = before
            .iter()
            .zip(&after)
            .filter(|(before, after)| {
                (before.size.is_some() || before.sliver.is_some()) && before != after
            })
            .map(|(before, after)| format!("  {before:?}\n  then {after:?}"))
            .collect::<Vec<String>>();
        if !differing.is_empty() {
            failures.push(format!("{name}:\n{}", differing.join("\n")));
        }
        assert_eq!(before.len(), after.len(), "{name}: a layout adds no node");
        assert_ne!(
            before, between,
            "{name}: the second constraints lay the row's tree out otherwise"
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
