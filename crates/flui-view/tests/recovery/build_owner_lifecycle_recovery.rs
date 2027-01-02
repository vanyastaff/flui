use super::*;

#[derive(Clone)]
struct DependencyPanicView {
    hook_calls: Arc<AtomicUsize>,
}

struct DependencyPanicState {
    hook_calls: Arc<AtomicUsize>,
}

impl crate::StatefulView for DependencyPanicView {
    type State = DependencyPanicState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        DependencyPanicState {
            hook_calls: Arc::clone(&self.hook_calls),
        }
    }
}

impl crate::ViewState<DependencyPanicView> for DependencyPanicState {
    fn build(
        &self,
        _view: &DependencyPanicView,
        _ctx: &dyn crate::BuildContext,
    ) -> impl crate::IntoView {
        TestView
    }

    fn did_change_dependencies(&mut self, _ctx: &dyn crate::LifecycleContext) {
        self.hook_calls.fetch_add(1, Ordering::Relaxed);
        panic!("dependency hook panic");
    }
}

impl View for DependencyPanicView {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::stateful(self)
    }
}

#[derive(Clone)]
struct InitPanicView {
    failed_id: std::rc::Rc<std::cell::RefCell<Option<ElementId>>>,
}

struct InitPanicState {
    failed_id: std::rc::Rc<std::cell::RefCell<Option<ElementId>>>,
}

impl crate::StatefulView for InitPanicView {
    type State = InitPanicState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        InitPanicState {
            failed_id: std::rc::Rc::clone(&self.failed_id),
        }
    }
}

impl crate::ViewState<InitPanicView> for InitPanicState {
    fn init_state(&mut self, ctx: &dyn crate::LifecycleContext) {
        *self.failed_id.borrow_mut() = Some(ctx.element_id());
        panic!("scoped descendant init_state panic");
    }

    fn build(&self, _view: &InitPanicView, _ctx: &dyn crate::BuildContext) -> impl crate::IntoView {
        TestView
    }
}

impl View for InitPanicView {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::stateful(self)
    }
}

#[test]
fn scoped_child_dependency_panic_is_replaced_without_consuming_foreign_work() {
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let root = tree.mount_root(&TestView.boxed(), &mut owner.element_owner_mut());
    settle_initial_builds(&mut tree, &mut owner);
    let hook_calls = Arc::new(AtomicUsize::new(0));
    let scope = tree.insert(
        &ReparentingLayoutHost {
            children: vec![
                DependencyPanicView {
                    hook_calls: Arc::clone(&hook_calls),
                }
                .boxed(),
            ],
        }.boxed(),
        root,
        0,
        &mut owner.element_owner_mut(),
    );
    tree.mark_needs_build(scope);
    owner.schedule_build_for(scope, 1, RebuildReason::InitialMount);
    settle_initial_builds(&mut tree, &mut owner);
    let panicking = tree.get(scope).expect("scope stays live").child_ids()[0];
    let foreign = insert_child(&mut tree, &mut owner, root, 1);
    settle_initial_builds(&mut tree, &mut owner);
    let _cell = owner.register_layout_builder_for_test(RenderId::new(71), scope);

    tree.mark_needs_build(panicking);
    owner.schedule_build_for(panicking, 2, RebuildReason::DependencyChange);
    owner.pending_dependency_changes.insert(panicking);
    tree.mark_needs_build(foreign);
    owner.schedule_build_for(foreign, 1, RebuildReason::StateChange);

    let foreign_reasons = owner
        .pending_rebuild_reasons(foreign)
        .expect("foreign work is queued");
    let live_scopes = owner.live_layout_scope_ids(&tree);
    owner.repartition_dirty(&tree, &live_scopes);
    owner.activate_build_target(BuildScopeTarget::LayoutBuilder(scope));
    BuildOwner::reset_layout_scope_classifications();
    let result = owner.drain_prepared_build_target(
        &mut tree,
        BuildScopeTarget::LayoutBuilder(scope),
        Some(&live_scopes),
    );

    assert_eq!(hook_calls.load(Ordering::Relaxed), 1);
    assert!(result.any_rebuilt);
    assert!(!result.target_rebuilt);
    assert_eq!(BuildOwner::layout_scope_classifications(), 4);
    let replacement = tree.get(scope).expect("scope stays live").child_ids()[0];
    assert_ne!(replacement, panicking);
    assert_eq!(
        tree.get(replacement)
            .expect("replacement stays live")
            .element()
            .view_type_id(),
        TypeId::of::<ErrorView>(),
    );
    assert!(tree.get(panicking).is_none());
    assert_eq!(owner.pending_rebuild_reasons(panicking), None);
    assert!(!owner.pending_dependency_changes.contains(panicking));
    assert_eq!(owner.pending_rebuild_reasons(replacement), None);
    assert_eq!(
        owner.pending_rebuild_reasons(foreign),
        Some(foreign_reasons)
    );
    assert_eq!(owner.dirty_count(), 1, "only foreign work remains queued");
    let recovered = owner.take_recovered_panics();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].hook, LifecycleHook::DidChangeDependencies);
    assert!(matches!(
        recovered[0].at,
        RecoveredAt::Element {
            element,
            parent: None,
        } if element == panicking
    ));
    #[cfg(debug_assertions)]
    {
        assert!(!owner.is_building());
        assert_eq!(owner.scope_depth(), 0);
    }
}

#[test]
fn production_layout_builder_contains_a_stateful_descendant_init_panic() {
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let pipeline = PipelineCell::new(PipelineOwner::new(flui_rendering::TextContextHandle::standalone()));
    let failed_id = std::rc::Rc::new(std::cell::RefCell::new(None));
    let child = InitPanicView {
        failed_id: std::rc::Rc::clone(&failed_id),
    };
    let host = ReparentingLayoutHost {
        children: vec![LayoutBuilder::new(move |_ctx, _constraints| child.clone()).boxed()],
    };
    let root = tree.mount_root_with_pipeline_owner(
        &host.boxed(),
        Some(pipeline.clone()),
        &mut owner.element_owner_mut(),
    );
    tree.mark_needs_build(root);
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    assert_eq!(owner.layout_builder_count(), 1);
    let (scope, cell) = owner.layout_builder_registry.with_entries(|entries| {
        let entry = entries.values().next().expect("live LayoutBuilder entry");
        (entry.element, Rc::clone(&entry.cell))
    });
    (&*cell as &dyn std::any::Any)
        .downcast_ref::<flui_objects::LayoutConstraintsCell>()
        .expect("LayoutBuilder owns a constraints cell")
        .publish(flui_rendering::constraints::BoxConstraints::tight_for(
            Some(100.0),
            Some(100.0),
        ));

    assert!(owner.service_layout_builders(&mut tree, &pipeline));

    let failed = failed_id.borrow_mut().expect("init_state records the failed id");
    let replacement = tree.get(scope).expect("scope root stays live").child_ids()[0];
    assert!(tree.get(failed).is_none());
    assert_eq!(
        tree.get(replacement)
            .expect("replacement stays live")
            .element()
            .view_type_id(),
        TypeId::of::<ErrorView>(),
    );
    let recovered = owner.take_recovered_panics();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].hook, LifecycleHook::InitState);
    assert!(matches!(
        recovered[0].at,
        RecoveredAt::Element {
            element,
            parent: None,
        } if element == failed
    ));
    assert_eq!(owner.layout_builder_count(), 1);
    assert!(tree.contains(scope));
    assert_eq!(owner.pending_rebuild_reasons(replacement), None);
    assert_eq!(owner.dirty_count(), 0);
    assert!(owner.take_recovered_panics().is_empty());
    assert!(!owner.service_layout_builders(&mut tree, &pipeline));
    assert_eq!(
        tree.get(scope).expect("scope root stays live").child_ids(),
        &[replacement]
    );
}

#[test]
fn repartition_walks_each_ancestor_once() {
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let root = tree.mount_root(&TestView.boxed(), &mut owner.element_owner_mut());
    settle_initial_builds(&mut tree, &mut owner);
    let scope = insert_child(&mut tree, &mut owner, root, 0);
    let mut chain = vec![scope];
    for _ in 0..20 {
        let parent = *chain.last().expect("chain starts at the scope");
        chain.push(insert_child(&mut tree, &mut owner, parent, 0));
    }
    settle_initial_builds(&mut tree, &mut owner);
    let _cell = owner.register_layout_builder_for_test(RenderId::new(72), scope);
    for &element in &chain[1..] {
        tree.mark_needs_build(element);
        let depth = tree.get(element).expect("chain element is live").depth();
        owner.schedule_build_for(element, depth, RebuildReason::StateChange);
    }

    let live_scopes = owner.live_layout_scope_ids(&tree);
    BuildOwner::take_layout_scope_hops();
    owner.repartition_dirty(&tree, &live_scopes);

    assert_eq!(owner.ready_layout_scopes(), [scope]);
    assert!(
        BuildOwner::take_layout_scope_hops() <= chain.len(),
        "each element of the chain is walked once, not once per dirty descendant"
    );
}

#[test]
fn build_scope_drain_retains_scope_memo_across_pops() {
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let root = tree.mount_root(&TestView.boxed(), &mut owner.element_owner_mut());
    settle_initial_builds(&mut tree, &mut owner);
    // Register a live LayoutBuilder scope under `root`, and mount a separate 20-node global chain
    // beside it so `owner.build_scope` runs `BuildScopeTarget::Global` across all 20 pops.
    let scope = insert_child(&mut tree, &mut owner, root, 0);
    let mut chain = Vec::with_capacity(20);
    let mut parent = root;
    for slot in 0..20 {
        let child_slot = usize::from(slot == 0);
        let child = insert_child(&mut tree, &mut owner, parent, child_slot);
        chain.push(child);
        parent = child;
    }
    settle_initial_builds(&mut tree, &mut owner);
    let _cell = owner.register_layout_builder_for_test(RenderId::new(73), scope);

    for &element in &chain {
        tree.mark_needs_build(element);
        let depth = tree.get(element).expect("chain element is live").depth();
        owner.schedule_build_for(element, depth, RebuildReason::StateChange);
    }

    BuildOwner::take_layout_scope_hops();
    owner.build_scope(&mut tree);
    let hops = BuildOwner::take_layout_scope_hops();
    assert_eq!(owner.dirty_count(), 0);
    assert!(
        hops <= chain.len() + 2,
        "expected O(D + ancestors) hops across full build_scope drain, got {hops}"
    );
}

