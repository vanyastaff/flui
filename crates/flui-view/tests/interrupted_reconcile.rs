//! What a reconcile that a panic stops leaves to its parent: every child it placed and every old
//! one it did not come to, with their state and keys, for the next build to match.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::ElementId;
use flui_foundation::panic::payload_text;
use flui_view::{BoxedView, GlobalKey, ViewExt};

use crate::failed_inserts::{Guarded, NoElementError};
use crate::first_build::{BuildLog, FailsToMount, Keyed, PanicsWhenDropped, Row, Trees};

/// A reconcile of the root that stops: what the root holds, what it declares, and what it is left
/// with.
struct Stopped {
    held: Vec<BoxedView>,
    declared: Vec<BoxedView>,
    /// The children after the panic: where each stands, and which of `held` it is. `None` is one
    /// this reconcile mounted.
    left: &'static [(usize, Option<usize>)],
    /// Where each of `left` stands once the root is built.
    settled: &'static [usize],
}

/// The children of the root, each with its slot.
fn standing(trees: &Trees) -> Vec<(usize, ElementId)> {
    let children = trees.children(trees.root);
    children
        .into_iter()
        .map(|child| (trees.slot(child), child))
        .collect()
}

/// The children a stopped reconcile leaves keep their elements through any number of builds that
/// stop as well, and through the one that does not.
#[test]
fn a_reconcile_that_stops_keeps_every_child_that_is_left() {
    let fails = Rc::new(Cell::new(false));
    let row = || Row::default().boxed();
    let keyed = || {
        Keyed {
            key: GlobalKey::new(),
            log: BuildLog::default(),
        }
        .boxed()
    };
    let fails_to_mount = || {
        FailsToMount {
            fails: Rc::clone(&fails),
            _guard: Rc::new(PanicsWhenDropped {
                armed: Rc::default(),
            }),
        }
        .boxed()
    };
    let guarded = || {
        Guarded {
            key: None,
            fails: Rc::clone(&fails),
            armed: Rc::default(),
        }
        .boxed()
    };
    let [a, b, c] = [keyed(), keyed(), keyed()];
    let cases = [
        // One child mounted before the one that fails.
        Stopped {
            held: vec![row()],
            declared: vec![row(), keyed(), fails_to_mount()],
            left: &[(0, Some(0)), (1, None)],
            settled: &[0, 1],
        },
        // One claimed by its key, two the pass had not come to in the middle, one at the bottom.
        Stopped {
            held: vec![a.clone(), b.clone(), c.clone(), row()],
            declared: vec![c, fails_to_mount(), a, b, row()],
            left: &[(0, Some(2)), (1, Some(0)), (2, Some(1)), (3, Some(3))],
            settled: &[0, 2, 3, 4],
        },
        // One updated, and one after the child that cannot take its view.
        Stopped {
            held: vec![row(), guarded(), row()],
            declared: vec![row(), guarded(), row()],
            left: &[(0, Some(0)), (2, Some(2))],
            settled: &[0, 2],
        },
    ];
    for (case, stopped) in cases.into_iter().enumerate() {
        fails.set(false);
        let mut trees = Trees::new();
        trees.owner.capabilities_mut().error_view_builder = Some(|_| NoElementError.boxed());
        trees.declare(stopped.held);
        trees.build();
        let held = trees.children(trees.root);

        fails.set(true);
        trees.declare(stopped.declared);
        let mut left: Option<Vec<(usize, ElementId)>> = None;
        for _ in 0..2 {
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
                .expect_err("the panic of the error view goes on");
            assert_eq!(
                payload_text(payload.as_ref()),
                Some("the error view has no element"),
                "case {case}"
            );
            let now = standing(&trees);
            assert_eq!(
                now.iter()
                    .map(|(slot, id)| (*slot, held.iter().position(|held| held == id)))
                    .collect::<Vec<_>>(),
                stopped.left,
                "case {case}"
            );
            assert_eq!(*left.get_or_insert_with(|| now.clone()), now, "case {case}");
            let _ = trees.owner.take_recovered_panics();
        }

        fails.set(false);
        trees.build();

        let settled = standing(&trees);
        let left = left.expect("the reconcile stopped twice");
        for ((_, id), slot) in left.iter().zip(stopped.settled) {
            assert_eq!(settled[*slot], (*slot, *id), "case {case}");
        }
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0, "case {case}");
    }
}

/// A child whose state panics as the parent drops it stops the reconcile and is gone; the ones
/// around it stay.
#[test]
fn a_reconcile_that_a_removal_stops_keeps_the_children_around_it() {
    let armed = Rc::new(Cell::new(false));
    let kept = Keyed {
        key: GlobalKey::new(),
        log: BuildLog::default(),
    }
    .boxed();
    let mut trees = Trees::new();
    trees.declare(vec![
        Row::default().boxed(),
        Guarded {
            key: None,
            fails: Rc::default(),
            armed: Rc::clone(&armed),
        }
        .boxed(),
        kept.clone(),
    ]);
    trees.build();
    let held = trees.children(trees.root);

    armed.set(true);
    trees.declare(vec![Row::default().boxed(), kept]);
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
        .expect_err("the panic of the destructor goes on");
    assert_eq!(
        payload_text(payload.as_ref()),
        Some("the view cannot be dropped")
    );
    assert_eq!(standing(&trees), [(0, held[0]), (2, held[2])]);
    assert!(trees.tree.get(held[1]).is_none());

    trees.build();

    assert_eq!(standing(&trees), [(0, held[0]), (1, held[2])]);
    trees.assert_render_children_follow_slots(trees.root);
    assert_eq!(trees.owner.dirty_count(), 0);
}
