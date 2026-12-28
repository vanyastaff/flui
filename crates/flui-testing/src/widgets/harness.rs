//! An element-level headless harness for widget crates' tests.
//!
//! [`lay_out`](super::lay_out) is the canonical geometry harness, but route,
//! overlay and text-editing code needs element-tree probes (`children_of`,
//! `view_type_of`) and the text-input capability, which
//! [`LaidOut`](super::LaidOut) deliberately does not expose. This is the
//! trimmed element-level equivalent: the same UI runtime host (every frame is
//! `UiRuntime::pump`), an 800 × 600 surface with the root aligned top-left, no
//! geometry helpers, and the same pointer-contact identity and
//! sample-interval policy as the canonical harness via [`PointerContacts`] /
//! [`POINTER_SAMPLE_INTERVAL`].
//!
//! [`mount_with_ime`] gives the UI runtime's window a recording input-method host
//! (pull-model, as on Windows) and [`mount_with_push_ime`] a recording push
//! text input, so the UI runtime's presentation owns the IME
//! session and its frames are text-store
//! transactions exactly as on screen: commits close for the frame's
//! duration, and the grants queued meanwhile run once it returns.

use std::any::TypeId;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ElementId;
use flui_foundation::geometry::Bounds;
use flui_foundation::geometry::Offset;
use flui_interaction::events::{
    PointerButton, PointerKind, make_cancel_event_for_id, make_down_event_for_id_with_button,
    make_move_event_for_id_with_button, make_up_event_for_id_with_button,
};
use flui_interaction::ids::PointerId;
use flui_painting::Alignment;
use flui_platform::PlatformInput;
use flui_rendering::pipeline::PipelineCell;
use flui_view::__runtime::ElementNode;
use flui_view::{View, ViewExt};
use flui_widgets::Align;

use super::host::WidgetHost;
use super::{POINTER_SAMPLE_INTERVAL, PointerContacts, dispatch_synthetic_pointer};
use crate::host::HeadlessWindow;

/// The surface every [`Harness`] mounts into.
const SURFACE: (u32, u32) = (800, 600);

/// A mounted, laid-out widget tree.
pub struct Harness {
    host: WidgetHost,
    /// Concrete type of the caller's logical root below presentation
    /// infrastructure. Element-structure probes resolve this node lazily.
    logical_root_type: TypeId,
    pipeline_owner: PipelineCell,
    /// Per-contact pointer identity, shared with [`super::LaidOut`] so the
    /// two cannot drift.
    contacts: PointerContacts,
    /// The button the in-flight contact pressed, which its moves hold and
    /// its release lets go.
    button: std::cell::Cell<PointerButton>,
}

impl std::fmt::Debug for Harness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Harness")
            .field("ui_runtime", self.host.ui_runtime())
            .finish_non_exhaustive()
    }
}

/// Mount `root` as the render-tree root and drive one frame. The UI runtime's
/// window offers no text input, so a field attaches to a session no
/// platform input method serves.
pub fn mount(root: impl View) -> Harness {
    mount_in(root, HeadlessWindow::new(SURFACE.0, SURFACE.1))
}

/// [`mount`], on a window that names `platform`: the runtime installs its
/// [`PlatformConvention`](flui_view::environment::PlatformConvention) above
/// the root and the app-root bindings, so the whole tree, the clipboard and
/// traversal chords included, follows that platform's conventions.
pub fn mount_on(root: impl View, platform: flui_platform::TargetPlatform) -> Harness {
    mount_in(
        root,
        HeadlessWindow::new(SURFACE.0, SURFACE.1).with_platform(platform),
    )
}

/// [`mount`], with a window whose input method pulls from the focused field,
/// as the Win32 text services do (ADR-0135): the UI runtime's presentation tells
/// a recording host which field's store takes input
/// ([`Harness::active_text_store`], [`Harness::store_host_calls`]), and
/// [`Harness::dispatch_ime`] still delivers push events to the active field.
pub fn mount_with_ime(root: impl View) -> Harness {
    mount_in(
        root,
        HeadlessWindow::new(SURFACE.0, SURFACE.1).with_text_store_host(),
    )
}

/// [`mount_with_ime`], on a window that names `platform`, as
/// [`mount_on`] names it.
pub fn mount_with_ime_on(root: impl View, platform: flui_platform::TargetPlatform) -> Harness {
    mount_in(
        root,
        HeadlessWindow::new(SURFACE.0, SURFACE.1)
            .with_text_store_host()
            .with_platform(platform),
    )
}

/// [`mount_with_ime_on`], with a host that answers `ui` for who draws the
/// focused field's selection UI, as iOS's host answers
/// [`SelectionUi::Platform`](flui_platform::text::store::SelectionUi::Platform).
pub fn mount_with_selection_ui_on(
    root: impl View,
    platform: flui_platform::TargetPlatform,
    ui: flui_platform::text::store::SelectionUi,
) -> Harness {
    mount_in(
        root,
        HeadlessWindow::new(SURFACE.0, SURFACE.1)
            .with_text_store_host_drawing(ui)
            .with_platform(platform),
    )
}

/// [`mount`], with a window that offers a recording push-model text input:
/// the UI runtime's presentation enables the IME and reports the
/// candidate area ([`Harness::cursor_area_calls`],
/// [`Harness::ime_allowed_calls`]), and [`Harness::dispatch_ime`] delivers
/// platform IME events to it.
pub fn mount_with_push_ime(root: impl View) -> Harness {
    mount_in(
        root,
        HeadlessWindow::new(SURFACE.0, SURFACE.1).with_text_input(),
    )
}

fn mount_in(root: impl View, window: HeadlessWindow) -> Harness {
    let logical_root_type = root.view_type_id();
    let host = WidgetHost::mount(aligned(root), window, None);
    let pipeline_owner = host.pipeline().clone();
    Harness {
        host,
        logical_root_type,
        pipeline_owner,
        contacts: PointerContacts::new(),
        button: std::cell::Cell::new(PointerButton::PRIMARY),
    }
}

/// The harness's one wrapper: the root at its own size in the top-left.
fn aligned(root: impl View) -> flui_view::BoxedView {
    Align::new(Alignment::TOP_LEFT).child(root).boxed()
}

impl Harness {
    /// Focus manager that owns this harness's mounted tree.
    pub fn focus_manager(&self) -> Rc<flui_interaction::focus::FocusManager> {
        self.host
            .ui_runtime()
            .ui_runtime()
            .widgets()
            .with_build_owner(flui_view::__runtime::BuildOwner::focus_manager)
    }

    /// The clipboard this tree's widgets acquire through
    /// `ctx.capability::<ClipboardCapability>()`.
    pub fn clipboard(&self) -> flui_interaction::testing::ScriptedClipboard {
        self.host.ui_runtime().clipboard()
    }

    /// The primary selection this tree's widgets acquire through
    /// `ctx.capability::<PrimarySelectionCapability>()`, on a window whose
    /// platform has one (Linux, through [`mount_on`]); elsewhere they are
    /// refused it.
    pub fn primary_selection(&self) -> flui_interaction::testing::ScriptedPrimarySelection {
        self.host.ui_runtime().primary_selection()
    }

    /// Run an owner-side test action inside the UI runtime's owner scope.
    pub fn enter_owner_scope<R>(&self, callback: impl FnOnce() -> R) -> R {
        self.host.ui_runtime().enter(|_| callback())
    }

    /// Run `f` over the tree's `BuildOwner`, for a test that sets a per-owner
    /// knob (the error-view factory) the public widget surface does not expose.
    pub fn with_build_owner_mut<R>(
        &mut self,
        f: impl FnOnce(&mut flui_view::__runtime::BuildOwner) -> R,
    ) -> R {
        self.host
            .ui_runtime()
            .ui_runtime()
            .widgets()
            .with_build_owner_mut(f)
    }

    /// Turn semantics on, as a platform adapter does when assistive
    /// technology attaches; the next frame assembles the tree.
    pub fn enable_semantics(&mut self) {
        self.host.ui_runtime().enable_semantics();
    }

    /// The accessibility tree as a platform adapter would receive it, or
    /// `None` until [`enable_semantics`](Self::enable_semantics) has been
    /// called and a frame has run since.
    #[must_use]
    pub fn a11y_tree(&self) -> Option<crate::a11y::A11yTree> {
        super::a11y_tree(&self.pipeline_owner)
    }

    /// Deliver an accessibility action inside this tree's UI runtime; see
    /// [`LaidOut::invoke_semantics_action`](super::LaidOut::invoke_semantics_action).
    ///
    /// # Errors
    ///
    /// See [`InvokeActionError`](crate::a11y::InvokeActionError).
    pub fn invoke_semantics_action(
        &self,
        request: crate::a11y::ActionRequest,
    ) -> Result<flui_semantics::ActionOutcome, crate::a11y::InvokeActionError> {
        let host = self.host.ui_runtime();
        let presentation = host.primary_window().presentation_id();
        host.enter(|ui_runtime| {
            crate::a11y::invoke_semantics_action(
                ui_runtime,
                presentation,
                &self.pipeline_owner,
                request,
            )
        })
    }

    /// Advance the UI runtime's virtual clock by the shared
    /// [`POINTER_SAMPLE_INTERVAL`] before a synthetic Move that records a new
    /// velocity sample — the same mechanism (and same 8ms rationale) as
    /// [`super::LaidOut`]. Synthetic readings carry the UI runtime clock's elapsed
    /// time as their hardware timestamp, so a spin-wait on the real clock (which
    /// made sample spacing depend on however much wall-clock time the test
    /// process happened to be scheduled between dispatch calls) is neither
    /// necessary nor correct.
    ///
    /// Only a Move calls this: `DragGestureRecognizer::handle_down` always
    /// resets the velocity tracker before recording its own sample, so a Down
    /// has no predecessor sample to space apart from, and advancing the clock
    /// there would only cost deadline-timing tests virtual time they did not
    /// ask to spend.
    fn advance_pointer_clock(&self) {
        self.host.advance(POINTER_SAMPLE_INTERVAL);
    }

    /// Begin a new mouse contact at logical `(x, y)`, hit-testing the mounted
    /// render tree.
    pub fn dispatch_pointer_down(&self, x: f64, y: f64) {
        self.dispatch_pointer_down_with_button(x, y, PointerButton::PRIMARY);
    }

    /// Begin a new mouse contact at logical `(x, y)` with `button` pressed,
    /// hit-testing the mounted render tree. The contact's moves hold
    /// `button` and its release lets it go.
    pub fn dispatch_pointer_down_with_button(&self, x: f64, y: f64, button: PointerButton) {
        self.button.set(button);
        let event = make_down_event_for_id_with_button(
            self.contacts.begin(),
            Offset::new(x, y),
            PointerKind::Mouse,
            button,
        )
        .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// Move the in-flight contact to logical `(x, y)`, one sample interval
    /// after the previous event.
    pub fn dispatch_pointer_move(&self, x: f64, y: f64) {
        self.advance_pointer_clock();
        let event = make_move_event_for_id_with_button(
            self.current_contact(),
            Offset::new(x, y),
            PointerKind::Mouse,
            self.button.get(),
        )
        .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// Lift the in-flight contact at logical `(x, y)`.
    pub fn dispatch_pointer_up(&self, x: f64, y: f64) {
        let event = make_up_event_for_id_with_button(
            self.current_contact(),
            Offset::new(x, y),
            PointerKind::Mouse,
            self.button.get(),
        )
        .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// Cancel the in-flight contact — the platform withdrawing a gesture
    /// (a system gesture taking over, a window losing the pointer). Carries no
    /// position, matching `make_cancel_event_for_id`.
    pub fn dispatch_pointer_cancel(&self) {
        let event = make_cancel_event_for_id(self.current_contact(), PointerKind::Mouse);
        dispatch_synthetic_pointer(&self.host, event);
    }

    fn current_contact(&self) -> PointerId {
        self.contacts.current()
    }

    /// Every IME cursor area the UI runtime reported to the window, in delivery
    /// order.
    ///
    /// # Panics
    ///
    /// Panics unless the harness was mounted with [`mount_with_push_ime`]:
    /// no other window offers a push text input, so there is
    /// nothing to record, and a test reading this without it is testing the
    /// wrong harness.
    pub fn cursor_area_calls(&self) -> Vec<Bounds<f64>> {
        self.host
            .ui_runtime()
            .window()
            .ime_cursor_areas()
            .expect("cursor_area_calls requires a window with a text input (mount_with_push_ime)")
    }

    /// Platform IME enable/disable calls in delivery order.
    ///
    /// # Panics
    ///
    /// As [`Self::cursor_area_calls`].
    pub fn ime_allowed_calls(&self) -> Vec<bool> {
        self.host
            .ui_runtime()
            .window()
            .ime_allowed_calls()
            .expect("ime_allowed_calls requires mount_with_push_ime")
    }

    /// Every field status the UI runtime's presentation told the platform
    /// text input, in delivery order: one when a field is attached, one each
    /// time its status changes.
    ///
    /// # Panics
    ///
    /// As [`Self::cursor_area_calls`].
    pub fn field_status_calls(&self) -> Vec<flui_platform::text::store::TextStoreStatus> {
        self.host
            .ui_runtime()
            .window()
            .ime_field_statuses()
            .expect("field_status_calls requires mount_with_push_ime")
    }

    /// Deliver an IME event to the UI runtime's primary presentation, as the
    /// platform delivers one between frames.
    pub fn dispatch_ime(&self, event: &flui_platform::ImeEvent) {
        self.host
            .ui_runtime()
            .dispatch(PlatformInput::Ime(event.clone()));
    }

    /// Number of fields the UI runtime's input-method host serves (zero or one).
    ///
    /// # Panics
    ///
    /// As [`Self::store_host_calls`].
    pub fn active_ime_clients(&self) -> usize {
        usize::from(self.active_text_store().is_some())
    }

    /// The text store the UI runtime's presentation last told its host to serve:
    /// the surface a platform input method pulls from (ADR-0090).
    ///
    /// # Panics
    ///
    /// As [`Self::store_host_calls`].
    pub fn active_text_store(&self) -> Option<Rc<dyn flui_platform::text::store::TextStore>> {
        self.store_host().focused_store()
    }

    /// Every call the UI runtime's presentation made on its input-method host, in
    /// order.
    ///
    /// # Panics
    ///
    /// Panics unless the harness was mounted with [`mount_with_ime`]: no
    /// other window offers a host.
    pub fn store_host_calls(&self) -> Vec<crate::text_store_host::StoreHostCall> {
        self.store_host().calls()
    }

    /// Has the input-method host put completions off
    /// ([`RecordingTextStoreHost::put_completions_off`](crate::text_store_host::RecordingTextStoreHost::put_completions_off)).
    ///
    /// # Panics
    ///
    /// As [`Self::store_host_calls`].
    pub fn put_completions_off(&self) {
        self.store_host().put_completions_off();
    }

    fn store_host(&self) -> &Rc<crate::text_store_host::RecordingTextStoreHost> {
        self.host
            .ui_runtime()
            .text_store_host()
            .expect("the input-method host requires mount_with_ime")
    }

    /// The root element id.
    pub fn root(&mut self) -> ElementId {
        self.host
            .shallowest(self.logical_root_type)
            .map(|(id, _)| id)
            .expect("the caller's logical root must remain mounted below presentation scopes")
    }

    /// Drive a frame **without** dirtying the root, so only what an
    /// `OverlayHandle` / `OverlayEntry` scheduled through its `RebuildHandle`
    /// rebuilds. Every rebuild assertion depends on this: a root-dirtying pump
    /// would rebuild the whole tree and prove nothing.
    ///
    /// The frame is the UI runtime's `UiRuntime::pump`, so it is a transaction for
    /// text stores as on screen: commits close for its duration, and the
    /// grants queued meanwhile run once it returns.
    pub fn tick(&mut self) {
        self.host.pump(Duration::ZERO);
    }

    /// Advance the UI runtime's clock by `dt`, then drive a frame as
    /// [`tick`](Self::tick) does.
    pub fn pump_for(&mut self, dt: Duration) {
        self.host.pump(dt);
    }

    /// The headless window the tree is mounted in: its haptic actuator,
    /// cursor and input regions record what the UI runtime handed it.
    #[must_use]
    pub fn window(&self) -> &crate::host::HeadlessWindow {
        self.host.ui_runtime().window()
    }

    /// Apply `values` as the host's next system-preference revision; see
    /// [`HeadlessHost::set_system_preferences`](crate::host::HeadlessHost::set_system_preferences).
    pub fn set_system_preferences(&self, values: flui_platform::SystemPreferences) {
        self.host.ui_runtime().set_system_preferences(values);
    }

    /// Report the window shown or hidden; see
    /// [`HeadlessHost::set_window_visible`](crate::host::HeadlessHost::set_window_visible).
    pub fn set_window_visible(&self, visible: bool) {
        self.host.ui_runtime().set_window_visible(visible);
    }

    /// Report the window focused or not; see
    /// [`HeadlessHost::set_window_focused`](crate::host::HeadlessHost::set_window_focused).
    pub fn set_window_focused(&self, focused: bool) {
        self.host.ui_runtime().set_window_focused(focused);
    }

    /// Replace the root view and settle.
    ///
    /// The harness root rebuilds with `new_root` under the same `Align`, so a
    /// root of the same type updates in place; toggling a field on one root
    /// type is how a subtree gets unmounted.
    pub fn swap_root(&mut self, new_root: impl View) {
        self.logical_root_type = new_root.view_type_id();
        self.host.swap(aligned(new_root));
    }

    /// The children of `parent`, in order: by slot under a parent that lists
    /// its children, and by the position the host answers under a lazy one,
    /// whose children all hold slot 0.
    pub fn children_of(&mut self, parent: ElementId) -> Vec<ElementId> {
        let mut kids: Vec<_> = self.host.with_tree(|tree| {
            let host = tree.get(parent).map(ElementNode::element);
            tree.iter_nodes()
                .filter(|(_, node)| node.parent() == Some(parent))
                .map(|(id, node)| {
                    let lazy_slot = host.and_then(|host| host.lazy_slot_of(id));
                    (lazy_slot, node.slot(), id)
                })
                .collect()
        });
        kids.sort_unstable();
        kids.into_iter().map(|(_, _, id)| id).collect()
    }

    /// The UI runtime's **own** scheduler — never `UpdateScheduler::instance()`.
    ///
    /// A post-frame callback registered here is drained by the UI runtime's
    /// frame, after the pipeline commits layout.
    pub fn scheduler(&self) -> &flui_scheduler::UpdateScheduler {
        self.host.ui_runtime().ui_runtime().scheduler()
    }

    /// The shared pipeline owner, so a post-frame callback can read committed
    /// geometry from inside the frame.
    pub fn pipeline_owner(&self) -> PipelineCell {
        self.pipeline_owner.clone()
    }

    /// The owner-local post-frame handle the UI runtime installed on this tree's
    /// `BuildOwner`, so a test can `schedule` a callback that captures
    /// the (`!Send`) [`PipelineCell`] on its owning thread.
    pub fn post_frame_handle(&mut self) -> flui_scheduler::PostFrameHandle {
        self.host
            .ui_runtime()
            .ui_runtime()
            .widgets()
            .with_build_owner(|owner| owner.post_frame_handle().cloned())
            .expect("the ui_runtime installs an owner-local post-frame handle")
    }

    /// The `kind()` of every render object currently in the tree.
    ///
    /// The one structural probe a widget-level test has: it says *which* render
    /// objects a view built, without duplicating the render-layer harness in
    /// `flui-objects`, which is where their behavior is pinned.
    pub fn render_kinds(&self) -> Vec<&'static str> {
        self.pipeline_owner.with(|owner| {
            owner
                .render_tree()
                .iter()
                .map(|(_, node)| node.kind())
                .collect()
        })
    }

    /// The concrete view type behind element `id`.
    pub fn view_type_of(&mut self, id: ElementId) -> TypeId {
        self.host.with_tree(|tree| {
            tree.get(id)
                .map(|node| node.element().view_type_id())
                .expect("the probed element must be mounted")
        })
    }

    /// The parent of element `id`, if any.
    pub fn parent_of(&mut self, id: ElementId) -> Option<ElementId> {
        self.host
            .with_tree(|tree| tree.get(id).and_then(ElementNode::parent))
    }

    /// Every mounted element whose view is of type `ty`, in arbitrary order.
    pub fn elements_of_type(&mut self, ty: TypeId) -> Vec<ElementId> {
        self.host.with_tree(|tree| {
            tree.iter_nodes()
                .filter(|(_, node)| node.element().view_type_id() == ty)
                .map(|(id, _)| id)
                .collect()
        })
    }

    /// The only child of `parent`.
    pub fn only_child(&mut self, parent: ElementId) -> ElementId {
        let kids = self.children_of(parent);
        assert_eq!(kids.len(), 1, "expected exactly one child of {parent:?}");
        kids[0]
    }
}
