//! `testing::Recorder`: the lifecycle calls its element receives, in order,
//! and the hooks it runs with each call's context.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::ElementId;
use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::testing::{Record, Recorder, Recording};
use flui_view::{
    BoxedView, BuildContextExt, InheritedView, RebuildReason, RenderView, View, ViewExt,
};
use std::cell::RefCell;

/// The render leaf a recorder builds, so its build chain bottoms out.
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
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A provider no test mounts: a read of it finds nothing and, through
/// `depend_on`, still makes the reader depend on its ancestry.
#[derive(Clone)]
struct Absent {
    child: BoxedView,
}

impl InheritedView for Absent {
    type Data = ();

    fn data(&self) -> &Self::Data {
        &()
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, _old: &Self) -> bool {
        true
    }
}

impl View for Absent {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::inherited(self)
    }
}

fn build(
    tree: &Rc<RefCell<ElementTree>>,
    owner: &Rc<RefCell<BuildOwner>>,
    id: ElementId,
    reason: RebuildReason,
) {
    owner.borrow_mut().schedule_build_for(id, 0, reason);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
}

/// Each lifecycle call is recorded once, in the order the element receives
/// it, and each hook runs with the context of its call: `create_state` once,
/// `build` on each build with the recorder's own element, and
/// `did_change_dependencies` when a reactivation refreshes what the build
/// depended on. A build of the recorder alone does not build its child.
pub(crate) fn a_recorder_records_each_lifecycle_call_and_runs_its_hooks() {
    let tree = Rc::new(RefCell::new(ElementTree::new()));
    let owner = Rc::new(RefCell::new(BuildOwner::new()));
    let outer = Recording::new();
    let inner = Recording::new();
    let created = Rc::new(Cell::new(0_usize));
    let built_at = Rc::new(Cell::new(None));
    let found_absent = Rc::new(Cell::new(None));
    let refreshed = Rc::new(Cell::new(0_usize));
    let recorder = Recorder::new(Recorder::new(LeafView, &inner), &outer)
        .on_create_state({
            let created = Rc::clone(&created);
            move |ctx| {
                let _source = ctx.writer_source();
                created.set(created.get() + 1);
            }
        })
        .on_build({
            let built_at = Rc::clone(&built_at);
            let found_absent = Rc::clone(&found_absent);
            move |ctx| {
                built_at.set(Some(ctx.element_id()));
                found_absent.set(Some(ctx.depend_on::<Absent, _>(|_| ()).is_some()));
            }
        })
        .on_dependencies_changed({
            let refreshed = Rc::clone(&refreshed);
            move |_ctx| refreshed.set(refreshed.get() + 1)
        });
    let root = tree.borrow_mut().mount_root(
        &recorder.clone().boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    build(&tree, &owner, root, RebuildReason::InitialMount);
    assert_eq!(outer.records(), [Record::StateCreated, Record::Built]);
    assert_eq!(inner.records(), [Record::StateCreated, Record::Built]);
    assert_eq!(created.get(), 1);
    assert_eq!(
        built_at.get(),
        Some(root),
        "the build hook sees the recorder's element"
    );
    assert_eq!(
        found_absent.get(),
        Some(false),
        "the build read finds no provider nobody mounted"
    );

    // The parent hands it a new configuration that shares the child.
    tree.borrow_mut()
        .update(root, &recorder, &mut owner.borrow_mut().element_owner_mut());
    build(&tree, &owner, root, RebuildReason::ParentUpdate);
    assert_eq!(outer.records()[2..], [Record::ViewUpdated, Record::Built]);
    assert_eq!(
        inner.count(Record::Built),
        1,
        "the child keeps its identity across the recorder's builds: {inner:?}"
    );

    tree.borrow_mut()
        .deactivate(root, &mut owner.borrow_mut().element_owner_mut());
    tree.borrow_mut()
        .activate(root, &mut owner.borrow_mut().element_owner_mut());
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    assert_eq!(
        outer.records()[4..],
        [
            Record::Deactivated,
            Record::Activated,
            Record::DependenciesChanged,
            Record::Built
        ]
    );
    assert_eq!(refreshed.get(), 1);

    tree.borrow_mut()
        .remove(root, &mut owner.borrow_mut().element_owner_mut());
    assert_eq!(outer.records().last(), Some(&Record::Disposed), "{outer:?}");
    assert_eq!(outer.count(Record::Disposed), 1);
    assert_eq!(outer.count(Record::StateCreated), 1);
    assert_eq!(created.get(), 1);
    assert!(owner.borrow_mut().take_recovered_panics().is_empty());
}

/// A new recorder handed to the element replaces the old one's recording and
/// hooks: the update and every later call land in the new recording, and the
/// new `did_change_dependencies` hook runs in place of the old.
pub(crate) fn an_updated_recorder_records_into_the_new_recording_with_the_new_hooks() {
    let tree = Rc::new(RefCell::new(ElementTree::new()));
    let owner = Rc::new(RefCell::new(BuildOwner::new()));
    let first = Recording::new();
    let other = Recording::new();
    let first_refreshed = Rc::new(Cell::new(0_usize));
    let other_refreshed = Rc::new(Cell::new(0_usize));
    // Each recorder's build depends on an absent provider, so a reactivation
    // refreshes its dependencies.
    let reader = |recording: &Recording, refreshed: &Rc<Cell<usize>>| {
        let refreshed = Rc::clone(refreshed);
        Recorder::new(LeafView, recording)
            .on_build(|ctx| {
                let _ = ctx.depend_on::<Absent, _>(|_| ());
            })
            .on_dependencies_changed(move |_ctx| refreshed.set(refreshed.get() + 1))
    };
    let root = tree.borrow_mut().mount_root(
        &reader(&first, &first_refreshed).boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    build(&tree, &owner, root, RebuildReason::InitialMount);

    tree.borrow_mut().update(
        root,
        &reader(&other, &other_refreshed),
        &mut owner.borrow_mut().element_owner_mut(),
    );
    build(&tree, &owner, root, RebuildReason::ParentUpdate);
    tree.borrow_mut()
        .deactivate(root, &mut owner.borrow_mut().element_owner_mut());
    tree.borrow_mut()
        .activate(root, &mut owner.borrow_mut().element_owner_mut());
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());
    tree.borrow_mut()
        .remove(root, &mut owner.borrow_mut().element_owner_mut());

    assert_eq!(first.records(), [Record::StateCreated, Record::Built]);
    assert_eq!(
        other.records(),
        [
            Record::ViewUpdated,
            Record::Built,
            Record::Deactivated,
            Record::Activated,
            Record::DependenciesChanged,
            Record::Built,
            Record::Disposed,
        ]
    );
    assert_eq!(first_refreshed.get(), 0, "the replaced hook never runs");
    assert_eq!(other_refreshed.get(), 1, "the new hook runs");
    assert!(owner.borrow_mut().take_recovered_panics().is_empty());
}
