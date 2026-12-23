//! Where a mounted element's render object enters the render tree, and what its
//! mount queues in the pipeline.

use flui_foundation::ElementId;
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::{BoxedView, RebuildReason, RenderView, View, ViewExt};

/// A render element over `width` of itself, `depth` levels down.
#[derive(Clone)]
struct Nest {
    children: Vec<BoxedView>,
}

impl Nest {
    fn new(depth: usize, width: usize) -> Self {
        let children = if depth == 0 { 0 } else { width };
        Self {
            children: (0..children)
                .map(|_| Self::new(depth - 1, width).boxed())
                .collect::<Vec<BoxedView>>(),
        }
    }
}

impl RenderView for Nest {
    type Protocol = flui_rendering::protocol::BoxProtocol;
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
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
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

impl View for Nest {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// `root` mounted and built on a pipeline of its own.
fn mounted(root: &Nest) -> (PipelineCell, ElementTree, BuildOwner, ElementId) {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root_id = tree.mount_root_with_pipeline_owner(
        &root.clone().boxed(),
        Some(pipeline.clone()),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root_id, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    (pipeline, tree, owner, root_id)
}

/// Mounting a subtree of render elements leaves the pipeline one entry in each
/// queue, the root's, however many render objects the mount creates: each
/// enters the render tree under its parent, and the parent's work reaches it.
#[test]
fn a_mounted_subtree_queues_its_root_alone() {
    for (depth, width, nodes) in [(0, 0, 1), (1, 3, 4), (3, 3, 40)] {
        let (pipeline, tree, _owner, root_id) = mounted(&Nest::new(depth, width));
        let root = tree
            .get(root_id)
            .and_then(|node| node.element().child_render_id())
            .expect("the root element created its render object");
        pipeline.with(|pipeline| {
            assert_eq!(pipeline.render_tree().len(), nodes);
            assert_eq!(pipeline.queued_for_layout(), [root], "{nodes} nodes");
            assert_eq!(pipeline.queued_for_paint(), [root], "{nodes} nodes");
            assert_eq!(
                pipeline.queued_for_compositing_bits(),
                [root],
                "{nodes} nodes"
            );
        });
    }
}

/// An element whose render parent was removed behind the element tree's back
/// still mounts: its render object enters the tree as a root, in need of the
/// layout and paint no parent gives it.
#[test]
fn a_child_of_a_render_parent_that_is_gone_enters_the_render_tree_as_a_root() {
    let (pipeline, mut tree, mut owner, root_id) = mounted(&Nest::new(0, 0));
    pipeline.with_mut(|pipeline| {
        let root = pipeline.render_tree().iter().next().map(|(id, _)| id);
        let root = root.expect("the root element created its render object");
        assert_eq!(pipeline.remove_render_object(root), 1);
    });

    tree.insert(
        &Nest::new(0, 0).boxed(),
        root_id,
        0,
        &mut owner.element_owner_mut(),
    );

    pipeline.with(|pipeline| {
        let nodes: Vec<_> = pipeline.render_tree().iter().map(|(id, _)| id).collect();
        let [child] = nodes[..] else {
            panic!("the child alone is in the render tree: {nodes:?}");
        };
        assert_eq!(pipeline.render_tree().parent(child), None);
        assert_eq!(pipeline.queued_for_layout(), [child]);
        assert_eq!(pipeline.queued_for_paint(), [child]);
    });
}
