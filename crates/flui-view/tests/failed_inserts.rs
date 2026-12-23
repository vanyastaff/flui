//! What a child that cannot be put in the tree leaves behind: nothing. Its element, its render
//! object and its `GlobalKey` are gone, and the build that declares it again starts afresh.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::ViewKey;
use flui_foundation::panic::payload_text;
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::LifecycleHook;
use flui_view::{
    BoxedView, BuildContext, ErrorViewBuilder, GlobalKey, IntoView, LifecycleContext,
    ParentDataView, RebuildReason, RenderView, StatefulView, View, ViewExt, ViewState,
};

use crate::first_build::{
    BuildLog, FailsToMount, FailsToStart, Keyed, PanicsWhenDropped, Row, Trees,
};

/// A `GlobalKey` that cannot be copied while `fails` is set, so its element is
/// mounted and never registered.
struct FailsToCopy {
    fails: Rc<Cell<bool>>,
}

impl ViewKey for FailsToCopy {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| Rc::ptr_eq(&self.fails, &other.fails))
    }

    fn key_hash(&self) -> u64 {
        1
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        assert!(!self.fails.get(), "the key cannot be copied");
        Box::new(Self {
            fails: Rc::clone(&self.fails),
        })
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FailsToCopy")
    }

    fn is_global_key(&self) -> bool {
        true
    }
}

/// A render element without children under a key.
#[derive(Clone)]
struct KeyedRow {
    key: Rc<FailsToCopy>,
}

impl View for KeyedRow {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(Rc::new(Row::default()))
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&*self.key)
    }
}

/// Contributes parent data that cannot be made while `fails` is set.
#[derive(Clone)]
struct Placed {
    fails: Rc<Cell<bool>>,
    child: BoxedView,
}

impl ParentDataView for Placed {
    type ParentData = BoxParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> BoxParentData {
        assert!(!self.fails.get(), "the parent data cannot be made");
        BoxParentData::default()
    }

    fn apply_parent_data(&self, _parent_data: &mut BoxParentData) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui_view::impl_parent_data_view!(Placed);

/// A component whose state cannot start, or take a new view, while `fails` is
/// set, and which panics when dropped while `armed` is.
#[derive(Clone)]
struct Guarded {
    key: Option<GlobalKey<Guard>>,
    fails: Rc<Cell<bool>>,
    armed: Rc<Cell<bool>>,
}

/// The state of a [`Guarded`].
struct Guard {
    fails: Rc<Cell<bool>>,
    _guard: PanicsWhenDropped,
}

impl StatefulView for Guarded {
    type State = Guard;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Guard {
        Guard {
            fails: Rc::clone(&self.fails),
            _guard: PanicsWhenDropped {
                armed: Rc::clone(&self.armed),
            },
        }
    }
}

impl ViewState<Guarded> for Guard {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        assert!(!self.fails.get(), "the state cannot start");
    }

    fn did_update_view(&mut self, _old: &Guarded, _new: &Guarded) {
        assert!(!self.fails.get(), "the state cannot take the view");
    }

    fn build(&self, _view: &Guarded, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default().boxed()
    }
}

impl View for Guarded {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        self.key.as_ref().map(|key| key as &dyn ViewKey)
    }
}

/// A render element over `child` that cannot configure its render object again
/// while `fails` is set.
#[derive(Clone)]
struct FailsToPush {
    fails: Rc<Cell<bool>>,
    child: BoxedView,
}

impl RenderView for FailsToPush {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        assert!(!self.fails.get(), "the render object cannot be configured");
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl View for FailsToPush {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

fn row(children: Vec<BoxedView>) -> BoxedView {
    Row { children }.boxed()
}

/// The message of the panic the next build goes on with.
#[track_caller]
fn failure(trees: &mut Trees) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
        .expect_err("the panic goes on");
    payload_text(payload.as_ref())
        .expect("a panic with a message")
        .to_owned()
}

/// An error view no element can be made from.
#[derive(Clone)]
pub(crate) struct NoElementError;

impl View for NoElementError {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        panic!("the error view has no element")
    }
}

/// An error view whose render object cannot be created.
#[derive(Clone)]
struct NoRenderObjectError;

impl RenderView for NoRenderObjectError {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        panic!("the error view has no render object")
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for NoRenderObjectError {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A child that fails while it is built, whose error view cannot be mounted
/// either, leaves its place empty and its parent waiting: the next build mounts
/// the child, whether a first build or the queue built it, and the siblings
/// after it that a first build did not reach.
#[test]
fn an_error_view_that_cannot_be_mounted_leaves_the_parent_queued() {
    // One fails before it has an element, the other once its element stands in the tree.
    let no_element: ErrorViewBuilder = |_| NoElementError.boxed();
    let no_render_object: ErrorViewBuilder = |_| NoRenderObjectError.boxed();
    let errors = [
        (no_element, "the error view has no element"),
        (no_render_object, "the error view has no render object"),
    ];
    for ((error_view, message), (built_before, after)) in errors
        .into_iter()
        .flat_map(|error| [(0, 0), (1, 0), (0, 1)].map(|place| (error, place)))
    {
        let fails = Rc::new(Cell::new(true));
        let log = BuildLog::default();
        let mut trees = Trees::new();
        trees.owner.capabilities_mut().error_view_builder = Some(error_view);
        let rows = || vec![Row::default().boxed(); built_before];
        trees.declare(rows());
        trees.build();
        let kept = trees.children(trees.root);
        let elements = trees.tree.len();

        let mut children = rows();
        children.push(
            FailsToStart {
                fails: Rc::clone(&fails),
                log: Rc::clone(&log),
            }
            .boxed(),
        );
        children.extend(vec![Row::default().boxed(); after]);
        trees.declare(children);
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
            .expect_err("the panic of the error view goes on");
        assert_eq!(
            flui_foundation::panic::payload_text(payload.as_ref()),
            Some(message)
        );
        assert_eq!(trees.children(trees.root), kept, "the place is empty");
        assert_eq!(trees.tree.len(), elements, "neither view left an element");
        assert_eq!(trees.owner.dirty_count(), 1, "the root waits");
        assert_eq!(
            trees
                .owner
                .pending_rebuild_reasons(trees.root)
                .is_some_and(|reasons| reasons.contains(RebuildReason::ParentUpdate)),
            after > 0,
            "the root keeps the cause of a build that did not finish"
        );

        fails.set(false);
        trees.build();

        assert_eq!(*log.borrow(), ["started"]);
        let children = trees.children(trees.root);
        assert_eq!(children.len(), built_before + 1 + after);
        assert_eq!(children[..built_before], kept);
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// A child that fails after it was mounted, as its key is copied for the tree
/// or its parent data is made, leaves no element, no render object and no key
/// behind, however often its parent is built. The build that succeeds attaches
/// the only one, whether that is a first build again or, with a sibling before
/// the child, a reconcile.
#[test]
fn a_child_that_fails_after_it_mounted_leaves_nothing_behind() {
    for before in [0, 1] {
        for (key_fails, message) in [
            (true, "the key cannot be copied"),
            (false, "the parent data cannot be made"),
        ] {
            let key_fails = Rc::new(Cell::new(key_fails));
            let data_fails = Rc::new(Cell::new(true));
            let mut trees = Trees::new();
            let mut children = vec![Row::default().boxed(); before];
            children.push(
                Placed {
                    fails: Rc::clone(&data_fails),
                    child: KeyedRow {
                        key: Rc::new(FailsToCopy {
                            fails: Rc::clone(&key_fails),
                        }),
                    }
                    .boxed(),
                }
                .boxed(),
            );
            trees.declare(vec![row(children)]);
            for _ in 0..2 {
                assert_eq!(failure(&mut trees), message);
                let row = trees.children(trees.root)[0];
                let children = trees.children(row);
                assert_eq!(children.len(), before + 1);
                assert_eq!(trees.children(children[before]), [], "the place is empty");
                assert_eq!(trees.tree.len(), 2 + children.len());
                assert_eq!(trees.render_children(row).len(), before);
                assert_eq!(trees.owner.dirty_count(), 1, "the parent waits");
            }

            key_fails.set(false);
            data_fails.set(false);
            trees.build();

            let row = trees.children(trees.root)[0];
            assert_eq!(trees.children(row).len(), before + 1);
            trees.assert_render_children_follow_slots(row);
            assert_eq!(trees.owner.dirty_count(), 0);
        }
    }
}

/// An element a `GlobalKey` brings to a place where its parent data cannot be
/// made is in neither parent's child list. It leaves the tree with its key, and
/// the build that succeeds mounts another one.
#[test]
fn a_retaken_child_that_fails_under_its_new_parent_leaves_nothing_behind() {
    // The parent that gives the child up is built before the one that takes it, or after.
    for (from, to) in [(0, 1), (1, 0)] {
        let fails = Rc::new(Cell::new(true));
        let child = Keyed {
            key: GlobalKey::new(),
            log: BuildLog::default(),
        }
        .boxed();
        let mut trees = Trees::new();
        let rows = |filled: usize, child: BoxedView| {
            let mut rows = vec![row(Vec::new()), row(Vec::new())];
            rows[filled] = row(vec![child]);
            rows
        };
        trees.declare(rows(from, child.clone()));
        trees.build();
        let moved = trees.children(trees.children(trees.root)[from])[0];

        let placed = Placed {
            fails: Rc::clone(&fails),
            child,
        };
        trees.declare(rows(to, placed.boxed()));
        for _ in 0..2 {
            assert_eq!(failure(&mut trees), "the parent data cannot be made");
            assert!(trees.tree.get(moved).is_none(), "the child left the tree");
            let new_parent = trees.children(trees.root)[to];
            assert_eq!(trees.render_children(new_parent).len(), 0);
        }

        fails.set(false);
        trees.build();

        let rows = trees.children(trees.root);
        assert_eq!(trees.children(rows[from]), []);
        assert_eq!(
            trees.tree.len(),
            6,
            "the root, its rows, the place, the child and its row"
        );
        trees.assert_render_children_follow_slots(rows[to]);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// An error view that cannot stand where the child stood, because the place
/// gives no parent data, leaves the place empty and the parent waiting, as one
/// that cannot be mounted does.
#[test]
fn an_error_view_that_fails_after_it_mounted_leaves_the_parent_queued() {
    let fails = Rc::new(Cell::new(true));
    let log = BuildLog::default();
    let mut trees = Trees::new();
    trees.declare(vec![
        Placed {
            fails: Rc::clone(&fails),
            child: FailsToStart {
                fails: Rc::clone(&fails),
                log: Rc::clone(&log),
            }
            .boxed(),
        }
        .boxed(),
    ]);
    for _ in 0..2 {
        assert_eq!(failure(&mut trees), "the parent data cannot be made");
        let placed = trees.children(trees.root)[0];
        assert_eq!(trees.children(placed), []);
        assert_eq!(trees.tree.len(), 2, "neither view left an element");
        assert_eq!(trees.owner.dirty_count(), 1, "the parent waits");
        assert!(trees.owner.take_recovered_panics().is_empty());
    }

    fails.set(false);
    trees.build();

    assert_eq!(*log.borrow(), ["started"]);
    trees.assert_render_children_follow_slots(trees.root);
}

/// An error view that cannot be mounted either, in the place of a child that
/// did not mount or did not take its new view, leaves no element, however often
/// its parent is built.
#[test]
fn an_error_view_that_fails_too_leaves_no_element() {
    let error_view: ErrorViewBuilder = |_| NoRenderObjectError.boxed();
    let disarmed = || Rc::new(Cell::new(false));
    let fails = Rc::new(Cell::new(false));
    let updated = Guarded {
        key: None,
        fails: Rc::clone(&fails),
        armed: disarmed(),
    };
    let mounted = FailsToMount {
        fails: Rc::clone(&fails),
        _guard: Rc::new(PanicsWhenDropped { armed: disarmed() }),
    };
    // What the root holds, and what it declares once the child fails, which comes last.
    for (held, declared) in [
        (vec![], vec![mounted.clone().boxed()]),
        (
            vec![Row::default().boxed()],
            vec![Row::default().boxed(), mounted.boxed()],
        ),
        (vec![updated.clone().boxed()], vec![updated.boxed()]),
    ] {
        fails.set(false);
        let mut trees = Trees::new();
        trees.owner.capabilities_mut().error_view_builder = Some(error_view);
        trees.declare(held);
        trees.build();

        fails.set(true);
        let count = declared.len();
        trees.declare(declared);
        for _ in 0..2 {
            assert_eq!(failure(&mut trees), "the error view has no render object");
            assert_eq!(trees.tree.len(), count, "the root and the child's siblings");
            assert_eq!(trees.owner.dirty_count(), 1, "the root waits");
        }

        fails.set(false);
        trees.build();

        assert_eq!(trees.children(trees.root).len(), count);
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// A state that cannot be dropped as a failed child leaves the tree is a second
/// failure: the error view takes the place and the first one is recorded,
/// whether the child failed as its parent updated it or in its own rebuild.
#[test]
fn a_failed_child_that_panics_when_dropped_leaves_its_place_to_the_error_view() {
    for in_own_rebuild in [false, true] {
        let armed = Rc::new(Cell::new(false));
        let fails = Rc::new(Cell::new(false));
        // A view of its own for each build: an element does not take the one it holds again.
        let child = || {
            let guarded = |fails| Guarded {
                key: None,
                fails,
                armed: Rc::clone(&armed),
            };
            if in_own_rebuild {
                FailsToPush {
                    fails: Rc::clone(&fails),
                    child: guarded(Rc::default()).boxed(),
                }
                .boxed()
            } else {
                guarded(Rc::clone(&fails)).boxed()
            }
        };
        let mut trees = Trees::new();
        trees.declare(vec![child()]);
        trees.build();
        let failed = trees.children(trees.root)[0];

        fails.set(true);
        armed.set(true);
        trees.declare(vec![child()]);
        trees.build();

        assert!(!armed.get(), "the state was dropped, and panicked");
        assert!(trees.tree.get(failed).is_none(), "the child left the tree");
        let records = trees.owner.take_recovered_panics();
        let [record] = &records[..] else {
            panic!("one failed child, one record: {records:?}");
        };
        assert_eq!(record.hook, LifecycleHook::Update);
        assert_eq!(trees.children(trees.root).len(), 1);
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// A state that cannot be dropped stops no removal: everything the parent gave
/// up is gone when the panic goes on, and the next build finds an empty parent.
#[test]
fn a_state_that_panics_when_dropped_leaves_nothing_of_its_subtree() {
    let armed = Rc::new(Cell::new(false));
    let mut trees = Trees::new();
    trees.declare(vec![row(vec![
        Row::default().boxed(),
        Guarded {
            key: None,
            fails: Rc::default(),
            armed: Rc::clone(&armed),
        }
        .boxed(),
    ])]);
    trees.build();

    armed.set(true);
    trees.declare(Vec::new());
    assert_eq!(failure(&mut trees), "the view cannot be dropped");

    assert_eq!(trees.tree.len(), 1, "the root alone");
    assert_eq!(trees.render_children(trees.root).len(), 0);
    trees.build();
    assert_eq!(trees.children(trees.root), []);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// Nor does it stop the sweep that ends the frame, which unmounts what left the
/// tree under a `GlobalKey` and was not taken back.
#[test]
fn a_state_that_panics_when_dropped_stops_no_sweep() {
    let armed = [Rc::new(Cell::new(false)), Rc::new(Cell::new(false))];
    let mut trees = Trees::new();
    trees.declare(
        armed
            .iter()
            .map(|armed| {
                Guarded {
                    key: Some(GlobalKey::new()),
                    fails: Rc::default(),
                    armed: Rc::clone(armed),
                }
                .boxed()
            })
            .collect(),
    );
    trees.build();
    trees.declare(Vec::new());
    trees.build();
    assert_eq!(
        trees.tree.len(),
        5,
        "the root, both states and their rows wait"
    );

    // Whichever is dropped first, the other one follows.
    for armed in &armed {
        armed.set(true);
    }
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        trees.owner.finalize_tree(&mut trees.tree);
    }))
    .expect_err("the panic goes on");

    assert_eq!(
        payload_text(payload.as_ref()),
        Some("the view cannot be dropped")
    );
    assert!(armed.iter().all(|armed| !armed.get()), "both were dropped");
    assert_eq!(trees.tree.len(), 1, "the root alone");
}
