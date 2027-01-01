//! Production-path keyed reconciliation locks.
//!
//! These tests exercise the public `ElementTree` + `BuildOwner::build_scope`
//! path, not a direct call to `tree::id_reconcile::reconcile_children_by_id`.
//! The production chain is:
//!
//! `mount_root/update` → `BuildOwner::build_scope` → `ElementBase::build_into_views`
//! → `tree::id_reconcile::reconcile_children_by_id`.
//!
//! # What this test locks
//!
//! - `set_self_id` is still stamped before mount, so the mounted element can
//!   later rebuild through the production path without losing its own
//!   `ElementId`.
//! - A real variable-arity render view can reorder keyed children through
//!   `build_scope`; element ids follow keys, no remount occurs, and the
//!   `flui.tree.reconcile` trace stream reports the real parent id.

#![cfg(feature = "testing")]
#![expect(
    clippy::unwrap_used,
    reason = "a panic is the failure report in a test scenario"
)]

use std::{any::TypeId, cell::Cell, rc::Rc};

use flui_foundation::{ElementId, ValueKey, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::{
    BoxedView, ErrorView, GlobalKey, ObjectKey, ReconcileEventKind, RenderView, View, ViewExt,
};
use serial_test::serial;

use crate::dense_reconcile_containment::DensePanicsOnCreate;
use crate::dense_update_containment::DenseDidUpdateView;
use crate::reconcile_capture::capture;

#[derive(Clone)]
struct KeyedLeafBox<K = ValueKey<u32>> {
    key: K,
}

impl KeyedLeafBox {
    fn new(tag: u32) -> Self {
        Self {
            key: ValueKey::new(tag),
        }
    }
}

impl<K: ViewKey + Clone + 'static> RenderView for KeyedLeafBox<K> {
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
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl<K: ViewKey + Clone + 'static> View for KeyedLeafBox<K> {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// A GlobalKey-keyed box carrying a subtree, so a move relocates more than
/// one render node.
#[derive(Clone)]
struct GlobalBox {
    key: GlobalKey<()>,
    children: Vec<BoxedView>,
}

impl GlobalBox {
    fn new(key: GlobalKey<()>, children: Vec<BoxedView>) -> Self {
        Self { key, children }
    }
}

impl RenderView for GlobalBox {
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

impl View for GlobalBox {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

#[derive(Clone)]
struct MultiBox {
    key: Option<ValueKey<u32>>,
    children: Vec<flui_view::BoxedView>,
}

impl MultiBox {
    fn host(tag: u32, children: Vec<flui_view::BoxedView>) -> Self {
        Self {
            key: Some(ValueKey::new(tag)),
            children,
        }
    }
}

impl RenderView for MultiBox {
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

impl View for MultiBox {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        self.key.as_ref().map(|key| key as &dyn ViewKey)
    }
}

fn direct_children_in_slot_order(tree: &ElementTree, parent: ElementId) -> Vec<ElementId> {
    let mut children: Vec<_> = tree
        .iter_nodes()
        .filter(|(_, node)| node.parent() == Some(parent))
        .map(|(id, node)| (node.slot(), id))
        .collect();
    children.sort_by_key(|(slot, _)| *slot);
    children.into_iter().map(|(_, id)| id).collect()
}

#[serial]
pub(crate) fn active_global_key_move_through_build_scope_updates_render_parent_links() {
    let pipeline_owner = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();

    let global = GlobalKey::<()>::new();
    let root_v1 = MultiBox::host(
        0,
        vec![
            MultiBox::host(
                1,
                vec![
                    GlobalBox::new(global.clone(), vec![MultiBox::host(9, Vec::new()).boxed()])
                        .boxed(),
                ],
            )
            .boxed(),
            MultiBox::host(2, vec![MultiBox::host(3, Vec::new()).boxed()]).boxed(),
        ],
    );
    let root_id = tree.mount_root_with_pipeline_owner(
        &root_v1.boxed(),
        Some(pipeline_owner.clone()),
        &mut owner.element_owner_mut(),
    );

    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    let parents = direct_children_in_slot_order(&tree, root_id);
    assert_eq!(parents.len(), 2);
    let (parent_a, parent_b) = (parents[0], parents[1]);
    let moved_before = direct_children_in_slot_order(&tree, parent_a);
    assert_eq!(moved_before.len(), 1);
    let moved_id = moved_before[0];
    let destination = direct_children_in_slot_order(&tree, parent_b)[0];
    let render_of = |id: ElementId| {
        tree.get(id)
            .and_then(|node| node.element().render_id())
            .expect("every element here has a render object")
    };

    let parent_a_render = render_of(parent_a);
    let parent_b_render = render_of(parent_b);
    let destination_render = render_of(destination);
    let moved_render = render_of(moved_id);
    let moved_child_render = render_of(direct_children_in_slot_order(&tree, moved_id)[0]);
    let root_render = render_of(root_id);

    pipeline_owner.with(|pipeline| {
        let render_tree = pipeline.render_tree();
        assert_eq!(
            render_tree.get(parent_a_render).unwrap().children(),
            &[moved_render],
            "precondition: parent A owns the moved render child before reparent",
        );
        assert_eq!(
            [moved_render, moved_child_render].map(|id| render_tree.depth(id)),
            [Some(2), Some(3)],
            "precondition: the moved subtree starts one level shallower than its destination",
        );
    });

    pipeline_owner.with_mut(|pipeline| {
        pipeline.set_semantics_enabled(true);
        pipeline.clear_all_dirty_nodes();
        for render_id in [
            root_render,
            parent_a_render,
            parent_b_render,
            destination_render,
            moved_render,
            moved_child_render,
        ] {
            assert!(
                pipeline.render_tree().contains(render_id),
                "mounted render ID must resolve before the move"
            );
            flui_rendering::testing::raw_tree::clear_dirty_flags(pipeline, render_id);
        }
    });

    let parent_b_v2 = MultiBox::host(
        2,
        vec![
            MultiBox::host(
                3,
                vec![GlobalBox::new(global, vec![MultiBox::host(9, Vec::new()).boxed()]).boxed()],
            )
            .boxed(),
        ],
    );
    tree.update(parent_b, &parent_b_v2, &mut owner.element_owner_mut());
    owner.schedule_build_for(
        parent_b,
        tree.get(parent_b).unwrap().depth(),
        flui_view::RebuildReason::ParentUpdate,
    );

    let events = capture(|| {
        owner.build_scope(&mut tree);
    });

    assert!(
        direct_children_in_slot_order(&tree, parent_a).is_empty(),
        "old parent must forget the moved active GlobalKey child",
    );
    assert_eq!(
        direct_children_in_slot_order(&tree, destination),
        vec![moved_id],
        "new parent must own the moved GlobalKey child",
    );

    let reparent_events: Vec<_> = events
        .iter()
        .filter(|event| event.kind == ReconcileEventKind::Reparent)
        .collect();
    assert_eq!(
        reparent_events.len(),
        1,
        "exactly one active Reparent event expected; got {events:?}",
    );
    assert_eq!(reparent_events[0].parent, destination.name().as_u64());
    assert_eq!(
        reparent_events[0].from_parent,
        Some(parent_a.name().as_u64())
    );

    pipeline_owner.with(|pipeline| {
        let render_tree = pipeline.render_tree();
        assert!(
            !render_tree
                .get(parent_a_render)
                .unwrap()
                .children()
                .contains(&moved_render),
            "old render parent must no longer list the moved render child",
        );
        assert_eq!(
            render_tree.get(destination_render).unwrap().children(),
            &[moved_render],
            "new render parent must list the moved render child",
        );
        assert_eq!(
            render_tree.parent(moved_render),
            Some(destination_render),
            "moved render child parent pointer must follow the element reparent",
        );
        assert_eq!(
            [moved_render, moved_child_render].map(|id| render_tree.depth(id)),
            [Some(3), Some(4)],
            "the moved render subtree takes the depth of its new position",
        );

        assert!(render_tree.get(parent_a_render).unwrap().needs_layout());
        assert!(render_tree.get(destination_render).unwrap().needs_layout());
        assert_eq!(
            pipeline.queued_for_layout(),
            vec![root_render],
            "both changed parents propagate layout to their shared relayout boundary",
        );
        let semantics_ids = pipeline.queued_for_semantics();
        assert_eq!(semantics_ids.len(), 3, "{semantics_ids:?}");
        assert!(semantics_ids.contains(&parent_a_render));
        assert!(semantics_ids.contains(&destination_render));
        assert!(semantics_ids.contains(&moved_render));
        assert_eq!(
            pipeline.queued_for_paint(),
            vec![root_render],
            "a fresh attachment interval canonically repaints through its boundary",
        );
    });
}

const FAILED_SLOT: usize = 7;
const DESTINATION_CHILD_COUNT: usize = 10;

fn dense_stream_children(failed: BoxedView) -> Vec<BoxedView> {
    (0..DESTINATION_CHILD_COUNT)
        .map(|slot| {
            if slot == FAILED_SLOT {
                failed.clone()
            } else {
                KeyedLeafBox::new(slot as u32).boxed()
            }
        })
        .collect()
}

fn expected_destination_mounts() -> Vec<(ReconcileEventKind, u64, String)> {
    (0..DESTINATION_CHILD_COUNT)
        .map(|slot| {
            let view_type_id = if slot == FAILED_SLOT {
                TypeId::of::<ErrorView>()
            } else {
                TypeId::of::<KeyedLeafBox>()
            };
            (
                ReconcileEventKind::Mount,
                slot as u64,
                format!("{view_type_id:?}"),
            )
        })
        .collect()
}

#[serial]
pub(crate) fn a_failed_first_build_emits_the_child_and_then_its_substitute() {
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let root = MultiBox::host(
        0,
        dense_stream_children(DensePanicsOnCreate::ordinary().boxed()),
    );
    let root_id = tree.mount_root_with_pipeline_owner(
        &root.boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::InitialMount);

    let events = capture(|| owner.build_scope(&mut tree));

    // The child mounts, fails as its first build creates the render object, and
    // the error view mounts in its slot before the next sibling does.
    let mut expected = expected_destination_mounts();
    expected.insert(
        FAILED_SLOT,
        (
            ReconcileEventKind::Mount,
            FAILED_SLOT as u64,
            format!("{:?}", TypeId::of::<DensePanicsOnCreate>()),
        ),
    );
    let emitted: Vec<_> = events
        .iter()
        .filter(|event| event.parent == root_id.name().as_u64())
        .map(|event| (event.kind, event.slot, event.view_type_id.clone()))
        .collect();
    assert_eq!(emitted, expected);
}

pub(crate) fn object_keys_follow_retained_allocations_through_reorder() {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let first = Rc::new(42);
    let second = Rc::new(42);
    let first_key = ObjectKey::new(&first);
    let second_key = ObjectKey::new(&second);
    let retained = Rc::downgrade(&first);
    drop(first);
    let root = MultiBox::host(
        0,
        vec![
            KeyedLeafBox {
                key: first_key.clone(),
            }
            .boxed(),
            KeyedLeafBox {
                key: second_key.clone(),
            }
            .boxed(),
        ],
    );
    let root_id = tree.mount_root_with_pipeline_owner(
        &root.boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let before = direct_children_in_slot_order(&tree, root_id);
    assert_eq!(before.len(), 2);
    let next = MultiBox::host(
        0,
        vec![
            KeyedLeafBox { key: second_key }.boxed(),
            KeyedLeafBox { key: first_key }.boxed(),
        ],
    );
    tree.update(root_id, &next, &mut owner.element_owner_mut());
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::ParentUpdate);
    owner.build_scope(&mut tree);
    assert_eq!(
        direct_children_in_slot_order(&tree, root_id),
        vec![before[1], before[0]],
        "same-valued distinct allocations must move their own elements"
    );
    assert!(
        retained.upgrade().is_some(),
        "keys retain the source allocation"
    );
}

thread_local! {
    /// The calls of [`HashCounted`]'s `Hash` on this thread.
    static KEY_HASHES: Cell<usize> = const { Cell::new(0) };
}

/// A key value that counts each hash taken of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HashCounted(u32);

impl std::hash::Hash for HashCounted {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        KEY_HASHES.with(|count| count.set(count.get() + 1));
        self.0.hash(state);
    }
}

fn counted_rows(ids: impl IntoIterator<Item = u32>) -> MultiBox {
    MultiBox::host(
        0,
        ids.into_iter()
            .map(|id| {
                KeyedLeafBox {
                    key: ValueKey::new(HashCounted(id)),
                }
                .boxed()
            })
            .collect(),
    )
}

/// Filtering keyed children to their even half hashes each key once, to
/// index the old children and to look each new one up, and no more: no
/// subscriber listens for the reconcile's events, so none is built, and a
/// candidate is matched by `key_eq` alone. A mount hashes nothing.
#[serial]
pub(crate) fn a_keyed_filter_hashes_each_key_once_for_its_index() {
    // The binary installs a global subscriber for its captures: this case runs
    // under none, with the callsite cache made to ask the thread's dispatcher.
    flui_testing::log_capture::disarm_interest_cache();
    tracing::dispatcher::with_default(&tracing::Dispatch::none(), filter_hashing_each_key_once);
}

fn filter_hashing_each_key_once() {
    const ROWS: u32 = 10;
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    KEY_HASHES.with(|count| count.set(0));
    let root_id = tree.mount_root_with_pipeline_owner(
        &counted_rows(0..ROWS).boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let before = direct_children_in_slot_order(&tree, root_id);
    assert_eq!(before.len(), ROWS as usize);
    assert_eq!(KEY_HASHES.with(Cell::get), 0, "a mount hashes no key");

    tree.update(
        root_id,
        &counted_rows((0..ROWS).filter(|id| id % 2 == 0)),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::ParentUpdate);
    owner.build_scope(&mut tree);

    let kept: Vec<ElementId> = before.iter().copied().step_by(2).collect();
    assert_eq!(
        direct_children_in_slot_order(&tree, root_id),
        kept,
        "each even row keeps its element"
    );
    // Row 0 matches in place; the old rows 1 to 9 are indexed, and the new rows
    // 2, 4, 6 and 8 are looked up.
    assert_eq!(KEY_HASHES.with(Cell::get), 9 + 4);
}

/// What the `Unmount` events of a rebuild from `old` to `new` say of the
/// children it dropped: slot, key hash and view type. `armed` is set between
/// the two, for a child that panics when it is updated.
fn dropped_children(
    old: Vec<BoxedView>,
    armed: &Cell<bool>,
    new: Vec<BoxedView>,
) -> Vec<(u64, Option<u64>, String)> {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let root_id = tree.mount_root_with_pipeline_owner(
        &MultiBox::host(0, old).boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    armed.set(true);
    tree.update(
        root_id,
        &MultiBox::host(0, new),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::ParentUpdate);
    capture(|| owner.build_scope(&mut tree))
        .into_iter()
        .filter(|event| event.kind == ReconcileEventKind::Unmount)
        .filter(|event| event.parent == root_id.name().as_u64())
        .map(|event| (event.slot, event.child_key, event.view_type_id))
        .collect()
}

/// A subscriber is told each child a rebuild dropped by the slot, the key and
/// the type it had, which the tree no longer holds when the event goes out:
/// a child no view claims, and one whose update panicked on its way to
/// another slot.
#[serial]
pub(crate) fn a_dropped_child_is_named_by_what_it_was() {
    let named = |slot: u64, key: u32, view_type: TypeId| {
        let key = ValueKey::new(key).key_hash();
        (slot, Some(key), format!("{view_type:?}"))
    };
    let leaves = |keys: &[u32]| -> Vec<BoxedView> {
        keys.iter()
            .map(|&key| KeyedLeafBox::new(key).boxed())
            .collect()
    };
    let armed = Rc::new(Cell::new(false));

    let leaf = TypeId::of::<KeyedLeafBox>();
    assert_eq!(
        dropped_children(leaves(&[10, 11, 12, 13]), &armed, leaves(&[10, 12])),
        [named(1, 11, leaf), named(3, 13, leaf)],
        "the rows a filter hides"
    );

    armed.set(false);
    let failing = || DenseDidUpdateView::new(11, armed.clone()).boxed();
    let mut old = leaves(&[10]);
    old.push(failing());
    let mut new = leaves(&[10, 17]);
    new.push(failing());
    assert_eq!(
        dropped_children(old, &armed, new),
        [named(1, 11, TypeId::of::<DenseDidUpdateView>())],
        "the child an error view replaced"
    );
}
