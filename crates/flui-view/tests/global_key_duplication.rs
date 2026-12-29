//! `GlobalKey` duplication: what the element tree does when one key is claimed twice.
//!
//! ## The optimistic graft, and what happens when it is wrong
//!
//! A `GlobalKey` is resolved optimistically. `reuse_or_mount` →
//! `retake_active_global_key` (`crates/flui-view/src/tree/element_tree/global_key_retake.rs`)
//! takes the keyed element even when it is still attached to a live parent:
//! the old parent is assumed to be about to give the child up, and the only
//! way that assumption is false is if the key is duplicated. The cases below
//! are about what happens when the optimism turns out to be wrong.
//!
//! - **Same parent, twice — rejected eagerly.** `retake_active_global_key`
//!   panics in debug when the element's parent *is* the parent now asking for
//!   it.
//! - **Two different parents — re-checked at the frame boundary.** Each
//!   declaration is recorded during build and verified at the end of the frame
//!   (`finalize_tree`), reporting a duplicate when two parents reserved one
//!   key. The losing parent is repaired so teardown does not cascade. The
//!   verification is not debug-only, and the duplicate arrives as a typed
//!   [`DuplicateGlobalKey`](flui_view::__runtime::DuplicateGlobalKey) on
//!   `BuildOwner::take_global_key_diagnostics` instead of being thrown —
//!   a duplicate key is caller-controlled input, so the frame completes.
//!
//! Where a case's channel is a typed diagnostic rather than a panic, the test
//! says so and asserts what FLUI actually does.
//!
//! The tests drive `ElementTree` directly with N parents, each given a child
//! carrying the key, because the subject is the element tree's keyed
//! reconciliation, not any widget's layout.

// ADR-0027: the test/prod seam still hands `Arc<RwLock<ElementTree/BuildOwner>>`
// around, and the owner graph is `!Send`. Do not restore `Send + Sync` to
// satisfy clippy — the sibling `global_key.rs` carries the same waiver for the
// same reason, and a future UiRuntime/`Rc` migration removes both.

use flui_foundation::{ElementId, ViewKey};
use flui_rendering::{PipelineCell, pipeline::PipelineOwner, protocol::BoxProtocol};
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::LifecycleContext;
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, KeyLookup, RenderView, StatefulView,
    StatelessView, View, ViewExt, ViewState,
};
use std::cell::RefCell;
use std::rc::Rc;

use crate::first_build::{Row, Trees};

// ============================================================================
// Fixtures — mirrors `global_key.rs`'s, kept local so the two files can
// evolve independently.
// ============================================================================

/// A leaf used as a parent slot or filler, with no child.
#[derive(Clone)]
struct Filler;

impl StatelessView for Filler {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.clone().boxed()
    }
}

impl View for Filler {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

thread_local! {
    /// The tag of the view that created the last `Keyed` element: an element
    /// is created once, by the first parent that builds it.
    static CREATED_BY: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

struct KeyedState;

/// A stateful view carrying a `GlobalKey`.
#[derive(Clone)]
struct Keyed {
    key: GlobalKey<KeyedState>,
    tag: i32,
}

impl StatefulView for Keyed {
    type State = KeyedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        KeyedState
    }
}

impl ViewState<Keyed> for KeyedState {
    fn build(&self, _view: &Keyed, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf.boxed()
    }
}

/// A terminal leaf — a render view, so building it mounts a render object and
/// stops.
///
/// It exists because [`Filler`] cannot be a build *output*. `Filler::build`
/// returns `self.clone()`, which is harmless for the tests that only call
/// `ElementTree::insert` (nothing ever builds it) and non-terminating the
/// moment a real build pass runs: each Filler builds another Filler, forever.
/// Anything reached through `build_scope` in this file must bottom out here.
#[derive(Clone)]
pub(crate) struct Leaf;

impl flui_view::RenderView for Leaf {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = flui_objects::RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        flui_objects::RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

#[derive(Clone)]
struct SlotHost {
    children: Vec<flui_view::BoxedView>,
}

impl RenderView for SlotHost {
    type Protocol = BoxProtocol;
    type RenderObject = flui_objects::RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        flui_objects::RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for child in &self.children {
            visitor(child);
        }
    }
}

impl View for SlotHost {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

impl View for Keyed {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        CREATED_BY.set(Some(self.tag));
        flui_view::element::ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

fn fresh_tree() -> (Rc<RefCell<ElementTree>>, Rc<RefCell<BuildOwner>>) {
    (
        Rc::new(RefCell::new(ElementTree::new())),
        Rc::new(RefCell::new(BuildOwner::new())),
    )
}

/// Mounts a root with `parent_count` `Filler` parents beneath it and returns
/// their ids.
fn tree_with_parents(
    tree: &Rc<RefCell<ElementTree>>,
    owner: &Rc<RefCell<BuildOwner>>,
    parent_count: usize,
) -> Vec<ElementId> {
    let root = tree.borrow_mut().mount_root_with_pipeline_owner(
        &SlotHost {
            children: Vec::new(),
        }
        .boxed(),
        Some(PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ))),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    build(tree, owner, root);
    (0..parent_count)
        .map(|slot| {
            let parent = tree.borrow_mut().insert(
                &SlotHost {
                    children: Vec::new(),
                }
                .boxed(),
                root,
                slot,
                &mut owner.borrow_mut().element_owner_mut(),
            );
            build(tree, owner, parent);
            parent
        })
        .collect()
}

/// Builds the element `id`, just mounted.
fn build(tree: &Rc<RefCell<ElementTree>>, owner: &Rc<RefCell<BuildOwner>>, id: ElementId) {
    let depth = tree.borrow().get(id).expect("the element is live").depth();
    let mut owner = owner.borrow_mut();
    owner.schedule_build_for(id, depth, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree.borrow_mut());
}

/// Attaches a child carrying `key` under `parent`.
fn attach_keyed(
    tree: &Rc<RefCell<ElementTree>>,
    owner: &Rc<RefCell<BuildOwner>>,
    parent: ElementId,
    key: &GlobalKey<KeyedState>,
    tag: i32,
) -> ElementId {
    let view = Keyed {
        key: key.clone(),
        tag,
    };
    tree.borrow_mut().update(
        parent,
        &SlotHost {
            children: vec![view.boxed()],
        },
        &mut owner.borrow_mut().element_owner_mut(),
    );
    let depth = tree.borrow().get(parent).expect("parent exists").depth();
    owner
        .borrow_mut()
        .schedule_build_for(parent, depth, flui_view::RebuildReason::ParentUpdate);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    children_of(tree, parent)[0]
}

/// Children of `parent` in slot order, as the tree currently holds them.
fn children_of(tree: &Rc<RefCell<ElementTree>>, parent: ElementId) -> Vec<ElementId> {
    let tree = tree.borrow();
    let mut children: Vec<_> = tree
        .iter_nodes()
        .filter(|(_, node)| node.parent() == Some(parent))
        .map(|(id, node)| (node.slot(), id))
        .collect();
    children.sort_by_key(|(slot, _)| *slot);
    children.into_iter().map(|(_, id)| id).collect()
}

// ============================================================================
// Cases 1, 7, 8, 9, 10 — the key appears under two DIFFERENT parents
// ============================================================================

/// The optimistic graft: a second parent claiming the key takes the *same*
/// element, rather than a second one being created.
///
/// The graft happens first and only *afterwards*, at end of frame, is the tree
/// judged illegal. This test pins the graft half; the verdict half is pinned by
/// the tug-of-war test below.
pub(crate) fn a_second_parent_grafts_the_same_element_rather_than_creating_another() {
    let (tree, owner) = fresh_tree();
    // `GlobalKey::current_element` reads a ui_runtime-scoped registry that is
    // inactive in unit tests driving `ElementTree` directly.
    let _registry = flui_view::testing::activate_global_key_registry(&tree, &owner);
    let parents = tree_with_parents(&tree, &owner, 2);
    let key = GlobalKey::<KeyedState>::new();

    let first = attach_keyed(&tree, &owner, parents[0], &key, 1);
    assert_eq!(
        children_of(&tree, parents[0]),
        vec![first],
        "the first parent holds the keyed child",
    );

    let second = attach_keyed(&tree, &owner, parents[1], &key, 2);

    assert_eq!(
        second, first,
        "FLUI reuses the element rather than mounting a second one — the \
         element identity is preserved across the relocation",
    );
    assert_eq!(
        children_of(&tree, parents[1]),
        vec![first],
        "the element ends up under the second parent",
    );
    assert!(
        children_of(&tree, parents[0]).is_empty(),
        "and is gone from the first — the graft leaves a hole that is \
         repaired at end of frame; see this file's module doc",
    );
    assert_eq!(
        key.current_element(),
        KeyLookup::Mounted(first),
        "the registry points at the single surviving element",
    );
}

/// A parent whose *build output* carries the key, expressed through the build
/// path rather than by a direct tree insert. This is what makes a reservation
/// check observable: the key is declared by a build, which is where it is
/// recorded.
#[derive(Clone)]
struct KeyedParent {
    key: GlobalKey<KeyedState>,
    tag: i32,
}

impl StatelessView for KeyedParent {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Keyed {
            key: self.key.clone(),
            tag: self.tag,
        }
        .boxed()
    }
}

impl View for KeyedParent {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// **End to end.** Two parents each *build* a child
/// carrying the same key; a whole frame runs — `build_scope` then
/// `finalize_tree` — and the duplicate is reported.
///
/// Each declaration is recorded during build and verified at the frame
/// boundary (`finalize_tree`); the verdict arrives as a typed diagnostic
/// rather than a panic, so the frame still completes.
///
/// Why this shape rather than a sequence of inserts: the graft
/// (`retake_active_global_key`) unlinks the child from its previous parent
/// before relinking it, so raw inserts never leave two parents claiming the
/// key and never cross a frame boundary. Here both parents genuinely declare
/// the key in one frame, so the check must see the conflict.
pub(crate) fn two_parents_declaring_one_key_in_one_frame_are_reported() {
    let (tree, owner) = fresh_tree();
    CREATED_BY.set(None);
    let _registry = flui_view::testing::activate_global_key_registry(&tree, &owner);
    let key = GlobalKey::<KeyedState>::new();

    let root = tree
        .borrow_mut()
        .mount_root(&Filler.boxed(), &mut owner.borrow_mut().element_owner_mut());
    let parent_a = tree.borrow_mut().insert(
        &KeyedParent {
            key: key.clone(),
            tag: 1,
        }
        .boxed(),
        root,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    let parent_b = tree.borrow_mut().insert(
        &KeyedParent {
            key: key.clone(),
            tag: 2,
        }
        .boxed(),
        root,
        1,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    // Drive the boundary the reservation check hooks into. Both guards must
    // be held across the call — `build_scope` takes `&mut` to each — which is
    // why nothing inside may re-enter these locks.
    {
        let mut owner_guard = owner.borrow_mut();
        owner_guard.schedule_build_for(parent_a, 1, flui_view::RebuildReason::InitialMount);
        owner_guard.schedule_build_for(parent_b, 1, flui_view::RebuildReason::InitialMount);
        let mut tree_guard = tree.borrow_mut();
        owner_guard.build_scope(&mut tree_guard);
        owner_guard.finalize_tree(&mut tree_guard);
    }

    let a_children = children_of(&tree, parent_a);
    let b_children = children_of(&tree, parent_b);

    assert_eq!(
        a_children.len() + b_children.len(),
        1,
        "one keyed element for two declarations — the graft is unchanged \
         (a: {a_children:?}, b: {b_children:?})",
    );

    // That count alone would also hold if only ONE parent had ever built, so
    // it cannot be the whole proof. The creation settles it: the element is
    // created once, by the parent that built FIRST, which records its tag,
    // while the parent now holding the child is the
    // one that built LAST. Different values mean both parents ran and the
    // second took the element from the first — which is the duplicate.
    //
    // Deliberately not asserting *which* parent wins: `DirtyElement::cmp`
    // orders the dirty heap by depth alone, so two siblings at the same depth
    // have no defined build order. Pinning one would be pinning heap
    // incidentals.
    assert!(
        key.with_current_state(|_: &KeyedState| ()).is_some(),
        "the surviving element still carries state"
    );
    let creator_tag = CREATED_BY
        .get()
        .expect("a parent created the keyed element");
    let holder_tag = if a_children.is_empty() { 2 } else { 1 };
    assert_ne!(
        creator_tag, holder_tag,
        "both parents built: one created the keyed element (tag {creator_tag}) \
         and the other took it over (tag {holder_tag}) — a frame in which only \
         one parent built would leave these equal",
    );

    let reports = owner.borrow_mut().take_global_key_diagnostics();
    assert_eq!(
        reports.len(),
        1,
        "one key, two declaring parents, one report: {reports:?}",
    );
    let report = &reports[0];
    assert_eq!(report.key_hash, key.id());
    let surviving = a_children
        .first()
        .or_else(|| b_children.first())
        .copied()
        .expect("exactly one keyed element survives");
    assert_eq!(
        (report.first_child, report.second_child),
        (surviving, surviving),
        "both parents fought over the one element, so the report names it twice",
    );
    assert_ne!(
        report.first_parent, report.second_parent,
        "a duplicate is by definition two DIFFERENT parents",
    );
    assert!(
        [parent_a, parent_b].contains(&report.first_parent)
            && [parent_a, parent_b].contains(&report.second_parent),
        "both named parents are the two that declared the key: {report:?}",
    );

    // The reservations were consumed by the verification, so a second,
    // conflict-free frame reports nothing — the ledger is per-frame, not
    // cumulative.
    {
        let mut owner_guard = owner.borrow_mut();
        let mut tree_guard = tree.borrow_mut();
        owner_guard.finalize_tree(&mut tree_guard);
    }
    assert!(
        owner.borrow_mut().take_global_key_diagnostics().is_empty(),
        "the duplicate must not be re-reported every subsequent frame",
    );
}

// ============================================================================
// Case 11 — the key appears twice under the SAME parent
// ============================================================================

/// A leaf of another type than [`Keyed`] that carries a key of the same kind.
#[derive(Clone)]
struct KeyedLeaf {
    key: GlobalKey<KeyedState>,
}

impl StatelessView for KeyedLeaf {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf.boxed()
    }
}

impl View for KeyedLeaf {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// A parent that keeps its keyed child in place declares the key in that frame as much as a parent
/// that mounts another child under it.
#[test]
fn a_key_kept_in_place_and_mounted_elsewhere_is_reported() {
    let key = GlobalKey::new();
    let keyed = || {
        Keyed {
            key: key.clone(),
            tag: 1,
        }
        .boxed()
    };
    let row = |children: Vec<BoxedView>| Row { children }.boxed();
    let mut trees = Trees::new();
    trees.declare(vec![row(vec![keyed()]), row(vec![])]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);
    assert_eq!(trees.owner.take_global_key_diagnostics(), []);

    let other = KeyedLeaf { key: key.clone() }.boxed();
    trees.declare(vec![row(vec![keyed()]), row(vec![other])]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);

    let reports = trees.owner.take_global_key_diagnostics();
    assert_eq!(reports.len(), 1, "one key, two parents: {reports:?}");
    assert_ne!(reports[0].first_parent, reports[0].second_parent);
}

/// The report names the parents in the order of their newest builds: one that builds again in the
/// frame declares its key anew, after the others.
#[test]
fn a_parent_that_builds_again_declares_its_key_after_the_others() {
    for builds_again in [false, true] {
        let key = GlobalKey::new();
        let held = Keyed {
            key: key.clone(),
            tag: 1,
        };
        let other = KeyedLeaf { key };
        let row = |child: BoxedView| {
            Row {
                children: vec![child],
            }
            .boxed()
        };
        let mut trees = Trees::new();
        trees.declare(vec![row(held.boxed()), row(other.boxed())]);
        trees.build();
        let [first, second] = trees.children(trees.root)[..] else {
            panic!("the root has two rows");
        };
        if builds_again {
            let node = trees.tree.get_mut(first).expect("the row stands");
            node.element_mut().mark_needs_build();
            trees
                .owner
                .schedule_build_for(first, 1, flui_view::RebuildReason::ParentUpdate);
            trees.build();
        }
        trees.owner.finalize_tree(&mut trees.tree);

        let reports = trees.owner.take_global_key_diagnostics();
        let named: Vec<_> = reports
            .iter()
            .map(|report| (report.first_parent, report.second_parent))
            .collect();
        let expected = if builds_again {
            (second, first)
        } else {
            (first, second)
        };
        assert_eq!(named, [expected], "builds again: {builds_again}");
    }
}

/// Two lazy lists that hold one key take the element from each other in every pass of the frame's
/// layout. That is one mistake of the application's, reported once a frame, however many passes
/// there were, and in a frame that begins with one of them holding the element as in the first.
#[test]
fn two_lazy_lists_that_hold_one_key_are_reported_once_a_frame() {
    use crate::interrupted_lazy_service::list_of;
    use crate::lazy_update_containment::{LazyList, LazyViewport};

    let key = GlobalKey::new();
    let list = |tag| {
        let key = key.clone();
        list_of(1, move |_| {
            Keyed {
                key: key.clone(),
                tag,
            }
            .boxed()
        })
    };
    let page = LazyViewport {
        pixels: 0.0,
        slivers: vec![list(1), list(2)],
    };
    let mut lists = LazyList::over(&page);
    for frame in 0..3 {
        // The end of a frame: the requests its last layout left, then the verdict.
        lists
            .owner
            .service_child_requests(&mut lists.tree, &lists.pipeline);
        lists.owner.finalize_tree(&mut lists.tree);
        let reports = lists.owner.take_global_key_diagnostics();
        let [report] = &reports[..] else {
            panic!("one key, two lists, frame {frame}: {reports:?}");
        };
        assert_ne!(report.first_parent, report.second_parent);
        lists.run_frame();
    }
}

/// A row robbed of two children, one of which left the tree in the same frame, is reported for the
/// other.
#[test]
fn a_child_taken_that_left_the_tree_hides_no_other_that_was_taken() {
    let keys = [GlobalKey::new(), GlobalKey::new()];
    let held = |at: usize| {
        Keyed {
            key: keys[at].clone(),
            tag: 1,
        }
        .boxed()
    };
    let row = |children: Vec<BoxedView>| Row { children };
    let mut trees = Trees::new();
    trees.declare(vec![
        row(vec![held(0), held(1)]).boxed(),
        row(vec![row(vec![]).boxed()]).boxed(),
        row(vec![]).boxed(),
    ]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);
    let [robbed, outer, taker] = trees.children(trees.root)[..] else {
        panic!("the root has three rows");
    };
    let inner = trees.children(outer)[0];

    let hand = |trees: &mut Trees, id, children| {
        let mut owner = trees.owner.element_owner_mut();
        trees.tree.update(id, &row(children), &mut owner);
        trees
            .owner
            .schedule_build_for(id, 1, flui_view::RebuildReason::ParentUpdate);
        trees.build();
    };
    hand(&mut trees, inner, vec![held(0)]);
    hand(&mut trees, taker, vec![held(1)]);
    hand(&mut trees, outer, vec![]);
    trees.owner.finalize_tree(&mut trees.tree);

    let reports = trees.owner.take_global_key_diagnostics();
    let named: Vec<_> = reports
        .iter()
        .map(|report| (report.first_parent, report.second_parent))
        .collect();
    assert_eq!(named, [(robbed, taker)]);
}

/// An item under a key moves from one lazy list to another in one frame, whichever of the two is
/// served first, and no duplicate is reported.
#[test]
fn a_key_moves_between_lazy_lists_without_a_report() {
    use crate::interrupted_lazy_service::list_of;
    use crate::lazy_update_containment::{LazyList, LazyViewport};

    let keys = [GlobalKey::new(), GlobalKey::new()];
    let list = |held: &[usize]| {
        let held: Vec<_> = held.iter().map(|&at| keys[at].clone()).collect();
        list_of(held.len(), move |index| {
            Keyed {
                key: held[index].clone(),
                tag: 1,
            }
            .boxed()
        })
    };
    let page = |first: &[usize], second: &[usize]| LazyViewport {
        pixels: 0.0,
        slivers: vec![list(first), list(second)],
    };
    for (before, after) in [
        (page(&[0], &[]), page(&[], &[0])),
        (page(&[], &[0]), page(&[0], &[])),
        (page(&[0, 1], &[]), page(&[0], &[1])),
        (page(&[], &[0, 1]), page(&[1], &[0])),
    ] {
        let mut lists = LazyList::over(&before);
        lists.owner.finalize_tree(&mut lists.tree);
        assert_eq!(lists.owner.take_global_key_diagnostics(), []);

        lists.show(&after);
        lists.owner.finalize_tree(&mut lists.tree);
        assert_eq!(lists.owner.take_global_key_diagnostics(), []);
    }
}

/// A lazy list that goes through its items and keeps a keyed item in place declares its key in
/// that frame, as a parent that keeps its keyed child in place does: another list that mounts a
/// view of another type by the same key in that frame is reported, whichever is served first.
///
/// Red-check: update a kept item without declaring its key (no report, two elements under one
/// key).
/// ```diff
/// src/element/lazy_children.rs
/// -        scope.owner.reserve_global_key(scope.host, now, key);
/// ```
#[test]
fn a_key_kept_in_place_by_a_lazy_list_and_mounted_elsewhere_is_reported() {
    use crate::interrupted_lazy_service::list_of;
    use crate::lazy_update_containment::{LazyList, LazyViewport};

    let key = GlobalKey::new();
    // A new delegate each time, so the list goes through its items again.
    let holder = || {
        let key = key.clone();
        list_of(1, move |_| {
            Keyed {
                key: key.clone(),
                tag: 1,
            }
            .boxed()
        })
    };
    let leaf = || {
        let key = key.clone();
        list_of(1, move |_| KeyedLeaf { key: key.clone() }.boxed())
    };
    let empty = || list_of(0, |_| unreachable!("the list has no items"));
    for holder_is_first in [true, false] {
        let page = |holder, other| LazyViewport {
            pixels: 0.0,
            slivers: if holder_is_first {
                vec![holder, other]
            } else {
                vec![other, holder]
            },
        };
        let mut lists = LazyList::over(&page(holder(), empty()));
        lists.owner.finalize_tree(&mut lists.tree);
        assert_eq!(lists.owner.take_global_key_diagnostics(), []);
        let kept = lists.residents_of(usize::from(!holder_is_first));
        assert_eq!(kept.len(), 1, "the holder shows its item");

        lists.show(&page(holder(), leaf()));
        assert_eq!(
            lists.residents_of(usize::from(!holder_is_first))[0].1,
            kept[0].1,
            "the holder kept its item in place"
        );
        lists.owner.finalize_tree(&mut lists.tree);
        let reports = lists.owner.take_global_key_diagnostics();
        assert_eq!(
            reports.len(),
            1,
            "holder first: {holder_is_first}: {reports:?}"
        );
        assert_ne!(reports[0].first_parent, reports[0].second_parent);
    }
}

/// A lazy list that keeps a keyed item in place and gives it up later in the same frame lets
/// another list take it: its earlier declaration is no claim at the frame's end.
#[test]
fn a_kept_lazy_item_given_up_later_in_the_frame_moves_without_a_report() {
    use crate::interrupted_lazy_service::list_of;
    use crate::lazy_update_containment::{LazyList, LazyViewport};

    let key = GlobalKey::new();
    let holder = || {
        let key = key.clone();
        list_of(1, move |_| {
            Keyed {
                key: key.clone(),
                tag: 1,
            }
            .boxed()
        })
    };
    let empty = || list_of(0, |_| unreachable!("the list has no items"));
    for holder_is_first in [true, false] {
        let page = |first, second| LazyViewport {
            pixels: 0.0,
            slivers: if holder_is_first {
                vec![first, second]
            } else {
                vec![second, first]
            },
        };
        let mut lists = LazyList::over(&page(holder(), empty()));
        lists.owner.finalize_tree(&mut lists.tree);
        assert_eq!(lists.owner.take_global_key_diagnostics(), []);

        // Kept in place, then given up to the other list, before the frame ends.
        lists.show(&page(holder(), empty()));
        lists.show(&page(empty(), holder()));
        assert_eq!(lists.residents_of(usize::from(!holder_is_first)), []);
        assert_eq!(lists.residents_of(usize::from(holder_is_first)).len(), 1);
        lists.owner.finalize_tree(&mut lists.tree);
        let reports = lists.owner.take_global_key_diagnostics();
        assert_eq!(reports, [], "holder first: {holder_is_first}");
    }
}

/// A lazy item as tall as the list's extent, so a list's band holds only some of its items.
#[derive(Clone)]
struct Row20;

impl flui_view::RenderView for Row20 {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = flui_objects::RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        flui_objects::RenderSizedBox::new(None, Some(crate::lazy_update_containment::ITEM_EXTENT))
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for Row20 {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A [`Row20`] under a `GlobalKey`.
#[derive(Clone)]
struct KeyedRow20 {
    key: GlobalKey<KeyedState>,
}

impl StatelessView for KeyedRow20 {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Row20.boxed()
    }
}

impl View for KeyedRow20 {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// An item under a key that scrolls out of one lazy list's band while the same key scrolls into
/// another's, in one frame and with no new delegate, moves without a report, scrolling down and
/// scrolling up.
///
/// Red-check: keep the claim of an item the band evicts (one report).
/// ```diff
/// src/element/lazy_children.rs
/// -        .note_band_release(scope.host, resident.child);
/// +        .is_empty();
/// ```
#[test]
fn a_key_scrolled_from_one_lazy_list_into_another_moves_without_a_report() {
    use crate::interrupted_lazy_service::list_of;
    use crate::lazy_update_containment::{ITEM_EXTENT, LazyList, LazyViewport};

    // 40 items of 20 px each: one list spans 800 px, more than a 200 px viewport and its band.
    const COUNT: usize = 40;
    let key = GlobalKey::new();
    let keyed_at = |at: usize| {
        let key = key.clone();
        list_of(COUNT, move |index| {
            if index == at {
                KeyedRow20 { key: key.clone() }.boxed()
            } else {
                Row20.boxed()
            }
        })
    };
    // The upper list holds the key at its top, the lower at its bottom.
    let (upper, lower) = (keyed_at(0), keyed_at(COUNT - 1));
    let page = |pixels| LazyViewport {
        pixels,
        slivers: vec![upper.clone(), lower.clone()],
    };
    let bottom = 2.0 * COUNT as f64 * ITEM_EXTENT - 200.0;
    let holds = |lists: &LazyList, place: usize, index: usize| {
        lists
            .residents_of(place)
            .iter()
            .any(|&(at, _, _)| at == index)
    };
    for (from, to) in [(bottom, 0.0), (0.0, bottom)] {
        let mut lists = LazyList::over(&page(0.0));
        lists.owner.finalize_tree(&mut lists.tree);
        assert_eq!(lists.owner.take_global_key_diagnostics(), []);
        lists.show(&page(from));
        lists.owner.finalize_tree(&mut lists.tree);
        assert_eq!(lists.owner.take_global_key_diagnostics(), [], "at {from}");
        let held_by_upper = from == 0.0;
        assert_eq!(
            (holds(&lists, 0, 0), holds(&lists, 1, COUNT - 1)),
            (held_by_upper, !held_by_upper),
            "at {from}, one list shows the keyed item"
        );

        lists.show(&page(to));
        assert_eq!(
            (holds(&lists, 0, 0), holds(&lists, 1, COUNT - 1)),
            (!held_by_upper, held_by_upper),
            "at {to}, the other list shows it"
        );
        lists.owner.finalize_tree(&mut lists.tree);
        let reports = lists.owner.take_global_key_diagnostics();
        assert_eq!(reports, [], "from {from} to {to}");
    }
}

/// A lazy list that keeps a keyed item in place as it goes through its items, and then evicts it
/// by its band in the same frame, gives its claim up with the item: another list that mounts the
/// key in that frame takes the element without a report.
///
/// Red-check: keep the claim of an evicted item (one report).
/// ```diff
/// src/element/lazy_children.rs
/// -        .note_band_release(scope.host, resident.child);
/// +        .is_empty();
/// ```
#[test]
fn a_kept_item_its_band_evicts_in_the_same_frame_is_no_claim() {
    use crate::interrupted_lazy_service::list_of;
    use crate::lazy_update_containment::{ITEM_EXTENT, LazyList, LazyViewport};

    const COUNT: usize = 40;
    let key = GlobalKey::new();
    // A new delegate each time, so a list goes through its items again.
    let keyed_at = |at: usize| {
        let key = key.clone();
        list_of(COUNT, move |index| {
            if index == at {
                KeyedRow20 { key: key.clone() }.boxed()
            } else {
                Row20.boxed()
            }
        })
    };
    let page = |pixels| LazyViewport {
        pixels,
        slivers: vec![keyed_at(0), keyed_at(COUNT - 1)],
    };
    let bottom = 2.0 * COUNT as f64 * ITEM_EXTENT - 200.0;
    let mut lists = LazyList::over(&page(0.0));
    lists.owner.finalize_tree(&mut lists.tree);
    assert_eq!(lists.owner.take_global_key_diagnostics(), []);

    // New delegates and a scroll in one frame: the upper list goes through its items and keeps
    // the keyed one, then its band lets it go, and the lower list mounts the key.
    lists.show(&page(bottom));
    let shows_key = |lists: &LazyList, place: usize, index: usize| {
        lists
            .residents_of(place)
            .iter()
            .any(|&(at, _, _)| at == index)
    };
    assert!(!shows_key(&lists, 0, 0), "the upper list let the item go");
    assert!(shows_key(&lists, 1, COUNT - 1), "the lower list shows it");
    lists.owner.finalize_tree(&mut lists.tree);
    assert_eq!(lists.owner.take_global_key_diagnostics(), []);
}

/// A list robbed of the element that goes by a key, which builds a view of another type by the same
/// key in that frame, has made one mistake with the list that robbed it.
#[test]
fn a_robbed_list_that_uses_its_key_again_is_reported_once() {
    use crate::interrupted_lazy_service::list_of;
    use crate::lazy_update_containment::{LazyList, LazyViewport};

    let key = GlobalKey::new();
    let holder = {
        let key = key.clone();
        list_of(1, move |_| {
            Keyed {
                key: key.clone(),
                tag: 1,
            }
            .boxed()
        })
    };
    let leaf = list_of(1, move |_| KeyedLeaf { key: key.clone() }.boxed());
    let empty = || list_of(0, |_| unreachable!("the list has no items"));
    for robbed_is_first in [true, false] {
        let page = |robbed, other| LazyViewport {
            pixels: 0.0,
            slivers: if robbed_is_first {
                vec![robbed, other]
            } else {
                vec![other, robbed]
            },
        };
        let mut lists = LazyList::over(&page(holder.clone(), empty()));
        lists.owner.finalize_tree(&mut lists.tree);
        assert_eq!(lists.owner.take_global_key_diagnostics(), []);

        lists.show(&page(leaf.clone(), holder.clone()));
        lists.owner.finalize_tree(&mut lists.tree);
        let reports = lists.owner.take_global_key_diagnostics();
        assert_eq!(reports.len(), 1, "{robbed_is_first}: {reports:?}");
    }
}
