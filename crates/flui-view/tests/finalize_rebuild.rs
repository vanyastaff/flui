//! A rebuild a disposal at the end of a frame schedules is built in that frame.

use flui_rendering::layout::Mounted;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_objects::RenderFlex;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, WidgetsBinding};
use flui_view::element::ElementKind;
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, LifecycleContext, RebuildHandle, RebuildReason,
    RenderObjectContext, RenderView, StatefulView, View, ViewExt as _, ViewState,
};

use crate::global_key_duplication::Leaf;

/// The rebuild capability of the [`Watcher`], for the [`Leaver`] to call.
type Wire = Rc<RefCell<Option<RebuildHandle>>>;

/// Counts its builds and publishes its rebuild capability.
#[derive(Clone)]
struct Watcher {
    wire: Wire,
    builds: Rc<Cell<usize>>,
}

struct WatcherState;

impl StatefulView for Watcher {
    type State = WatcherState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.wire.borrow_mut() = Some(ctx.rebuild_handle());
        WatcherState
    }
}

impl ViewState<Watcher> for WatcherState {
    fn build(&self, view: &Watcher, _ctx: &dyn BuildContext) -> impl IntoView {
        view.builds.set(view.builds.get() + 1);
        Leaf.boxed()
    }
}

impl View for Watcher {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

/// Under a global key, so that when it leaves the tree it waits in the
/// inactive list and is disposed when the frame finalizes; its disposal
/// schedules the [`Watcher`].
#[derive(Clone, StatefulView)]
struct Leaver {
    #[view(key)]
    key: GlobalKey<LeaverState>,
    wire: Wire,
}

struct LeaverState {
    wire: Wire,
}

impl StatefulView for Leaver {
    type State = LeaverState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LeaverState {
            wire: Rc::clone(&self.wire),
        }
    }
}

impl ViewState<Leaver> for LeaverState {
    fn build(&self, _view: &Leaver, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf.boxed()
    }

    fn dispose(&mut self) {
        let handle = self.wire.borrow().clone();
        if let Some(handle) = handle {
            handle.schedule(RebuildReason::StateChange);
        }
    }
}

/// Stacks its children top to bottom.
#[derive(Clone)]
struct Column {
    children: Vec<BoxedView>,
}

impl RenderView for Column {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderFlex>;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        Mounted::new(RenderFlex::column())
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.iter().for_each(visitor);
    }
}

impl View for Column {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// The leaver while `gone` is unset, else a leaf; it publishes its rebuild
/// capability so a test rebuilds it and not the watcher beside it.
#[derive(Clone)]
struct Holder {
    leaver: BoxedView,
    gone: Rc<Cell<bool>>,
    wire: Wire,
}

struct HolderState;

impl StatefulView for Holder {
    type State = HolderState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.wire.borrow_mut() = Some(ctx.rebuild_handle());
        HolderState
    }
}

impl ViewState<Holder> for HolderState {
    fn build(&self, view: &Holder, _ctx: &dyn BuildContext) -> impl IntoView {
        if view.gone.get() {
            Leaf.boxed()
        } else {
            view.leaver.clone()
        }
    }
}

impl View for Holder {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

/// A keyed element that leaves the tree is disposed when the frame
/// finalizes; the rebuild its disposal schedules for an element that stays
/// is built before the frame ends, not one frame later.
///
/// Fails if the build pass returns with work its finalization scheduled.
#[test]
fn a_rebuild_a_disposal_schedules_is_built_in_the_same_frame() {
    let (watcher_wire, holder_wire) = (Wire::default(), Wire::default());
    let builds = Rc::new(Cell::new(0));
    let gone = Rc::new(Cell::new(false));
    let binding = WidgetsBinding::new();
    binding.set_pipeline_owner(PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    )));
    let root = Column {
        children: vec![
            Watcher {
                wire: Rc::clone(&watcher_wire),
                builds: Rc::clone(&builds),
            }
            .boxed(),
            Holder {
                leaver: Leaver {
                    key: GlobalKey::new(),
                    wire: Rc::clone(&watcher_wire),
                }
                .boxed(),
                gone: Rc::clone(&gone),
                wire: Rc::clone(&holder_wire),
            }
            .boxed(),
        ],
    };
    binding
        .attach_root_widget(&root)
        .expect("a fresh binding takes a root");
    binding.draw_frame();
    assert_eq!(builds.get(), 1);

    gone.set(true);
    holder_wire
        .borrow()
        .as_ref()
        .expect("the holder is mounted")
        .schedule(RebuildReason::StateChange);
    binding.draw_frame();
    assert_eq!(
        builds.get(),
        2,
        "the watcher was rebuilt in the frame the leaver was disposed"
    );
    assert!(
        !binding.has_pending_builds(),
        "the frame left no build behind"
    );
    let report = binding.with_build_owner(BuildOwner::last_frame_build_report);
    assert!(
        report.by_reason.contains(&(RebuildReason::StateChange, 2)),
        "the frame's report keeps the holder's build and the watcher's: {report:?}"
    );
}
