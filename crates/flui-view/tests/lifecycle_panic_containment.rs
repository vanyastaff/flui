//! Pins the containment seams around `ViewState::dispose`,
//! `ViewState::deactivate`, `RenderView::did_unmount_render_object`, and
//! `AnimatedView::listenable()`: a panic in any of the first
//! three is caught per element instead of unwinding out of
//! `BuildOwner::build_scope` / `BuildOwner::finalize_tree`; the fourth is
//! closed by caching instead — see below.
//!
//! FLUI bounds the panic to the one element whose hook threw and lets the
//! rest of the frame continue: see `StatefulBehavior::{on_unmount,
//! on_deactivate, on_activate}` and `RenderBehavior::on_unmount`
//! (`crates/flui-view/src/element/behavior.rs`).
//!
//! `AnimatedView::listenable()` is different: it is the only handle to the
//! listenable an `AnimatedBehavior` subscribed to, so a `catch_unwind`
//! around a *second* call to it at unmount cannot make removal safe — if
//! that call panicked, there would be nothing left to remove the listener
//! from. `AnimatedBehavior` closes this one by caching the `Arc` it
//! subscribed to and removing through the cache, so `listenable()` is never
//! called again on the removal path at all.
//!
//! Also pins the state gate: `dispose` runs only for a state whose
//! `init_state` actually completed. Mount and build are split, so an element
//! can be mounted and removed again before its first `build_scope` drain ever
//! reaches it; such an element has no state, since `create_state` runs at the
//! first build, so there is nothing to dispose.

use std::{any::TypeId, cell::Cell, rc::Rc};

use flui_foundation::{ElementId, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementNode, ElementTree, LifecycleHook, RecoveredAt};
use flui_view::{
    BoxedView, BuildContext, BuildContextExt, ErrorView, GlobalKey, InheritedView, IntoView,
    LifecycleContext, RebuildReason, RenderView, StatefulView, StatelessView, View, ViewExt,
    ViewState,
};

// ============================================================================
// Fixtures
// ============================================================================

/// A true tree leaf: renders directly, with no further `build()` in the
/// chain.
#[derive(Clone)]
struct PlainLeaf;

impl RenderView for PlainLeaf {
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

impl View for PlainLeaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

#[derive(Clone)]
struct KeyedPlainLeaf {
    key: GlobalKey<()>,
}

impl RenderView for KeyedPlainLeaf {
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

impl View for KeyedPlainLeaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// A panic payload whose own `Drop` panics.
struct DropPanics;

impl Drop for DropPanics {
    fn drop(&mut self) {
        panic!("induced payload drop panic (lifecycle containment test)");
    }
}

#[derive(Clone, StatefulView)]
struct InitStatePanicChild {
    #[view(key)]
    key: GlobalKey<InitStatePanicChildState>,
    failed_id: Rc<Cell<Option<ElementId>>>,
    init_calls: Rc<Cell<u32>>,
    dispose_calls: Rc<Cell<u32>>,
    /// Panic with a payload whose own `Drop` panics.
    payload_drop_panics: bool,
}

struct InitStatePanicChildState {
    failed_id: Rc<Cell<Option<ElementId>>>,
    init_calls: Rc<Cell<u32>>,
    dispose_calls: Rc<Cell<u32>>,
    payload_drop_panics: bool,
}

impl StatefulView for InitStatePanicChild {
    type State = InitStatePanicChildState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        InitStatePanicChildState {
            failed_id: self.failed_id.clone(),
            init_calls: self.init_calls.clone(),
            dispose_calls: self.dispose_calls.clone(),
            payload_drop_panics: self.payload_drop_panics,
        }
    }
}

impl ViewState<InitStatePanicChild> for InitStatePanicChildState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.failed_id.set(Some(ctx.element_id()));
        self.init_calls.set(self.init_calls.get() + 1);
        if self.payload_drop_panics {
            std::panic::panic_any(DropPanics);
        }
        panic!("induced child init_state panic");
    }

    fn build(&self, _view: &InitStatePanicChild, _ctx: &dyn BuildContext) -> impl IntoView {
        PlainLeaf
    }

    fn dispose(&mut self) {
        self.dispose_calls.set(self.dispose_calls.get() + 1);
    }
}

/// A `render_variable` parent hosting a variable-length, unkeyed child
/// list. The id-reconciler matches unkeyed children purely positionally
/// (a top/bottom two-pointer scan; see `tree::id_reconcile`'s module doc),
/// so dropping the MIDDLE child on rebuild removes exactly that child and
/// keeps the two around it at their original slab ids.
#[derive(Clone)]
struct Row {
    children: Vec<BoxedView>,
}

impl RenderView for Row {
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

impl View for Row {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A Stateful view whose `dispose` panics exactly once, then behaves. The
/// `armed` flag flips to `false` the first time it fires, so a stray
/// second dispose call — there should never be one; that is exactly what
/// these tests pin — records a count instead of aborting the test process
/// on a double panic.
#[derive(Clone, StatefulView)]
struct DisposeCounter {
    #[view(key)]
    key: Option<GlobalKey<DisposeCounterState>>,
    armed: Rc<Cell<bool>>,
    disposed: Rc<Cell<u32>>,
    init_state_calls: Rc<Cell<u32>>,
}

struct DisposeCounterState {
    armed: Rc<Cell<bool>>,
    disposed: Rc<Cell<u32>>,
    init_state_calls: Rc<Cell<u32>>,
}

impl StatefulView for DisposeCounter {
    type State = DisposeCounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        DisposeCounterState {
            armed: self.armed.clone(),
            disposed: self.disposed.clone(),
            init_state_calls: self.init_state_calls.clone(),
        }
    }
}

impl ViewState<DisposeCounter> for DisposeCounterState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.init_state_calls.set(self.init_state_calls.get() + 1);
    }

    fn build(&self, _view: &DisposeCounter, _ctx: &dyn BuildContext) -> impl IntoView {
        PlainLeaf.boxed()
    }

    fn dispose(&mut self) {
        self.disposed.set(self.disposed.get() + 1);
        if self.armed.get() {
            self.armed.set(false);
            panic!("induced dispose panic (lifecycle containment test)");
        }
    }
}

/// Build a fresh `DisposeCounter` plus the two counters the test reads
/// back — `armed` controls whether its one dispose call panics.
fn new_counter(
    key: Option<GlobalKey<DisposeCounterState>>,
    armed: bool,
) -> (DisposeCounter, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let disposed = Rc::new(Cell::new(0));
    let init_state_calls = Rc::new(Cell::new(0));
    let view = DisposeCounter {
        key,
        armed: Rc::new(Cell::new(armed)),
        disposed: disposed.clone(),
        init_state_calls: init_state_calls.clone(),
    };
    (view, disposed, init_state_calls)
}

/// `parent`'s direct children, in `child_ids` slot order.
fn direct_children_in_slot_order(tree: &ElementTree, parent: ElementId) -> Vec<ElementId> {
    let mut children: Vec<_> = tree
        .iter_nodes()
        .filter(|(_, node)| node.parent() == Some(parent))
        .map(|(id, node)| (node.slot(), id))
        .collect();
    children.sort_by_key(|(slot, _)| *slot);
    children.into_iter().map(|(_, id)| id).collect()
}

pub(crate) fn child_init_state_panic_is_replaced_in_place_and_the_build_scope_continues() {
    let left_key = GlobalKey::<()>::new();
    let failed_key = GlobalKey::<InitStatePanicChildState>::new();
    let right_key = GlobalKey::<()>::new();
    let failed_id = Rc::new(Cell::new(None));
    let init_calls = Rc::new(Cell::new(0));
    let dispose_calls = Rc::new(Cell::new(0));
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let parent = tree.mount_root_with_pipeline_owner(
        &Row {
            children: vec![
                KeyedPlainLeaf {
                    key: left_key.clone(),
                }
                .boxed(),
                InitStatePanicChild {
                    key: failed_key.clone(),
                    failed_id: failed_id.clone(),
                    init_calls: init_calls.clone(),
                    dispose_calls: dispose_calls.clone(),
                    payload_drop_panics: false,
                }
                .boxed(),
                KeyedPlainLeaf {
                    key: right_key.clone(),
                }
                .boxed(),
            ],
        }
        .boxed(),
        Some(pipeline.clone()),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(parent, 0, RebuildReason::InitialMount);

    let ((), captured_log) = flui_testing::log_capture::capture(|| owner.build_scope(&mut tree));

    let failed = failed_id.get().expect("init_state records its element id");
    let left = owner
        .element_for_global_key(&left_key)
        .expect("left sibling stays mounted");
    let right = owner
        .element_for_global_key(&right_key)
        .expect("right sibling stays mounted");
    let children = tree
        .get(parent)
        .expect("parent stays live")
        .child_ids()
        .to_vec();
    assert_eq!((children[0], children[2]), (left, right));
    let replacement = children[1];
    assert_eq!(
        tree.get(replacement)
            .expect("replacement stays live")
            .element()
            .view_type_id(),
        TypeId::of::<ErrorView>(),
    );
    assert!(tree.get(failed).is_none());
    assert_eq!(owner.element_for_global_key(&failed_key), None);
    assert_eq!((init_calls.get(), dispose_calls.get()), (1, 0));
    let parent_render = tree
        .get(parent)
        .expect("parent stays live")
        .element()
        .render_id()
        .expect("row owns a render object");
    pipeline.with(|pipeline| {
        assert_eq!(
            pipeline
                .render_tree()
                .get(parent_render)
                .expect("parent render object stays live")
                .children()
                .len(),
            3,
        );
    });
    let recovered = owner.take_recovered_panics();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].hook, LifecycleHook::InitState);
    assert_eq!(
        recovered[0].view_type_id,
        TypeId::of::<InitStatePanicChild>()
    );
    assert!(matches!(
        recovered[0].at,
        RecoveredAt::Element {
            element,
            parent: None,
            ..
        } if element == failed
    ));
    assert!(owner.take_recovered_panics().is_empty());
    assert_eq!(
        captured_log.count_containing("recovery transaction pending"),
        1
    );
    assert_eq!(
        captured_log.count_containing("lifecycle hook panicked; contained"),
        0,
        "committing a staged init_state record must not log twice: {captured_log}"
    );
    assert_eq!(owner.dirty_count(), 0);
    assert_eq!(owner.pending_rebuild_reasons(replacement), None);
    owner.build_scope(&mut tree);
    assert_eq!(
        tree.get(parent).expect("parent stays live").child_ids(),
        children
    );
}

/// A child's `init_state` that panics with a payload whose own `Drop` panics
/// is still replaced in place: the payload is destroyed under containment
/// and the build scope returns.
pub(crate) fn a_child_init_state_panic_payload_is_destroyed_under_containment() {
    let failed_id = Rc::new(Cell::new(None));
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let parent = tree.mount_root_with_pipeline_owner(
        &Row {
            children: vec![
                InitStatePanicChild {
                    key: GlobalKey::new(),
                    failed_id: failed_id.clone(),
                    init_calls: Rc::new(Cell::new(0)),
                    dispose_calls: Rc::new(Cell::new(0)),
                    payload_drop_panics: true,
                }
                .boxed(),
            ],
        }
        .boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(parent, 0, RebuildReason::InitialMount);

    owner.build_scope(&mut tree);

    let failed = failed_id.get().expect("init_state records its element id");
    assert!(tree.get(failed).is_none());
    let children = tree
        .get(parent)
        .expect("parent stays live")
        .child_ids()
        .to_vec();
    assert_eq!(
        tree.get(children[0])
            .expect("replacement stays live")
            .element()
            .view_type_id(),
        TypeId::of::<ErrorView>(),
    );
    let recovered = owner.take_recovered_panics();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].hook, LifecycleHook::InitState);
}
// Inline removal: an unkeyed dispose panic is contained during the
// id-reconcile that drops the child, and the freed slot never re-disposes.
// ============================================================================

pub(crate) fn a_dispose_panic_during_finalize_is_contained_and_the_slot_is_freed() {
    let (counter, disposed, _init_state_calls) = new_counter(None, true);

    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();

    let row_v1 = Row {
        children: vec![PlainLeaf.boxed(), counter.boxed(), PlainLeaf.boxed()],
    };
    let parent_id = tree.mount_root(&row_v1.boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(parent_id, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    let before = direct_children_in_slot_order(&tree, parent_id);
    assert_eq!(before.len(), 3, "row mounts all three children");
    let mid = before[1];

    // Rebuild WITHOUT the middle child — the armed dispose panic fires
    // during the reconcile's inline removal. Containment means
    // `build_scope` must RETURN, not unwind (asserted implicitly: this
    // test function keeps running past the call below).
    let row_v2 = Row {
        children: vec![PlainLeaf.boxed(), PlainLeaf.boxed()],
    };
    tree.update(parent_id, &row_v2, &mut owner.element_owner_mut());
    owner.schedule_build_for(parent_id, 0, RebuildReason::ParentUpdate);
    owner.build_scope(&mut tree);

    assert!(
        tree.get(mid).is_none(),
        "the panicking child's slab slot is freed inline during the reconcile that dropped it"
    );
    let after = direct_children_in_slot_order(&tree, parent_id);
    assert_eq!(
        after.len(),
        2,
        "the parent's surviving child list drops the removed middle child, got {after:?}"
    );

    assert_eq!(
        disposed.get(),
        1,
        "dispose ran exactly once despite panicking"
    );

    let mut recovered = owner.take_recovered_panics();
    assert_eq!(
        recovered.len(),
        1,
        "exactly one contained panic must be recorded, got {recovered:?}"
    );
    let panic = recovered.remove(0);
    assert_eq!(panic.hook, LifecycleHook::Dispose);
    assert!(
        matches!(
            panic.at,
            RecoveredAt::Element {
                element,
                parent: None,
                ..
            } if element == mid
        ),
        "the recorded element is the panicking child; the unmount-side seam does not see the \
         parent: {:?}",
        panic.at
    );
    assert_eq!(panic.view_type_id, TypeId::of::<DisposeCounter>());
    assert!(
        !panic.internal_invariant,
        "an ordinary panic message is not a BUG: internal invariant"
    );

    // A freed slab slot is never disposed a second time — dropping the
    // tree/owner must not touch it again.
    drop(tree);
    drop(owner);
    assert_eq!(
        disposed.get(),
        1,
        "dropping the tree/owner must not re-dispose a freed slot"
    );
}

// ============================================================================
// The finalize path: a GlobalKey'd element's dispose panic is contained
// inside `BuildOwner::finalize_tree`, and the key registry is still
// cleared.
// ============================================================================

pub(crate) fn a_dispose_panic_on_a_global_keyed_element_still_clears_the_registry() {
    let key = GlobalKey::<DisposeCounterState>::new();
    let (counter, disposed, init_state_calls) = new_counter(Some(key.clone()), true);

    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root_id = tree.mount_root(&counter.boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(root_id, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    assert_eq!(
        init_state_calls.get(),
        1,
        "init_state ran once at the first build"
    );
    assert_eq!(
        owner.element_for_global_key(&key),
        Some(root_id),
        "the key resolves to the mounted element before removal"
    );

    // Soft-remove: a GlobalKey'd top node parks into the inactive queue
    // instead of finalizing immediately (`ElementTree::remove`), keeping
    // a same-frame retake window open.
    tree.remove(root_id, &mut owner.element_owner_mut());
    assert!(
        tree.get(root_id).is_some(),
        "soft removal keeps the slab slot alive for a same-frame retake"
    );

    // End-of-frame finalize drains the inactive queue: dispose runs,
    // panics, and is contained — `finalize_tree` must RETURN (asserted
    // implicitly: this test function keeps running past the call below).
    owner.finalize_tree(&mut tree);

    assert!(
        tree.get(root_id).is_none(),
        "finalize_tree frees the slab slot"
    );
    assert_eq!(
        owner.element_for_global_key(&key),
        None,
        "finalize_tree unregisters the GlobalKey even though dispose panicked"
    );
    assert_eq!(disposed.get(), 1);

    let mut recovered = owner.take_recovered_panics();
    assert_eq!(recovered.len(), 1, "got {recovered:?}");
    let panic = recovered.remove(0);
    assert_eq!(panic.hook, LifecycleHook::Dispose);
    assert!(
        matches!(
            panic.at,
            RecoveredAt::Element {
                element,
                parent: None,
                ..
            } if element == root_id
        ),
        "the unmount-side seam does not see the parent: {:?}",
        panic.at
    );
    assert_eq!(panic.view_type_id, TypeId::of::<DisposeCounter>());
    assert!(!panic.internal_invariant);

    drop(tree);
    drop(owner);
    assert_eq!(
        disposed.get(),
        1,
        "no re-dispose of a freed slot after the tree/owner drop"
    );
}

// ============================================================================
// The state gate: an element removed before its first `build_scope`
// drain never had `init_state` run, so `dispose` must not run for it
// either.
// ============================================================================

// ============================================================================
// Deactivate panic containment: a panic inside `ViewState::deactivate` is
// caught inside `StatefulBehavior::on_deactivate` instead of unwinding out
// of the reconcile that dropped the element, and `ElementCore::deactivate`
// (the lifecycle flip to `Inactive`) still runs right after.
// ============================================================================

/// A minimal `InheritedView` provider: descendants read `value` through
/// `BuildContextExt::depend_on` and are recorded as dependents.
#[derive(Clone)]
struct CountProvider {
    value: u32,
    child: BoxedView,
}

impl InheritedView for CountProvider {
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

impl View for CountProvider {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::inherited(self)
    }
}

/// A `GlobalKey`'d Stateful view whose `deactivate` panics exactly once
/// (mirrors `DisposeCounter`'s one-shot `armed` shape), and whose `build`
/// depends on `CountProvider` so the list of its dependents is exercised
/// end to end by the panic.
#[derive(Clone, StatefulView)]
struct DeactivateCounter {
    #[view(key)]
    key: GlobalKey<DeactivateCounterState>,
    armed: Rc<Cell<bool>>,
    deactivated: Rc<Cell<u32>>,
    disposed: Rc<Cell<u32>>,
    built: Rc<Cell<u32>>,
    told: Rc<Cell<u32>>,
}

struct DeactivateCounterState {
    armed: Rc<Cell<bool>>,
    deactivated: Rc<Cell<u32>>,
    disposed: Rc<Cell<u32>>,
    built: Rc<Cell<u32>>,
    told: Rc<Cell<u32>>,
}

impl StatefulView for DeactivateCounter {
    type State = DeactivateCounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        DeactivateCounterState {
            armed: self.armed.clone(),
            deactivated: self.deactivated.clone(),
            disposed: self.disposed.clone(),
            built: self.built.clone(),
            told: self.told.clone(),
        }
    }
}

impl ViewState<DeactivateCounter> for DeactivateCounterState {
    fn build(&self, _view: &DeactivateCounter, ctx: &dyn BuildContext) -> impl IntoView {
        self.built.set(self.built.get() + 1);
        // Register as a dependent of `CountProvider` — the panic below must
        // not leave a stale entry among the provider's dependents once this
        // element is parked.
        let _ = ctx.depend_on::<CountProvider, ()>(|_| ());
        PlainLeaf.boxed()
    }

    fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {
        self.told.set(self.told.get() + 1);
    }

    fn deactivate(&mut self) {
        self.deactivated.set(self.deactivated.get() + 1);
        if self.armed.get() {
            self.armed.set(false);
            panic!("induced deactivate panic (lifecycle containment test)");
        }
    }

    fn dispose(&mut self) {
        self.disposed.set(self.disposed.get() + 1);
    }
}

/// A build-counting Stateless leaf — proof that `build_scope` keeps
/// servicing OTHER dirty elements after containing a panic elsewhere in the
/// same pass.
#[derive(Clone)]
struct BuildCountingLeaf {
    build_calls: Rc<Cell<u32>>,
}

impl StatelessView for BuildCountingLeaf {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.build_calls.set(self.build_calls.get() + 1);
        PlainLeaf.boxed()
    }
}

impl View for BuildCountingLeaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

pub(crate) fn a_deactivate_panic_is_contained_and_the_element_is_still_parked_inactive() {
    let key = GlobalKey::<DeactivateCounterState>::new();
    let armed = Rc::new(Cell::new(true));
    let deactivated = Rc::new(Cell::new(0u32));
    let disposed = Rc::new(Cell::new(0u32));
    let built = Rc::new(Cell::new(0u32));
    let told = Rc::new(Cell::new(0u32));
    let counter = DeactivateCounter {
        key: key.clone(),
        armed,
        deactivated: deactivated.clone(),
        disposed: disposed.clone(),
        built: built.clone(),
        told: told.clone(),
    };

    let sibling_build_calls = Rc::new(Cell::new(0u32));
    let sibling = BuildCountingLeaf {
        build_calls: sibling_build_calls.clone(),
    };

    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();

    let provider_v1 = CountProvider {
        value: 1,
        child: Row {
            children: vec![counter.clone().boxed(), sibling.clone().boxed()],
        }
        .boxed(),
    };
    let provider_id = tree.mount_root(&provider_v1.boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(provider_id, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    let deactivate_id = owner
        .element_for_global_key(&key)
        .expect("the GlobalKey'd counter is mounted after the initial build");
    assert!(
        tree.get(deactivate_id).is_some(),
        "the counter is live before removal"
    );

    let row_id = tree
        .get(deactivate_id)
        .and_then(ElementNode::parent)
        .expect("the counter is parented under the Row");
    let row_depth = tree.get(row_id).expect("row is live").depth();
    let sibling_id = direct_children_in_slot_order(&tree, row_id)
        .into_iter()
        .find(|&id| id != deactivate_id)
        .expect("the sibling leaf is the Row's other child");
    let sibling_depth = tree.get(sibling_id).expect("sibling is live").depth();

    // Rebuild the Row WITHOUT the GlobalKey'd counter — a keyed child that
    // disappears from its parent's declared children soft-parks (see
    // `ElementTree::remove`'s "Soft vs eager removal" doc) instead of
    // unmounting eagerly, which is what keeps the slab slot alive for the
    // `tree.get(deactivate_id).is_some()` check below. The armed
    // `deactivate` panic fires during that soft-park, inside
    // `deactivate_subtree`'s reconcile-triggered removal.
    let row_v2 = Row {
        children: vec![sibling.clone().boxed()],
    };
    tree.update(row_id, &row_v2, &mut owner.element_owner_mut());
    owner.schedule_build_for(row_id, row_depth, RebuildReason::ParentUpdate);
    // Scheduled independently of the Row's own reconcile, so servicing it
    // in the same `build_scope` pass is direct evidence the pass did not
    // abort when the counter's `deactivate` panicked.
    owner.schedule_build_for(sibling_id, sibling_depth, RebuildReason::StateChange);

    let sibling_build_calls_before = sibling_build_calls.get();

    // Containment means `build_scope` must RETURN, not unwind (asserted
    // implicitly: this test function keeps running past the call below).
    owner.build_scope(&mut tree);

    assert_eq!(
        sibling_build_calls.get(),
        sibling_build_calls_before + 1,
        "a sibling scheduled in the same build_scope still builds despite the contained \
         deactivate panic"
    );

    assert!(
        tree.get(deactivate_id).is_some(),
        "soft removal parks the counter's slab slot alive for a same-frame retake, even though \
         its deactivate panicked"
    );
    assert_eq!(
        tree.get(deactivate_id)
            .expect("the soft-parked element remains addressable")
            .element()
            .lifecycle(),
        flui_view::element::Lifecycle::Inactive,
        "the behavior-level catch must return so ElementCore performs the Active -> Inactive flip"
    );
    assert_eq!(
        deactivated.get(),
        1,
        "deactivate ran exactly once despite panicking"
    );

    // The provider no longer lists the parked element as a dependent:
    // `deactivate_subtree` ends its lookups before calling
    // `ElementBase::deactivate`, so a provider update after the panic does
    // not wake it.
    assert!(
        !owner
            .inherited_dependents(provider_id)
            .contains(&deactivate_id),
        "the provider no longer lists the parked element as a dependent"
    );
    let provider_v2 = CountProvider {
        value: 2,
        child: Row {
            children: vec![sibling.clone().boxed()],
        }
        .boxed(),
    };
    let (built_before, told_before) = (built.get(), told.get());
    tree.update(provider_id, &provider_v2, &mut owner.element_owner_mut());
    owner.build_scope(&mut tree);
    assert!(
        !owner
            .inherited_dependents(provider_id)
            .contains(&deactivate_id),
        "the update lists no parked dependent"
    );
    assert_eq!(
        (built.get(), told.get()),
        (built_before, told_before),
        "the drain after the update runs neither the build nor the hook of the parked element"
    );

    // Reintroduce the same key before finalization: this is the same-frame
    // retake the lifecycle flip exists to permit. Identity must survive even
    // though the preceding deactivate hook panicked.
    let row_v3 = Row {
        children: vec![counter.boxed(), sibling.boxed()],
    };
    tree.update(row_id, &row_v3, &mut owner.element_owner_mut());
    owner.schedule_build_for(row_id, row_depth, RebuildReason::ParentUpdate);
    owner.build_scope(&mut tree);
    assert_eq!(
        owner.element_for_global_key(&key),
        Some(deactivate_id),
        "a same-frame retake preserves the original element identity"
    );
    assert_eq!(
        tree.get(deactivate_id)
            .expect("the retaken element is live")
            .element()
            .lifecycle(),
        flui_view::element::Lifecycle::Active,
        "the same-frame retake reactivates the parked element"
    );

    // Drop it again so end-of-frame finalization proves dispose still runs.
    tree.update(
        row_id,
        &Row {
            children: vec![PlainLeaf.boxed()],
        },
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(row_id, row_depth, RebuildReason::ParentUpdate);
    owner.build_scope(&mut tree);

    // End-of-frame finalize drains the inactive queue: `dispose` runs
    // cleanly (it is not armed to panic) because the element holds an initialized state.
    owner.finalize_tree(&mut tree);

    assert!(
        tree.get(deactivate_id).is_none(),
        "finalize_tree frees the parked slot"
    );
    assert_eq!(disposed.get(), 1, "dispose ran once at finalize");

    let mut recovered = owner.take_recovered_panics();
    assert_eq!(
        recovered.len(),
        1,
        "exactly one contained panic must be recorded, got {recovered:?}"
    );
    let panic = recovered.remove(0);
    assert_eq!(panic.hook, LifecycleHook::Deactivate);
    assert!(
        matches!(
            panic.at,
            RecoveredAt::Element {
                element,
                parent: None,
                ..
            } if element == deactivate_id
        ),
        "the recorded element is the panicking counter; the unmount-side seam does not see the \
         parent: {:?}",
        panic.at
    );
    assert_eq!(panic.view_type_id, TypeId::of::<DeactivateCounter>());
    assert!(
        !panic.internal_invariant,
        "an ordinary panic message is not a BUG: internal invariant"
    );
}

// ============================================================================
// `did_unmount_render_object` panic containment: a panic in the render-
// object unmount hook is caught inside `RenderBehavior::on_unmount`'s
// `with_mut` closure instead of unwinding out of `build_scope`, and the
// render node is still detached from the render tree either way.
// ============================================================================

// ============================================================================
// `listenable()` closed by caching: `AnimatedBehavior` caches the
// `Arc<dyn Listenable>` it subscribed to and unsubscribes through that
// cache — it never calls `listenable()` again at unmount, so a
// `listenable()` that panics on every call after mount cannot make removal
// panic too.
// ============================================================================

#[path = "support/observer_recovery.rs"]
pub(crate) mod observer_recovery;

#[path = "support/build_payload_recovery.rs"]
pub(crate) mod build_payload_recovery;
