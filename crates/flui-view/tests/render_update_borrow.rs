//! Render-object updates and unmounts run without holding the `PipelineCell`
//! borrow, so application code inside `update_render_object`,
//! `did_unmount_render_object`, a sliver delegate's methods, or a replaced
//! delegate's `Drop` can read the pipeline cleanly.

use std::cell::Cell;
use std::num::NonZeroU64;
use std::rc::Rc;

use flui_foundation::RebuildReason;
use flui_foundation::geometry::AxisDirection;
use flui_foundation::inspect::SnapshotQuery;
use flui_objects::{
    ItemExtentDelegate, ItemExtentDimensions, RenderSizedBox, RenderViewport, RosterEdit, RosterId,
    RosterRevision, TreeIndentation, TreeRowDelegate,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::element::{SliverTree, SliverTreeConfig, SliverVariedExtentList};
use flui_view::{BoxedView, RenderView, View, ViewExt};

/// A single-sliver viewport for testing sliver updates.
#[derive(Clone)]
struct SingleSliverViewport {
    sliver: BoxedView,
}

impl RenderView for SingleSliverViewport {
    type Protocol = BoxProtocol;
    type RenderObject = RenderViewport;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderViewport::new(AxisDirection::TopToBottom)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.sliver);
    }
}

impl View for SingleSliverViewport {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A leaf box view that reads the pipeline during `update_render_object` and
/// `did_unmount_render_object`.
#[derive(Clone)]
struct PipelineReadingBox {
    height: f64,
    pipeline: PipelineCell,
    update_reads: Rc<Cell<usize>>,
    unmount_reads: Rc<Cell<usize>>,
}

impl RenderView for PipelineReadingBox {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::new(None, Some(self.height))
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        let count = self.pipeline.with(|owner| owner.render_tree().len());
        assert!(count >= 1, "render tree is readable during update");
        let snapshot = self.pipeline.inspect_render(SnapshotQuery::default());
        assert!(
            !matches!(
                snapshot,
                Err(flui_foundation::inspect::SnapshotError::Busy(_))
            ),
            "inspect_render is not blocked by a pipeline borrow during update: {snapshot:?}"
        );
        self.update_reads.set(self.update_reads.get() + 1);
        let _ = (render_object, self.height);
        RenderUpdateImpact::LAYOUT
    }

    fn did_unmount_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) {
        let count = self.pipeline.with(|owner| owner.render_tree().len());
        assert!(count >= 1, "render tree is readable during unmount");
        self.unmount_reads.set(self.unmount_reads.get() + 1);
    }
}

impl View for PipelineReadingBox {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

fn new_pipeline() -> PipelineCell {
    PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ))
}

#[test]
fn render_view_update_and_unmount_can_read_pipeline() {
    let pipeline = new_pipeline();
    let mut tree = ElementTree::new();
    let mut build_owner = BuildOwner::new();
    let update_reads = Rc::new(Cell::new(0));
    let unmount_reads = Rc::new(Cell::new(0));

    let first = PipelineReadingBox {
        height: 20.0,
        pipeline: pipeline.clone(),
        update_reads: Rc::clone(&update_reads),
        unmount_reads: Rc::clone(&unmount_reads),
    };
    let root = tree.mount_root_with_pipeline_owner(
        &first.boxed(),
        Some(pipeline.clone()),
        &mut build_owner.element_owner_mut(),
    );
    build_owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    build_owner.build_scope(&mut tree);
    let render_root = tree
        .get(root)
        .and_then(|node| node.element().render_id())
        .expect("mounted box owns its render object");
    pipeline.with_mut(|owner| owner.set_root_id(Some(render_root)));

    let second = PipelineReadingBox {
        height: 40.0,
        pipeline,
        update_reads: Rc::clone(&update_reads),
        unmount_reads: Rc::clone(&unmount_reads),
    };
    tree.update(root, &second, &mut build_owner.element_owner_mut());
    build_owner.schedule_build_for(root, 0, RebuildReason::ParentUpdate);
    build_owner.build_scope(&mut tree);
    assert_eq!(update_reads.get(), 2);
    assert_eq!(unmount_reads.get(), 0);
    assert!(build_owner.take_recovered_panics().is_empty());

    let _removed = tree.remove(root, &mut build_owner.element_owner_mut());
    assert_eq!(unmount_reads.get(), 1);
    assert!(build_owner.take_recovered_panics().is_empty());
}

/// An extent delegate that reads the pipeline in `should_relayout` and when
/// dropped on replacement.
#[derive(Debug)]
struct PipelineReadingExtentDelegate {
    extent: f64,
    pipeline: PipelineCell,
    relayout_reads: Rc<Cell<usize>>,
    drop_reads: Rc<Cell<usize>>,
}

impl ItemExtentDelegate for PipelineReadingExtentDelegate {
    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        self.extent
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        let count = self.pipeline.with(|owner| owner.render_tree().len());
        assert!(count >= 1, "render tree is readable during should_relayout");
        self.relayout_reads.set(self.relayout_reads.get() + 1);
        true
    }
}

impl Drop for PipelineReadingExtentDelegate {
    fn drop(&mut self) {
        let readable = self.pipeline.try_with(|owner| owner.render_tree().len());
        assert!(
            readable.is_some(),
            "pipeline is not borrowed during delegate Drop"
        );
        self.drop_reads.set(self.drop_reads.get() + 1);
    }
}

#[test]
fn varied_extent_delegate_can_read_pipeline_during_update_and_drop() {
    let pipeline = new_pipeline();
    let mut tree = ElementTree::new();
    let mut build_owner = BuildOwner::new();
    let relayout_reads = Rc::new(Cell::new(0));
    let drop_reads = Rc::new(Cell::new(0));

    let make = |extent: f64| {
        let delegate: Rc<dyn ItemExtentDelegate> = Rc::new(PipelineReadingExtentDelegate {
            extent,
            pipeline: pipeline.clone(),
            relayout_reads: Rc::clone(&relayout_reads),
            drop_reads: Rc::clone(&drop_reads),
        });
        let sliver = SliverVariedExtentList::new(5, delegate, Rc::new(|_index| None));
        SingleSliverViewport {
            sliver: sliver.boxed(),
        }
    };

    let root = tree.mount_root_with_pipeline_owner(
        &make(20.0).boxed(),
        Some(pipeline.clone()),
        &mut build_owner.element_owner_mut(),
    );
    build_owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    build_owner.build_scope(&mut tree);

    let updated = make(30.0);
    tree.update(root, &updated, &mut build_owner.element_owner_mut());
    build_owner.schedule_build_for(root, 0, RebuildReason::ParentUpdate);
    build_owner.build_scope(&mut tree);

    assert_eq!(relayout_reads.get(), 1);
    assert_eq!(drop_reads.get(), 1);
    assert!(build_owner.take_recovered_panics().is_empty());

    let _removed = tree.remove(root, &mut build_owner.element_owner_mut());
}

/// A tree row delegate that reads the pipeline during `len`, `revision`,
/// `edits_since`, and `Drop`.
#[derive(Debug)]
struct PipelineReadingTreeDelegate {
    count: usize,
    rev: RosterRevision,
    pipeline: PipelineCell,
    method_reads: Rc<Cell<usize>>,
    drop_reads: Rc<Cell<usize>>,
}

impl PipelineReadingTreeDelegate {
    fn read_pipeline(&self) {
        let count = self.pipeline.with(|owner| owner.render_tree().len());
        assert!(count >= 1, "render tree is readable during tree update");
        self.method_reads.set(self.method_reads.get() + 1);
    }
}

impl TreeRowDelegate for PipelineReadingTreeDelegate {
    fn len(&self) -> usize {
        self.read_pipeline();
        self.count
    }

    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        24.0
    }

    fn depth(&self, _index: usize) -> usize {
        0
    }

    fn revision(&self) -> RosterRevision {
        self.read_pipeline();
        self.rev
    }

    fn edits_since(&self, _since: RosterRevision) -> Option<Vec<RosterEdit>> {
        self.read_pipeline();
        None
    }
}

impl Drop for PipelineReadingTreeDelegate {
    fn drop(&mut self) {
        let readable = self.pipeline.try_with(|owner| owner.render_tree().len());
        assert!(
            readable.is_some(),
            "pipeline is not borrowed during tree delegate Drop"
        );
        self.drop_reads.set(self.drop_reads.get() + 1);
    }
}

#[test]
fn tree_row_delegate_can_read_pipeline_during_update_and_drop() {
    let pipeline = new_pipeline();
    let mut tree = ElementTree::new();
    let mut build_owner = BuildOwner::new();
    let method_reads = Rc::new(Cell::new(0));
    let drop_reads = Rc::new(Cell::new(0));

    // Seed a node so render_tree().len() >= 1 even during initial SliverTree::new.
    let _seed = pipeline.with_mut(|owner| owner.insert(Box::new(RenderSizedBox::new(None, None))));
    let roster = RosterId::try_new().expect("first roster id");

    let make = |count: usize, edit: u64| {
        let rev = RosterRevision::new(roster, NonZeroU64::new(edit).expect("non-zero edit"));
        let rows: Rc<dyn TreeRowDelegate> = Rc::new(PipelineReadingTreeDelegate {
            count,
            rev,
            pipeline: pipeline.clone(),
            method_reads: Rc::clone(&method_reads),
            drop_reads: Rc::clone(&drop_reads),
        });
        let config = SliverTreeConfig::new(rows, TreeIndentation::STANDARD, Rc::from([]));
        let sliver = SliverTree::new(config, Rc::new(|_index| None));
        SingleSliverViewport {
            sliver: sliver.boxed(),
        }
    };

    let root = tree.mount_root_with_pipeline_owner(
        &make(4, 1).boxed(),
        Some(pipeline.clone()),
        &mut build_owner.element_owner_mut(),
    );
    build_owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    build_owner.build_scope(&mut tree);
    let reads_before_update = method_reads.get();

    // Update once (self.laid still holds rev 1, self.rows holds rev 2), then a
    // second time so rev 2 is dropped directly inside `RenderTreeSliver::set_rows`.
    let updated_2 = make(6, 2);
    tree.update(root, &updated_2, &mut build_owner.element_owner_mut());
    build_owner.schedule_build_for(root, 0, RebuildReason::ParentUpdate);
    build_owner.build_scope(&mut tree);
    drop(updated_2);

    let updated_3 = make(8, 3);
    tree.update(root, &updated_3, &mut build_owner.element_owner_mut());
    build_owner.schedule_build_for(root, 0, RebuildReason::ParentUpdate);
    build_owner.build_scope(&mut tree);

    assert!(
        method_reads.get() > reads_before_update,
        "tree delegate methods ran and read pipeline during update"
    );
    assert_eq!(drop_reads.get(), 1);
    assert!(build_owner.take_recovered_panics().is_empty());

    drop(updated_3);
    let _removed = tree.remove(root, &mut build_owner.element_owner_mut());
}

#[test]
fn an_update_lends_only_a_render_object_of_its_type_that_is_in_its_slot() {
    use flui_objects::RenderSliverToBoxAdapter;
    use flui_rendering::protocol::SliverProtocol;
    use flui_rendering::traits::RenderObject;

    let pipeline = new_pipeline();
    let (sized, sliver) = pipeline.with_mut(|owner| {
        let sized =
            owner
                .insert(Box::new(RenderSizedBox::fixed(10.0, 20.0))
                    as Box<dyn RenderObject<BoxProtocol>>);
        let sliver = owner
            .insert(Box::new(RenderSliverToBoxAdapter) as Box<dyn RenderObject<SliverProtocol>>);
        (sized, sliver)
    });
    let lent = Cell::new(0);
    let lend = || {
        lent.set(lent.get() + 1);
        RenderUpdateImpact::NONE
    };

    // Another type is not lent, on a box node or a sliver node.
    assert_eq!(
        pipeline.update_render_object::<RenderSliverToBoxAdapter>(sized, |_| lend()),
        None
    );
    assert_eq!(
        pipeline.update_render_object::<RenderSizedBox>(sliver, |_| lend()),
        None
    );
    assert_eq!(
        lent.get(),
        0,
        "no update ran on a render object of another type"
    );

    // Its own type is lent once, and while it is lent, it is not in its slot to lend again.
    for (id, nested) in [(sized, sized), (sliver, sliver)] {
        let impact = if id == sized {
            pipeline.update_render_object::<RenderSizedBox>(id, |_| {
                assert_eq!(
                    pipeline.update_render_object::<RenderSizedBox>(nested, |_| lend()),
                    None,
                    "a lent render object is not lent again"
                );
                lend()
            })
        } else {
            pipeline.update_render_object::<RenderSliverToBoxAdapter>(id, |_| {
                assert_eq!(
                    pipeline.update_render_object::<RenderSliverToBoxAdapter>(nested, |_| lend()),
                    None,
                    "a lent render object is not lent again"
                );
                lend()
            })
        };
        assert_eq!(impact, Some(RenderUpdateImpact::NONE));
    }
    assert_eq!(
        lent.get(),
        2,
        "each update ran once, on its own render object"
    );

    // Restored, each is lent again.
    assert!(
        pipeline
            .update_render_object::<RenderSizedBox>(sized, |_| lend())
            .is_some()
    );
    assert!(
        pipeline
            .update_render_object::<RenderSliverToBoxAdapter>(sliver, |_| lend())
            .is_some()
    );
}
