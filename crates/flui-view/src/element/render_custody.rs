//! An element's custody of one render object: its creation and insertion at
//! the element's first build, the configuration pushed into it at each later
//! one, and its removal.
//!
//! Every behavior that owns a render object goes through these
//! functions, so the insertion order, the panic containment and the removal
//! are written once. What differs between behaviors is only who answers the
//! hooks: a [`RenderView`] itself, or the state of a
//! [`StatefulRenderView`](crate::StatefulRenderView).

use std::any::{Any, TypeId};

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;
use flui_interaction::pointer::{InteractionDispatchHandle, TargetMark};
use flui_rendering::{
    RenderUpdateImpact,
    pipeline::{InsertedRenderObject, PipelineCell},
    protocol::Protocol,
    traits::RenderObject as RenderObjectTrait,
};

use super::{
    arity::ElementArity,
    generic::{Building, CoreState, ElementCore},
};
use crate::{
    RenderObjectContext, RenderView,
    owner::LifecycleHook,
    tree::{ElementTree, RenderPlace, contain_cleanup, stamp_lazy_slot},
    view::RenderUpdate,
};

/// Creates the element's render object with `create`, configured in full, and
/// inserts it into the render tree under the element's render parent.
///
/// It runs in the element's first build, so the context carries the borrowed
/// tree and `create` reads the same inherited values a later
/// [`push`] would.
///
/// `slot` is the behavior's render id, the one name of the created render
/// object. Where this returns the panic of a failed creation, a render object
/// that stands in the tree is there under `slot`: the caller takes it out the
/// way an unmount does ([`unmount`]), so that the release hook of the view
/// meets what `create` registered, and then goes on with the panic. The next
/// build of the element finds `slot` empty and creates another one.
///
/// `create` is user code, and so is the `attach` of what it returns. A panic of
/// either is staged as [`push`] stages one of `update`, so the `build_scope`
/// seam gives the element's place to the registered `ErrorView`. No object
/// stands in the tree then, since the insertion takes back the one it refuses,
/// and the release hook has nothing to run on: the targets `create` registered
/// in the interaction lane are withdrawn here.
///
/// The wake of the host the insertion sends is the host's, and the parent data
/// is an ancestor's (`Expanded`, `Positioned`). A panic there is not this
/// element's failure: it is not staged, and the element stays queued. The wake
/// comes first, so its panic is the one that goes on, whatever panics after it.
///
/// An element with no `PipelineOwner` in scope (a render-less unit test tree)
/// creates nothing.
pub(crate) fn create<V, A, R, P>(
    slot: &mut Option<RenderId>,
    core: &ElementCore<V, A>,
    owner: &mut crate::ElementOwner<'_>,
    create: impl Fn(&RenderObjectContext<'_>) -> R,
) -> Result<(), FirstPanic>
where
    V: Clone + 'static,
    A: ElementArity,
    R: RenderObjectTrait<P>,
    P: Protocol,
    flui_rendering::storage::RenderNode: From<Box<dyn RenderObjectTrait<P>>>,
{
    create_boxed(slot, core.building(), owner, &|ctx| Box::new(create(ctx)))
}

/// The part of [`create`] that names neither the view nor the render object,
/// compiled once per protocol (ADR-0405).
#[inline(never)]
fn create_boxed<P>(
    slot: &mut Option<RenderId>,
    element: Building<'_>,
    owner: &mut crate::ElementOwner<'_>,
    create: &dyn Fn(&RenderObjectContext<'_>) -> Box<dyn RenderObjectTrait<P>>,
) -> Result<(), FirstPanic>
where
    P: Protocol,
    flui_rendering::storage::RenderNode: From<Box<dyn RenderObjectTrait<P>>>,
{
    let core = element.core;
    let Some(pipeline_owner) = core.pipeline_owner.as_ref() else {
        created_without_pipeline_owner();
        return Ok(());
    };
    let ctx = context(core, owner);
    let tree = owner.build_view.map(|handle| handle.tree);
    let lane = owner.interaction_dispatch.as_ref();
    let registered = lane.and_then(InteractionDispatchHandle::target_mark);
    let mut caught = FirstPanic::new();
    let mut wake = FirstPanic::new();
    let inserted =
        caught.contain(|| insert(slot, core, tree, pipeline_owner, create(&ctx), &mut wake));
    let Some(place) = inserted else {
        if wake.is_held() {
            return Err(wake);
        }
        if slot.is_none() {
            withdraw_targets(lane, registered);
        }
        stage_hook_panic(
            core,
            owner,
            element.view_type,
            LifecycleHook::Mount,
            "creating the render object of RenderElement",
            &caught,
        );
        return Err(caught);
    };
    take_parent_data(*slot, core, tree, place, wake)
}

/// Withdraws what a failed creation or update registered in the
/// interaction lane since `registered`. The render object is what would have
/// released it. A copy of a target the view keeps elsewhere, as in the state of
/// the element above, answers from then on that the target is gone.
#[inline(never)]
#[cold]
fn withdraw_targets(lane: Option<&InteractionDispatchHandle>, registered: Option<TargetMark>) {
    if let (Some(lane), Some(registered)) = (lane, registered) {
        // The captures of the handlers are dropped here.
        contain_cleanup(|| lane.withdraw_targets_since(registered));
    }
}

#[inline(never)]
#[cold]
fn created_without_pipeline_owner() {
    tracing::warn!("a render element was built without a PipelineOwner");
}

/// Gives the created render object the parent data of the `ParentDataView` it
/// stands under, if any, and answers the first panic of what followed the
/// insertion: `wake`, or one of the parent data.
#[inline(never)]
fn take_parent_data(
    created: Option<RenderId>,
    core: &CoreState,
    tree: Option<&ElementTree>,
    place: RenderPlace,
    wake: FirstPanic,
) -> Result<(), FirstPanic> {
    let mut caught = wake;
    if place.parent_data.is_some()
        && let (Some(tree), Some(id), Some(render_id), Some(pipeline_owner)) =
            (tree, core.self_id, created, core.pipeline_owner.as_ref())
    {
        caught.contain(|| tree.contribute_parent_data(id, render_id, place, pipeline_owner));
    }
    if caught.is_held() {
        return Err(caught);
    }
    Ok(())
}

/// The view-independent half of [`create`], compiled once per protocol:
/// inserts the created render object at its place in the render tree, which
/// `tree` answers (`ElementTree::render_place`), and returns that place. A panic
/// of the host's wake is held in `wake`, where a later one does not reach it.
#[inline(never)]
fn insert<P>(
    slot: &mut Option<RenderId>,
    core: &CoreState,
    tree: Option<&ElementTree>,
    pipeline_owner: &PipelineCell,
    render_object: Box<dyn RenderObjectTrait<P>>,
    wake: &mut FirstPanic,
) -> RenderPlace
where
    P: Protocol,
    flui_rendering::storage::RenderNode: From<Box<dyn RenderObjectTrait<P>>>,
{
    let place = tree
        .zip(core.self_id)
        .map_or_else(RenderPlace::default, |(tree, id)| tree.render_place(id));
    // Asked before anything enters the render tree. The host's own service is not on the stack:
    // a service mounts and updates its children, and a first build runs after it.
    let lazy_slot = tree.and_then(|tree| tree.lazy_slot_at(place));
    let parent = place.parent.filter(|&parent| {
        pipeline_owner.with(|pipeline_owner| pipeline_owner.render_tree().contains(parent))
    });
    let InsertedRenderObject {
        id: render_id,
        wake: woken,
    } = match parent {
        Some(parent) => pipeline_owner
            .insert_child_render_object(parent, render_object)
            .expect("BUG: the render parent was found in the tree above"),
        None => pipeline_owner.insert(render_object),
    };
    *slot = Some(render_id);
    wake.absorb(woken);
    if parent.is_none() {
        created_without_render_parent(core, tree, place, render_id);
    }

    pipeline_owner.with_mut(|pipeline_owner| {
        // The node reports where its view was created when an error names it.
        pipeline_owner.set_creation_site(render_id, core.site);

        // The first render descendants of a lazy host's child carry its
        // position the moment they attach, however many composite elements
        // stand between; the render object finds the child of a key through
        // this parent data on every layout.
        if let Some(lazy_slot) = lazy_slot {
            stamp_lazy_slot(pipeline_owner, render_id, lazy_slot);
        }
    });
    tracing::debug!(render_id = ?*slot, "render element created its render object");
    place
}

/// Reports a render object that entered the render tree with no parent under
/// an element that has one.
///
/// A render element under an element-tree parent with an active PipelineOwner
/// must have a render parent in the chain. Without one the render object sits
/// in the render tree with no parent link: present in render space, invisible
/// to layout and paint. The legal bare one (the element-tree root) has no
/// element parent and stays silent; flui-testing's
/// `the_mount_frame_installs_the_render_root_at_the_window_size_and_paints`
/// pins it.
#[cold]
fn created_without_render_parent(
    core: &CoreState,
    tree: Option<&ElementTree>,
    place: RenderPlace,
    render_id: RenderId,
) {
    let Some(element_parent) = tree
        .zip(core.self_id)
        .and_then(|(tree, id)| tree.get(id)?.parent())
    else {
        return;
    };
    tracing::error!(
        element_id = ?core.self_id,
        ?element_parent,
        ?render_id,
        render_parent = ?place.parent,
        "BUG: a render element built under an element-tree parent with an \
         active PipelineOwner has no render parent in the tree, which would \
         orphan the render object"
    );
    debug_assert!(
        place.parent.is_some(),
        "BUG: render element {:?} built under element-tree parent {:?} with \
         an active PipelineOwner has no render ancestor in the chain, which \
         would orphan the render object",
        core.self_id,
        element_parent,
    );
}

/// Hands the live render object to `update` and applies the impact it
/// returns.
///
/// Inside a `build_scope` drain the context carries the borrowed tree, so
/// `RenderObjectContext::depend_on` resolves and records; outside one it is
/// tree-less.
///
/// `update` is user code. It runs contained on the render object checked out of
/// its slot, with no borrow of the pipeline held, and the object is back in its
/// slot before the unwind resumes. A caught panic is staged
/// through the armed lifecycle handoff, so the `build_scope` seam replaces the
/// element with the registered `ErrorView` (ADR-0287) and the half-applied
/// render object goes with it; the impact of a failed update is not applied.
/// With no handoff armed the unwind reaches the caller's own containment window.
pub(crate) fn push<V, A, R>(
    render_id: RenderId,
    core: &ElementCore<V, A>,
    owner: &mut crate::ElementOwner<'_>,
    mut update: impl FnMut(&RenderObjectContext<'_>, &mut R) -> RenderUpdateImpact,
) where
    V: Clone + 'static,
    A: ElementArity,
    R: 'static,
{
    push_any(
        render_id,
        core.state(),
        owner,
        TypeId::of::<V>(),
        TypeId::of::<R>(),
        &mut |ctx, render_object| {
            let render_object = render_object
                .downcast_mut()
                .expect("BUG: the checkout compared the render object's type with R's");
            update(ctx, render_object)
        },
    );
}

/// The part of [`push`] that names neither the view nor the render object,
/// compiled once (ADR-0405).
#[inline(never)]
fn push_any(
    render_id: RenderId,
    core: &CoreState,
    owner: &mut crate::ElementOwner<'_>,
    view_type: TypeId,
    object_type: TypeId,
    update: &mut RenderUpdate<'_, dyn Any>,
) {
    let pipeline_owner = core
        .pipeline_owner
        .as_ref()
        .expect("BUG: an element that owns a render object has a PipelineOwner");
    let ctx = context(core, owner);
    let lane = owner.interaction_dispatch.as_ref();
    let registered = lane.and_then(InteractionDispatchHandle::target_mark);
    let mut caught = FirstPanic::new();
    // The render object is checked out of its tree slot before `update` is
    // invoked, so application code inside it (delegates, replaced values'
    // `Drop`s) runs with no pipeline borrow held.
    let updated =
        pipeline_owner.update_render_object_any(render_id, object_type, &mut |render_object| {
            // A panic here replaces the element with an ErrorView, through the
            // caller; the failed update reports no impact, so none is applied.
            caught
                .contain(|| update(&ctx, render_object))
                .unwrap_or(RenderUpdateImpact::NONE)
        });
    assert!(
        updated.is_some(),
        "BUG: a render element's RenderId must resolve to a live node holding its render \
         object type during update"
    );
    if caught.is_held() {
        withdraw_targets(lane, registered);
        stage_hook_panic(
            core,
            owner,
            view_type,
            LifecycleHook::Update,
            "updating the render object of RenderElement",
            &caught,
        );
        caught.resume();
    }
}

/// Hands the live render object to the update of the element's [`RenderView`], as [`push_lent`]
/// does.
pub(crate) fn push_view<V, A>(
    render_id: RenderId,
    core: &ElementCore<V, A>,
    owner: &mut crate::ElementOwner<'_>,
) where
    V: RenderView,
    A: ElementArity,
{
    push_lent(render_id, core, owner, |apply| {
        core.view().lend_update(apply);
    });
}

/// Hands the live render object to the update that `lend` lends, as [`push`] does.
///
/// What the update of a configuration replaced is held by `lend` and dropped last, with the object
/// back in its slot, its impact applied and no borrow held.
pub(crate) fn push_lent<V, A, R>(
    render_id: RenderId,
    core: &ElementCore<V, A>,
    owner: &mut crate::ElementOwner<'_>,
    lend: impl FnOnce(&mut dyn FnMut(&mut RenderUpdate<'_, R>)),
) where
    V: Clone + 'static,
    A: ElementArity,
    R: 'static,
{
    let mut update_progress = UpdateProgress::Nothing;
    let mut caught = FirstPanic::new();
    caught.contain(|| {
        lend(&mut |update| {
            update_progress = UpdateProgress::Update;
            push(render_id, core, owner, |ctx, render_object| {
                update(ctx, render_object)
            });
            update_progress = UpdateProgress::End;
        });
    });
    if caught.is_held() {
        update_unwound(
            core.state(),
            owner,
            TypeId::of::<V>(),
            update_progress,
            caught,
        );
    }
}

/// How far an update went before it unwound.
#[derive(Clone, Copy)]
enum UpdateProgress {
    /// It failed before the render object was handed to it.
    Nothing,
    /// It failed on the render object.
    Update,
    /// It was applied, and what it replaced panicked in its `Drop`.
    End,
}

/// The failure half of [`push_lent`], compiled once. A failed update goes on, staged for the
/// `ErrorView` of the element here or by [`push`]. After a complete one the failure is recorded, and
/// the element stays, configured by its new view.
#[inline(never)]
#[cold]
fn update_unwound(
    core: &CoreState,
    owner: &mut crate::ElementOwner<'_>,
    view_type: TypeId,
    update_progress: UpdateProgress,
    caught: FirstPanic,
) {
    match update_progress {
        UpdateProgress::Nothing => {
            stage_hook_panic(
                core,
                owner,
                view_type,
                LifecycleHook::Update,
                "updating the render object of RenderElement",
                &caught,
            );
            caught.resume();
        }
        UpdateProgress::Update => caught.resume(),
        UpdateProgress::End => owner.record_hook_panic(
            core.self_id,
            core.site,
            view_type,
            LifecycleHook::Update,
            &caught,
            "dropping what an update of RenderElement replaced",
        ),
    }
}

/// The context lent to `create` and `update`: the borrowed tree inside a
/// drain, tree-less outside one.
fn context<'a>(core: &CoreState, owner: &crate::ElementOwner<'a>) -> RenderObjectContext<'a> {
    match (owner.build_view, core.self_id) {
        (Some(handle), Some(element_id)) => RenderObjectContext::for_rebuild(
            owner.interaction_dispatch.as_ref(),
            Some(owner.reactive),
            handle.tree,
            element_id,
            owner.collects_semantics,
        ),
        _ => RenderObjectContext::new(
            owner.interaction_dispatch.as_ref(),
            Some(owner.reactive),
            owner.collects_semantics,
        ),
    }
}

/// The failure half of [`create`] and [`push`], compiled once: stages the
/// hook's panic for the `build_scope` seam.
#[inline(never)]
#[cold]
fn stage_hook_panic(
    core: &CoreState,
    owner: &mut crate::ElementOwner<'_>,
    view_type: TypeId,
    hook: LifecycleHook,
    context: &'static str,
    caught: &FirstPanic,
) {
    owner.record_armed_lifecycle_panic(core.self_id, core.site, view_type, hook, caught, context);
}

/// Runs `release` on the render object, then removes it and its subtree from
/// the render tree and clears `slot`.
///
/// `release` is user code: it runs contained and with no borrow of the
/// pipeline held, since the object is lent out of its slot for it. Its panic is
/// recorded once the object is removed, which happens whether or not it
/// panicked.
pub(crate) fn unmount<V, A, R>(
    slot: &mut Option<RenderId>,
    core: &ElementCore<V, A>,
    owner: &mut crate::ElementOwner<'_>,
    behavior_name: &'static str,
    release: impl Fn(&RenderObjectContext<'_>, &mut R),
) where
    V: Clone + 'static,
    A: ElementArity,
    R: 'static,
{
    unmount_any(
        slot,
        core.building(),
        owner,
        behavior_name,
        TypeId::of::<R>(),
        &|ctx, render_object| {
            let render_object = render_object
                .downcast_mut()
                .expect("BUG: the checkout compared the render object's type with R's");
            release(ctx, render_object);
        },
    );
}

/// The part of [`unmount`] that names neither the view nor the render object,
/// compiled once (ADR-0405).
///
/// The hook and the removal are one call of the pipeline cell
/// ([`PipelineCell::release_render_object`](flui_rendering::pipeline::PipelineCell::release_render_object)).
/// The removal runs the render object's `detach`; its destructor waits for the
/// frame to end (ADR-0541). A panic of `detach` is recorded like the hook's, once the render object is out of the tree:
/// raised from here, it would leave the element half unmounted, a child of its
/// parent with no render object behind its id.
#[inline(never)]
fn unmount_any(
    slot: &mut Option<RenderId>,
    element: Building<'_>,
    owner: &mut crate::ElementOwner<'_>,
    behavior_name: &'static str,
    object_type: TypeId,
    release: &dyn Fn(&RenderObjectContext<'_>, &mut dyn Any),
) {
    let Building { core, view_type } = element;
    // The unmount hook runs contained; the element still unmounts.
    let mut caught = FirstPanic::new();
    let mut removal = FirstPanic::new();
    if let Some(render_id) = slot.take()
        && let Some(pipeline_owner) = core.pipeline_owner.as_ref()
    {
        let ctx = RenderObjectContext::new(
            owner.interaction_dispatch.as_ref(),
            Some(owner.reactive),
            owner.collects_semantics,
        );
        // The hook runs with no pipeline borrow held. The removal cascades: what is left of the
        // subtree comes down with its node. The dirty entries are evicted and the slots freed
        // here; the render objects wait in the pipeline cell until the frame is out (ADR-0541).
        removal.contain(|| {
            pipeline_owner.release_render_object(render_id, object_type, &mut |render_object| {
                let _ = caught.contain(|| release(&ctx, render_object));
            });
            tracing::debug!(
                "{}::on_unmount removed render_id={:?}",
                behavior_name,
                render_id
            );
        });
    }
    let mut record = |caught: FirstPanic, context: &'static str| {
        owner.record_hook_panic(
            core.self_id,
            core.site,
            view_type,
            LifecycleHook::UnmountRenderObject,
            &caught,
            context,
        );
        // Recorded, the payload is destroyed under containment.
    };
    record(caught, "unmounting the render object of RenderElement");
    record(removal, "removing the render object of RenderElement");
}
