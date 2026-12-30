use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use flui_foundation::geometry::Size;
use flui_foundation::{ElementId, Leaf, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::lazy::IndexBand;
use flui_rendering::lazy::LazySlot;
use flui_rendering::parent_data::SliverSlot;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::{BoxLayoutContext, parent_data::BoxParentData, traits::RenderBox};

use super::{ChildSource, KeyLookup, LazyChildren, ServiceScope};
use crate::element::child_manager::ServicePass;
use crate::owner::RecoveredAt;
use crate::view::{RenderView, View, ViewExt};
use crate::{BoxedView, GlobalKey};
use crate::{owner::BuildOwner, tree::ElementTree};

/// A minimal render-bearing leaf view used as both host and child in these
/// tests — mirrors the `SizedBoxView` in `view/render.rs` tests.
#[derive(Clone)]
struct LeafBox {
    side: f64,
}

impl RenderView for LeafBox {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::new(Some(self.side), Some(self.side))
    }

    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_size(Some(self.side), Some(self.side))
    }
}

impl View for LeafBox {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }
}

/// Like [`LeafBox`] but carries a [`GlobalKey`] so `tree.remove` soft-removes
/// it into the inactive queue instead of freeing the slab entry immediately.
/// Used to test the globally-keyed eviction → `finalize_tree` → slab-free path.
#[derive(Clone)]
struct GlobalKeyedLeafBox {
    side: f64,
    key: GlobalKey<Self>,
    detach_count: Arc<AtomicUsize>,
}

#[derive(Debug)]
struct DetachCountingBox {
    side: f64,
    detach_count: Arc<AtomicUsize>,
}

impl flui_foundation::inspect::Inspect for DetachCountingBox {
    fn kind(&self) -> &'static str {
        "DetachCountingBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for DetachCountingBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Size::new(self.side, self.side))
    }

    fn detach(&mut self) {
        self.detach_count.fetch_add(1, Ordering::SeqCst);
    }
}

impl RenderView for GlobalKeyedLeafBox {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = DetachCountingBox;

    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        DetachCountingBox {
            side: self.side,
            detach_count: Arc::clone(&self.detach_count),
        }
    }

    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.side = self.side;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }
}

impl View for GlobalKeyedLeafBox {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// Mount a render-bearing host root wired to a fresh `PipelineOwner`, and
/// return everything the tests drive `LazyChildren` against.
fn host_tree() -> (
    ElementTree,
    BuildOwner,
    PipelineCell,
    flui_foundation::ElementId,
) {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut build_owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let host = tree.mount_root_with_pipeline_owner(
        &LeafBox { side: 10.0 }.boxed(),
        Some(pipeline.clone()),
        &mut build_owner.element_owner_mut(),
    );
    build_owner.build_alone(&mut tree, host);
    (tree, build_owner, pipeline, host)
}

/// What one service of a test's host is asked for.
pub(super) struct Request<'a> {
    pub(super) region: IndexBand,
    pub(super) wanted: &'a [usize],
    pub(super) builder: &'a dyn Fn(usize) -> Option<BoxedView>,
    pub(super) find: Option<&'a KeyLookup<'a, usize>>,
}

/// Runs `run` over `children` as a service of `host` does, with `request`'s delegate as a source
/// of a hundred items, which may hold no item at some index.
pub(super) fn in_service<T>(
    children: &mut LazyChildren<usize>,
    host: ElementId,
    tree: &mut ElementTree,
    owner: &mut BuildOwner,
    request: &Request<'_>,
    run: impl FnOnce(
        &mut LazyChildren<usize>,
        IndexBand,
        &ChildSource<'_, usize>,
        &mut ServiceScope<'_, '_>,
    ) -> T,
) -> T {
    children.begin().extend_from_slice(request.wanted);
    run(
        children,
        request.region,
        &ChildSource {
            builder: request.builder,
            find_key: request.find,
            holds: &|index| index < 100,
            slot_of: &|index| LazySlot::Index(SliverSlot::identity(index)),
            ends_at_decline: false,
        },
        &mut ServiceScope {
            host,
            host_view_type: std::any::TypeId::of::<LeafBox>(),
            tree,
            owner: &mut owner.element_owner_mut(),
        },
    )
}

/// Builds `view` at `index` of `children`, which may hold every index.
pub(super) fn build_at(
    children: &mut LazyChildren<usize>,
    index: usize,
    view: &BoxedView,
    host: ElementId,
    tree: &mut ElementTree,
    owner: &mut BuildOwner,
) -> ElementId {
    let request = Request {
        region: IndexBand::new(0..100),
        wanted: &[index],
        builder: &|_| Some(view.clone()),
        find: None,
    };
    let built = in_service(children, host, tree, owner, &request, serve);
    assert!(built, "index {index} is built");
    child_at(children, index).expect("a built child stands at its index")
}

/// The child at `index`.
pub(super) fn child_at(children: &LazyChildren<usize>, index: usize) -> Option<ElementId> {
    children
        .residents
        .iter()
        .find(|resident| resident.key == index)
        .map(|resident| resident.child)
}

/// A GlobalKey moving between two lazy hosts preserves the element's
/// identity and updates its parent. Lazy hosts keep resident children in
/// `LazyChildren`, so relocation must not require membership in the
/// donor's dense `child_ids` list. The mount supplies the reconciliation guard
/// needed to move the child's render subtree.
fn a_global_key_moving_between_lazy_hosts_relocates_instead_of_panicking() {
    let (mut tree, mut build_owner, _pipeline, host_a) = host_tree();
    let host_b = tree.insert(
        &LeafBox { side: 10.0 }.boxed(),
        host_a,
        1,
        &mut build_owner.element_owner_mut(),
    );

    let keyed_item = GlobalKeyedLeafBox {
        side: 4.0,
        key: GlobalKey::<GlobalKeyedLeafBox>::new(),
        detach_count: Arc::new(AtomicUsize::new(0)),
    };

    let mut list_a = LazyChildren::new();
    let first = build_at(
        &mut list_a,
        0,
        &keyed_item.clone().boxed(),
        host_a,
        &mut tree,
        &mut build_owner,
    );

    // The same key surfacing under a different lazy host — a keyed item
    // scrolled from one list into another.
    let mut list_b = LazyChildren::new();
    let moved = build_at(
        &mut list_b,
        0,
        &keyed_item.boxed(),
        host_b,
        &mut tree,
        &mut build_owner,
    );

    assert_eq!(
        moved, first,
        "the keyed child must relocate, preserving element identity, not mount a duplicate"
    );
    assert_eq!(
        tree.get(moved).and_then(crate::tree::ElementNode::parent),
        Some(host_b),
        "the relocated child must be reparented onto the new host"
    );
}

/// A `GlobalKey`'d stateful item whose `ViewState::activate` panics once
/// armed — the retake half of a mount that runs *before* the retake's own
/// `update`, so this exercises the containment window's earlier half
/// (the `Retaken` report is written before `activate_subtree` runs, so
/// the undo always has a relocated element to act on).
#[derive(Clone, crate::StatefulView)]
struct GlobalKeyedPanicsOnActivate {
    #[view(key)]
    key: GlobalKey<Self>,
    armed: Arc<std::sync::atomic::AtomicBool>,
}

struct GlobalKeyedPanicsOnActivateState {
    armed: Arc<std::sync::atomic::AtomicBool>,
}

impl crate::StatefulView for GlobalKeyedPanicsOnActivate {
    type State = GlobalKeyedPanicsOnActivateState;

    fn create_state(&self, _ctx: &dyn crate::LifecycleContext) -> Self::State {
        GlobalKeyedPanicsOnActivateState {
            armed: Arc::clone(&self.armed),
        }
    }
}

impl crate::ViewState<GlobalKeyedPanicsOnActivate> for GlobalKeyedPanicsOnActivateState {
    fn build(
        &self,
        _view: &GlobalKeyedPanicsOnActivate,
        _ctx: &dyn crate::BuildContext,
    ) -> impl crate::IntoView {
        LeafBox { side: 4.0 }
    }

    fn activate(&mut self) {
        assert!(
            !self.armed.load(std::sync::atomic::Ordering::SeqCst),
            "retake activate boom"
        );
    }
}

/// A panic in `activate_subtree` (not the retake's `update`) is undone
/// too. Before the `Retaken` write moved ahead of `activate_subtree`, it
/// ran AFTER it instead, so an `activate` panic left the relocated
/// element live and reparented but reported nowhere: the undo found
/// nothing armed and removed nothing, stranding it.
fn a_panicking_activate_removes_the_reactivated_element_instead_of_stranding_it() {
    let (mut tree, mut build_owner, _pipeline, host) = host_tree();
    let pre_mount_count = tree.len();
    let item = GlobalKeyedPanicsOnActivate {
        key: GlobalKey::<GlobalKeyedPanicsOnActivate>::new(),
        armed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };

    let mut children = LazyChildren::new();
    let first = build_at(
        &mut children,
        0,
        &item.clone().boxed(),
        host,
        &mut tree,
        &mut build_owner,
    );
    // Drive the first build so `init_state` actually runs before the
    // retake — `StatefulBehavior::on_activate` is
    // gated on a completed `init_state` (the guaranteed
    // `init_state` -> `activate` ordering), so an item that was only
    // mounted, never built, never runs its `activate` callback (and
    // this fixture's induced panic would never fire).
    build_owner.build_scope(&mut tree);

    // Evict: the `GlobalKey` makes this a soft removal, so the element
    // waits in the inactive queue for a retake instead of being freed.
    let evict_all = Request {
        region: IndexBand::default(),
        wanted: &[],
        builder: &|_| None,
        find: None,
    };
    in_service(
        &mut children,
        host,
        &mut tree,
        &mut build_owner,
        &evict_all,
        serve,
    );
    assert!(
        tree.get(first).is_some(),
        "a globally-keyed eviction is a soft removal — the slab entry survives"
    );

    item.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    // Built again at a DIFFERENT index within the same frame: the retake
    // still resolves by GlobalKey, not by index.
    let recovered = build_at(
        &mut children,
        1,
        &item.clone().boxed(),
        host,
        &mut tree,
        &mut build_owner,
    );

    assert_ne!(
        recovered, first,
        "the reactivated element was removed, not handed back broken"
    );
    assert!(
        tree.get(first).is_none(),
        "the half-activated element must not stay parented under the host"
    );
    assert!(
        build_owner.element_for_global_key(&item.key).is_none(),
        "the GlobalKey registration must not still resolve to the removed element"
    );
    assert_eq!(
        tree.get(recovered)
            .expect("a live element")
            .element()
            .view_type_id(),
        std::any::TypeId::of::<crate::view::ErrorView>(),
        "the index carries the error view"
    );
    assert_eq!(
        tree.len(),
        pre_mount_count + 1,
        "only the substitute error view remains — the stranded original is gone"
    );

    let recovered_panics = build_owner.take_recovered_panics();
    assert_eq!(
        recovered_panics.len(),
        1,
        "exactly one panic must be recorded, not double-counted across the retake \
             and its substitute mount"
    );
    assert_eq!(
        recovered_panics[0].hook,
        crate::owner::LifecycleHook::Activate
    );
    // `StatefulBehavior::on_activate` catches its OWN panic and records
    // it under its own accurate identity — `first`,
    // the retaken candidate itself, since `activate` panicked on the
    // candidate's own state, not a descendant's — then re-raises so
    // the retake window still observes the unwind. Without that
    // behavior-level catch the retake window one level up would be the
    // only thing to record it, and could only name the retake as a
    // `Substituted { element: Some(first), .. }` (a coarser identity
    // than the element whose hook actually panicked, which differs from
    // `first` when the panic comes from a descendant's `activate`).
    assert!(matches!(
        recovered_panics[0].at,
        RecoveredAt::Element {
            element,
            parent: None,
            ..
        } if element == first
    ));
}

/// A service mounts what it builds, so a wanted item whose builder panics gets its error view and
/// is recorded once, at the position it was built for.
#[test]
fn service_records_a_requested_panicking_item_as_one_lazy_delegate_panic() {
    let (mut tree, mut build_owner, _pipeline, host) = host_tree();
    let mut children = LazyChildren::new();
    let request = Request {
        region: IndexBand::new(0..3),
        wanted: &[1],
        builder: &|index| {
            assert_ne!(index, 1, "requested item builder panic");
            Some(LeafBox { side: 1.0 }.boxed())
        },
        find: None,
    };
    let worked = in_service(
        &mut children,
        host,
        &mut tree,
        &mut build_owner,
        &request,
        serve,
    );

    assert!(worked, "the substituted item was mounted");
    let recovered = build_owner.take_recovered_panics();
    assert_eq!(recovered.len(), 1, "one builder call yields one record");
    assert_eq!(recovered[0].hook, crate::owner::LifecycleHook::Build);
    assert!(matches!(
        recovered[0].at,
        RecoveredAt::LazyDelegate {
            host: recorded_host,
            slot: Some(slot),
            ..
        } if recorded_host == host && slot == LazySlot::Index(SliverSlot::identity(1))
    ));
}

#[test]
fn lazy_children_global_key_matrix() {
    crate::table_test::run_table(
        "lazy_children_global_key_matrix",
        &[
            (
                "a_global_key_moving_between_lazy_hosts_relocates_instead_of_panicking",
                a_global_key_moving_between_lazy_hosts_relocates_instead_of_panicking as fn(),
            ),
            (
                "a_panicking_activate_removes_the_reactivated_element_instead_of_stranding_it",
                a_panicking_activate_removes_the_reactivated_element_instead_of_stranding_it
                    as fn(),
            ),
        ],
    );
}

/// A service that takes the demand and builds.
pub(super) fn serve(
    children: &mut LazyChildren<usize>,
    region: IndexBand,
    source: &ChildSource<'_, usize>,
    scope: &mut ServiceScope<'_, '_>,
) -> bool {
    children.serve(ServicePass::Build, region, source, scope)
}
