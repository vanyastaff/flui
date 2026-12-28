//! Render-object updates and unmounts run without holding the `PipelineCell`
//! borrow, so application code inside `update_render_object`,
//! `did_unmount_render_object`, a sliver delegate's methods, or a replaced
//! delegate's `Drop` can read the pipeline cleanly.
//! What a configured view replaced drops once its update is applied.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;

use flui_foundation::geometry::AxisDirection;
use flui_foundation::inspect::{Fields, Inspect, SnapshotQuery};
use flui_foundation::{RebuildReason, RenderId};
use flui_objects::{
    ItemExtentDelegate, ItemExtentDimensions, RenderSizedBox, RenderViewport, RosterEdit, RosterId,
    RosterRevision, TreeIndentation, TreeRowDelegate,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{Mounted, Render, RenderConfig, Through};
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::storage::RenderNode;
use flui_rendering::testing::raw_tree::clear_dirty_flags;
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
use flui_view::element::{SliverTree, SliverTreeConfig, SliverVariedExtentList};
use flui_view::{
    BoxedView, ConfiguredView, RenderUpdate, RenderView, RenderViewState, StatefulRenderView, View,
    ViewExt, impl_stateful_render_view,
};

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
        render_object.set_size(None, Some(self.height))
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
    assert_eq!(update_reads.get(), 1, "the rebuild alone updates the box");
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

/// What a dropped [`WatchedLabel`] found in the render tree.
#[derive(Debug, PartialEq)]
struct SeenByDrop {
    /// The label of the box as the tree holds it, `None` while it is taken out of the tree.
    shown: Option<&'static str>,
    /// Whether the change was marked by then.
    needs_paint: bool,
}

/// A label that looks at the render tree when it is dropped, and may panic then.
struct WatchedLabel {
    text: &'static str,
    pipeline: PipelineCell,
    at: Rc<Cell<Option<RenderId>>>,
    seen: Rc<RefCell<Vec<SeenByDrop>>>,
    panics: bool,
}

impl PartialEq for WatchedLabel {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Drop for WatchedLabel {
    fn drop(&mut self) {
        let Some(at) = self.at.get() else { return };
        let seen = self
            .pipeline
            .try_with(|owner| SeenByDrop {
                shown: owner
                    .render_object::<Mounted<RenderLabelled>>(at)
                    .map(|mounted| mounted.configuration().label.text),
                needs_paint: owner
                    .render_tree()
                    .get(at)
                    .is_some_and(RenderNode::needs_paint),
            })
            .expect("nothing borrows the render tree while a replaced value drops");
        self.seen.borrow_mut().push(seen);
        assert!(!self.panics, "deliberate test panic in a replaced value");
    }
}

/// A box that names its child and owns the name.
#[derive(RenderConfig)]
struct RenderLabelled {
    #[affects(paint)]
    label: WatchedLabel,
}

impl Inspect for RenderLabelled {
    fn kind(&self) -> &'static str {
        "RenderLabelled"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("label", &self.label.text);
    }
}

impl Render for RenderLabelled {
    type Children = Through;
}

#[derive(Clone)]
struct Labelled {
    text: &'static str,
    pipeline: PipelineCell,
    at: Rc<Cell<Option<RenderId>>>,
    seen: Rc<RefCell<Vec<SeenByDrop>>>,
    panics: bool,
}

impl ConfiguredView for Labelled {
    type Protocol = BoxProtocol;
    type Render = RenderLabelled;

    fn configure(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        shown: Option<&RenderLabelled>,
    ) -> RenderLabelled {
        assert_eq!(
            shown.is_some(),
            self.at.get().is_some(),
            "an update reads the configuration it replaces, the first build none"
        );
        RenderLabelled {
            label: WatchedLabel {
                text: self.text,
                pipeline: self.pipeline.clone(),
                at: Rc::clone(&self.at),
                seen: Rc::clone(&self.seen),
                panics: self.panics,
            },
        }
    }
}

impl View for Labelled {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// The same box over a [`StatefulRenderView`], whose state lends the update.
#[derive(Clone)]
struct StatefulLabelled(Labelled);

struct Labels;

impl StatefulRenderView for StatefulLabelled {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderLabelled>;
    type State = Labels;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Labels {
        Labels
    }

    fn create_render_object(
        &self,
        _state: &Labels,
        ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        Mounted::new(self.0.configure(ctx, None))
    }
}

impl RenderViewState<StatefulLabelled> for Labels {
    fn update_render_object(
        &self,
        view: &StatefulLabelled,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Mounted<RenderLabelled>,
    ) -> RenderUpdateImpact {
        let mut next = view.0.configure(ctx, Some(render_object.configuration()));
        render_object.update(&mut next)
    }

    fn lend_update(
        &self,
        view: &StatefulLabelled,
        apply: &mut dyn FnMut(&mut RenderUpdate<'_, Mounted<RenderLabelled>>),
    ) {
        let mut next = None;
        apply(&mut |ctx, render_object| {
            let next = next.insert(view.0.configure(ctx, Some(render_object.configuration())));
            render_object.update(next)
        });
    }
}

impl_stateful_render_view!(StatefulLabelled);

/// The value an update replaced drops with the render object back in the tree, showing the next
/// configuration, and the change marked. A panic in that `Drop` is recorded, and the element and
/// its render object stay.
#[test]
fn a_replaced_configuration_drops_after_the_update_is_applied() {
    for (panics, stateful) in [(false, false), (true, false), (false, true), (true, true)] {
        let pipeline = new_pipeline();
        let mut tree = ElementTree::new();
        let mut build_owner = BuildOwner::new();
        let at = Rc::new(Cell::new(None));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let labelled = |text, panics| {
            let view = Labelled {
                text,
                pipeline: pipeline.clone(),
                at: Rc::clone(&at),
                seen: Rc::clone(&seen),
                panics,
            };
            if stateful {
                StatefulLabelled(view).boxed()
            } else {
                view.boxed()
            }
        };

        let root = tree.mount_root_with_pipeline_owner(
            &labelled("first", panics),
            Some(pipeline.clone()),
            &mut build_owner.element_owner_mut(),
        );
        build_owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        build_owner.build_scope(&mut tree);
        let render_id = tree
            .get(root)
            .and_then(|node| node.element().render_id())
            .expect("a mounted view owns its render object");
        pipeline.with_mut(|owner| {
            owner.set_root_id(Some(render_id));
            clear_dirty_flags(owner, render_id);
        });
        at.set(Some(render_id));

        tree.update(
            root,
            &labelled("second", false),
            &mut build_owner.element_owner_mut(),
        );
        build_owner.schedule_build_for(root, 0, RebuildReason::ParentUpdate);
        build_owner.build_scope(&mut tree);

        assert_eq!(
            *seen.borrow(),
            [SeenByDrop {
                shown: Some("second"),
                needs_paint: true,
            }],
            "panics={panics}, stateful={stateful}"
        );
        let records = build_owner.take_recovered_panics();
        assert_eq!(records.len(), usize::from(panics));
        for record in &records {
            assert_eq!(record.hook, LifecycleHook::Update);
        }
        assert_eq!(
            tree.get(root).and_then(|node| node.element().render_id()),
            Some(render_id),
            "panics={panics}, stateful={stateful}: the element keeps its render object"
        );
        assert_eq!(
            build_owner.dirty_count(),
            0,
            "panics={panics}, stateful={stateful}"
        );
        at.set(None);
    }
}
