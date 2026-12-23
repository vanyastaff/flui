//! Where a mounted element's render object enters the render tree, and what its
//! mount queues in the pipeline.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{ElementId, Leaf};
use flui_objects::RenderSizedBox;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderResult, RenderUpdateImpact};
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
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

/// A box whose `detach` panics.
#[derive(Debug)]
struct RenderDetachRefuses;

impl Inspect for RenderDetachRefuses {
    fn kind(&self) -> &'static str {
        "RenderDetachRefuses"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for RenderDetachRefuses {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().smallest())
    }

    fn detach(&mut self) {
        panic!("detach refuses");
    }
}

/// The view of a [`RenderDetachRefuses`].
#[derive(Clone)]
struct DetachRefuses;

impl RenderView for DetachRefuses {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RenderDetachRefuses;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderDetachRefuses
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for DetachRefuses {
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
        let ((pipeline, tree, _owner, root_id), log) =
            flui_testing::log_capture::capture(|| mounted(&Nest::new(depth, width)));
        assert_eq!(
            log.at_level(tracing::Level::ERROR).count(),
            0,
            "every render parent was in the tree: {log}"
        );
        let root = tree
            .get(root_id)
            .and_then(|node| node.element().render_id())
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
/// layout and paint no parent gives it, and the log says which parent was missing.
#[test]
fn a_child_of_a_render_parent_that_is_gone_enters_the_render_tree_as_a_root() {
    let (pipeline, mut tree, mut owner, root_id) = mounted(&Nest::new(0, 0));
    pipeline.with_mut(|pipeline| {
        let root = pipeline.render_tree().iter().next().map(|(id, _)| id);
        let root = root.expect("the root element created its render object");
        assert_eq!(pipeline.remove_render_object(root), 1);
    });

    let ((), log) = flui_testing::log_capture::capture(|| {
        let child = tree.insert(
            &Nest::new(0, 0).boxed(),
            root_id,
            0,
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(child, 1, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
    });
    assert_eq!(
        log.at_level(tracing::Level::ERROR)
            .filter(|record| record.contains("has no render parent in the tree"))
            .count(),
        1,
        "the missing render parent is reported once: {log}"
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

/// A render object whose `detach` panics while its element unmounts leaves with the element: the
/// panic is one recovered record of that element, both trees hold the siblings alone, and the
/// parent takes the same child back in a later build.
#[test]
fn an_element_whose_render_object_panics_on_detach_leaves_whole() {
    let row = |with_middle: bool| Nest {
        children: [
            Some(Nest::new(0, 0).boxed()),
            with_middle.then(|| DetachRefuses.boxed()),
            Some(Nest::new(0, 0).boxed()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<BoxedView>>(),
    };
    let (pipeline, mut tree, mut owner, root_id) = mounted(&row(true));
    let render_children = |tree: &ElementTree| -> Vec<_> {
        let node = tree.get(root_id).expect("the root is live");
        node.child_ids()
            .iter()
            .map(|&child| {
                tree.get(child)
                    .and_then(|child| child.element().render_id())
            })
            .collect::<Option<Vec<_>>>()
            .expect("every child holds its render object")
    };
    let root_render = tree
        .get(root_id)
        .and_then(|node| node.element().render_id())
        .expect("the root created its render object");

    for _ in 0..2 {
        let removed = tree.get(root_id).expect("the root is live").child_ids()[1];

        tree.update(root_id, &row(false).boxed(), &mut owner.element_owner_mut());
        owner.schedule_build_for(root_id, 0, RebuildReason::ParentUpdate);
        owner.build_scope(&mut tree);
        owner.finalize_tree(&mut tree);

        let records = owner.take_recovered_panics();
        let [record] = &records[..] else {
            panic!("one panic, one record: {records:?}");
        };
        assert_eq!(record.hook, LifecycleHook::UnmountRenderObject);
        assert_eq!(record.element(), Some(removed));
        assert_eq!(record.payload_text.as_deref(), Some("detach refuses"));
        assert!(
            record
                .error
                .details
                .as_deref()
                .is_some_and(|details| details.contains("removing the render object")),
            "{:?}",
            record.error.details
        );
        assert!(!tree.contains(removed));
        pipeline.with(|pipeline| {
            let kept = render_children(&tree);
            assert_eq!(kept.len(), 2);
            assert_eq!(pipeline.render_tree().children(root_render), &kept[..]);
            assert_eq!(pipeline.render_tree().len(), 3, "the root and its two rows");
        });

        tree.update(root_id, &row(true).boxed(), &mut owner.element_owner_mut());
        owner.schedule_build_for(root_id, 0, RebuildReason::ParentUpdate);
        owner.build_scope(&mut tree);

        assert!(owner.take_recovered_panics().is_empty());
        pipeline.with(|pipeline| {
            let back = render_children(&tree);
            assert_eq!(back.len(), 3);
            assert_eq!(pipeline.render_tree().children(root_render), &back[..]);
        });
    }
}
