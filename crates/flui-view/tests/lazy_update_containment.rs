//! Lazy sliver update containment: a resident a delegate returns as a render view directly,
//! whose render object hook panics as it builds, is replaced by an error view at its
//! logical index while the rest of the band and the frame carry on.

use std::{any::TypeId, rc::Rc};

use flui_foundation::geometry::{AxisDirection, Size};
use flui_foundation::{ElementId, RebuildReason};
use flui_objects::{RenderSizedBox, RenderViewport};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::lazy::LazySlot;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::SceneHost;
use flui_rendering::view::{ScrollPosition, ViewportOffset};
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook, RecoveredAt};
use flui_view::element::SliverList;
use flui_view::{BoxedView, ErrorView, ErrorViewBuilder, RenderView, View, ViewExt};

use crate::dense_reconcile_containment::first_render_descendant;
use crate::failed_inserts::NoElementError;

const ITEM_COUNT: usize = 3;
const PANICKING_INDEX: usize = 1;
pub(crate) const ITEM_EXTENT: f64 = 20.0;

/// A box viewport over lazy lists.
#[derive(Clone)]
pub(crate) struct LazyViewport {
    /// How far the viewport is scrolled.
    pub(crate) pixels: f64,
    pub(crate) slivers: Vec<SliverList>,
}

impl RenderView for LazyViewport {
    type Protocol = BoxProtocol;
    type RenderObject = RenderViewport;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        let mut viewport = RenderViewport::new(AxisDirection::TopToBottom);
        let _ = viewport.set_offset(ScrollPosition::fixed(self.pixels));
        viewport
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        if render_object.offset().pixels() == self.pixels {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            render_object.set_offset(ScrollPosition::fixed(self.pixels))
        }
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for sliver in &self.slivers {
            visitor(&sliver.clone().boxed());
        }
    }
}

impl View for LazyViewport {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// The item the delegate returns: a render view with no composite above it, whose
/// render object hook `fails` names panics when it is the panicking index.
#[derive(Clone)]
struct LazyRenderItem {
    /// `Mount` for `create_render_object`, `Update` for `update_render_object`.
    fails: Option<LifecycleHook>,
}

impl RenderView for LazyRenderItem {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        assert!(
            self.fails != Some(LifecycleHook::Mount),
            "lazy create_render_object panic"
        );
        RenderSizedBox::new(None, Some(ITEM_EXTENT))
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        assert!(
            self.fails != Some(LifecycleHook::Update),
            "lazy update_render_object panic"
        );
        render_object.set_size(None, Some(ITEM_EXTENT))
    }
}

impl View for LazyRenderItem {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A fresh builder delegate on every call, so each root update refreshes the residents.
fn lazy_viewport(fails: Option<LifecycleHook>) -> LazyViewport {
    let builder = Rc::new(move |index: usize| -> Option<BoxedView> {
        (index < ITEM_COUNT).then(|| {
            LazyRenderItem {
                fails: fails.filter(|_| index == PANICKING_INDEX),
            }
            .boxed()
        })
    });
    LazyViewport {
        pixels: 0.0,
        slivers: vec![SliverList::new(ITEM_COUNT, ITEM_EXTENT, builder)],
    }
}

fn run_frame(
    scene: &mut SceneHost,
    tree: &mut ElementTree,
    owner: &mut BuildOwner,
    pipeline: &PipelineCell,
) {
    scene
        .drive_cell(pipeline, |writer| {
            owner.run_frame_with_layout_builders(tree, pipeline, writer)
        })
        .0
        .expect("the lazy viewport frame must complete");
}

fn update_root(
    tree: &mut ElementTree,
    owner: &mut BuildOwner,
    root: ElementId,
    view: &LazyViewport,
) {
    tree.update(root, view, &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, RebuildReason::ParentUpdate);
    owner.build_scope(tree);
}

/// The host of the viewport's list at `place`: its dense child there.
fn sliver_host(tree: &ElementTree, root: ElementId, place: usize) -> ElementId {
    tree.get(root).expect("live viewport").child_ids()[place]
}

/// `(logical index, element, view type)` for every element parented on the sliver host, which
/// answers the index: the tree slot of a lazy child holds none.
fn residents(tree: &ElementTree, host: ElementId) -> Vec<(usize, ElementId, TypeId)> {
    let sliver = tree.get(host).expect("live host").element();
    let mut residents: Vec<_> = tree
        .iter_nodes()
        .filter(|(_, node)| node.parent() == Some(host))
        .map(|(id, node)| {
            let index = index_of(sliver.lazy_slot_of(id));
            (index, id, node.element().view_type_id())
        })
        .collect();
    residents.sort_by_key(|(index, _, _)| *index);
    residents
}

/// The logical index `slot` holds.
pub(crate) fn index_of(slot: Option<LazySlot>) -> usize {
    let Some(LazySlot::Index(slot)) = slot else {
        panic!("a child of a lazy list has an index: {slot:?}");
    };
    slot.logical
}

fn assert_item_residents(tree: &ElementTree, host: ElementId) -> Vec<ElementId> {
    let residents = residents(tree, host);
    assert_eq!(
        residents
            .iter()
            .map(|(index, _, view_type_id)| (*index, *view_type_id))
            .collect::<Vec<_>>(),
        (0..ITEM_COUNT)
            .map(|index| (index, TypeId::of::<LazyRenderItem>()))
            .collect::<Vec<_>>(),
        "every logical index holds exactly one item resident"
    );
    residents.into_iter().map(|(_, id, _)| id).collect()
}

/// A viewport over a lazy list, after its first frame.
pub(crate) struct LazyList {
    scene: SceneHost,
    pub(crate) pipeline: PipelineCell,
    pub(crate) owner: BuildOwner,
    pub(crate) tree: ElementTree,
    root: ElementId,
    /// The host of the first list, whose residents the delegate returns.
    pub(crate) host: ElementId,
}

impl LazyList {
    fn first_frame(fails: Option<LifecycleHook>) -> Self {
        Self::over(&lazy_viewport(fails))
    }

    /// `viewport`, 200 pixels high, mounted and laid out.
    pub(crate) fn over(viewport: &LazyViewport) -> Self {
        let mut scene = SceneHost::new();
        let pipeline = PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ));
        let mut owner = BuildOwner::new();
        let mut tree = ElementTree::new();
        let root = tree.mount_root_with_pipeline_owner(
            &viewport.clone().boxed(),
            Some(pipeline.clone()),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        let render_root = tree
            .get(root)
            .and_then(|node| node.element().render_id())
            .expect("the viewport owns its render object");
        pipeline.with_mut(|pipeline_owner| {
            pipeline_owner.set_root_id(Some(render_root));
            pipeline_owner
                .set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 200.0))));
        });
        run_frame(&mut scene, &mut tree, &mut owner, &pipeline);
        let host = sliver_host(&tree, root, 0);
        Self {
            scene,
            pipeline,
            owner,
            tree,
            root,
            host,
        }
    }

    /// Hands the viewport a new delegate, which refreshes every resident inside
    /// the frame's lazy service pass.
    fn frame(&mut self, fails: Option<LifecycleHook>) {
        self.show(&lazy_viewport(fails));
    }

    /// Replaces the viewport and lays the frame out.
    pub(crate) fn show(&mut self, viewport: &LazyViewport) {
        update_root(&mut self.tree, &mut self.owner, self.root, viewport);
        self.run_frame();
    }

    /// A frame that changes no view.
    pub(crate) fn run_frame(&mut self) {
        run_frame(
            &mut self.scene,
            &mut self.tree,
            &mut self.owner,
            &self.pipeline,
        );
    }

    /// `(logical index, element, view type)` for every resident of the first list.
    pub(crate) fn residents(&self) -> Vec<(usize, ElementId, TypeId)> {
        self.residents_of(0)
    }

    /// `(logical index, element, view type)` for every resident of the list at `place`.
    pub(crate) fn residents_of(&self, place: usize) -> Vec<(usize, ElementId, TypeId)> {
        residents(&self.tree, sliver_host(&self.tree, self.root, place))
    }

    /// Asserts that the error view stands at the panicking index alone, laid out in the frame that
    /// recovered, and that `hook` was recorded once against the resident it replaced. Answers the
    /// residents by index and the element that failed.
    #[track_caller]
    fn assert_substituted(&mut self, hook: LifecycleHook) -> (Vec<ElementId>, ElementId) {
        let after = residents(&self.tree, self.host);
        assert_eq!(
            after
                .iter()
                .map(|(index, _, view)| (*index, *view))
                .collect::<Vec<_>>(),
            (0..ITEM_COUNT)
                .map(|index| match index {
                    PANICKING_INDEX => (index, TypeId::of::<ErrorView>()),
                    _ => (index, TypeId::of::<LazyRenderItem>()),
                })
                .collect::<Vec<_>>(),
            "the band keeps one resident per index, and the panicking one is the error view"
        );
        let after: Vec<ElementId> = after.into_iter().map(|(_, id, _)| id).collect();
        let substitute = after[PANICKING_INDEX];
        let substitute_render =
            first_render_descendant(&self.tree, substitute).expect("the error view renders");
        let substitute_size = self.pipeline.with(|pipeline_owner| {
            pipeline_owner
                .render_tree()
                .get(substitute_render)
                .and_then(flui_rendering::storage::RenderNode::geometry_box)
        });
        assert!(
            substitute_size.is_some_and(|size| size.is_finite() && !size.is_zero_area()),
            "the error view is laid out in the frame that recovered: {substitute_size:?}"
        );

        let recovered = self.owner.take_recovered_panics();
        let [panic] = &recovered[..] else {
            panic!("one hook panic records once: {recovered:?}");
        };
        assert_eq!(panic.hook, hook);
        assert_eq!(panic.view_type_id, TypeId::of::<LazyRenderItem>());
        let RecoveredAt::Substituted {
            element: Some(failed),
            substitute: recorded_substitute,
            parent,
            slot,
            lazy_slot,
            ..
        } = panic.at
        else {
            panic!("the panic names a substituted resident: {:?}", panic.at);
        };
        assert_eq!(
            (recorded_substitute, parent, slot, index_of(lazy_slot)),
            (substitute, self.host, 0, PANICKING_INDEX),
            "the panic names the substitute and its logical index"
        );
        assert!(
            self.tree.get(failed).is_none(),
            "the failed resident is freed"
        );
        (after, failed)
    }

    /// Asserts that a delegate whose items do not fail replaces the error view, and that the other
    /// residents of `failed` keep their elements: the residency map follows the substitute.
    #[track_caller]
    fn assert_heals(&mut self, failed: &[ElementId]) {
        self.frame(None);
        let healed = assert_item_residents(&self.tree, self.host);
        assert!(
            self.tree.get(failed[PANICKING_INDEX]).is_none(),
            "the substitute is evicted"
        );
        for index in (0..ITEM_COUNT).filter(|index| *index != PANICKING_INDEX) {
            assert_eq!(
                healed[index], failed[index],
                "healthy index {index} keeps its element"
            );
        }
        assert!(self.owner.take_recovered_panics().is_empty());
    }
}

/// A resident whose `create_render_object` panics as the frame's service pass first builds it.
pub(crate) fn lazy_render_create_panic_substitutes_at_its_logical_index() {
    let mut list = LazyList::first_frame(Some(LifecycleHook::Mount));
    let (after, _) = list.assert_substituted(LifecycleHook::Mount);
    list.assert_heals(&after);
}

/// A resident whose `update_render_object` panics as it rebuilds from a new delegate.
pub(crate) fn lazy_render_update_panic_substitutes_at_its_logical_index() {
    let mut list = LazyList::first_frame(None);
    let before = assert_item_residents(&list.tree, list.host);
    assert!(list.owner.take_recovered_panics().is_empty());

    list.frame(Some(LifecycleHook::Update));

    let (after, failed) = list.assert_substituted(LifecycleHook::Update);
    assert_eq!(failed, before[PANICKING_INDEX]);
    for index in (0..ITEM_COUNT).filter(|index| *index != PANICKING_INDEX) {
        assert_eq!(
            after[index], before[index],
            "healthy index {index} keeps its element"
        );
    }
    list.assert_heals(&after);
}

/// An error view that fails as it is mounted or built leaves the logical index vacant, and the next
/// frame asks the delegate for the item again.
pub(crate) fn lazy_error_view_that_fails_too_leaves_its_index_to_the_item() {
    let no_element: ErrorViewBuilder = |_| NoElementError.boxed();
    let no_render_object: ErrorViewBuilder = |_| {
        LazyRenderItem {
            fails: Some(LifecycleHook::Mount),
        }
        .boxed()
    };
    assert_failed_error_view_leaves_its_index(no_element, "the error view has no element");
    assert_failed_error_view_leaves_its_index(no_render_object, "lazy create_render_object panic");
}

/// The case of [`lazy_error_view_that_fails_too_leaves_its_index_to_the_item`] whose error view is
/// `error_view`, which fails with `message`.
#[track_caller]
fn assert_failed_error_view_leaves_its_index(error_view: ErrorViewBuilder, message: &str) {
    let mut list = LazyList::first_frame(None);
    let before = assert_item_residents(&list.tree, list.host);
    let elements = list.tree.len();
    list.owner.capabilities_mut().error_view_builder = Some(error_view);

    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        list.frame(Some(LifecycleHook::Update));
    }))
    .expect_err("the panic of the error view goes on");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some(message)
    );
    let left: Vec<usize> = residents(&list.tree, list.host)
        .into_iter()
        .map(|(index, _, _)| index)
        .collect();
    assert_eq!(
        left,
        (0..ITEM_COUNT)
            .filter(|index| *index != PANICKING_INDEX)
            .collect::<Vec<_>>()
    );
    assert_eq!(list.tree.len(), elements - 1);
    let _ = list.owner.take_recovered_panics();

    // The delegate stays: its item at the index fails to update, and is created again.
    list.run_frame();

    let after = assert_item_residents(&list.tree, list.host);
    for index in (0..ITEM_COUNT).filter(|index| *index != PANICKING_INDEX) {
        assert_eq!(
            after[index], before[index],
            "index {index} keeps its element"
        );
    }
}
