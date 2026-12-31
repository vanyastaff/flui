//! What a child that cannot be put in the tree leaves behind: nothing. Its element, its render
//! object and its `GlobalKey` are gone, and the build that declares it again starts afresh.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::panic::payload_text;
use flui_foundation::{Listenable, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::parent_data::BoxParentData;

use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::LifecycleHook;
use flui_view::{
    AnimatedView, BoxedView, BuildContext, BuildContextExt, ErrorViewBuilder, FrameworkError,
    GlobalKey, InheritedView, IntoView, LifecycleContext, ParentDataView, RenderView,
    RenderViewState, StatefulRenderView, StatefulView, StatelessView, View, ViewExt, ViewState,
};

use crate::first_build::{BuildLog, FailsToMount, FailsToStart, PanicsWhenDropped, Row, Trees};
use crate::interrupted_lazy_service::viewport;
use crate::lazy_update_containment::LazyList;
use crate::panicking_subscriber::with_a_subscriber_that_fails_at;

/// Which copies of a [`FailsToCopy`] cannot be made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Copies {
    AllMade,
    /// None is made: an element under the key is mounted and never registered.
    NoneMade,
    /// The one after so many others fails, and every later one is made.
    OneFailsAfter(usize),
}

/// A `GlobalKey` some copies of which cannot be made.
struct FailsToCopy {
    copies: Rc<Cell<Copies>>,
}

impl ViewKey for FailsToCopy {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| Rc::ptr_eq(&self.copies, &other.copies))
    }

    fn key_hash(&self) -> u64 {
        1
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        let (fails, next) = match self.copies.get() {
            Copies::OneFailsAfter(0) => (true, Copies::AllMade),
            Copies::OneFailsAfter(copies) => (false, Copies::OneFailsAfter(copies - 1)),
            Copies::NoneMade => (true, Copies::NoneMade),
            Copies::AllMade => (false, Copies::AllMade),
        };
        self.copies.set(next);
        assert!(!fails, "the key cannot be copied");
        Box::new(Self {
            copies: Rc::clone(&self.copies),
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

/// A component over a row, under the key a [`KeyedRow`] takes from it.
#[derive(Clone)]
struct KeyedHolder {
    key: Rc<FailsToCopy>,
}

impl StatelessView for KeyedHolder {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default().boxed()
    }
}

impl View for KeyedHolder {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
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
pub(crate) struct Guarded {
    pub(crate) key: Option<GlobalKey<Guard>>,
    pub(crate) fails: Rc<Cell<bool>>,
    pub(crate) armed: Rc<Cell<bool>>,
}

/// The state of a [`Guarded`].
pub(crate) struct Guard {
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
pub(crate) struct FailsToPush {
    pub(crate) fails: Rc<Cell<bool>>,
    pub(crate) child: BoxedView,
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

/// A render element that holds something in `held` from the creation of its
/// render object until its release.
#[derive(Clone)]
struct Holds {
    held: Rc<Cell<usize>>,
}

impl RenderView for Holds {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        self.held.set(self.held.get() + 1);
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn did_unmount_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) {
        self.held.set(self.held.get() - 1);
    }
}

impl View for Holds {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A [`Holds`] with a state beside its render object.
#[derive(Clone)]
struct HoldsWithState {
    held: Rc<Cell<usize>>,
}

/// The state of a [`HoldsWithState`], which outlives the render objects it configures.
struct Holding;

impl StatefulRenderView for HoldsWithState {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = Holding;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Holding {
        Holding
    }

    fn create_render_object(
        &self,
        _state: &Holding,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> RenderSizedBox {
        self.held.set(self.held.get() + 1);
        RenderSizedBox::shrink()
    }

    fn did_unmount_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) {
        self.held.set(self.held.get() - 1);
    }
}

impl RenderViewState<HoldsWithState> for Holding {
    fn update_render_object(
        &self,
        _view: &HoldsWithState,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn child(
        &self,
        _view: &HoldsWithState,
        _ctx: &dyn BuildContext,
    ) -> impl Into<flui_view::Child> {
        Row::default()
    }
}

flui_view::impl_stateful_render_view!(HoldsWithState);

/// A render element under a key whose render object cannot be created while
/// `fails` is set.
#[derive(Clone)]
struct FailsToCreate {
    key: Rc<FailsToCopy>,
    fails: Rc<Cell<bool>>,
}

impl RenderView for FailsToCreate {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        assert!(!self.fails.get(), "the render object cannot be created");
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for FailsToCreate {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&*self.key)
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

/// An error view factory that makes none, so nothing stands in for a child that fails.
pub(crate) fn no_error_view(_: &FrameworkError) -> BoxedView {
    panic!("the error view cannot be made")
}

/// A render element whose render object cannot be created while `fails` is set,
/// which tells so in `failed`.
#[derive(Clone)]
struct FailsAndTells {
    fails: Rc<Cell<bool>>,
    failed: Arc<AtomicBool>,
}

impl RenderView for FailsAndTells {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        self.failed.store(self.fails.get(), Ordering::Relaxed);
        assert!(!self.fails.get(), "the render object cannot be created");
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for FailsAndTells {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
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

/// An error view that fails as it is mounted, once its element stands in the tree.
#[derive(Clone)]
struct NothingToListenToError;

/// The state of a [`NothingToListenToError`].
struct Stateless;

impl StatefulView for NothingToListenToError {
    type State = Stateless;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Stateless {
        Stateless
    }
}

impl ViewState<NothingToListenToError> for Stateless {
    fn build(&self, _view: &NothingToListenToError, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default()
    }
}

impl AnimatedView for NothingToListenToError {
    fn listenable(&self) -> Rc<dyn Listenable> {
        panic!("the error view has nothing to listen to")
    }
}

impl View for NothingToListenToError {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::animated(self)
    }
}

/// A child that fails while it is built, whose error view cannot be mounted
/// either, leaves its place empty and its parent waiting: the next build mounts
/// the child, whether a first build or the queue built it. The siblings after it
/// stand meanwhile. What stands for the child is taken out again: the error view
/// is mounted in the first build of the element that holds it.
#[test]
fn an_error_view_that_cannot_be_mounted_leaves_the_parent_queued() {
    // One fails before it has an element, the other once its element stands in the tree.
    let no_element: ErrorViewBuilder = |_| NoElementError.boxed();
    let nothing_to_listen_to: ErrorViewBuilder = |_| NothingToListenToError.boxed();
    let errors = [
        (no_element, "the error view has no element"),
        (
            nothing_to_listen_to,
            "the error view has nothing to listen to",
        ),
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
        let standing = trees.children(trees.root);
        assert_eq!(standing.len(), built_before + after, "the place is empty");
        assert_eq!(standing[..built_before], kept);
        assert_eq!(
            trees.tree.len(),
            elements + after,
            "neither view left an element"
        );
        assert_eq!(trees.owner.dirty_count(), 1, "the root waits");

        fails.set(false);
        trees.build();

        assert_eq!(*log.borrow(), ["started"]);
        let children = trees.children(trees.root);
        assert_eq!(children.len(), built_before + 1 + after);
        assert_eq!(children[..built_before], kept);
        if after > 0 {
            assert_eq!(children[built_before + 1..], standing[built_before..]);
        }
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// What takes the place of a failed child cannot be mounted itself, for a
/// subscriber that panics as its element enters the tree. The place is empty
/// and waits for the child, under a render parent and in a lazy list.
#[test]
fn a_replacement_that_cannot_be_mounted_leaves_the_place_to_the_child() {
    let fails = Rc::new(Cell::new(true));
    let failed = Arc::new(AtomicBool::new(false));
    let child = FailsAndTells {
        fails: Rc::clone(&fails),
        failed: Arc::clone(&failed),
    }
    .boxed();
    let interrupted = |frame: &mut dyn FnMut()| {
        failed.store(false, Ordering::Relaxed);
        let failed = Arc::clone(&failed);
        // The element after the one that failed is the replacement.
        let is_the_replacement = move |message: &str| {
            message.starts_with("ElementCore::mount") && failed.load(Ordering::Relaxed)
        };
        with_a_subscriber_that_fails_at(is_the_replacement, || {
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(frame))
                .expect_err("the panic of the subscriber goes on");
            assert_eq!(payload_text(payload.as_ref()), Some("the subscriber fails"));
        });
    };

    let mut trees = Trees::new();
    trees.declare(vec![Row::default().boxed(), child.clone()]);
    interrupted(&mut || trees.build());
    assert_eq!(trees.children(trees.root).len(), 1, "the place is empty");
    assert_eq!(trees.tree.len(), 2, "neither view left an element");
    assert_eq!(trees.owner.dirty_count(), 1, "the root waits");

    fails.set(false);
    trees.build();
    assert_eq!(trees.children(trees.root).len(), 2);
    trees.assert_render_children_follow_slots(trees.root);
    assert_eq!(trees.owner.dirty_count(), 0);

    fails.set(true);
    let show = |count: usize| {
        let child = child.clone();
        viewport(count, move |_| child.clone())
    };
    let mut list = LazyList::over(&show(0));
    let elements = list.tree.len();
    interrupted(&mut || list.show(&show(1)));
    assert_eq!(list.residents(), [], "the index is vacant");
    assert_eq!(list.tree.len(), elements, "neither view left an element");

    fails.set(false);
    list.run_frame();
    assert_eq!(list.residents().len(), 1);
}

/// A child that fails after it was mounted, as its key is copied for the tree,
/// leaves no element and no key behind, however often its parent is built. The
/// build that succeeds mounts the only one, whether that is a first build again
/// or, with a sibling before the child, a reconcile.
#[test]
fn a_child_that_fails_after_it_mounted_leaves_nothing_behind() {
    for before in [0, 1] {
        let copies = Rc::new(Cell::new(Copies::NoneMade));
        let mut trees = Trees::new();
        let mut children = vec![Row::default().boxed(); before];
        children.push(
            KeyedRow {
                key: Rc::new(FailsToCopy {
                    copies: Rc::clone(&copies),
                }),
            }
            .boxed(),
        );
        trees.declare(vec![row(children)]);
        for _ in 0..2 {
            assert_eq!(failure(&mut trees), "the key cannot be copied");
            let row = trees.children(trees.root)[0];
            assert_eq!(trees.children(row).len(), before, "the place is empty");
            assert_eq!(trees.tree.len(), 2 + before);
            assert_eq!(trees.render_children(row).len(), before);
            assert_eq!(trees.owner.dirty_count(), 1, "the parent waits");
        }

        copies.set(Copies::AllMade);
        trees.build();

        let row = trees.children(trees.root)[0];
        assert_eq!(trees.children(row).len(), before + 1);
        trees.assert_render_children_follow_slots(row);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// A `GlobalKey` a child took from an element of another type goes back to that element when the
/// child cannot join its parent after all.
#[test]
fn a_child_that_cannot_join_its_parent_gives_back_the_key_it_took() {
    // The copy the child holds is made before it takes the key, the one its parent declares it
    // with after.
    for made in [0, 1] {
        let copies = Rc::new(Cell::new(Copies::AllMade));
        let key = Rc::new(FailsToCopy {
            copies: Rc::clone(&copies),
        });
        let holder = KeyedHolder {
            key: Rc::clone(&key),
        }
        .boxed();
        let mut trees = Trees::new();
        trees.declare(vec![row(Vec::new()), row(vec![holder.clone()])]);
        trees.build();
        let held = trees.children(trees.children(trees.root)[1])[0];
        assert_eq!(trees.owner.element_for_global_key(&*key), Some(held));

        copies.set(Copies::OneFailsAfter(made));
        let taking = KeyedRow {
            key: Rc::clone(&key),
        };
        trees.declare(vec![row(vec![taking.boxed()]), row(vec![holder])]);
        assert_eq!(failure(&mut trees), "the key cannot be copied");

        let taker = trees.children(trees.root)[0];
        assert_eq!(trees.children(taker), [], "the child did not join it");
        assert_eq!(
            trees.owner.element_for_global_key(&*key),
            Some(held),
            "{made} copies made"
        );
    }
}

/// A `GlobalKey` a child took from an element of another type goes back to that element when the
/// child fails after its insert, in its first build, and the element moves by the key as before.
#[test]
fn a_key_goes_back_when_its_taker_fails_to_build() {
    let key = Rc::new(FailsToCopy {
        copies: Rc::new(Cell::new(Copies::AllMade)),
    });
    let holder = KeyedHolder {
        key: Rc::clone(&key),
    }
    .boxed();
    let taking = FailsToCreate {
        key: Rc::clone(&key),
        fails: Rc::new(Cell::new(true)),
    }
    .boxed();
    let mut trees = Trees::new();
    trees.declare(vec![row(Vec::new()), row(vec![holder.clone()])]);
    trees.build();
    let held = trees.children(trees.children(trees.root)[1])[0];

    trees.declare(vec![row(vec![taking]), row(vec![holder.clone()])]);
    trees.build();

    let records = trees.owner.take_recovered_panics();
    let [record] = &records[..] else {
        panic!("one failed child, one record: {records:?}");
    };
    assert_eq!(record.hook, LifecycleHook::Mount);
    assert_eq!(trees.owner.element_for_global_key(&*key), Some(held));

    trees.declare(vec![row(vec![holder]), row(Vec::new())]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);

    let rows = trees.children(trees.root);
    assert_eq!(trees.children(rows[0]), [held], "the element moved");
    assert_eq!(trees.children(rows[1]), []);
}

/// A `GlobalKey` two live elements of different types claimed belongs to the one that stays,
/// whichever leaves first, and to nobody once both have left.
#[test]
fn a_key_two_elements_claimed_belongs_to_the_one_that_stays() {
    for taker_leaves_first in [true, false] {
        let key = Rc::new(FailsToCopy {
            copies: Rc::new(Cell::new(Copies::AllMade)),
        });
        let holder = KeyedHolder {
            key: Rc::clone(&key),
        }
        .boxed();
        let taking = FailsToCreate {
            key: Rc::clone(&key),
            fails: Rc::default(),
        }
        .boxed();
        let mut trees = Trees::new();
        trees.declare(vec![row(vec![holder.clone()]), row(Vec::new())]);
        trees.build();
        trees.declare(vec![row(vec![holder.clone()]), row(vec![taking.clone()])]);
        trees.build();
        let [holds, takes] = [0, 1].map(|place| {
            let row = trees.children(trees.root)[place];
            trees.children(row)[0]
        });
        assert_eq!(trees.owner.element_for_global_key(&*key), Some(takes));

        let (rows, stays) = if taker_leaves_first {
            (vec![row(vec![holder]), row(Vec::new())], holds)
        } else {
            (vec![row(Vec::new()), row(vec![taking])], takes)
        };
        trees.declare(rows);
        trees.build();
        trees.owner.finalize_tree(&mut trees.tree);
        assert_eq!(trees.owner.element_for_global_key(&*key), Some(stays));

        trees.declare(vec![row(Vec::new()), row(Vec::new())]);
        trees.build();
        trees.owner.finalize_tree(&mut trees.tree);
        assert_eq!(trees.owner.element_for_global_key(&*key), None);
    }
}

/// A render object whose place cannot give it its parent data is released and
/// taken out of the render tree again. The panic is the ancestor's, so no error
/// view stands in for the child: its element waits, and its next build creates
/// the render object with the parent data, in its place among its siblings. A
/// child with a state beside the render object does the same.
#[test]
fn a_render_object_without_its_parent_data_is_created_again() {
    let held = Rc::new(Cell::new(0));
    let without_a_state = Holds {
        held: Rc::clone(&held),
    };
    let with_a_state = HoldsWithState {
        held: Rc::clone(&held),
    };
    for child in [without_a_state.boxed(), with_a_state.boxed()] {
        held.set(0);
        is_created_again(child, &held);
    }
}

/// Publishes a number to the subtree of `child`.
#[derive(Clone)]
struct Shade {
    value: u32,
    child: BoxedView,
}

impl InheritedView for Shade {
    type Data = u32;

    fn data(&self) -> &u32 {
        &self.value
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.value != old.value
    }
}

impl View for Shade {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::inherited(self)
    }
}

/// What a [`Following`] does with the [`Shade`] above it as it starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Reads,
    /// Fails after the read.
    FailsOver,
    Ignores,
}

/// A render object whose state reads the [`Shade`] above it as it starts, and nowhere else.
#[derive(Clone)]
struct FollowsShade {
    start: Rc<Cell<Start>>,
    /// How many states started, and how many changes one was told of.
    started: Rc<Cell<usize>>,
    told: Rc<Cell<usize>>,
}

impl FollowsShade {
    fn new(start: Start) -> Self {
        Self {
            start: Rc::new(Cell::new(start)),
            started: Rc::default(),
            told: Rc::default(),
        }
    }
}

/// The state of a [`FollowsShade`].
struct Following(FollowsShade);

impl StatefulRenderView for FollowsShade {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = Following;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Following {
        Following(self.clone())
    }

    fn create_render_object(
        &self,
        _state: &Following,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }
}

impl RenderViewState<FollowsShade> for Following {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let start = self.0.start.get();
        if start != Start::Ignores {
            assert!(ctx.depend_on::<Shade, _>(|_| ()).is_some());
        }
        assert!(start != Start::FailsOver, "the state cannot start");
        self.0.started.set(self.0.started.get() + 1);
    }

    fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {
        self.0.told.set(self.0.told.get() + 1);
    }

    fn update_render_object(
        &self,
        _view: &FollowsShade,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui_view::impl_stateful_render_view!(FollowsShade);

/// A state that started in a build that did not finish stays, and is told when what it read as it
/// started changes: the builds that follow do not start it again.
#[test]
fn a_state_whose_first_build_failed_follows_what_it_read_as_it_started() {
    let fails = Rc::new(Cell::new(true));
    let follows = FollowsShade::new(Start::Reads);
    let placed = Placed {
        fails: Rc::clone(&fails),
        child: follows.clone().boxed(),
    }
    .boxed();
    let shaded = |value| {
        let child = placed.clone();
        vec![Shade { value, child }.boxed()]
    };
    let mut trees = Trees::new();
    trees.declare(shaded(1));
    assert_eq!(failure(&mut trees), "the parent data cannot be made");
    fails.set(false);
    trees.build();
    assert_eq!((follows.started.get(), follows.told.get()), (1, 0));

    trees.declare(shaded(2));
    trees.build();

    assert_eq!((follows.started.get(), follows.told.get()), (1, 1));
}

/// What a state looked up before it failed to start stays a hook's lookup until its element is
/// deactivated (ADR-0549 §1), whatever the builds after it read: the state that starts in its place
/// is told of a change to that value, since its hook may read it again.
#[test]
fn a_first_state_that_unwound_keeps_its_lookups_as_a_hooks() {
    let follows = FollowsShade::new(Start::FailsOver);
    let shaded = |value| {
        let child = follows.clone().boxed();
        vec![Shade { value, child }.boxed()]
    };
    let mut trees = Trees::new();
    trees.owner.capabilities_mut().error_view_builder = Some(no_error_view);
    trees.declare(shaded(1));
    assert_eq!(failure(&mut trees), "the error view cannot be made");
    let shade = trees.children(trees.root)[0];
    let follower = trees.children(shade)[0];
    assert_eq!(trees.owner.inherited_dependents(shade), [follower]);

    follows.start.set(Start::Ignores);
    trees.build();
    assert_eq!((follows.started.get(), follows.told.get()), (1, 0));
    assert_eq!(
        trees.owner.inherited_dependents(shade),
        [follower],
        "a build that read nothing keeps the failed hook's lookup"
    );

    trees.declare(shaded(2));
    trees.build();

    assert_eq!((follows.started.get(), follows.told.get()), (1, 1));
}

/// A value that changes while a state that failed to start waits to be tried again tells nobody:
/// the state that then starts reads it as it is.
#[test]
fn a_change_before_a_state_starts_again_is_not_told_to_it() {
    let follows = FollowsShade::new(Start::FailsOver);
    let placed = follows.clone().boxed();
    let shaded = |value| {
        let child = placed.clone();
        vec![Shade { value, child }.boxed()]
    };
    let mut trees = Trees::new();
    trees.owner.capabilities_mut().error_view_builder = Some(no_error_view);
    trees.declare(shaded(1));
    assert_eq!(failure(&mut trees), "the error view cannot be made");
    follows.start.set(Start::Reads);

    trees.declare(shaded(2));
    trees.build();
    assert_eq!((follows.started.get(), follows.told.get()), (1, 0));

    trees.declare(shaded(3));
    trees.build();
    assert_eq!((follows.started.get(), follows.told.get()), (1, 1));
}

/// Fails to give `child` its parent data twice, and gives it the third time. `held` is how many
/// render objects of the child stand.
#[track_caller]
fn is_created_again(child: BoxedView, held: &Cell<usize>) {
    let fails = Rc::new(Cell::new(true));
    let mut trees = Trees::new();
    trees.declare(vec![row(vec![
        Row::default().boxed(),
        Placed {
            fails: Rc::clone(&fails),
            child,
        }
        .boxed(),
        Row::default().boxed(),
    ])]);
    for _ in 0..2 {
        assert_eq!(failure(&mut trees), "the parent data cannot be made");
        let row = trees.children(trees.root)[0];
        let placed = trees.children(row)[1];
        let child = trees.children(placed)[0];
        let element = trees.tree.get(child).expect("the child waits").element();
        assert_eq!(element.render_id(), None);
        assert!(element.is_dirty());
        assert_eq!(held.get(), 0, "the object it created was released");
        assert!(trees.owner.take_recovered_panics().is_empty());
    }

    fails.set(false);
    trees.build();

    assert_eq!(held.get(), 1);
    let row = trees.children(trees.root)[0];
    assert_eq!(trees.render_children(row).len(), 3);
    let placed = trees.children(row)[1];
    let child = trees.children(placed)[0];
    let render_id = trees
        .tree
        .get(child)
        .and_then(|node| node.element().render_id())
        .expect("the child owns a render object");
    assert_eq!(trees.render_children(row)[1], render_id, "in slot order");
    let has_parent_data = trees.pipeline.with(|pipeline| {
        let render_object = pipeline.render_tree().get(render_id);
        render_object.is_some_and(|node| node.parent_data().is_some())
    });
    assert!(has_parent_data);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// An element a `GlobalKey` brings to a place where its parent data cannot be
/// made is in neither parent's child list. It leaves the tree with its key, and
/// the build that succeeds mounts another one.
#[test]
fn a_retaken_child_that_fails_under_its_new_parent_leaves_nothing_behind() {
    // The parent that gives the child up is built before the one that takes it, or after; the
    // state of the child is dropped with a panic of its own, or without one.
    for ((from, to), panics) in [
        ((0, 1), false),
        ((1, 0), false),
        ((0, 1), true),
        ((1, 0), true),
    ] {
        let fails = Rc::new(Cell::new(true));
        let armed = Rc::new(Cell::new(false));
        let child = Guarded {
            key: Some(GlobalKey::new()),
            fails: Rc::default(),
            armed: Rc::clone(&armed),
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
        armed.set(panics);
        for _ in 0..2 {
            assert_eq!(failure(&mut trees), "the parent data cannot be made");
            assert!(!armed.get(), "the state was dropped");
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
/// that cannot be mounted does, though the panic is not its own.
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
        let records = trees.owner.take_recovered_panics();
        assert_eq!(records.len(), 1, "the child's own failure: {records:?}");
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
