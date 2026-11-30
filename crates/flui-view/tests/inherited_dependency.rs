//! Acceptance + edge-case tests for `BuildContext::depend_on_inherited`,
//! `InheritedBehavior::on_view_updated` dependent-notification, and
//! `BuildContext::get_inherited` (non-recording read).
//!
//! Coverage:
//! - `depend_on_inherited::<T, _>` returns `Some(R)` and records
//!   the caller in the InheritedElement's dependent map.
//! - Rebuilding the InheritedView with a value where
//!   `update_should_notify` returns `true` marks dependents dirty.
//! - Edge: no ancestor of `T` -> returns `None`, retaining an ancestry dependency
//!   for reactivation without creating a provider notification edge.
//! - Edge: deduplication when the same element calls `depend_on` twice.
//! - Unmount/deactivate remove provider edges synchronously, so long-lived
//!   providers do not accumulate historical dependents.
//! - Reactivation schedules dependency lifecycle refresh against the new
//!   ancestry.
//! - `get_inherited::<T, _>` returns `Some(R)` BUT does NOT
//!   record the caller in the InheritedElement's dependent map. Used for
//!   one-time reads (settings/theme captured at mount).
//! - Edge: no ancestor of `T` -> returns `None`, no dependent-set write.

// Target-level lint relaxations — crate-level allows don't reach this
// target. `unwrap` in test/example code: a panic IS the failure report
// (docs/PANIC-POLICY.md); style items here are ship-wave debt.
use flui_view::LifecycleContext;
use std::sync::Arc;

use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::element::InheritedElement;
use flui_view::testing::{Record, Recorder, Recording};
use flui_view::{
    BoxedView, BuildContext, BuildContextExt, ElementBase, InheritedView, IntoView, RebuildReason,
    RenderView, StatelessView, View, ViewExt,
};
use std::cell::RefCell;
use std::rc::Rc;

// ============================================================================
// Test fixtures: a simple `MyTheme` InheritedView and a leaf dependent View
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
struct MyTheme {
    color: u32,
}

#[derive(Clone)]
struct DummyChild;

impl StatelessView for DummyChild {
    // Bottom out at the shared terminal leaf: a self-recursive build
    // (`self.clone().boxed()`) would drive `build_scope`'s drain forever once
    // the render-root helper below builds a `DummyChild` element. The file's
    // terminal-leaf rule says build chains bottom out in `LeafView`.
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        LeafView.boxed()
    }
}

impl View for DummyChild {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// Test InheritedView providing `MyTheme` to descendants.
#[derive(Clone)]
struct ThemeProvider {
    theme: MyTheme,
    child: BoxedView,
}

/// The provider's element, downcast through the trait object's `Any` upcast.
fn theme_provider_element(element: &dyn ElementBase) -> Option<&InheritedElement<ThemeProvider>> {
    let element: &dyn std::any::Any = element;
    element.downcast_ref::<InheritedElement<ThemeProvider>>()
}

impl InheritedView for ThemeProvider {
    type Data = MyTheme;

    fn data(&self) -> &Self::Data {
        &self.theme
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.theme != old.theme
    }
}

impl View for ThemeProvider {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::inherited(self)
    }
}

// ============================================================================
// Shared terminal leaf — a build chain must bottom out, so probe/consumer
// views return this leaf as their child instead of recursing on themselves.
// `LeafElement::build_into_views` returns no children, so `build_scope`
// terminates one hop below the deepest interesting node.
// ============================================================================

#[derive(Clone)]
struct LeafView;

impl RenderView for LeafView {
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

impl View for LeafView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

// ============================================================================
// Helpers
// ============================================================================

fn create_tree_and_owner() -> (Rc<RefCell<ElementTree>>, Rc<RefCell<BuildOwner>>) {
    let tree = Rc::new(RefCell::new(ElementTree::new()));
    let owner = Rc::new(RefCell::new(BuildOwner::new()));
    (tree, owner)
}

/// A dependent of `ThemeProvider`: a recorder whose build reads the theme.
fn theme_reader(recording: &Recording) -> BoxedView {
    Recorder::new(LeafView, recording)
        .on_build(|ctx| {
            let _ = ctx.depend_on::<ThemeProvider, ()>(|_| ());
        })
        .boxed()
}

/// Inserts `view` at `slot` under the root `parent` and builds it, as the drain
/// builds a newly mounted child.
fn insert_built(
    tree: &Rc<RefCell<ElementTree>>,
    owner: &Rc<RefCell<BuildOwner>>,
    view: &BoxedView,
    parent: flui_foundation::ElementId,
    slot: usize,
) -> flui_foundation::ElementId {
    let id = tree.borrow_mut().insert(
        view,
        parent,
        slot,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    owner
        .borrow_mut()
        .schedule_build_for(id, 1, RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    id
}

// ============================================================================
// depend_on returns Some(value) and records the dependent
// ============================================================================

// ============================================================================
// rebuilding the InheritedView with update_should_notify=true marks
//      dependents dirty
// ============================================================================

pub(crate) fn inherited_update_notifies_dependents() {
    // Same scaffolding as the depend_on-records-dependent test above.
    let (tree, owner) = create_tree_and_owner();

    let provider_v1 = ThemeProvider {
        theme: MyTheme { color: 0x00FF_0000 },
        child: DummyChild.boxed(),
    };

    let provider_id = tree.borrow_mut().mount_root(
        &provider_v1.boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );

    // A child whose build records its dependency via depend_on.
    let _reader = insert_built(
        &tree,
        &owner,
        &theme_reader(&Recording::new()),
        provider_id,
        0,
    );

    // Confirm the dirty list is currently empty (registration alone does
    // not schedule a build).
    assert_eq!(
        owner.borrow().dirty_count(),
        0,
        "no dirty elements pre-update"
    );

    // Now rebuild the InheritedView with a different MyTheme.
    let provider_v2 = ThemeProvider {
        theme: MyTheme { color: 0x0000_FF00 },
        child: DummyChild.boxed(),
    };
    tree.borrow_mut().update(
        provider_id,
        &provider_v2,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    // The dependent (child_id) should now be marked dirty.
    assert_eq!(
        owner.borrow().dirty_count(),
        1,
        "dependent should be scheduled for rebuild"
    );
}

// ============================================================================
// Edge: no ancestor InheritedView -> returns None, no dependent-set write
// ============================================================================

// ============================================================================
// Edge: same element calls depend_on twice in one build -> dedup
// ============================================================================

// ============================================================================
// Edge: unmounted dependent is removed from the provider immediately
// ============================================================================

pub(crate) fn missing_inherited_reads_refresh_lifecycle_and_survive_build_recovery() {
    // `depend_on` subscribes the build's element to a provider it did not
    // find; `get` reads without subscribing. A failed rebuild keeps the
    // dependencies the last successful build recorded.
    for (depend_on, failed_rebuild) in [(false, false), (true, false), (false, true), (true, true)]
    {
        let (tree, owner) = create_tree_and_owner();
        let recording = Recording::new();
        let fail_build = Rc::new(std::cell::Cell::new(false));
        // Whether each read found a provider, kept for the test thread: a
        // panic inside a hook is recovered by the build, not raised here.
        let found_in_build: Rc<RefCell<Vec<bool>>> = Rc::default();
        let found_in_refresh: Rc<RefCell<Vec<bool>>> = Rc::default();
        let reader = Recorder::new(LeafView, &recording)
            .on_dependencies_changed({
                let found_in_refresh = Rc::clone(&found_in_refresh);
                move |ctx| {
                    let found = ctx.depend_on::<ThemeProvider, _>(|_| ()).is_some();
                    found_in_refresh.borrow_mut().push(found);
                }
            })
            .on_build({
                let fail_build = Rc::clone(&fail_build);
                let found_in_build = Rc::clone(&found_in_build);
                move |ctx| {
                    assert!(
                        !fail_build.replace(false),
                        "authored build failure before reading dependencies"
                    );
                    let found = if depend_on {
                        ctx.depend_on::<ThemeProvider, _>(|_| ())
                    } else {
                        ctx.get::<ThemeProvider, _>(|_| ())
                    };
                    found_in_build.borrow_mut().push(found.is_some());
                }
            });
        let root = tree.borrow_mut().mount_root(
            &reader.clone().boxed(),
            &mut owner.borrow_mut().element_owner_mut(),
        );
        owner
            .borrow_mut()
            .schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.borrow_mut().build_scope(&mut tree.borrow_mut());
        if failed_rebuild {
            fail_build.set(true);
            tree.borrow_mut()
                .update(root, &reader, &mut owner.borrow_mut().element_owner_mut());
            owner
                .borrow_mut()
                .schedule_build_for(root, 0, RebuildReason::ParentUpdate);
            owner.borrow_mut().build_scope(&mut tree.borrow_mut());
            assert_eq!(owner.borrow_mut().take_recovered_panics().len(), 1);
        }
        for cycle in 1..=2 {
            tree.borrow_mut()
                .deactivate(root, &mut owner.borrow_mut().element_owner_mut());
            tree.borrow_mut()
                .activate(root, &mut owner.borrow_mut().element_owner_mut());
            owner.borrow_mut().build_scope(&mut tree.borrow_mut());
            assert_eq!(
                recording.count(Record::DependenciesChanged),
                if depend_on { cycle } else { 0 },
                "only dependency reads refresh lifecycle after activation: {recording:?}"
            );
        }
        tree.borrow_mut()
            .remove(root, &mut owner.borrow_mut().element_owner_mut());
        // The authored failure is recorded as a build and fails before its read.
        assert_eq!(
            *found_in_build.borrow(),
            vec![false; recording.count(Record::Built) - usize::from(failed_rebuild)],
            "every build read reaches the read and finds no provider: {recording:?}"
        );
        assert_eq!(
            *found_in_refresh.borrow(),
            vec![false; recording.count(Record::DependenciesChanged)],
            "every refresh read finds no provider"
        );
        assert!(owner.borrow_mut().take_recovered_panics().is_empty());
    }
}

pub(crate) fn unmounted_dependent_is_removed_from_provider_before_next_notification() {
    let (tree, owner) = create_tree_and_owner();

    let provider_v1 = ThemeProvider {
        theme: MyTheme { color: 0x00FF_0000 },
        child: DummyChild.boxed(),
    };

    let provider_id = tree.borrow_mut().mount_root(
        &provider_v1.boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );

    // A child whose build registers it as a dependent.
    let child_id = insert_built(
        &tree,
        &owner,
        &theme_reader(&Recording::new()),
        provider_id,
        0,
    );
    {
        let tree_guard = tree.borrow();
        let provider_node = tree_guard.get(provider_id).expect("provider exists");
        let provider = theme_provider_element(provider_node.element())
            .expect("provider is InheritedElement<ThemeProvider>");
        assert!(
            provider.dependent(child_id).is_some(),
            "the build registered the dependent",
        );
    }

    // Remove the dependent from the tree before updating the inherited.
    tree.borrow_mut()
        .remove(child_id, &mut owner.borrow_mut().element_owner_mut());

    {
        let tree_guard = tree.borrow();
        let provider_node = tree_guard.get(provider_id).expect("provider exists");
        let provider = theme_provider_element(provider_node.element())
            .expect("provider is InheritedElement<ThemeProvider>");
        assert!(
            provider.dependent(child_id).is_none(),
            "unmount must remove the dependent from the provider immediately",
        );
    }

    // A later provider update must not schedule the removed element. This
    // asserts both memory ownership and notification cost: historical
    // dependents cannot accumulate in a long-lived provider.
    let provider_v2 = ThemeProvider {
        theme: MyTheme { color: 0x0000_FF00 },
        child: DummyChild.boxed(),
    };
    tree.borrow_mut().update(
        provider_id,
        &provider_v2,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    assert_eq!(
        owner.borrow().dirty_count(),
        0,
        "a provider update must not enqueue an already-unmounted dependent",
    );
}

/// A provider read by more dependents than it scans keeps every one of them
/// through removals in any order, and an update schedules exactly the ones
/// still mounted.
pub(crate) fn a_provider_with_many_dependents_keeps_exactly_the_mounted_ones() {
    let (tree, owner) = create_tree_and_owner();
    let provider_id = tree.borrow_mut().mount_root(
        &ThemeProvider {
            theme: MyTheme { color: 1 },
            child: DummyChild.boxed(),
        }
        .boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    let children: Vec<_> = (0..20)
        .map(|slot| {
            insert_built(
                &tree,
                &owner,
                &theme_reader(&Recording::new()),
                provider_id,
                slot,
            )
        })
        .collect();
    // Remove from the front, the back and the middle, past the point where
    // the holes outnumber the live entries.
    let removed: Vec<usize> = vec![0, 19, 7, 8, 9, 10, 11, 12, 13, 1, 2, 3];
    for &slot in &removed {
        tree.borrow_mut()
            .remove(children[slot], &mut owner.borrow_mut().element_owner_mut());
    }
    {
        let tree_guard = tree.borrow();
        let provider = theme_provider_element(
            tree_guard
                .get(provider_id)
                .expect("provider exists")
                .element(),
        )
        .expect("provider is InheritedElement<ThemeProvider>");
        for (slot, child) in children.iter().enumerate() {
            assert_eq!(
                provider.dependent(*child).is_some(),
                !removed.contains(&slot),
                "dependent in slot {slot}"
            );
        }
    }
    tree.borrow_mut().update(
        provider_id,
        &ThemeProvider {
            theme: MyTheme { color: 2 },
            child: DummyChild.boxed(),
        },
        &mut owner.borrow_mut().element_owner_mut(),
    );
    assert_eq!(
        owner.borrow().dirty_count(),
        children.len() - removed.len(),
        "an update schedules every mounted dependent and no removed one",
    );
}

/// A dependent that reads `ThemeProvider` `reads` times in each build and
/// logs its tag when its dependencies change.
#[derive(Clone)]
struct TaggedDependent {
    tag: usize,
    reads: usize,
    log: Rc<RefCell<Vec<usize>>>,
}

struct TaggedDependentState(Rc<RefCell<Vec<usize>>>, usize);

impl View for TaggedDependent {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl flui_view::StatefulView for TaggedDependent {
    type State = TaggedDependentState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        TaggedDependentState(Rc::clone(&self.log), self.tag)
    }
}

impl flui_view::ViewState<TaggedDependent> for TaggedDependentState {
    fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {
        self.0.borrow_mut().push(self.1);
    }
    fn build(&self, view: &TaggedDependent, ctx: &dyn BuildContext) -> impl IntoView {
        for _ in 0..view.reads {
            let _ = ctx.depend_on::<ThemeProvider, ()>(|_| ());
        }
        LeafView
    }
}

/// A provider whose dependents outgrew its scan keeps finding them after a
/// compaction: dependents registered once the live count fell back to the
/// scanned size, while the index is still kept, are found and notified once
/// each, in registration order, and a second read in one build or a later
/// rebuild adds no second entry.
pub(crate) fn a_provider_with_many_dependents_finds_ones_added_after_compaction() {
    let (tree, owner) = create_tree_and_owner();
    let log = Rc::new(RefCell::new(Vec::new()));
    let provider_id = tree.borrow_mut().mount_root(
        &ThemeProvider {
            theme: MyTheme { color: 1 },
            child: DummyChild.boxed(),
        }
        .boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    let mount = |tag: usize| {
        let child = tree.borrow_mut().insert(
            &TaggedDependent {
                tag,
                // One dependent reads the provider twice in each build.
                reads: if tag == 5 { 2 } else { 1 },
                log: Rc::clone(&log),
            }
            .boxed(),
            provider_id,
            tag,
            &mut owner.borrow_mut().element_owner_mut(),
        );
        owner
            .borrow_mut()
            .schedule_build_for(child, 1, flui_view::RebuildReason::InitialMount);
        owner.borrow_mut().build_scope(&mut tree.borrow_mut());
        child
    };
    let dependents_of_provider = || {
        tree.borrow()
            .get(provider_id)
            .expect("provider exists")
            .element()
            .as_inherited()
            .expect("the provider is inherited")
            .dependent_count()
    };
    let mut children: Vec<_> = (0..20).map(mount).collect();
    assert_eq!(dependents_of_provider(), 20);

    // Past the point where the holes outnumber the live entries, which
    // compacts the list; eight stay, as many as a provider scans, while the
    // index it built for twenty is still kept.
    let removed: Vec<usize> = vec![0, 19, 7, 8, 9, 10, 11, 12, 13, 1, 2, 3];
    for &slot in &removed {
        tree.borrow_mut()
            .remove(children[slot], &mut owner.borrow_mut().element_owner_mut());
    }
    assert_eq!(dependents_of_provider(), 8);
    children.extend((20..25).map(mount));
    assert_eq!(dependents_of_provider(), 13);

    // A survivor reads again from a rebuild.
    let survivor = children[4];
    owner
        .borrow_mut()
        .schedule_build_for(survivor, 1, flui_view::RebuildReason::StateChange);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    assert_eq!(
        dependents_of_provider(),
        13,
        "a re-read adds no second entry"
    );
    {
        let tree_guard = tree.borrow();
        let provider = theme_provider_element(
            tree_guard
                .get(provider_id)
                .expect("provider exists")
                .element(),
        )
        .expect("provider is InheritedElement<ThemeProvider>");
        for (slot, child) in children.iter().enumerate() {
            assert_eq!(
                provider.dependent(*child).is_some(),
                !removed.contains(&slot),
                "dependent in slot {slot}"
            );
        }
    }

    log.borrow_mut().clear();
    tree.borrow_mut().update(
        provider_id,
        &ThemeProvider {
            theme: MyTheme { color: 2 },
            child: DummyChild.boxed(),
        },
        &mut owner.borrow_mut().element_owner_mut(),
    );
    assert_eq!(owner.borrow().dirty_count(), 13);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    let expected: Vec<usize> = (0..25).filter(|slot| !removed.contains(slot)).collect();
    assert_eq!(
        *log.borrow(),
        expected,
        "every live dependent is notified once, in registration order"
    );
    assert_eq!(dependents_of_provider(), 13);
}

// ============================================================================
// get_inherited returns the value WITHOUT recording a
// dependent.
// ============================================================================

// ============================================================================
// Edge: get_inherited returns None when no ancestor InheritedView
// of that type exists — no dependent-set write happens because nothing
// was found to write into.
// ============================================================================

// ============================================================================
// Wires `did_change_dependencies` to inherited updates.
//
// When `InheritedView::update_should_notify` returns `true`, the
// dependent's typed `ViewState::did_change_dependencies` hook fires
// exactly once, BEFORE the dependent's `perform_build`.
// ============================================================================

mod did_change_dependencies_on_inherited_update {
    use std::{
        any::TypeId,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook, RecoveredAt};
    use flui_view::{
        BoxedView, BuildContext, BuildContextExt, ErrorView, InheritedView, IntoView,
        LifecycleContext, RebuildReason, RenderView, StatefulView, StatelessView, View, ViewExt,
        ViewState,
    };

    use super::{LeafView, MyTheme};

    // ========================================================================
    // Stateful dependent that records `did_change_dependencies` + `build`
    // invocations into a shared probe.
    // ========================================================================

    // ========================================================================
    // Stateless dependent — exercises the default no-op
    // `ElementBase::notify_dependency_change` path. Build returns a true
    // leaf so build_scope terminates.
    // ========================================================================

    // ========================================================================
    // Panic-safety: a panic in the typed `did_change_dependencies` hook (the
    // `notify_dependency_change` branch of the build-scope take/put window)
    // must restore the dependent's slab slot, not leave a `None` hole.
    // ========================================================================

    #[derive(Clone)]
    struct PanicDcd;

    struct PanicDcdState;

    impl StatefulView for PanicDcd {
        type State = PanicDcdState;

        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            PanicDcdState
        }
    }

    impl ViewState<PanicDcd> for PanicDcdState {
        fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {
            panic!("induced did_change_dependencies panic (build-window panic-safety test)");
        }

        fn build(&self, _view: &PanicDcd, ctx: &dyn BuildContext) -> impl IntoView {
            let _ = ctx.depend_on::<PanicThemeProvider, ()>(|_| ());
            LeafView.boxed()
        }
    }

    impl View for PanicDcd {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }

    #[derive(Clone)]
    struct PanicThemeProvider {
        theme: MyTheme,
        child: BoxedView,
    }

    impl InheritedView for PanicThemeProvider {
        type Data = MyTheme;

        fn data(&self) -> &Self::Data {
            &self.theme
        }

        fn child(&self) -> &BoxedView {
            &self.child
        }

        fn update_should_notify(&self, old: &Self) -> bool {
            self.theme != old.theme
        }
    }

    impl View for PanicThemeProvider {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::inherited(self)
        }
    }

    #[derive(Clone)]
    struct DcdHost {
        children: Vec<BoxedView>,
    }

    impl RenderView for DcdHost {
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

        fn has_children(&self) -> bool {
            true
        }

        fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
            self.children.iter().for_each(visitor);
        }
    }

    impl View for DcdHost {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::render_variable(self)
        }
    }

    #[derive(Clone)]
    struct CountingSibling(Arc<AtomicUsize>);

    impl StatelessView for CountingSibling {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            self.0.fetch_add(1, Ordering::Relaxed);
            LeafView
        }
    }

    impl View for CountingSibling {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateless(self)
        }
    }

    #[test]
    fn did_change_dependencies_panic_is_replaced_and_the_sibling_continues() {
        let mut tree = ElementTree::new();
        let mut owner = BuildOwner::new();
        let sibling_builds = Arc::new(AtomicUsize::new(0));
        let provider_v1 = PanicThemeProvider {
            theme: MyTheme { color: 0x00FF_0000 },
            child: DcdHost {
                children: vec![
                    PanicDcd.boxed(),
                    CountingSibling(sibling_builds.clone()).boxed(),
                ],
            }
            .boxed(),
        };
        // Production shape (the bootstrap idiom): the provider sits under a
        // render root, so `DcdHost`'s render object mounts with a render
        // parent instead of orphaning under a render-less owner-carrying
        // root.
        let render_root_element = tree.mount_root_with_pipeline_owner(
            &flui_view::__runtime::RootRenderView::new(provider_v1.clone()).boxed(),
            Some(flui_rendering::pipeline::PipelineCell::new(
                flui_rendering::pipeline::PipelineOwner::new(
                    flui_rendering::TextContextHandle::standalone(),
                ),
            )),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(render_root_element, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        let provider_id = tree
            .get(render_root_element)
            .expect("render root stays live")
            .child_ids()[0];
        let host = tree
            .get(provider_id)
            .expect("provider stays live")
            .child_ids()[0];
        let before = tree
            .get(host)
            .expect("host stays live")
            .child_ids()
            .to_vec();
        let dep_id = before[0];
        let sibling = before[1];
        let sibling_before = sibling_builds.load(Ordering::Relaxed);

        let provider_v2 = PanicThemeProvider {
            theme: MyTheme { color: 0x0000_FF00 },
            child: provider_v1.child,
        };
        tree.update(provider_id, &provider_v2, &mut owner.element_owner_mut());
        tree.mark_needs_build(sibling);
        owner.schedule_build_for(sibling, 2, RebuildReason::StateChange);

        let ((), captured_log) =
            flui_testing::log_capture::capture(|| owner.build_scope(&mut tree));

        let children = tree.get(host).expect("host stays live").child_ids();
        assert_eq!(children.len(), 2);
        assert_eq!(children[1], sibling);
        let replacement = children[0];
        assert_ne!(replacement, dep_id);
        assert_eq!(
            tree.get(replacement)
                .expect("replacement stays live")
                .element()
                .view_type_id(),
            TypeId::of::<ErrorView>(),
        );
        assert!(tree.get(dep_id).is_none());
        assert_eq!(owner.pending_rebuild_reasons(dep_id), None);
        assert!(
            !owner
                .element_owner_mut()
                .has_pending_dependency_change(dep_id)
        );
        assert_eq!(owner.pending_rebuild_reasons(replacement), None);
        assert_eq!(sibling_builds.load(Ordering::Relaxed), sibling_before + 1);
        let recovered = owner.take_recovered_panics();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].hook, LifecycleHook::DidChangeDependencies);
        assert_eq!(recovered[0].view_type_id, TypeId::of::<PanicDcd>());
        assert!(matches!(
            recovered[0].at,
            RecoveredAt::Element {
                element,
                parent: None,
                ..
            } if element == dep_id
        ));
        assert!(owner.take_recovered_panics().is_empty());
        assert_eq!(
            captured_log.count_containing("recovery transaction pending"),
            1
        );
        assert_eq!(
            captured_log.count_containing("lifecycle hook panicked; contained"),
            0,
            "committing a staged dependency record must not log twice: {captured_log}"
        );
        assert_eq!(owner.dirty_count(), 0);
    }
}

// ============================================================================
// A consumer's REAL build() resolves an inherited value two
// hops up through the LIVE element tree, and the dependency it records there
// drives its rebuild when the value later changes.
//
// `depend_on` inside a real build must reach the live tree rather than an
// empty context, or inherited data is unreachable from the very place it
// should be reachable. This module pins the
// wired behavior end to end: read-during-build → record → notify-on-update.
// ============================================================================

// ============================================================================
// Panic-safety of the build_scope take/put window.
//
// `build_scope` extracts each element BY VALUE for the duration of its build
// and puts it back afterward. A panic in a user hook reachable inside that
// window (`init_state` / `did_change_dependencies`) must NOT drop the element
// and leave a permanent `None` hole — every later `element()` access on that
// node would then panic with `ELEMENT_PRESENT`. A `catch_unwind` guard
// restores the slot before re-raising. These tests pin that contract: without
// the guard `element_opt()` returns `None` after the panic.
// ============================================================================

/// A frame request that fails while a rebuilt provider notifies its
/// dependents is the wake's failure, not the provider's: the subtree under
/// the provider keeps its state, the dependent rebuilds in the same pass,
/// and the failure reaches the caller once the pass is over.
///
/// Red-check: request the frame while the provider notifies (the provider
/// is replaced by an error view and the dependent mounts again).
pub(crate) fn a_failing_frame_request_while_a_provider_notifies_keeps_its_subtree() {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Clone)]
    struct Shade {
        color: u32,
        child: BoxedView,
    }
    impl InheritedView for Shade {
        type Data = u32;
        fn data(&self) -> &u32 {
            &self.color
        }
        fn child(&self) -> &BoxedView {
            &self.child
        }
        fn update_should_notify(&self, old: &Self) -> bool {
            self.color != old.color
        }
    }
    impl View for Shade {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::inherited(self)
        }
    }

    /// Counts its mounts and notes the color it last built with.
    #[derive(Clone)]
    struct Dependent {
        mounts: Rc<Cell<usize>>,
        seen: Rc<Cell<u32>>,
    }
    struct DependentState(Rc<Cell<usize>>);
    impl View for Dependent {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }
    impl flui_view::StatefulView for Dependent {
        type State = DependentState;
        fn create_state(&self, _ctx: &dyn LifecycleContext) -> DependentState {
            DependentState(Rc::clone(&self.mounts))
        }
    }
    impl flui_view::ViewState<Dependent> for DependentState {
        fn init_state(&mut self, _ctx: &dyn flui_view::LifecycleContext) {
            self.0.set(self.0.get() + 1);
        }
        fn build(&self, view: &Dependent, ctx: &dyn BuildContext) -> impl IntoView {
            if let Some(color) = ctx.depend_on::<Shade, _>(|shade| shade.color) {
                view.seen.set(color);
            }
            LeafView
        }
    }

    /// Provides its color to the dependent.
    #[derive(Clone)]
    struct Host {
        color: u32,
        child: Dependent,
    }
    impl StatelessView for Host {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            Shade {
                color: self.color,
                child: self.child.clone().boxed(),
            }
        }
    }
    impl View for Host {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateless(self)
        }
    }

    let (tree, owner) = create_tree_and_owner();
    let armed = Arc::new(AtomicBool::new(false));
    let arm = Arc::clone(&armed);
    owner.borrow_mut().set_on_build_scheduled(move || {
        assert!(!arm.load(Ordering::SeqCst), "the frame request failed");
    });
    let dependent = Dependent {
        mounts: Rc::new(Cell::new(0)),
        seen: Rc::new(Cell::new(0)),
    };
    let host = |color| Host {
        color,
        child: dependent.clone(),
    };
    let root = tree.borrow_mut().mount_root(
        &host(1).boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    owner
        .borrow_mut()
        .schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    assert_eq!(dependent.seen.get(), 1);

    tree.borrow_mut()
        .update(root, &host(2), &mut owner.borrow_mut().element_owner_mut());
    owner
        .borrow_mut()
        .schedule_build_for(root, 0, flui_view::RebuildReason::ParentUpdate);
    armed.store(true, Ordering::SeqCst);
    let pass = catch_unwind(AssertUnwindSafe(|| {
        owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    }));
    armed.store(false, Ordering::SeqCst);

    let failure = pass.expect_err("the failed frame request reaches the caller");
    assert_eq!(
        failure.downcast_ref::<&str>().copied(),
        Some("the frame request failed")
    );
    assert!(
        owner.borrow_mut().take_recovered_panics().is_empty(),
        "no element was replaced"
    );
    assert_eq!(dependent.mounts.get(), 1, "the dependent kept its state");
    assert_eq!(dependent.seen.get(), 2, "the dependent rebuilt in the pass");
}
