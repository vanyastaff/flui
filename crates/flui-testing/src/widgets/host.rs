//! The UI runtime both widget harnesses mount into.
//!
//! [`WidgetHost`] attaches one root, [`HarnessRoot`], to a [`HeadlessHost`]
//! and never replaces it: the tree under test lives in a slot the root reads
//! in `build`, so a root swap is a rebuild of that one element and the
//! UI runtime's own root scopes (`GestureArenaScope`, `VsyncScope`,
//! `FocusTreeRoot`, `MediaQuery`) and the host's `app_root` keyboard bindings
//! stay mounted across it. Every frame is the UI runtime's `UiRuntime::pump`.

use std::any::TypeId;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Vsync, VsyncRegistration, VsyncRegistrationError};
use flui_foundation::ElementId;
use flui_interaction::events::PointerEvent;
use flui_platform::PlatformInput;
use flui_rendering::pipeline::PipelineCell;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::BoxedView;
use flui_view::prelude::*;

use crate::host::{HeadlessHost, HeadlessWindow};

/// The one root a [`WidgetHost`] attaches: it builds whatever its slot holds.
#[derive(Clone, StatelessView)]
pub(super) struct HarnessRoot {
    slot: Rc<RefCell<BoxedView>>,
}

impl StatelessView for HarnessRoot {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.slot.borrow().clone()
    }
}

/// A [`HeadlessHost`] hosting one swappable widget tree.
pub(super) struct WidgetHost {
    ui_runtime: HeadlessHost,
    slot: Rc<RefCell<BoxedView>>,
    pipeline: PipelineCell,
    /// A registry the caller built its own `VsyncScope` over, ticked at each
    /// frame's time alongside the UI runtime's.
    adopted_vsync: RefCell<Option<(Vsync, VsyncRegistration)>>,
    /// Scenes the sink held before the last pump, to tell whether it painted.
    submits_before_last_pump: u64,
}

impl WidgetHost {
    pub(super) fn take_destructor_panics(&mut self) -> Vec<crate::host::DestructorPanicSeen> {
        self.ui_runtime.take_destructor_panics()
    }

    /// Attach `tree` to a UI runtime over `window` and run the first frame.
    pub(super) fn mount(
        tree: BoxedView,
        window: HeadlessWindow,
        storage: Option<crate::host::KitStorage>,
    ) -> Self {
        let ui_runtime = HeadlessHost::with_storage(window, storage);
        let slot = Rc::new(RefCell::new(tree));
        ui_runtime
            .attach(&HarnessRoot {
                slot: Rc::clone(&slot),
            })
            .expect("BUG: a fresh ui_runtime has no root attached");
        let pipeline = ui_runtime
            .ui_runtime()
            .widgets()
            .pipeline_owner()
            .expect("BUG: a ui_runtime's presentation installs its pipeline");
        let adopted_vsync = RefCell::new(None);
        let mut host = Self {
            ui_runtime,
            slot,
            pipeline,
            adopted_vsync,
            submits_before_last_pump: 0,
        };
        host.pump(Duration::ZERO);
        host
    }

    /// Replace the tree under test and run the next frame: at once, or once a
    /// dropped frame's retry is due.
    pub(super) fn swap(&mut self, tree: BoxedView) {
        *self.slot.borrow_mut() = tree;
        let root = self
            .shallowest(TypeId::of::<HarnessRoot>())
            .expect("BUG: the harness root stays mounted");
        self.schedule_rebuild(root);
        let wait = self
            .ui_runtime
            .time_to_next_frame()
            .unwrap_or(Duration::ZERO);
        self.pump(wait);
    }

    /// Mark `(element, depth)` dirty, as a `setState` does.
    pub(super) fn schedule_rebuild(&self, (element, depth): (ElementId, usize)) {
        let widgets = self.ui_runtime.ui_runtime().widgets();
        widgets.with_element_tree_mut(|tree| {
            if let Some(node) = tree.get_mut(element) {
                node.element_mut().mark_needs_build();
            }
        });
        widgets.with_build_owner_mut(|owner| {
            owner.schedule_build_for(element, depth, flui_view::RebuildReason::StateChange);
        });
    }

    /// Run one frame `dt` after the last.
    pub(super) fn pump(&mut self, dt: Duration) {
        self.submits_before_last_pump = self.ui_runtime.sink().submits();
        let _outcome = self.ui_runtime.pump(dt);
    }

    /// Run one frame `dt` after the last, as [`Self::pump`] does, and report what it did
    /// ([`HeadlessHost::pump_reported`]).
    pub(super) fn pump_reported(&mut self, dt: Duration) -> crate::FrameReport {
        self.submits_before_last_pump = self.ui_runtime.sink().submits();
        self.ui_runtime.pump_reported(dt)
    }

    /// Deliver a pointer event through the UI runtime's input path.
    pub(super) fn dispatch_pointer(&self, event: &PointerEvent) {
        self.ui_runtime
            .dispatch(PlatformInput::Pointer(event.clone()));
    }

    /// Deliver a key event through the UI runtime's input path.
    pub(super) fn dispatch_key(&self, event: flui_platform::input::keyboard::KeyEvent) {
        self.ui_runtime.dispatch(PlatformInput::Keyboard(event));
    }

    /// Deliver an input-method event, as the platform delivers one between
    /// frames.
    pub(super) fn dispatch_ime(&self, event: flui_platform::ImeEvent) {
        self.ui_runtime.dispatch(PlatformInput::Ime(event));
    }

    /// The shallowest mounted element of `view_type` below the harness root
    /// (the UI runtime's root scopes above it are never a caller's view), with its
    /// depth.
    pub(super) fn shallowest(&self, view_type: TypeId) -> Option<(ElementId, usize)> {
        let harness_root = TypeId::of::<HarnessRoot>();
        self.with_tree(|tree| {
            let root = if view_type == harness_root {
                None
            } else {
                Some(
                    shallowest_of(tree, harness_root, None)
                        .expect("BUG: the harness root stays mounted")
                        .0,
                )
            };
            shallowest_of(tree, view_type, root)
        })
    }

    /// Run `f` over the UI runtime's element tree.
    pub(super) fn with_tree<R>(&self, f: impl FnOnce(&mut ElementTree) -> R) -> R {
        self.ui_runtime
            .ui_runtime()
            .widgets()
            .with_element_tree_mut(f)
    }

    /// Run `f` over the UI runtime's build owner.
    pub(super) fn with_build_owner<R>(&self, f: impl FnOnce(&BuildOwner) -> R) -> R {
        self.ui_runtime.ui_runtime().widgets().with_build_owner(f)
    }

    /// Run `f` over the UI runtime's element tree with a predicate that says
    /// whether an element belongs to the tree under test (below the harness
    /// root) rather than to the UI runtime's root scopes.
    pub(super) fn with_tree_under_test<R>(
        &self,
        f: impl FnOnce(&ElementTree, &dyn Fn(ElementId) -> bool) -> R,
    ) -> R {
        self.with_tree(|tree| {
            let tree: &ElementTree = tree;
            let (root, _) = shallowest_of(tree, TypeId::of::<HarnessRoot>(), None)
                .expect("BUG: the harness root stays mounted");
            let under_test = |id: ElementId| is_descendant(tree, id, root);
            f(tree, &under_test)
        })
    }

    /// Replace the adopted registry.
    pub(super) fn adopt_vsync(&self, vsync: Vsync) -> Result<(), VsyncRegistrationError> {
        let unchanged = self
            .adopted_vsync
            .borrow()
            .as_ref()
            .is_some_and(|(current, _)| current.is_same(&vsync));
        if unchanged {
            return Ok(());
        }
        let parent = self.ui_runtime.ui_runtime().vsync();
        let registration = parent.attach_child(&vsync)?;
        let outgoing = self.adopted_vsync.replace(Some((vsync, registration)));
        if let Some((registry, seat)) = outgoing {
            parent.detach_child(&seat);
            drop(registry);
        }
        Ok(())
    }

    pub(super) fn ui_runtime(&self) -> &HeadlessHost {
        &self.ui_runtime
    }

    pub(super) fn ui_runtime_mut(&mut self) -> &mut HeadlessHost {
        &mut self.ui_runtime
    }

    pub(super) fn pipeline(&self) -> &PipelineCell {
        &self.pipeline
    }

    pub(super) fn clock(&self) -> &crate::host::HostClock {
        self.ui_runtime.clock()
    }

    /// Move the clock between two input events, applying what the host's
    /// scenario has due ([`HeadlessHost::advance`]).
    pub(super) fn advance(&self, dt: std::time::Duration) {
        self.ui_runtime.advance(dt);
    }

    /// Whether the last pump submitted a scene.
    pub(super) fn did_paint_last_frame(&self) -> bool {
        self.ui_runtime.sink().submits() > self.submits_before_last_pump
    }
}

/// The shallowest element of `view_type`, within `under`'s subtree when given.
fn shallowest_of(
    tree: &ElementTree,
    view_type: TypeId,
    under: Option<ElementId>,
) -> Option<(ElementId, usize)> {
    tree.iter_nodes()
        .filter(|(_, node)| node.element().view_type_id() == view_type)
        .filter(|(id, _)| under.is_none_or(|ancestor| is_descendant(tree, *id, ancestor)))
        .min_by_key(|(_, node)| node.depth())
        .map(|(id, node)| (id, node.depth()))
}

fn is_descendant(tree: &ElementTree, mut id: ElementId, ancestor: ElementId) -> bool {
    while let Some(parent) = tree
        .get(id)
        .and_then(flui_view::__runtime::ElementNode::parent)
    {
        if parent == ancestor {
            return true;
        }
        id = parent;
    }
    false
}
