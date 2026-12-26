//! A page of lazy slivers driven one layout pass or one service at a time, which is how a test
//! reads what a host did between two passes of a frame.

use flui_foundation::geometry::{AxisDirection, Size};
use flui_foundation::{ElementId, RebuildReason, RenderId};
use flui_objects::RenderViewport;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::lazy::{LazySlot, lazy_slot_of};
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::SceneHost;

use super::lazy_window::{RenderLazyWindow, with_lazy_window};
use crate::RenderObjectContext;
use crate::element::ElementKind;
use crate::owner::BuildOwner;
use crate::tree::ElementTree;
use crate::view::{BoxedView, RenderView, View, ViewExt};

/// A viewport over `slivers`, top to bottom.
#[derive(Clone)]
struct SliverPage {
    slivers: Vec<BoxedView>,
}

impl RenderView for SliverPage {
    type Protocol = BoxProtocol;
    type RenderObject = RenderViewport;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderViewport {
        RenderViewport::new(AxisDirection::TopToBottom)
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderViewport,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.slivers.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for sliver in &self.slivers {
            visitor(sliver);
        }
    }
}

impl View for SliverPage {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A page, 100 pixels wide and 200 high, and the owners that build and lay it out.
#[derive(Debug)]
pub struct LazyPage {
    /// The render side.
    pub pipeline: PipelineCell,
    /// The build side.
    pub owner: BuildOwner,
    /// The elements.
    pub tree: ElementTree,
    scene: SceneHost,
    root: ElementId,
}

impl LazyPage {
    /// A page of `slivers`, built and not laid out: no lazy host was asked for a child yet.
    #[must_use]
    pub fn new(slivers: Vec<BoxedView>) -> Self {
        let pipeline = PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ));
        let mut owner = BuildOwner::new();
        let mut tree = ElementTree::new();
        let root = tree.mount_root_with_pipeline_owner(
            &SliverPage { slivers }.boxed(),
            Some(pipeline.clone()),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        let render_root = tree.get(root).and_then(|node| node.element().render_id());
        pipeline.with_mut(|pipeline| {
            pipeline.set_root_id(render_root);
            pipeline.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 200.0))));
        });
        Self {
            pipeline,
            owner,
            tree,
            scene: SceneHost::new(),
            root,
        }
    }

    /// Replaces the slivers and builds, without a layout.
    pub fn show(&mut self, slivers: Vec<BoxedView>) {
        self.tree.update(
            self.root,
            &SliverPage { slivers },
            &mut self.owner.element_owner_mut(),
        );
        self.owner
            .schedule_build_for(self.root, 0, RebuildReason::ParentUpdate);
        self.owner.build_scope(&mut self.tree);
    }

    /// Asks for a layout of the sliver at `place`, whose region is what it was.
    pub fn mark_needs_layout(&self, place: usize) {
        let id = self.host_render(place);
        self.pipeline.with_mut(|pipeline| {
            flui_rendering::testing::update_render_object::<RenderLazyWindow>(pipeline, id, |_| {
                RenderUpdateImpact::LAYOUT
            });
        });
    }

    /// One layout pass, with no service after it.
    pub fn layout(&mut self) {
        self.pipeline
            .run_layout()
            .expect("no render object of the page fails its layout");
    }

    /// One service of the lazy hosts; says whether one of them did work.
    pub fn service(&mut self) -> bool {
        self.owner
            .service_child_requests(&mut self.tree, &self.pipeline)
    }

    /// One frame to its end, the passes and the services between them included. The service a host
    /// runs after its frame is [`service`](Self::service), which it does not call.
    pub fn frame(&mut self) {
        let Self {
            pipeline,
            owner,
            tree,
            scene,
            ..
        } = self;
        scene
            .drive_cell(pipeline, |writer| {
                owner.run_frame_with_layout_builders(tree, pipeline, writer)
            })
            .0
            .expect("no render object of the page fails its frame");
    }

    /// The host of the sliver at `place`, when the page's view gives the sliver itself.
    #[must_use]
    pub fn host(&self, place: usize) -> ElementId {
        self.element(self.root).child_ids()[place]
    }

    /// The node of `element`, which is in the tree.
    #[must_use]
    pub fn element(&self, element: ElementId) -> &crate::tree::ElementNode {
        self.tree.get(element).expect("the element is in the tree")
    }

    /// The first render object at or below `element`, by the first child of each on the way.
    #[must_use]
    pub fn render_id(&self, element: ElementId) -> Option<RenderId> {
        let node = self.element(element);
        node.element()
            .render_id()
            .or_else(|| self.render_id(*node.child_ids().first()?))
    }

    /// The position stamped on the first render object at or below `child`.
    #[must_use]
    pub fn stamp(&self, child: ElementId) -> Option<LazySlot> {
        let id = self.render_id(child)?;
        self.pipeline.with(|pipeline| {
            let node = pipeline.render_tree().get(id)?;
            lazy_slot_of(node.parent_data()?)
        })
    }

    /// The children of the lazy host at `place`, each with its index, ascending.
    #[must_use]
    pub fn residents(&self, place: usize) -> Vec<(usize, ElementId)> {
        self.residents_of(self.host(place))
    }

    /// The children of the lazy host `host`, each with its index, ascending.
    #[must_use]
    pub fn residents_of(&self, host: ElementId) -> Vec<(usize, ElementId)> {
        let sliver = self.element(host).element();
        let mut residents: Vec<_> = self
            .tree
            .iter_nodes()
            .filter(|(_, node)| node.parent() == Some(host))
            .map(|(child, _)| match sliver.lazy_slot_of(child) {
                Some(LazySlot::Index(slot)) => (slot.logical, child),
                slot => panic!("a child of a lazy sliver has an index: {slot:?}"),
            })
            .collect();
        residents.sort_unstable();
        residents
    }

    /// The indices of [`residents`](Self::residents).
    #[must_use]
    pub fn rows(&self, place: usize) -> Vec<usize> {
        self.residents(place)
            .into_iter()
            .map(|(index, _)| index)
            .collect()
    }

    /// Reads the [`RenderLazyWindow`] of the sliver at `place`, or edits what is its host's.
    pub fn window<T>(&self, place: usize, read: impl FnOnce(&mut RenderLazyWindow) -> T) -> T {
        with_lazy_window(&self.pipeline, self.host_render(place), read)
    }

    /// The absent rows the [`RenderLazyWindow`] at `place` wants, left for its host; `None` when
    /// no pass committed since the host took them.
    #[must_use]
    pub fn wanted(&self, place: usize) -> Option<Vec<usize>> {
        self.window(place, |window| {
            let mut wanted = Vec::new();
            window.demand_mut().take(&mut wanted)?;
            window.demand_mut().restore(&mut wanted.clone());
            Some(wanted)
        })
    }

    /// Whether the host at `place` is owed a service.
    #[must_use]
    pub fn is_owed(&self, place: usize) -> bool {
        let id = self.host_render(place);
        self.pipeline
            .with(|pipeline| pipeline.is_pending_lazy_host(id))
    }

    /// Whether the next pass lays the host at `place` out.
    #[must_use]
    pub fn waits_for_layout(&self, place: usize) -> bool {
        let id = self.host_render(place);
        self.pipeline.with(|pipeline| {
            pipeline
                .render_tree()
                .get(id)
                .expect("the host has a render object")
                .needs_layout()
        })
    }

    fn host_render(&self, place: usize) -> RenderId {
        self.render_id(self.host(place))
            .expect("the host has a render object")
    }
}
