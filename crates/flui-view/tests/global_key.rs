//! Acceptance + edge-case tests for `GlobalKey` register / unregister,
//! same-frame state migration, and `current_element` / `current_state`
//! lookup.
//!
//! Covers: registering on mount, pushing to the inactive queue on
//! unmount with same-frame state migration on remount (finalized at
//! end-of-frame), and the lookup methods.
//!
//! These tests are written TEST-FIRST: before this wiring lands,
//! `current_element`/`current_state` return `None` and reconciliation
//! creates fresh state on remount; the implementation below makes them
//! pass.

use flui_view::LifecycleContext;
// The duplicate-key fixture runs only where the debug check panics.
use flui_foundation::{ElementId, ValueKey, ViewKey};
#[cfg(debug_assertions)]
use flui_rendering::{PipelineCell, pipeline::PipelineOwner, protocol::BoxProtocol};
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::element::StatefulElement;
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, KeyLookup, StatefulView, StatelessView, View,
    ViewExt, ViewState,
};
use std::cell::RefCell;
use std::rc::Rc;

use crate::first_build::{BuildLog, Keyed, Row, Trees};

// ============================================================================
// Test fixtures
// ============================================================================

/// A leaf StatelessView used as a child / spacer.
#[derive(Clone)]
struct Spacer;

impl StatelessView for Spacer {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        crate::global_key_duplication::Leaf.boxed()
    }
}

impl View for Spacer {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// A StatefulView carrying a `GlobalKey` and an initial counter value.
///
/// `key` is wrapped in `Option` because `Default` is not derived (and a
/// global key counter would otherwise tick on every construction).
#[derive(Clone, StatefulView)]
struct KeyedCounter {
    #[view(key)]
    key: GlobalKey<KeyedCounterState>,
    initial: i32,
}

struct KeyedCounterState {
    /// Persists across rebuilds so we can detect state-recreation.
    count: i32,

    /// Sentinel value seeded on `init_state` then mutated by tests. If
    /// the state migrates, the sentinel survives; if it's a fresh state,
    /// the default value `0` is observed.
    sentinel: u64,
}

impl KeyedCounterState {
    fn count(&self) -> i32 {
        self.count
    }

    fn sentinel(&self) -> u64 {
        self.sentinel
    }
}

impl StatefulView for KeyedCounter {
    type State = KeyedCounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        KeyedCounterState {
            count: self.initial,
            sentinel: 0,
        }
    }
}

impl ViewState<KeyedCounter> for KeyedCounterState {
    fn build(&self, _view: &KeyedCounter, _ctx: &dyn BuildContext) -> impl IntoView {
        crate::global_key_duplication::Leaf.boxed()
    }
}

#[cfg(debug_assertions)]
#[derive(Clone)]
struct DuplicateHost {
    children: Vec<flui_view::BoxedView>,
}

#[cfg(debug_assertions)]
impl flui_view::RenderView for DuplicateHost {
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
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        for child in &self.children {
            visitor(child);
        }
    }
}

#[cfg(debug_assertions)]
impl View for DuplicateHost {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

// ============================================================================
// Helpers
// ============================================================================

fn fresh_tree() -> (Rc<RefCell<ElementTree>>, Rc<RefCell<BuildOwner>>) {
    (
        Rc::new(RefCell::new(ElementTree::new())),
        Rc::new(RefCell::new(BuildOwner::new())),
    )
}

/// Mutate the sentinel on the matching keyed element's state. Returns
/// `true` if the state was reachable + mutated.
fn set_sentinel(
    tree: &Rc<RefCell<ElementTree>>,
    key: &GlobalKey<KeyedCounterState>,
    value: u64,
) -> bool {
    let KeyLookup::Mounted(id) = key.current_element() else {
        return false;
    };
    let mut tree_guard = tree.borrow_mut();
    let Some(node) = tree_guard.get_mut(id) else {
        return false;
    };
    let element = node.element_mut();
    let downcast: &mut StatefulElement<KeyedCounter> =
        match (element as &mut dyn std::any::Any).downcast_mut::<StatefulElement<KeyedCounter>>() {
            Some(e) => e,
            None => return false,
        };
    let Some(state) = downcast.state_mut() else {
        return false;
    };
    state.sentinel = value;
    true
}

// ============================================================================
// Happy path — `current_state` after mount
// ============================================================================

// ============================================================================
// State migration — same-frame reparenting preserves state identity
// ============================================================================

/// The keyed element is unmounted from one parent
/// slot and re-inserted under a different parent (same frame). The
/// underlying state survives the move — `count` AND a sentinel mutated
/// after the first mount stay intact, proving the state was migrated,
/// not recreated.
///
/// The previously-keyed element is pulled out of the inactive queue and
/// re-mounted under the new parent.
pub(crate) fn global_key_state_migrates_to_new_parent_slot() {
    let (tree, owner) = fresh_tree();

    // Two distinct parents to migrate between.
    let parent_a = tree
        .borrow_mut()
        .mount_root(&Spacer.boxed(), &mut owner.borrow_mut().element_owner_mut());
    let parent_b = tree.borrow_mut().insert(
        &Spacer.boxed(),
        parent_a,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    let key = GlobalKey::<KeyedCounterState>::new();
    let counter = KeyedCounter {
        key: key.clone(),
        initial: 11,
    };

    // Mount under parent A.
    let original_id = tree.borrow_mut().insert(
        &counter.clone().boxed(),
        parent_a,
        1,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    // The state is created at the element's first build.
    owner
        .borrow_mut()
        .schedule_build_for(original_id, 2, flui_view::RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    // Make state mutation observable via sentinel.
    let _registry = flui_view::testing::activate_global_key_registry(&tree, &owner);
    assert!(set_sentinel(&tree, &key, 0xCAFE_BABE));

    // Soft-remove from parent A — should push to inactive,
    // not slab-remove.
    let left = tree
        .borrow_mut()
        .remove(original_id, &mut owner.borrow_mut().element_owner_mut());
    assert!(!left, "a keyed element is kept back until its frame ends");

    // Re-insert with the same GlobalKey under parent B. The keyed
    // element must be pulled back from the inactive queue instead of a
    // fresh element being created.
    let migrated_id = tree.borrow_mut().insert(
        &counter.boxed(),
        parent_b,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    assert_eq!(
        migrated_id, original_id,
        "state migration should reuse the same ElementId across the move"
    );

    // State is still reachable and the sentinel survived the migration.
    let count = key.with_current_state::<i32>(KeyedCounterState::count);
    let sentinel = key.with_current_state::<u64>(KeyedCounterState::sentinel);
    assert_eq!(
        count,
        Some(11),
        "count should be preserved across migration"
    );
    assert_eq!(
        sentinel,
        Some(0xCAFE_BABE),
        "sentinel mutation written before migration must survive"
    );
}

// ============================================================================
// Cleanup — full unmount drops the GlobalKey registration
// ============================================================================

// ============================================================================
// Duplicate GlobalKey — debug panic + release diagnostic
// ============================================================================

/// Two active elements cannot share the same `GlobalKey`. A debug build
/// panics before a duplicate child can
/// enter the element tree.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "duplicate GlobalKey children are not allowed")]
fn duplicate_global_key_panics_in_debug() {
    let (tree, owner) = fresh_tree();

    // Forge two `KeyedCounter`s that share the same GlobalKey id by
    // cloning. Cloning a GlobalKey preserves the id by design — that's
    // what tests-of-key-equality rely on. Mounting two distinct active
    // elements with the same key is the duplicate-GlobalKey defect we catch.
    let key = GlobalKey::<KeyedCounterState>::new();
    let counter_a = KeyedCounter {
        key: key.clone(),
        initial: 1,
    };
    let counter_b = KeyedCounter { key, initial: 2 };

    let root_id = tree.borrow_mut().mount_root_with_pipeline_owner(
        &DuplicateHost {
            children: vec![counter_a.boxed(), counter_b.boxed()],
        }
        .boxed(),
        Some(PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ))),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    owner
        .borrow_mut()
        .schedule_build_for(root_id, 0, flui_view::RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
}

// ============================================================================
// Type-bound enforcement — non-`StatefulView` types compile-only check
// ============================================================================

// ============================================================================
// Stress — state preserved across 100 reparents
// ============================================================================

// ============================================================================
// Concrete-type replacement: the key moves to the new element
// ============================================================================

/// A second view type whose state is the same, so one `GlobalKey` can name
/// either.
#[derive(Clone, StatefulView)]
struct OtherKeyedCounter {
    #[view(key)]
    key: GlobalKey<KeyedCounterState>,
}

impl StatefulView for OtherKeyedCounter {
    type State = KeyedCounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        KeyedCounterState {
            count: 0,
            sentinel: 0,
        }
    }
}

impl ViewState<OtherKeyedCounter> for KeyedCounterState {
    fn build(&self, _view: &OtherKeyedCounter, _ctx: &dyn BuildContext) -> impl IntoView {
        crate::global_key_duplication::Leaf.boxed()
    }
}

/// A key kept while the view under it changes concrete type cannot retake
/// the old element, so a fresh one mounts while the old waits in the
/// inactive queue. The fresh mount is not a duplicate, and finalizing the
/// old element at the frame's end leaves the key with the new one.
#[test]
fn a_key_kept_across_a_change_of_view_type_names_the_new_element() {
    let (tree, owner) = fresh_tree();
    let parent = tree
        .borrow_mut()
        .mount_root(&Spacer.boxed(), &mut owner.borrow_mut().element_owner_mut());
    let _registry = flui_view::testing::activate_global_key_registry(&tree, &owner);

    let key = GlobalKey::<KeyedCounterState>::new();
    let old_id = tree.borrow_mut().insert(
        &KeyedCounter {
            key: key.clone(),
            initial: 1,
        }
        .boxed(),
        parent,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    tree.borrow_mut()
        .remove(old_id, &mut owner.borrow_mut().element_owner_mut());

    let new_id = tree.borrow_mut().insert(
        &OtherKeyedCounter { key: key.clone() }.boxed(),
        parent,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    assert_ne!(new_id, old_id, "a change of view type mounts a new element");
    assert_eq!(key.current_element(), KeyLookup::Mounted(new_id));

    owner.borrow_mut().finalize_tree(&mut tree.borrow_mut());

    assert!(
        tree.borrow().get(old_id).is_none(),
        "the replaced element is disposed at the frame's end"
    );
    assert_eq!(
        key.current_element(),
        KeyLookup::Mounted(new_id),
        "finalizing the replaced element leaves the key with its replacement"
    );
    assert!(
        owner.borrow_mut().take_global_key_diagnostics().is_empty(),
        "a replacement is no duplicate"
    );
}

/// A parent whose one child keeps its `GlobalKey` while the child's view
/// type follows `other`.
#[derive(Clone)]
struct TypeSwapper {
    key: GlobalKey<KeyedCounterState>,
    other: Rc<std::cell::Cell<bool>>,
}

impl View for TypeSwapper {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for TypeSwapper {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.other.get() {
            OtherKeyedCounter {
                key: self.key.clone(),
            }
            .boxed()
        } else {
            KeyedCounter {
                key: self.key.clone(),
                initial: 1,
            }
            .boxed()
        }
    }
}

/// A parent rebuilds and the child under a kept `GlobalKey` changes concrete
/// type. The reconcile mounts the replacement while the old child is still
/// active, then removes the old one: the mount is no duplicate (no debug
/// panic, no frame-boundary report) and the key names the replacement after
/// the frame.
#[test]
fn a_parent_that_changes_the_type_of_its_keyed_child_moves_the_key() {
    let (tree, owner) = fresh_tree();
    let _registry = flui_view::testing::activate_global_key_registry(&tree, &owner);
    let key = GlobalKey::<KeyedCounterState>::new();
    let other = Rc::new(std::cell::Cell::new(false));
    let root = tree.borrow_mut().mount_root(
        &TypeSwapper {
            key: key.clone(),
            other: other.clone(),
        }
        .boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    owner
        .borrow_mut()
        .schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    let KeyLookup::Mounted(old_id) = key.current_element() else {
        panic!("the keyed child is mounted after the first build");
    };

    other.set(true);
    tree.borrow_mut().mark_needs_build(root);
    owner
        .borrow_mut()
        .schedule_build_for(root, 0, flui_view::RebuildReason::StateChange);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    owner.borrow_mut().finalize_tree(&mut tree.borrow_mut());

    let KeyLookup::Mounted(new_id) = key.current_element() else {
        panic!("the key names the replacement after the frame");
    };
    assert_ne!(new_id, old_id, "a change of view type mounts a new element");
    assert!(
        tree.borrow().get(old_id).is_none(),
        "the old child is disposed"
    );
    assert_eq!(
        tree.borrow()
            .get(new_id)
            .map(flui_view::__runtime::ElementNode::parent),
        Some(Some(root)),
        "the replacement is the parent's child"
    );
    assert!(
        owner.borrow_mut().take_global_key_diagnostics().is_empty(),
        "a replacement is no duplicate"
    );
}

/// Two live children of different view types that declare one `GlobalKey`
/// are a duplicate even though neither mount panics (a holder of another
/// type may be a replacement on its way out): the frame boundary reports it.
#[cfg(debug_assertions)]
#[test]
fn two_live_holders_of_different_types_are_reported_at_the_frame_boundary() {
    let (tree, owner) = fresh_tree();
    let _registry = flui_view::testing::activate_global_key_registry(&tree, &owner);
    let key = GlobalKey::<KeyedCounterState>::new();
    let root = tree.borrow_mut().mount_root_with_pipeline_owner(
        &DuplicateHost {
            children: vec![
                KeyedCounter {
                    key: key.clone(),
                    initial: 1,
                }
                .boxed(),
                OtherKeyedCounter { key: key.clone() }.boxed(),
            ],
        }
        .boxed(),
        Some(PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ))),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    owner
        .borrow_mut()
        .schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    owner.borrow_mut().finalize_tree(&mut tree.borrow_mut());

    let reports = owner.borrow_mut().take_global_key_diagnostics();
    assert_eq!(reports.len(), 1, "one key, two live holders: {reports:?}");
    assert_eq!(reports[0].key_hash, key.id());
}

/// A key belongs to the last element that claimed it. As claimants leave, it goes back to the
/// latest of the others, never to one that has left, and to nobody after the last of them.
#[test]
fn a_key_goes_back_to_a_claimant_that_has_not_left() {
    /// An element that leaves, and who holds the key after it.
    type Leaves = (usize, Option<usize>);
    // The elements in the order they claim the key, and in the order they leave.
    let cases: [(&[usize], &[Leaves]); 5] = [
        (&[1, 2, 3], &[(3, Some(2)), (2, Some(1)), (1, None)]),
        (&[1, 2, 3], &[(2, Some(3)), (3, Some(1)), (1, None)]),
        (&[1, 2], &[(1, Some(2)), (2, None)]),
        (&[1, 1], &[(1, None)]),
        (&[1, 2, 1], &[(1, Some(2)), (2, None)]),
    ];
    for (claimants, leaving) in cases {
        let mut owner = BuildOwner::new();
        let key = GlobalKey::<KeyedCounterState>::new();
        for &element in claimants {
            owner
                .element_owner_mut()
                .register_global_key(&key, ElementId::new(element));
        }
        for &(element, holder) in leaving {
            owner
                .element_owner_mut()
                .unregister_global_key(&key, ElementId::new(element));
            assert_eq!(
                owner.element_for_global_key(&key),
                holder.map(ElementId::new),
                "{claimants:?}, after {element} left"
            );
        }
    }
}

/// The replacement of another view type mounts under another parent before
/// the old holder's parent rebuilds and lets it go: the mount is no
/// duplicate whichever parent rebuilds first, and the key stays with the
/// replacement once the old holder is removed.
#[test]
fn a_replacement_of_another_type_under_another_parent_takes_the_key() {
    let (tree, owner) = fresh_tree();
    let root = tree
        .borrow_mut()
        .mount_root(&Spacer.boxed(), &mut owner.borrow_mut().element_owner_mut());
    let _registry = flui_view::testing::activate_global_key_registry(&tree, &owner);
    let other_parent = tree.borrow_mut().insert(
        &Spacer.boxed(),
        root,
        1,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    let key = GlobalKey::<KeyedCounterState>::new();
    let old_id = tree.borrow_mut().insert(
        &KeyedCounter {
            key: key.clone(),
            initial: 1,
        }
        .boxed(),
        root,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    let new_id = tree.borrow_mut().insert(
        &OtherKeyedCounter { key: key.clone() }.boxed(),
        other_parent,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    assert_eq!(key.current_element(), KeyLookup::Mounted(new_id));

    tree.borrow_mut()
        .remove(old_id, &mut owner.borrow_mut().element_owner_mut());
    owner.borrow_mut().finalize_tree(&mut tree.borrow_mut());

    assert!(
        tree.borrow().get(old_id).is_none(),
        "the old holder is disposed"
    );
    assert_eq!(
        key.current_element(),
        KeyLookup::Mounted(new_id),
        "the key stays with the replacement"
    );
}

/// A row with a key of its parent's.
#[derive(Clone)]
struct Labeled {
    label: ValueKey<u32>,
}

impl StatelessView for Labeled {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default().boxed()
    }
}

impl View for Labeled {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.label)
    }
}

/// A child that another parent took earlier in the frame leaves an empty slot. The children after
/// it are found by their keys all the same.
#[test]
fn the_children_beside_one_that_moved_away_keep_their_elements() {
    let labeled = |label: u32| {
        Labeled {
            label: ValueKey::new(label),
        }
        .boxed()
    };
    let key = GlobalKey::new();
    let moves = || {
        Keyed {
            key: key.clone(),
            log: BuildLog::default(),
        }
        .boxed()
    };
    let row = |children: Vec<BoxedView>| Row { children }.boxed();
    let mut trees = Trees::new();
    // The parent that gives the child up stands one level deeper, so it is built last.
    trees.declare(vec![
        row(vec![]),
        row(vec![row(vec![moves(), labeled(1), labeled(2)])]),
    ]);
    trees.build();
    let giver = trees.children(trees.children(trees.root)[1])[0];
    let before = trees.children(giver);

    trees.declare(vec![
        row(vec![moves()]),
        row(vec![row(vec![labeled(2), labeled(1)])]),
    ]);
    trees.build();

    assert_eq!(trees.children(trees.children(trees.root)[0]), [before[0]]);
    assert_eq!(trees.children(giver), [before[2], before[1]]);
    trees.assert_render_children_follow_slots(giver);
}
