//! What a reconcile that a panic stops leaves to its parent: every child it placed and every old
//! one it did not come to, with their state and keys, for the next build to match.

use std::any::{Any, TypeId};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::panic::payload_text;
use flui_foundation::{ElementId, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, LifecycleHook};
use flui_view::{
    BoxedView, BuildContext, ErrorView, GlobalKey, IntoView, RenderView, StatelessView, View,
    ViewExt,
};

use crate::failed_inserts::{Guarded, no_error_view};
use crate::first_build::{BuildLog, FailsToMount, Keyed, PanicsWhenDropped, Row, Trees};
use crate::interrupted_lazy_service::viewport;
use crate::lazy_update_containment::LazyList;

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
        trees.owner.capabilities_mut().error_view_builder = Some(no_error_view);
        trees.declare(stopped.held);
        trees.build();
        let held = trees.children(trees.root);

        fails.set(true);
        trees.declare(stopped.declared);
        let mut stop = || {
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
                .expect_err("the panic of the error view factory goes on");
            assert_eq!(
                payload_text(payload.as_ref()),
                Some("the error view cannot be made"),
                "case {case}"
            );
            let _ = trees.owner.take_recovered_panics();
            standing(&trees)
        };
        let left = stop();
        assert_eq!(
            left.iter()
                .map(|(slot, id)| (*slot, held.iter().position(|held| held == id)))
                .collect::<Vec<_>>(),
            stopped.left,
            "case {case}"
        );
        // The child that fails may be mounted and wait for a build of its own by now.
        let again = stop();
        assert!(
            left.iter().all(|child| again.contains(child)),
            "case {case}: {left:?}, then {again:?}"
        );

        fails.set(false);
        trees.build();

        let settled = standing(&trees);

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

/// A view that cannot be mounted while `fails` is set, and that makes the wakes of the host panic
/// from the moment it fails.
#[derive(Clone)]
pub(crate) struct FailsAndArmsTheWake {
    pub(crate) fails: Rc<Cell<bool>>,
    /// What a wake of the host asks before it panics.
    pub(crate) wake_panics: Arc<AtomicBool>,
}

impl View for FailsAndArmsTheWake {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        if self.fails.get() {
            self.wake_panics.store(true, Ordering::Relaxed);
            panic!("the element cannot be made");
        }
        flui_view::element::ElementKind::render_variable(Rc::new(Row::default()))
    }
}

/// The new order of the children a stopped reconcile keeps wakes the host. A wake that panics is a
/// second failure: the one that stopped the reconcile goes on, and the parent waits.
#[test]
fn a_wake_that_panics_does_not_hide_what_stopped_the_reconcile() {
    let fails = Rc::new(Cell::new(true));
    let wake_panics = Arc::new(AtomicBool::new(false));
    let keyed = || {
        Keyed {
            key: GlobalKey::new(),
            log: BuildLog::default(),
        }
        .boxed()
    };
    let [a, b] = [keyed(), keyed()];
    let failing = FailsAndArmsTheWake {
        fails: Rc::clone(&fails),
        wake_panics: Arc::clone(&wake_panics),
    }
    .boxed();
    let mut trees = Trees::new();
    trees.owner.capabilities_mut().error_view_builder = Some(no_error_view);
    trees.declare(vec![a.clone(), b.clone()]);
    trees.build();
    let held = trees.children(trees.root);
    // A root that waits for a layout would have woken the host already.
    trees.lay_out_for_a_host_that_fails(&wake_panics);

    trees.declare(vec![b, a, failing]);
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
        .expect_err("the panic of the error view factory goes on");
    assert!(wake_panics.load(Ordering::Relaxed));
    assert_eq!(
        payload_text(payload.as_ref()),
        Some("the error view cannot be made")
    );
    assert_eq!(standing(&trees), [(0, held[1]), (1, held[0])]);
    assert_eq!(trees.owner.dirty_count(), 1, "the root waits");

    wake_panics.store(false, Ordering::Relaxed);
    fails.set(false);
    trees.build();

    assert_eq!(trees.children(trees.root)[..2], [held[1], held[0]]);
    trees.assert_render_children_follow_slots(trees.root);
}

/// A render element whose render object cannot be created, and that makes the wakes of the host
/// panic from then on.
#[derive(Clone)]
pub(crate) struct FailsToBuildAndArmsTheWake {
    pub(crate) wake_panics: Arc<AtomicBool>,
}

impl RenderView for FailsToBuildAndArmsTheWake {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        self.wake_panics.store(true, Ordering::Relaxed);
        panic!("the render object cannot be created");
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for FailsToBuildAndArmsTheWake {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// An error view that takes the place of a child wakes the host. The failure it stands for is on
/// record though that wake panics, and the error view stays and is built.
#[test]
fn a_wake_that_panics_does_not_hide_what_the_error_view_stands_for() {
    let records = |owner: &mut BuildOwner| {
        let records = owner.take_recovered_panics();
        let [record] = &records[..] else {
            panic!("one failed child, one record: {records:?}");
        };
        assert_eq!(record.hook, LifecycleHook::Mount);
        assert_eq!(record.error.message, "the render object cannot be created");
    };
    let wake_panics = Arc::new(AtomicBool::new(false));
    let failing = FailsToBuildAndArmsTheWake {
        wake_panics: Arc::clone(&wake_panics),
    }
    .boxed();

    // A child of the root, which nothing marked for layout before.
    let mut trees = Trees::new();
    trees.lay_out_for_a_host_that_fails(&wake_panics);
    trees.declare(vec![failing.clone()]);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
        .expect_err("the panic of the wake goes on");
    records(&mut trees.owner);
    let [error_view] = trees.children(trees.root)[..] else {
        panic!("the error view stands in the place of the child");
    };
    wake_panics.store(false, Ordering::Relaxed);
    trees.build();
    let element = trees.tree.get(error_view).expect("the error view stays");
    assert_eq!(element.element().view_type_id(), TypeId::of::<ErrorView>());
    trees.assert_render_children_follow_slots(trees.root);

    // An item of a lazy list.
    let show = |count: usize| {
        let failing = failing.clone();
        viewport(count, move |_| failing.clone())
    };
    let mut list = LazyList::over(&show(0));
    let asked = Arc::clone(&wake_panics);
    list.pipeline.with_mut(|pipeline| {
        pipeline.set_on_need_visual_update(move || {
            assert!(!asked.load(Ordering::Relaxed), "the host cannot wake");
        });
    });
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| list.show(&show(1))))
        .expect_err("the panic of the wake goes on");
    records(&mut list.owner);
    wake_panics.store(false, Ordering::Relaxed);
    list.run_frame();
    let residents = list.residents();
    let [(0, _, view)] = residents[..] else {
        panic!("the error view stands in the place of the item: {residents:?}");
    };
    assert_eq!(view, TypeId::of::<ErrorView>());
    assert!(list.owner.take_recovered_panics().is_empty());
}

/// The framework's own error view gets no other one either when it fails, as it does where the
/// host cannot wake for its render object: it leaves the place, and the panic goes on.
#[test]
fn an_error_view_of_the_framework_that_fails_gets_no_other() {
    let wake_panics = Arc::new(AtomicBool::new(false));
    let fails = Rc::new(Cell::new(true));
    let mut trees = Trees::new();
    trees.lay_out_for_a_host_that_fails(&wake_panics);
    trees.declare(vec![
        FailsAndArmsTheWake {
            fails: Rc::clone(&fails),
            wake_panics: Arc::clone(&wake_panics),
        }
        .boxed(),
    ]);
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
        .expect_err("the panic of the wake goes on");
    assert_eq!(payload_text(payload.as_ref()), Some("the host cannot wake"));
    assert_eq!(trees.children(trees.root), [], "no error view stands");
    assert_eq!(trees.tree.len(), 1);
    assert_eq!(trees.owner.dirty_count(), 1, "the root waits");
    let records = trees.owner.take_recovered_panics();
    let [record] = &records[..] else {
        panic!("the child alone was given an error view: {records:?}");
    };
    assert_eq!(record.error.message, "the element cannot be made");

    wake_panics.store(false, Ordering::Relaxed);
    fails.set(false);
    trees.build();
    assert_eq!(trees.children(trees.root).len(), 1);
    trees.assert_render_children_follow_slots(trees.root);
}

/// A key whose hash cannot be taken once `left` of them were, counted over every copy.
#[derive(Clone)]
struct FailsToHash {
    id: u64,
    left: Rc<Cell<Option<usize>>>,
}

impl ViewKey for FailsToHash {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| other.id == self.id)
    }

    fn key_hash(&self) -> u64 {
        if let Some(left) = self.left.get() {
            let left = left.checked_sub(1).expect("the key cannot be hashed");
            self.left.set(Some(left));
        }
        self.id
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        Box::new(self.clone())
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FailsToHash({})", self.id)
    }
}

/// A component over a row, under a [`FailsToHash`].
#[derive(Clone)]
struct HashedRow {
    key: FailsToHash,
}

impl StatelessView for HashedRow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default()
    }
}

impl View for HashedRow {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// Whichever hash of a key fails, no child is lost: each element of the tree is in its parent's
/// child list after the failure, and the next build has every declared child and no other.
#[test]
fn a_key_that_cannot_be_hashed_loses_no_child() {
    let mut stops = 0;
    loop {
        let left = Rc::new(Cell::new(None));
        let hashed = |id| {
            let left = Rc::clone(&left);
            HashedRow {
                key: FailsToHash { id, left },
            }
            .boxed()
        };
        let mut trees = Trees::new();
        trees.declare([1, 2, 3, 4].map(hashed).to_vec());
        trees.build();
        let held = trees.children(trees.root);

        left.set(Some(stops));
        trees.declare([4, 5, 1].map(hashed).to_vec());
        let stopped =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build())).is_err();
        let left_standing = standing(&trees);
        assert!(left_standing.is_sorted_by(|a, b| a.0 < b.0), "stop {stops}");
        let mounted: usize = left_standing
            .iter()
            .map(|(_, child)| 1 + trees.children(*child).len())
            .sum();
        assert_eq!(trees.tree.len(), 1 + mounted, "stop {stops}");

        left.set(None);
        trees.build();

        let settled = trees.children(trees.root);
        assert_eq!(settled.len(), 3, "stop {stops}");
        assert_eq!([settled[0], settled[2]], [held[3], held[0]], "stop {stops}");
        assert_eq!(trees.tree.len(), 7, "stop {stops}");
        trees.assert_render_children_follow_slots(trees.root);
        if !stopped {
            break;
        }
        stops += 1;
    }
    assert!(stops > 0, "no hash was made to fail");
}
