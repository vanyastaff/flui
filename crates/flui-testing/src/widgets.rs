//! Headless view-level layout harness, shared by the integration tests of
//! `flui-widgets` and of the design-system packages built on it
//! (`flui-material`, `flui-cupertino`).
//!
//! It mounts a root [`View`] (a widget tree) as the render-tree root, runs a
//! build pass (reconciling and mounting the whole subtree's render objects),
//! then drives a real headless frame and exposes the resulting render-node
//! geometry. The tree is the root of a [`HeadlessHost`](crate::host::HeadlessHost):
//! every frame is the UI runtime's own `UiRuntime::pump` on a manual clock, under
//! the UI runtime's root scopes (`GestureArenaScope`, `VsyncScope`, `FocusTreeRoot`,
//! `MediaQuery`) and `flui_widgets::app_root`, exactly as a runner drives it on
//! screen. No GPU, no OS
//! window, no process-global state, so the tests are order-independent and
//! run in parallel.
//!
//! This module is the single canonical harness: the per-crate
//! `tests/common/mod.rs` files are thin re-export shims over it, so mount
//! ordering, pointer-contact identity and virtual-clock policy cannot drift
//! apart between crates.

pub mod harness;
mod host;
mod shared_signal;
mod signal_probe;

pub use shared_signal::SharedSignal;
pub use signal_probe::{ProbeRoot, ProbeRootState, ProbeSignals, SignalProbe};

use rustc_hash::FxHashSet;
use std::any::TypeId;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_animation::{Vsync, VsyncRegistrationError};
use flui_foundation::geometry::Axis;
use flui_foundation::geometry::Matrix4;
use flui_foundation::geometry::{Offset, RRect, Rect, Size};
use flui_foundation::{ElementId, RenderId};
use flui_interaction::events::{
    PointerButtons, PointerEvent, PointerKind, make_cancel_event_for_id, make_down_event_for_id,
    make_down_event_for_id_with_button, make_move_event_for_id, make_up_event_for_id,
    make_up_event_for_id_with_button,
};
use flui_interaction::ids::PointerId;
use flui_objects::{
    RenderAnimatedInset, RenderAnimatedOpacity, RenderAnimatedSize, RenderClipOval, RenderClipPath,
    RenderClipRRect, RenderClipRect, RenderConstraintsTransformBox, RenderContainer,
    RenderFittedBox, RenderGrid, RenderImage, RenderIndexedStack, RenderOpacity, RenderParagraph,
    RenderPhysicalModel, RenderPhysicalShape, RenderStack, RenderWrap,
};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_painting::styling::BorderRadius;
use flui_platform::EventTime;
use flui_rendering::constraints::{BoxConstraints, SliverGeometry};
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineCell;
use flui_rendering::storage::{IntrinsicDimension, RenderNode};
use flui_rendering::testing::inspect;
use flui_view::BoxedView;
use flui_view::InheritedView;
use flui_view::View;
use flui_view::ViewExt;

use flui_widgets::{Align, ConstrainedBox, UnconstrainedBox};

use self::host::WidgetHost;
use crate::host::{HeadlessWindow, KitStorage};

/// A laid-out widget tree, mounted in a [`HeadlessHost`](crate::host::HeadlessHost)
/// so geometry can be queried after layout, and re-driven with
/// [`LaidOut::pump`] / [`LaidOut::tick`] / [`LaidOut::pump_for`]. Every frame
/// is the UI runtime's own `UiRuntime::pump`.
///
/// `pipeline_owner` is a clone of the UI runtime's own `PipelineCell`, so
/// geometry reads observe the frame the UI runtime just ran.
pub struct LaidOut {
    host: WidgetHost,
    pipeline_owner: PipelineCell,
    /// Concrete identity of the caller's root below the presentation scopes.
    logical_root_type: TypeId,
    /// Whether this mount wrapped the caller in [`Align`] so a non-tight
    /// [`lay_out`] request actually reaches the widget. [`Self::pump_widget`]
    /// keeps the same wrappers, so a swap reconciles them in place.
    loosen_with_align: bool,
    /// The caller's constraints, re-applied under the [`Align`] loosener
    /// when the surface cannot carry them itself: a non-zero minimum (`Align`
    /// loosens to `0..=max`, which would drop it, e.g.
    /// `StackFit::Passthrough` under min 50) or a fractional maximum (the
    /// surface is whole pixels). [`ConstrainedBox`] sits above the logical
    /// root so it does not steal `find_by_render_type("RenderConstrainedBox")`.
    reapply_constraints: Option<BoxConstraints>,
    /// How [`UnconstrainedBox`] restores infinite caller maxes after the
    /// pipeline `RenderView` tight-fills a finite surface. Ancestor of the
    /// logical root, so it does not steal
    /// `find_by_render_type("RenderConstraintsTransformBox")`.
    unconstrained_wrap: UnconstrainedWrap,
    /// Per-contact pointer identity for the synthetic dispatch helpers.
    contacts: PointerContacts,
    /// The kind of the in-flight contact, shared by its Move/Up/Cancel.
    contact_kind: Cell<PointerKind>,
}

impl std::fmt::Debug for LaidOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The ui_runtime/pipeline internals are deliberately opaque here — a
        // harness value in a test failure message is identified by what it
        // mounted, not by the machinery driving it.
        f.debug_struct("LaidOut")
            .field("logical_root_type", &self.logical_root_type)
            .finish_non_exhaustive()
    }
}

/// Pointer-contact identity for synthetic dispatch: every Down gets a fresh
/// pointer id so sequential contacts cannot collide in the UI runtime-owned
/// arena (matching production, where the platform never recycles an id into
/// a still-tracked gesture), while the contact's own Move/Up/Cancel share
/// the id its Down allocated.
#[derive(Debug)]
pub struct PointerContacts {
    /// Next contact's pointer id.
    next: Cell<u64>,
    /// Pointer id of the in-flight contact, shared by its Move/Up/Cancel.
    /// Zero means "no contact has begun yet" — [`PointerId`] itself starts
    /// at one, so the sentinel cannot collide with a real contact.
    current: Cell<u64>,
}

impl Default for PointerContacts {
    fn default() -> Self {
        Self::new()
    }
}

impl PointerContacts {
    /// A tracker with no contact begun yet.
    pub fn new() -> Self {
        Self {
            next: Cell::new(1),
            current: Cell::new(0),
        }
    }

    /// Allocate a fresh pointer id for a new contact and remember it.
    pub fn begin(&self) -> PointerId {
        let id = self.next.get();
        self.next.set(
            id.checked_add(1)
                .expect("BUG: headless pointer id space exhausted"),
        );
        self.current.set(id);
        PointerId::try_from(id).expect("BUG: headless pointer ids start at one")
    }

    /// Resolve the pointer id of the in-flight contact.
    ///
    /// # Panics
    ///
    /// Panics when no contact has begun — a synthetic Move/Up/Cancel without
    /// a preceding Down is a malformed stream no real platform produces, so
    /// the harness refuses it loudly instead of inventing an identity.
    pub fn current(&self) -> PointerId {
        PointerId::try_from(self.current.get())
            .expect("BUG: pointer Down must precede Move, Up, or Cancel")
    }

    /// Retire the in-flight contact, so a stray Move/Up/Cancel after it trips
    /// [`current`](Self::current)'s assertion instead of silently reusing a
    /// completed contact's id.
    ///
    /// Without this the sentinel only ever caught the very first malformed
    /// dispatch of a test — everything after the first completed contact
    /// inherited a plausible-looking id and was routed as if the gesture were
    /// still live.
    pub fn end(&self) {
        self.current.set(0);
    }
}

/// Default spacing between the synthetic pointer samples that record a
/// velocity sample — i.e. contact Moves, and only those (see
/// `LaidOut::advance_pointer_clock`).
///
/// 8ms is a ~120Hz pointer-report interval: faster than a 60Hz display, which
/// is what a high-report-rate pointer actually does, and comfortably inside
/// the velocity tracker's 100ms fit horizon so a short synthetic drag yields
/// several usable samples. It is deliberately NOT
/// `flui_interaction::pointer::DEFAULT_SAMPLE_PERIOD`
/// (16.667ms) — that constant is the *resampling* cadence, the rate at which
/// coalesced input is replayed toward the frame, a different quantity from
/// how far apart a test spaces the raw samples it feeds in.
///
/// Advancing the UI runtime's virtual clock by this fixed amount before each
/// such dispatch means the spacing the velocity tracker records never depends
/// on how much real time the test process happened to be scheduled between
/// calls.
pub const POINTER_SAMPLE_INTERVAL: Duration = Duration::from_millis(8);

/// Synthetic readings use the same virtual time as the UI runtime's frame and
/// gesture clocks. Explicit hardware events bypass this producer.
fn dispatch_synthetic_pointer(host: &WidgetHost, mut event: PointerEvent) {
    let nanos = u64::try_from(host.clock().elapsed().as_nanos())
        .expect("BUG: headless pointer time exceeds the nanosecond range");
    let time = EventTime::from_nanos(nanos);
    match &mut event {
        PointerEvent::Down(down) => down.sample.time = time,
        PointerEvent::Up(up) => up.sample.time = time,
        PointerEvent::Move(movement) => {
            let mut sample = *movement.current();
            sample.time = time;
            *movement = flui_interaction::events::PointerMove::new(
                movement.pointer,
                movement.buttons,
                sample,
            )
            .with_modifiers(movement.modifiers)
            .with_coalesced(movement.coalesced().to_vec())
            .with_predicted(movement.predicted().to_vec());
        }
        PointerEvent::Cancel(cancel) => cancel.time = time,
        PointerEvent::Scroll(scroll) => scroll.time = time,
        PointerEvent::SmartZoom(zoom) => zoom.time = time,
        PointerEvent::TouchpadHold(hold) => hold.time = time,
        PointerEvent::TouchpadSwipe(swipe) => swipe.time = time,
        _ => unreachable!(
            "synthetic pointer helpers produce measured contacts, scrolls and trackpad actions"
        ),
    }
    host.dispatch_pointer(&event);
}

/// Loose constraints from `0` up to `max × max` on both axes.
pub fn loose(max: f64) -> BoxConstraints {
    BoxConstraints::loose(Size::new(max, max))
}

/// Tight constraints forcing exactly `width × height`.
pub fn tight(width: f64, height: f64) -> BoxConstraints {
    BoxConstraints::tight(Size::new(width, height))
}

/// How the harness [`UnconstrainedBox`] wrap treats incoming maxes.
#[derive(Clone, Copy)]
enum UnconstrainedWrap {
    /// Both incoming maxes are finite — no wrap.
    Off,
    /// Caller asked for infinite max on both axes.
    Both,
    /// Keep this axis's incoming constraint, free the other.
    Keep(Axis),
}

/// Which [`UnconstrainedWrap`] restores infinite caller maxes after the
/// pipeline `RenderView` tight-fills a finite surface.
fn unconstrained_wrap_for(constraints: &BoxConstraints) -> UnconstrainedWrap {
    match (
        constraints.max_width.is_finite(),
        constraints.max_height.is_finite(),
    ) {
        (true, true) => UnconstrainedWrap::Off,
        (false, false) => UnconstrainedWrap::Both,
        (true, false) => UnconstrainedWrap::Keep(Axis::Horizontal),
        (false, true) => UnconstrainedWrap::Keep(Axis::Vertical),
    }
}

/// Presentation wrap under the UI runtime's root scopes: optional `Align`
/// loosener, then `UnconstrainedBox` for infinite axes, then `ConstrainedBox`
/// for the caller's constraints when the surface cannot carry them. Always
/// boxed, so [`LaidOut::pump_widget`] hands the harness root the same shape
/// it mounted.
fn wrap_presentation(
    scoped: impl View,
    loosen_with_align: bool,
    reapply_constraints: Option<BoxConstraints>,
    unconstrained_wrap: UnconstrainedWrap,
) -> BoxedView {
    let mut tree: BoxedView = scoped.boxed();
    if let Some(extra) = reapply_constraints {
        tree = ConstrainedBox::new(extra).child(tree).boxed();
    }
    match unconstrained_wrap {
        UnconstrainedWrap::Off => {}
        UnconstrainedWrap::Both => {
            tree = UnconstrainedBox::new()
                .alignment(Alignment::TOP_LEFT)
                .child(tree)
                .boxed();
        }
        UnconstrainedWrap::Keep(axis) => {
            tree = UnconstrainedBox::new()
                .alignment(Alignment::TOP_LEFT)
                .constrained_axis(axis)
                .child(tree)
                .boxed();
        }
    }
    if loosen_with_align {
        tree = Align::new(Alignment::TOP_LEFT).child(tree).boxed();
    }
    tree
}

/// Surface size used when a constraint axis is unbounded: the production
/// `WidgetsBinding` default root-view seed (800×600).
const DEFAULT_SURFACE: (u32, u32) = (800, 600);

/// The whole-pixel surface a mount under `constraints` presents into: the
/// biggest finite size, rounded up, or [`DEFAULT_SURFACE`] per unbounded axis.
fn surface_for(constraints: &BoxConstraints) -> (u32, u32) {
    let axis = |extent: f64, fallback: u32| {
        if extent.is_finite() {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a test surface is a small, non-negative pixel count"
            )]
            let pixels = extent.ceil().max(0.0) as u32;
            pixels
        } else {
            fallback
        }
    };
    let biggest = constraints.biggest();
    (
        axis(biggest.width, DEFAULT_SURFACE.0),
        axis(biggest.height, DEFAULT_SURFACE.1),
    )
}

/// Build `root`, mount it under a headless UI runtime, and lay it out under
/// `constraints` with one UI runtime frame. A frame the UI runtime drops (a panic or a
/// pipeline error) is raised, so a regression is loud.
///
/// The UI runtime's surface is the constraints' biggest finite size in whole
/// pixels (800×600 per unbounded axis), and the UI runtime tight-fills it. A tight
/// whole-pixel request reaches the caller as it is; anything else goes
/// through an `Align` loosener, with the caller's constraints re-applied
/// below it where the surface cannot carry them. Infinite maxes are restored
/// with `UnconstrainedBox`, so a `ListBody` or `Flex` does not see the
/// clamped surface and trip "must have unlimited space along its main axis".
pub fn lay_out(root: impl View, constraints: BoxConstraints) -> LaidOut {
    mount_laid_out(
        root,
        constraints,
        None,
        flui_platform::TargetPlatform::Unknown,
        KitInput::Push,
    )
}

/// Like [`lay_out`], in a window that names `platform`: the tree follows its
/// conventions, and the host provides what a runner provides there, the
/// primary selection on Linux among it.
pub fn lay_out_on(
    root: impl View,
    constraints: BoxConstraints,
    platform: flui_platform::TargetPlatform,
) -> LaidOut {
    mount_laid_out(root, constraints, None, platform, KitInput::Push)
}

/// Like [`lay_out_on`], in a window whose input method pulls from the focused
/// field through a recording host that answers `ui` for who draws the
/// field's selection UI, as a harness from
/// [`harness::mount_with_selection_ui_on`] has.
pub fn lay_out_with_selection_ui_on(
    root: impl View,
    constraints: BoxConstraints,
    platform: flui_platform::TargetPlatform,
    ui: flui_platform::text::store::SelectionUi,
) -> LaidOut {
    mount_laid_out(root, constraints, None, platform, KitInput::Pull(ui))
}

/// Like [`lay_out`], with `storage` as the UI runtime's byte storage: the tree's
/// widgets acquire it as the `StorageCapability`. Mounting a new tree
/// over the same storage after dropping the first is how a test restarts an
/// application.
pub fn lay_out_with_storage(
    root: impl View,
    constraints: BoxConstraints,
    storage: impl flui_platform::Storage,
) -> LaidOut {
    mount_laid_out(
        root,
        constraints,
        Some(KitStorage {
            host: Arc::new(storage),
            provided: None,
        }),
        flui_platform::TargetPlatform::Unknown,
        KitInput::Push,
    )
}

/// Like [`lay_out_with_storage`], with the application providing `provided`
/// as the `StorageCapability` in place of the host's `host` storage: the
/// tree's widgets acquire `provided`, and the host's own storage is still
/// there to tell whether anything reached it.
pub fn lay_out_with_provided_storage(
    root: impl View,
    constraints: BoxConstraints,
    host: impl flui_platform::Storage,
    provided: impl flui_platform::Storage,
) -> LaidOut {
    mount_laid_out(
        root,
        constraints,
        Some(KitStorage {
            host: Arc::new(host),
            provided: Some(Arc::new(provided)),
        }),
        flui_platform::TargetPlatform::Unknown,
        KitInput::Push,
    )
}

/// How a laid-out window's input method reaches the focused field.
#[derive(Clone, Copy)]
enum KitInput {
    /// Pushed events ([`LaidOut::dispatch_ime`]).
    Push,
    /// Pulled through a recording store host that answers this for who
    /// draws the selection UI.
    Pull(flui_platform::text::store::SelectionUi),
}

fn mount_laid_out(
    root: impl View,
    constraints: BoxConstraints,
    storage: Option<KitStorage>,
    platform: flui_platform::TargetPlatform,
    input: KitInput,
) -> LaidOut {
    let logical_root_type = root.view_type_id();
    let surface = surface_for(&constraints);
    let exact_surface =
        BoxConstraints::tight(Size::new(f64::from(surface.0), f64::from(surface.1)));
    let loosen_with_align = constraints != exact_surface;
    let fractional_max = [constraints.max_width, constraints.max_height]
        .iter()
        .any(|max| max.is_finite() && max.fract() != 0.0);
    let reapply_constraints = if loosen_with_align
        && (constraints.min_width > 0.0 || constraints.min_height > 0.0 || fractional_max)
    {
        Some(constraints)
    } else {
        None
    };
    let unconstrained_wrap = unconstrained_wrap_for(&constraints);
    let wrapped = wrap_presentation(
        root,
        loosen_with_align,
        reapply_constraints,
        unconstrained_wrap,
    );
    // Every platform window has an input method: the kit's plays a push-model
    // one, so [`LaidOut::dispatch_ime`] reaches the focused field, unless the
    // caller asked for a host the input method pulls through.
    let window = HeadlessWindow::new(surface.0, surface.1).with_platform(platform);
    let window = match input {
        KitInput::Push => window.with_text_input(),
        KitInput::Pull(ui) => window.with_text_store_host_drawing(ui),
    };
    let host = WidgetHost::mount(wrapped, window, storage);
    let pipeline_owner = host.pipeline().clone();

    LaidOut {
        host,
        pipeline_owner,
        logical_root_type,
        loosen_with_align,
        reapply_constraints,
        unconstrained_wrap,
        contacts: PointerContacts::new(),
        contact_kind: Cell::new(PointerKind::Touch),
    }
}

/// Shallowest mounted element of `logical_root_type` → its render id.
///
/// RenderViews own a node directly. Composition roots (`StatelessView` /
/// `StatefulView`, e.g. [`AnimatedContainer`](flui_widgets::AnimatedContainer)) do
/// not: walk to the first render-owning descendant so `LaidOut::root` still
/// names the caller's outermost laid-out box (the "size of the
/// widget"). [`Container`](flui_widgets::Container) is a `RenderView` and takes the
/// direct path.
fn resolve_logical_render_root(host: &WidgetHost, logical_root_type: TypeId) -> RenderId {
    let (logical_root_id, _) = host
        .shallowest(logical_root_type)
        .expect("the caller's logical root must remain mounted below presentation scopes");
    host.with_tree(|tree| {
        if let Some(render_id) = tree
            .get(logical_root_id)
            .and_then(|node| node.element().render_id())
        {
            return render_id;
        }

        // Level-order: the outermost composed render object is the first child
        // that owns one (`AnimatedContainer` → `RenderContainer`, …), not a
        // deeper leaf.
        let mut queue: Vec<_> = tree
            .get(logical_root_id)
            .map_or_default(|node| node.child_ids().to_vec());
        let mut index = 0;
        while index < queue.len() {
            let id = queue[index];
            index += 1;
            let Some(node) = tree.get(id) else {
                continue;
            };
            if let Some(render_id) = node.element().render_id() {
                return render_id;
            }
            queue.extend(node.child_ids().iter().copied());
        }

        panic!(
            "BUG: the caller's logical root must own a render object, or compose one, after \
             bootstrap"
        );
    })
}

/// Like [`lay_out`], but drives implicitly-animated widgets under a registry
/// the caller built: the harness adopts `vsync` and ticks it at every frame's
/// time, beside the UI runtime's own registry, so every controller a descendant
/// `VsyncScope` (built from the same `vsync`) registered advances.
///
/// The caller threads `vsync` into the root widget (so its build wraps the
/// animated subtree in `VsyncScope::new(vsync.clone(), …)`) AND passes the same
/// handle here, so the scope a descendant reads and the registry the harness
/// drives are one and the same. A widget below no scope of its own registers
/// with the UI runtime's registry, which the UI runtime ticks itself.
///
/// # Panics
/// Panics when `vsync` is closed, already belongs to another parent, or refuses
/// admission. Test setup must provide an admissible registry; later replacement
/// through [`LaidOut::adopt_vsync`] returns a typed error.
pub fn lay_out_animated(root: impl View, constraints: BoxConstraints, vsync: Vsync) -> LaidOut {
    let laid = lay_out(root, constraints);
    laid.host
        .adopt_vsync(vsync)
        .expect("animated harness requires an open registry without another parent");
    laid
}

impl LaidOut {
    /// Focus manager that owns this mounted widget tree.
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
    /// platform has one (Linux, through [`lay_out_on`]); elsewhere they are
    /// refused it.
    pub fn primary_selection(&self) -> flui_interaction::testing::ScriptedPrimarySelection {
        self.host.ui_runtime().primary_selection()
    }

    /// The UI runtime's own scheduler, for a probe that must observe frame
    /// ordering directly (e.g. whether a callback fired from inside
    /// [`LaidOut::pump_widget`]'s postframe recheck lands in the SAME
    /// frame's post-frame phase or a later one). `UpdateScheduler` is
    /// `Arc`-backed and `Clone`, so cloning it merely shares a handle to the
    /// same UI runtime-owned callback queues.
    pub fn scheduler(&self) -> flui_scheduler::UpdateScheduler {
        self.host.ui_runtime().ui_runtime().scheduler().clone()
    }

    /// Run an owner-side action inside the UI runtime's owner scope.
    pub fn enter_owner_scope<R>(&self, callback: impl FnOnce() -> R) -> R {
        self.host.ui_runtime().enter(|_| callback())
    }

    /// Apply application motion policy through this tree's UI runtime.
    /// The next pump observes it in animation ticks and inherited MediaQuery.
    ///
    /// # Panics
    ///
    /// Propagates the first publication or frame-request callback failure,
    /// after the runtime has committed the preference.
    pub fn set_motion_override(&self, preference: flui_animation::MotionOverride) {
        self.host.ui_runtime().set_motion_override(preference);
    }

    /// Apply `values` as the host's next system-preference revision; see
    /// [`HeadlessHost::set_system_preferences`](crate::host::HeadlessHost::set_system_preferences).
    pub fn set_system_preferences(&self, values: flui_platform::SystemPreferences) {
        self.host.ui_runtime().set_system_preferences(values);
    }

    /// Report the window focused or not; see
    /// [`HeadlessHost::set_window_focused`](crate::host::HeadlessHost::set_window_focused).
    pub fn set_window_focused(&self, focused: bool) {
        self.host.ui_runtime().set_window_focused(focused);
    }

    /// Report the window shown or hidden; see
    /// [`HeadlessHost::set_window_visible`](crate::host::HeadlessHost::set_window_visible).
    pub fn set_window_visible(&self, visible: bool) {
        self.host.ui_runtime().set_window_visible(visible);
    }

    /// Ask to close the tree's window for `reason`, as its platform does
    /// ([`HeadlessHost::request_close`](crate::host::HeadlessHost::request_close)).
    /// The window's close guard is asked first: a close it refuses is
    /// recorded and nothing changes, and the pump after its last hold is
    /// released carries the close out. Otherwise the window closes now: its
    /// composition is committed, its lifecycle observers are told it is
    /// detached, and, being the host's only window, it retires the UI runtime
    /// as a real host does, disposing the tree and ending what the runtime
    /// still held to answer. `true` when it closed now.
    pub fn request_close(&mut self, reason: flui_view::CloseReason) -> bool {
        let host = self.host.ui_runtime_mut();
        let window = host.primary_window();
        host.request_close(window, reason)
    }

    /// Whether the tree's window has closed: a close carried out at once by
    /// [`request_close`](Self::request_close), one carried out by a pump
    /// after its last hold was released or a decision closed it, or a session
    /// end. A close refused and still recorded is not one.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        let host = self.host.ui_runtime();
        host.is_closed(host.primary_window())
    }

    /// End the session the tree runs in, as the operating system does at log
    /// off or shut down once the session is ending, through the steps a
    /// runner answers it with ([`HeadlessHost::end_session`](crate::host::HeadlessHost::end_session)):
    /// the session-ended notice, then the presentation hears `Detached`, what
    /// the documents published is written, and the window closes past every
    /// hold ([`CloseReason::SessionEnd`](flui_view::CloseReason::SessionEnd)
    /// can no longer be refused once the session is ending). The tree's
    /// window plays the platform-neutral window system on every build
    /// target.
    ///
    /// # Panics
    ///
    /// As [`HeadlessHost::end_session`](crate::host::HeadlessHost::end_session).
    pub fn end_session(&mut self) {
        let _answer = self
            .host
            .ui_runtime_mut()
            .end_session(flui_platform::SessionEndPhase::Ending);
    }

    /// Deliver an accessibility action to the node it addresses, as a platform
    /// adapter would, inside this tree's UI runtime — where a widget's owner-local
    /// action handlers run.
    ///
    /// Synchronous: the handler has run when this returns. The production
    /// path queues the request and runs it at the next pump's drain; this
    /// hands it to the same door, the presentation's `dispatch_semantics_action`,
    /// at once, at the same kind of frame boundary.
    ///
    /// # Errors
    ///
    /// See [`InvokeActionError`](crate::a11y::InvokeActionError): a malformed node
    /// identity, a platform action FLUI does not route, or a request the
    /// semantics tree does not resolve.
    pub fn invoke_semantics_action(
        &self,
        request: crate::a11y::ActionRequest,
    ) -> Result<flui_semantics::ActionOutcome, crate::a11y::InvokeActionError> {
        let pipeline = self.pipeline_owner();
        let host = self.host.ui_runtime();
        let presentation = host.primary_window().presentation_id();
        host.enter(|ui_runtime| {
            crate::a11y::invoke_semantics_action(ui_runtime, presentation, &pipeline, request)
        })
    }

    /// The removed views and render objects whose destructors panicked since the last take
    /// ([`HeadlessHost::take_destructor_panics`](crate::host::HeadlessHost::take_destructor_panics)):
    /// one not taken fails the next pump.
    pub fn take_destructor_panics(&mut self) -> Vec<crate::host::DestructorPanicSeen> {
        self.host.take_destructor_panics()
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

    /// The last cursor the UI runtime set on its window, from the hovered
    /// region's cursor through the presentation's mouse tracker.
    pub fn cursor(&self) -> flui_platform::Cursor {
        self.host.ui_runtime().window().cursor()
    }

    /// The window the tree presents into, for what it recorded (the cursor, the input
    /// regions handed to the OS).
    pub fn window(&self) -> &crate::host::HeadlessWindow {
        self.host.ui_runtime().window()
    }

    /// Move the window to a monitor of scale `scale_factor` and run a frame at it; see
    /// [`HeadlessHost::set_scale_factor`](crate::host::HeadlessHost::set_scale_factor).
    ///
    /// # Panics
    ///
    /// If the window's logical size at `scale_factor` is no drawable area;
    /// [`try_set_scale_factor`](Self::try_set_scale_factor) answers that
    /// instead.
    pub fn set_scale_factor(&mut self, scale_factor: flui_foundation::geometry::DevicePixelRatio) {
        self.try_set_scale_factor(scale_factor).expect(
            "a scale the window's size has metrics at; try_set_scale_factor answers one it has not",
        );
    }

    /// [`set_scale_factor`](Self::set_scale_factor) for a scale that may make
    /// no metrics; see
    /// [`HeadlessHost::try_set_scale_factor`](crate::host::HeadlessHost::try_set_scale_factor).
    /// A frame runs only when the window changed.
    ///
    /// # Errors
    ///
    /// The [`InvalidMetrics`](flui_foundation::geometry::InvalidMetrics) the
    /// window's size at `scale_factor` makes; nothing changes.
    pub fn try_set_scale_factor(
        &mut self,
        scale_factor: flui_foundation::geometry::DevicePixelRatio,
    ) -> Result<(), flui_foundation::geometry::InvalidMetrics> {
        let host = self.host.ui_runtime_mut();
        let window = host.primary_window();
        host.try_set_scale_factor(window, scale_factor)?;
        self.host.pump(Duration::ZERO);
        Ok(())
    }

    /// Move the window to `display` at its current scale; see
    /// [`HeadlessHost::move_to_display`](crate::host::HeadlessHost::move_to_display). No frame
    /// runs.
    pub fn move_to_display(&mut self, display: Option<flui_platform::DisplayId>) {
        let host = self.host.ui_runtime_mut();
        let window = host.primary_window();
        host.move_to_display(window, display);
    }

    /// The listener the UI runtime registered on its window for actions assistive
    /// technology requests; see
    /// [`HeadlessHost::accessibility_action_listener`](crate::host::HeadlessHost::accessibility_action_listener).
    pub fn accessibility_action_listener(
        &self,
    ) -> Option<flui_semantics::platform::AccessibilityActionListener> {
        self.host.ui_runtime().accessibility_action_listener()
    }

    /// The current render id of the root widget's render object.
    /// A composition root can replace its render subtree during any frame.
    pub fn root(&self) -> RenderId {
        resolve_logical_render_root(&self.host, self.logical_root_type)
    }

    /// Resolve the caller's logical render root after the latest frame.
    pub fn current_root(&self) -> RenderId {
        self.root()
    }

    /// Number of nodes in the caller's logical render subtree.
    ///
    /// Presentation-owned traversal anchors are deliberately excluded: this
    /// helper measures the widget tree supplied to [`lay_out`], not the
    /// infrastructure that owns and presents it.
    pub fn render_node_count(&self) -> usize {
        let root = self.current_root();
        self.pipeline_owner.with(|owner| {
            let render_tree = owner.render_tree();
            let mut pending = vec![root];
            let mut count = 0;

            while let Some(id) = pending.pop() {
                count += 1;
                pending.extend(render_tree.children(id).iter().copied());
            }

            count
        })
    }

    /// Count live elements whose concrete view type is `V` in the tree under
    /// test (the UI runtime's root scopes above it are not counted).
    ///
    /// Build failures are recovered in the element tree as `ErrorView`
    /// substitutions and need not remove an outer presentation wrapper's
    /// render root, so render-tree inspection alone cannot observe that
    /// recovery — build-error assertions inspect the element tree directly.
    pub fn count_elements_by_view_type<V: View>(&mut self) -> usize {
        let expected = TypeId::of::<V>();
        self.host.with_tree_under_test(|tree, under_test| {
            tree.iter_nodes()
                .filter(|(id, node)| node.element().view_type_id() == expected && under_test(*id))
                .count()
        })
    }

    /// How many elements depend on the mounted inherited view of type `V`.
    ///
    /// Answers a question no other seam can: whether a widget took an
    /// inherited dependency. Rebuild counting cannot substitute — changing an
    /// inherited value means rebuilding the widget that provides it, which
    /// rebuilds the whole subtree regardless of who depends on what, so a
    /// rebuild-counting oracle reports the same thing for a dependent and a
    /// non-dependent child.
    ///
    /// # Panics
    ///
    /// If the tree holds no `V`, or more than one. A zero from an absent
    /// provider is indistinguishable from the real "nothing depends on it"
    /// such a test is usually establishing; and with two providers mounted
    /// (nested or sibling `Directionality` subtrees are ordinary) picking
    /// whichever occupies the first slab slot would let a dependency on the
    /// OTHER one read as zero — a broken test passing quietly. Both are
    /// refused rather than guessed.
    pub fn inherited_dependent_count<V: InheritedView>(&mut self) -> usize {
        let expected = TypeId::of::<V>();
        let providers: Vec<ElementId> = self.host.with_tree_under_test(|tree, under_test| {
            tree.iter_nodes()
                .filter(|(id, node)| node.element().view_type_id() == expected && under_test(*id))
                .map(|(id, _node)| id)
                .collect()
        });
        match providers.as_slice() {
            [only] => self
                .host
                .with_build_owner(|owner| owner.inherited_dependents(*only).len()),
            [] => panic!(
                "no mounted inherited element of type {} — a zero here would \
                 be indistinguishable from a real 'nothing depends on it'",
                std::any::type_name::<V>()
            ),
            many => panic!(
                "{} mounted inherited elements of type {} — this oracle cannot \
                 say which one a dependency was registered against, and \
                 picking the first would let a dependency on another read as \
                 zero",
                many.len(),
                std::any::type_name::<V>()
            ),
        }
    }

    /// The `i`-th render-tree child of `id`.
    pub fn child(&self, id: RenderId, index: usize) -> RenderId {
        self.pipeline_owner
            .with(|owner| owner.render_tree().children(id)[index])
    }

    /// The full ordered list of `id`'s direct render-tree children — paint
    /// AND (front-to-back) hit-test order in this rendering model: a LATER
    /// child paints on top and is hit-tested first.
    pub fn children(&self, id: RenderId) -> Vec<RenderId> {
        self.pipeline_owner
            .with(|owner| owner.render_tree().children(id).to_vec())
    }

    /// The first render-tree child of `id`.
    pub fn only_child(&self, id: RenderId) -> RenderId {
        self.child(id, 0)
    }

    /// The laid-out size of a render node, or `None` for a node that exists
    /// but has not been laid out yet — a lazy child built by the frame's
    /// post-paint safety net and waiting for the next frame, say.
    pub fn try_size(&self, id: RenderId) -> Option<Size> {
        self.pipeline_owner
            .with(|owner| inspect::box_geometry(owner, id))
    }

    /// The laid-out size of a render node.
    pub fn size(&self, id: RenderId) -> Size {
        self.pipeline_owner
            .with(|owner| inspect::box_geometry(owner, id))
            .expect("render node should have box geometry after layout")
    }

    /// The typed snapshot of one mounted render node, without its children: read a field by
    /// type, `laid.render_node(id).get::<Rgba>("color")`. Mirrors the flui-material harness
    /// helper, so parity ports can assert configuration reached the render object without
    /// downcasting.
    ///
    /// # Panics
    ///
    /// When `id` is not a live node of the render tree.
    pub fn render_node(&self, id: RenderId) -> flui_foundation::inspect::SnapshotNode {
        self.pipeline_owner
            .with(|owner| inspect::node_snapshot(owner, id))
    }

    /// The `Debug` text of a render node's untyped field `name` — a field its object could
    /// only describe by `Debug` (`Value::Debug`, counted as untyped by the snapshot), such as
    /// a `RenderDecoratedBox`'s `decoration`. `None` when the node has no such field or the
    /// field is typed; prefer [`render_node`](Self::render_node) and a typed `get` for those.
    pub fn render_debug_field(&self, id: RenderId, name: &str) -> Option<String> {
        use flui_foundation::inspect::OwnedValue;

        match self.render_node(id).field(name)?.value {
            OwnedValue::Debug(ref text) => Some(text.clone()),
            _ => None,
        }
    }

    /// The committed sliver geometry of a render node.
    pub fn sliver_geometry(&self, id: RenderId) -> SliverGeometry {
        self.pipeline_owner
            .with(|owner| inspect::sliver_geometry(owner, id))
            .expect("render node should have sliver geometry after layout")
    }

    /// The paint offset of a render node relative to its parent.
    pub fn offset(&self, id: RenderId) -> Offset {
        self.pipeline_owner
            .with(|owner| inspect::render_offset(owner, id))
            .expect("render node should have an offset after layout")
    }

    /// The screen-space (root-local) offset of `id`, by summing paint offsets
    /// up the render-tree ancestry.
    ///
    /// Use this instead of [`offset`](Self::offset) when the node whose own
    /// parent-relative offset carries a change (e.g. scroll translation) is
    /// not `id` itself but some ancestor of it (a sliver adapter, say) — a
    /// bare `offset(id)` would silently read 0 in that case. Only valid when
    /// every node between the root and `id` translates (no scale/rotation),
    /// which holds for the box-protocol trees these tests build.
    pub fn absolute_offset(&self, id: RenderId) -> Offset {
        self.pipeline_owner.with(|owner| {
            let render_tree = owner.render_tree();
            let mut x = 0.0_f64;
            let mut y = 0.0_f64;
            let mut current = id;
            loop {
                if let Some(node_offset) = inspect::render_offset(owner, current) {
                    x += node_offset.dx;
                    y += node_offset.dy;
                }
                match render_tree.parent(current) {
                    Some(parent) => current = parent,
                    None => break,
                }
            }
            offset(x, y)
        })
    }

    /// Turn on semantics, so the next [`pump`](Self::pump) assembles an
    /// accessibility tree this harness can query.
    ///
    /// Off by default: a harness that never asks pays nothing for the phase.
    /// It must be called BEFORE the frame that should carry the tree — the
    /// phase it controls has already run for the mount frame. It attaches
    /// assistive technology to the UI runtime's window, as a platform adapter
    /// does, and the next frame reconciles that onto the pipeline.
    pub fn enable_semantics(&mut self) {
        self.host.ui_runtime().enable_semantics();
    }

    /// Move the screen reader's cursor to `node` of the published tree, or
    /// off it for `None`, as VoiceOver or TalkBack reports it; the subtrees it
    /// left and entered hear of it at the next [`pump`](Self::pump)
    /// ([`HeadlessHost::move_assistive_focus`](crate::host::HeadlessHost::move_assistive_focus)).
    pub fn move_assistive_focus(&mut self, node: Option<crate::a11y::NodeId>) {
        self.host.ui_runtime().move_assistive_focus(node);
    }

    /// The accessibility tree exactly as a platform adapter would receive it,
    /// or `None` until [`enable_semantics`](Self::enable_semantics) has been
    /// called and a frame has run since.
    ///
    /// This is the widget layer's only window onto assembled semantics; the
    /// sliver parity cases that record a "no semantics-tree assertion
    /// capability here" gap are describing its absence.
    #[must_use]
    pub fn a11y_tree(&self) -> Option<crate::a11y::A11yTree> {
        a11y_tree(&self.pipeline_owner)
    }

    /// The published ids of the nodes that declare `anchor`
    /// ([`Semantics::anchor`](flui_widgets::Semantics::anchor)), in the
    /// vocabulary of [`a11y_tree`](Self::a11y_tree): how a test finds the
    /// node a widget named without naming it by label. Empty until
    /// [`enable_semantics`](Self::enable_semantics) has been called and a
    /// frame has run, and while no addressable node declares the anchor.
    #[must_use]
    pub fn a11y_nodes_named_by(
        &self,
        anchor: &flui_semantics::SemanticsAnchor,
    ) -> Vec<crate::a11y::NodeId> {
        self.pipeline_owner.with(|owner| {
            owner.semantics_owner().map_or_default(|semantics| {
                semantics
                    .tree()
                    .iter()
                    .filter(|(_, node)| node.config().anchors().contains(anchor))
                    .filter_map(|(_, node)| node.accessibility_id())
                    .map(|identity| crate::a11y::NodeId(identity.as_u64()))
                    .collect()
            })
        })
    }

    /// Drive one more frame after external state has changed — the headless
    /// equivalent of what `setState` schedules: mark the root dirty, then pump a
    /// zero-time frame (rebuild the subtree + re-run layout/paint). Used by the
    /// `setState` (contract C1) test, where the root's `ViewState` reads a value
    /// mutated between frames.
    ///
    /// The frame advances no time.
    pub fn pump(&mut self) {
        if self.host.ui_runtime().is_retired() {
            // The window closed and the tree went with its runtime: only
            // time, the writes and the background lanes move.
            self.host.pump(Duration::ZERO);
            return;
        }
        let logical_root = self
            .host
            .shallowest(self.logical_root_type)
            .expect("the caller's logical root must remain mounted below presentation scopes");
        self.host.schedule_rebuild(logical_root);
        self.host.pump(Duration::ZERO);
    }

    /// Drive a frame WITHOUT marking the root dirty — the headless equivalent of
    /// a vsync/animation tick. The frame's build absorbs
    /// whatever the external inbox holds (an `AnimatedView` scheduled by a
    /// listenable change) throughout the drain — both entries already queued
    /// between frames and ones a build in this same tick schedules mid-drain
    /// (issue #1180) — rebuilds those elements, and re-runs layout/paint.
    /// This is what distinguishes an animation-driven rebuild from a
    /// `setState`/`pump` one.
    pub fn tick(&mut self) {
        self.host.pump(Duration::ZERO);
    }

    /// Stop frames running background work; see
    /// [`HeadlessHost::hold_background`](crate::host::HeadlessHost::hold_background).
    pub fn hold_background(&mut self) {
        self.host.ui_runtime_mut().hold_background();
    }

    /// Let frames run background work again; see
    /// [`HeadlessHost::release_background`](crate::host::HeadlessHost::release_background).
    pub fn release_background(&mut self) {
        self.host.ui_runtime_mut().release_background();
    }

    /// Run queued background work now; see
    /// [`HeadlessHost::run_background`](crate::host::HeadlessHost::run_background).
    pub fn run_background(&mut self) -> usize {
        self.host.ui_runtime_mut().run_background()
    }

    /// Background work queued and not yet finished; see
    /// [`HeadlessHost::pending_background`](crate::host::HeadlessHost::pending_background).
    #[must_use]
    pub fn pending_background(&self) -> usize {
        self.host.ui_runtime().pending_background()
    }

    /// Hot-reload entry point: mark every mounted element dirty, without
    /// unmounting or disposing state.
    ///
    /// Call [`pump`](Self::pump) afterward to run the rebuild. Paired with
    /// [`reassemble_render_tree`](Self::reassemble_render_tree) this is the
    /// headless twin of production `Presentation::reassemble`.
    pub fn perform_reassemble(&mut self) {
        self.host.ui_runtime().enter(|ui_runtime| {
            ui_runtime
                .widgets()
                .perform_reassemble(flui_view::dev_reload::ReassembleImage::Kept);
        });
    }

    /// Hot-reload render half: mark the render tree's layout + paint dirty.
    ///
    /// Call before [`pump`](Self::pump) after
    /// [`perform_reassemble`](Self::perform_reassemble).
    pub fn reassemble_render_tree(&self) {
        self.pipeline_owner
            .with_mut(flui_rendering::pipeline::PipelineOwner::reassemble);
    }

    /// Adopt `vsync`: every frame ticks it at the frame's time, beside the
    /// UI runtime's own registry. Descendants must receive the same handle through
    /// their `VsyncScope`. Replaces a registry adopted before.
    /// Re-adopting the same registry is a no-op. A refused replacement keeps
    /// the current registry attached and its pending runs deliverable.
    ///
    /// # Errors
    /// Returns the child admission refusal from [`Vsync::attach_child`].
    pub fn adopt_vsync(&mut self, vsync: Vsync) -> Result<(), VsyncRegistrationError> {
        self.host.adopt_vsync(vsync)
    }

    /// Advance `dt` of virtual time and drive a frame — the animation-frame
    /// analogue: ticks registered controllers (whose listenable notifications
    /// schedule the dependent `AnimatedView`/`FadeTransition` rebuild into the
    /// build inbox), absorbs it throughout the drain — same-pump for a
    /// notification a build in this tick triggers, not just ones already
    /// queued (issue #1180) — and re-runs layout/paint. No root dirtying.
    pub fn pump_for(&mut self, dt: Duration) {
        self.host.pump(dt);
    }

    /// Advance `dt` and drive a frame, as [`Self::pump_for`] does, and report
    /// what it did: the build owner's report of the frame, the pipeline's
    /// counters across it and what its scene patch cost (see
    /// [`crate::FrameReport`]). Counts, not timings, so a perf scenario
    /// compares them exactly against a checked-in baseline.
    #[deprecated(
        note = "use `Tester::pump` and `Frame::report`, or `Tester::measure` for the steps it \
                runs (flui_testing::scenario), which count each frame as this does"
    )]
    pub fn pump_report(&mut self, dt: Duration) -> crate::FrameReport {
        self.host.pump_reported(dt)
    }

    /// Every node the last frame drew, with the geometry and opacity the window shows it at
    /// (ADR-0321 §1): what [`crate::motion::MotionRun`] samples each frame.
    pub(crate) fn presented_nodes(&self) -> Vec<flui_rendering::pipeline::PresentedNode> {
        let shown = self.host.ui_runtime().shown_at();
        let at = shown.unwrap_or(flui_layer::TrackTime::REST);
        self.pipeline_owner.with(|owner| owner.presented_nodes(at))
    }

    /// Virtual time since this harness mounted.
    pub(crate) fn elapsed(&self) -> Duration {
        self.host.clock().elapsed()
    }

    /// Whether the host's loop would run another frame at once: an animation, a scheduled
    /// frame or pending work asks for one.
    pub(crate) fn wants_frame(&self) -> bool {
        self.host.ui_runtime().time_to_next_frame() == Some(Duration::ZERO)
    }

    /// Run `f` over the tree's `BuildOwner`, for a test that needs to reach a
    /// knob the public widget surface does not expose (the fixpoint's
    /// lazy-band pass budget, a planted layout-builder entry). The UI runtime
    /// holds the owner behind its widgets binding, so the access is a
    /// closure, not a borrow.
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

    /// The UI runtime's **own** scheduler — never `UpdateScheduler::instance()`.
    ///
    /// `pump_for` drives this one; a post-frame callback parked anywhere else is
    /// never drained.
    pub fn binding_scheduler(&self) -> flui_scheduler::UpdateScheduler {
        self.scheduler()
    }

    /// The shared pipeline owner, so a post-frame callback can read committed
    /// geometry from inside the frame.
    pub fn pipeline_owner(&self) -> PipelineCell {
        self.pipeline_owner.clone()
    }

    /// The committed opacity of a [`RenderOpacity`] node (e.g. the one a
    /// `FadeTransition` builds) or a [`RenderAnimatedOpacity`] node (the one
    /// `AnimatedOpacity` builds): the accepted normalized value of the node. While a motion
    /// track draws the second it is the value the track rests at;
    /// [`Frame::opacities`](crate::frame::Frame::opacities) reads what is shown. Panics if `id`
    /// is neither.
    pub fn opacity(&self, id: RenderId) -> f64 {
        self.pipeline_owner.with(|owner| {
            let node = owner
                .render_tree()
                .get(id)
                .expect("render node should exist");
            if let Some(render) = node.downcast_render_object::<Mounted<RenderOpacity>>() {
                return render.configuration().opacity();
            }
            if let Some(render) = node.downcast_render_object::<Mounted<RenderAnimatedOpacity>>() {
                return render.configuration().opacity();
            }
            panic!("render node should be a RenderOpacity or RenderAnimatedOpacity");
        })
    }

    /// The opacity component of the [`RenderOpacity`] node's `paint_effects`
    /// — `None` when the node paints via a fast-path passthrough (opacity
    /// `1.0`, no `OpacityLayer` needed) or when it is fully transparent
    /// (opacity `0.0`, subtree skipped, also no layer needed); `Some(alpha)`
    /// otherwise. This is the exact quantity the pipeline reads through
    /// `&dyn RenderObject<BoxProtocol>` to decide whether to push an opacity
    /// layer. Panics if `id` is not a `RenderOpacity`.
    pub fn opacity_paint_alpha(&self, id: RenderId) -> Option<f64> {
        self.pipeline_owner.with(|owner| {
            let node = owner
                .render_tree()
                .get(id)
                .expect("render node should exist");
            node.downcast_render_object::<Mounted<RenderOpacity>>()
                .expect("render node should be a RenderOpacity");
            node.paint_effects()
                .and_then(|effects| effects.opacity)
                .map(flui_rendering::traits::PaintOpacity::alpha)
        })
    }

    /// Whether the [`RenderOpacity`] node at `id` suppresses painting its
    /// child entirely (a fully transparent opacity paints nothing). Panics if `id` is not a `RenderOpacity`.
    pub fn opacity_skip_paint(&self, id: RenderId) -> bool {
        self.pipeline_owner.with(|owner| {
            let node = owner
                .render_tree()
                .get(id)
                .expect("render node should exist");
            node.downcast_render_object::<Mounted<RenderOpacity>>()
                .expect("render node should be a RenderOpacity");
            node.skip_paint()
        })
    }

    /// The [`Clip`] behavior of a clip-family render node (`RenderClipRect`,
    /// `RenderClipRRect`, `RenderClipOval`, `RenderClipPath`), a
    /// [`RenderFittedBox`] (which stores `clip_behavior` today even though
    /// active clip-painting is still pending — see its module doc), a
    /// physical-model render node (`RenderPhysicalModel`,
    /// `RenderPhysicalShape`), or a [`RenderConstraintsTransformBox`]
    /// (`UnconstrainedBox`'s render object). Panics if `id` is none of the
    /// eight.
    pub fn clip_behavior(&self, id: RenderId) -> Clip {
        self.pipeline_owner.with(|owner| {
            let node = owner
                .render_tree()
                .get(id)
                .expect("render node should exist");
            if let Some(render) = node.downcast_render_object::<Mounted<RenderClipRect>>() {
                return render.configuration().clip_behavior();
            }
            if let Some(render) = node.downcast_render_object::<Mounted<RenderClipRRect>>() {
                return render.configuration().clip_behavior();
            }
            if let Some(render) = node.downcast_render_object::<Mounted<RenderClipOval>>() {
                return render.configuration().clip_behavior();
            }
            if let Some(render) = node.downcast_render_object::<Mounted<RenderClipPath>>() {
                return render.configuration().clip_behavior();
            }
            if let Some(render) = node.downcast_render_object::<Mounted<RenderFittedBox>>() {
                return render.configuration().clip_behavior();
            }
            if let Some(render) = node.downcast_render_object::<Mounted<RenderPhysicalModel>>() {
                return render.configuration().clip_behavior();
            }
            if let Some(render) = node.downcast_render_object::<Mounted<RenderPhysicalShape>>() {
                return render.configuration().clip_behavior();
            }
            if let Some(render) =
                node.downcast_render_object::<Mounted<RenderConstraintsTransformBox>>()
            {
                return render.configuration().clip_behavior();
            }
            panic!(
                "render node should be a clip-family render object (Rect/RRect/Oval/Path), a \
             RenderFittedBox, a physical-model render object (Model/Shape), or a \
             RenderConstraintsTransformBox"
            );
        })
    }

    /// Whether the render node at `id` must clip its children to its size. It is one of the boxes
    /// that clip at their overflow (`RenderStack`, `RenderIndexedStack`, `RenderWrap`,
    /// `RenderGrid`, `RenderFittedBox`, `RenderAnimatedSize`, `RenderConstraintsTransformBox`,
    /// `RenderAnimatedInset`), and the call panics for another.
    ///
    /// It is `true` when a child of the last layout that committed an answer lies outside the box,
    /// and after a layout that failed, that a descendant degraded or whose size the walk refused.
    /// `RenderGrid` answers whatever its clip is, and `true` before its first
    /// layout. The others answer by the clip they report: `false` under `Clip::None` and before the
    /// first layout.
    pub fn has_visual_overflow(&self, id: RenderId) -> bool {
        self.pipeline_owner.with(|owner| {
            let node = owner
                .render_tree()
                .get(id)
                .expect("render node should exist");
            if node
                .downcast_render_object::<Mounted<RenderStack>>()
                .is_some()
            {
                return clips_a_child(node);
            }
            if node
                .downcast_render_object::<Mounted<RenderIndexedStack>>()
                .is_some()
            {
                return clips_a_child(node);
            }
            if node
                .downcast_render_object::<Mounted<RenderWrap>>()
                .is_some()
            {
                return clips_a_child(node);
            }
            if let Some(render) = node.downcast_render_object::<RenderGrid>() {
                return render.has_visual_overflow();
            }
            if node
                .downcast_render_object::<Mounted<RenderFittedBox>>()
                .is_some()
            {
                return clips_a_child(node);
            }
            if node
                .downcast_render_object::<Mounted<RenderAnimatedSize>>()
                .is_some()
            {
                return clips_a_child(node);
            }
            if node
                .downcast_render_object::<Mounted<RenderConstraintsTransformBox>>()
                .is_some()
            {
                return clips_a_child(node);
            }
            if node
                .downcast_render_object::<Mounted<RenderAnimatedInset>>()
                .is_some()
            {
                return clips_a_child(node);
            }
            panic!("render node should be a box that clips at its overflow");
        })
    }

    /// The installed [`BorderRadius`] of a `RenderClipRRect` node. Panics if
    /// `id` is not a `RenderClipRRect`.
    pub fn clip_rrect_border_radius(&self, id: RenderId) -> BorderRadius {
        self.pipeline_owner.with(|owner| {
            owner
                .render_object::<Mounted<RenderClipRRect>>(id)
                .expect("render node should be a RenderClipRRect")
                .configuration()
                .shape()
                .0
        })
    }

    /// The paint transform of a [`RenderContainer`] node, painted or not (a
    /// collapsed matrix pushes no layer). Panics if `id` is not a `RenderContainer`.
    pub fn container_transform(&self, id: RenderId) -> Option<Matrix4> {
        self.pipeline_owner.with(|owner| {
            owner
                .render_object::<Mounted<RenderContainer>>(id)
                .map(|node| node.configuration().transform())
                .expect("render node should be a RenderContainer")
        })
    }

    /// One intrinsic dimension of a box-protocol render node at `extent`,
    /// queried through the live pipeline — min/max width/height, all four of
    /// which route through the same dispatch.
    ///
    /// # Panics
    ///
    /// Panics if `id` is stale, foreign, or a sliver node (box intrinsics are
    /// undefined there) — see
    /// [`PipelineOwner::box_intrinsic_dimension`](flui_rendering::pipeline::PipelineOwner::box_intrinsic_dimension).
    pub fn intrinsic_dimension(
        &self,
        id: RenderId,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> f64 {
        self.pipeline_owner
            .with_mut(|owner| owner.box_intrinsic_dimension(id, dimension, extent))
            .expect("box_intrinsic_dimension should succeed for a live box-protocol node")
    }

    /// Whether a [`RenderImage`] node currently holds a decoded image (as
    /// opposed to the empty placeholder it paints nothing for). Panics if
    /// `id` is not a `RenderImage`.
    pub fn image_has_image(&self, id: RenderId) -> bool {
        self.pipeline_owner.with(|owner| {
            owner
                .render_object::<RenderImage>(id)
                .map(|render| render.image().is_some())
                .expect("render node should be a RenderImage")
        })
    }

    /// The forced logical width of a [`RenderImage`] node (`Image::width`),
    /// or `None` when unset — used to prove a builder's config actually
    /// reaches the render object it currently owns after a rebuild/reorder
    /// (not just at initial creation). Panics if `id` is not a `RenderImage`.
    pub fn image_width(&self, id: RenderId) -> Option<f64> {
        self.pipeline_owner.with(|owner| {
            owner
                .render_object::<RenderImage>(id)
                .map(RenderImage::width)
                .expect("render node should be a RenderImage")
        })
    }

    /// The decorated/colored area of a [`RenderContainer`] inside its margin.
    ///
    /// [`size`](Self::size) on the same id includes the margin (the collapsed
    /// `Padding` level). Probes that used to read a nested `RenderDecoratedBox`
    /// want this instead. Panics if `id` is not a `RenderContainer`.
    pub fn container_inner_size(&self, id: RenderId) -> Size {
        let margin = self.pipeline_owner.with(|owner| {
            owner
                .render_object::<Mounted<RenderContainer>>(id)
                .map(|node| node.configuration().margin())
                .expect("render node should be a RenderContainer")
        });
        let size = self.size(id);
        Size::new(
            (size.width - margin.horizontal_total()).max(0.0),
            (size.height - margin.vertical_total()).max(0.0),
        )
    }

    /// The destination rectangle [`RenderImage::paint_rect_in`] computes for
    /// its CURRENT committed box size — where the image content actually
    /// paints once `fit`/`alignment` are applied, not merely the box's own
    /// size. `None` when the node carries no image (nothing to paint) or a
    /// degenerate (zero) intrinsic size. Panics if `id` is not a
    /// `RenderImage`.
    pub fn image_paint_rect(&self, id: RenderId) -> Option<Rect> {
        let box_size = self.size(id);
        self.pipeline_owner.with(|owner| {
            owner
                .render_object::<RenderImage>(id)
                .map(|render| render.paint_rect_in(box_size))
                .expect("render node should be a RenderImage")
        })
    }

    /// The paint-space left edge of a `RenderParagraph` node's first laid-out
    /// line — where `TextAlign` actually shifts the glyph run, as opposed to
    /// the node's own box (which stays whatever size layout constrained it
    /// to, regardless of alignment).
    ///
    /// Backed by `flui_painting::TextPainter::boxes_for_selection`, which
    /// folds in
    /// the alignment-driven paint offset (unlike `line_metrics`, whose
    /// `left` is the pre-alignment layout-local value). Panics if `id` is
    /// not a `RenderParagraph`, carries no text, or has no laid-out line —
    /// all of which indicate the paragraph was queried before layout ran.
    pub fn paragraph_first_line_left(&self, id: RenderId) -> f64 {
        self.pipeline_owner.with(|owner| {
            let node = owner
                .render_tree()
                .get(id)
                .expect("render node should exist");
            let paragraph = node
                .downcast_render_object::<RenderParagraph>()
                .expect("render node should be a RenderParagraph");
            let text_len = paragraph
                .painter()
                .text()
                .expect("a laid-out RenderParagraph carries a text span")
                .to_plain_text()
                .len();
            paragraph
                .painter()
                .boxes_for_selection(0, text_len)
                .first()
                .map(|text_box| text_box.rect.left())
                .expect("a laid-out non-empty paragraph has at least one selection box")
        })
    }

    /// The alphabetic baseline the `RenderParagraph` at `id` reported at its
    /// last layout — the distance from its top edge down to the line the
    /// glyphs sit on.
    ///
    /// FLUI shapes with whatever real font the machine resolves, so the number
    /// is not portable; tests that need it read the measured value here and
    /// assert the layout *relation* (row height = tallest ascent + deepest
    /// descent, child shift = tallest ascent − own ascent) rather than
    /// font-specific constants.
    ///
    /// Panics if `id` is not a laid-out `RenderParagraph`.
    pub fn text_baseline(&self, id: RenderId) -> f64 {
        self.pipeline_owner.with(|owner| {
            let node = owner
                .render_tree()
                .get(id)
                .expect("render node should exist");
            let paragraph = node
                .downcast_render_object::<RenderParagraph>()
                .expect("render node should be a RenderParagraph");
            flui_rendering::traits::RenderBox::compute_distance_to_actual_baseline(
                paragraph,
                flui_rendering::traits::TextBaseline::Alphabetic,
            )
            .expect("a laid-out RenderParagraph has valid baseline geometry")
            .expect("a laid-out RenderParagraph reports an alphabetic baseline")
        })
    }

    /// Replace the root widget with `new_root` and drive a frame (a root swap).
    ///
    /// The harness root rebuilds with `new_root` under the same constraint
    /// wrappers, so a root of the same type updates in place (its state
    /// kept) and one of another type replaces the old; the next frame settles
    /// the tree, at the same instant unless a dropped frame waits for its
    /// retry.
    pub fn pump_widget(&mut self, new_root: impl View) {
        self.logical_root_type = new_root.view_type_id();
        let wrapped = wrap_presentation(
            new_root,
            self.loosen_with_align,
            self.reapply_constraints,
            self.unconstrained_wrap,
        );
        self.host.swap(wrapped);
    }

    /// Every `RenderSemanticsAnnotations` node that describes a control —
    /// the nodes a widget's own `Semantics` wrapper mounts — as opposed to
    /// the helper annotations the framework adds beneath it: the actions-only
    /// one a `GestureDetector` mounts to advertise its tap (see
    /// `GestureDetector`'s "Assistive-technology activation" and
    /// `SemanticsConfiguration::is_actions_only`), and the focus-state one a
    /// `Focus` mounts (`SemanticsConfiguration::is_focus_state_only`). A
    /// widget test asserting "my Semantics wrapper is there and sized so"
    /// wants these.
    pub fn find_semantics_wrappers(&self) -> Vec<RenderId> {
        self.render_ids_named("RenderSemanticsAnnotations")
            .into_iter()
            .filter(|&id| {
                let node = self.render_node(id);
                node.get::<bool>("actions_only") == Ok(false)
                    && node.get::<bool>("focus_state_only") == Ok(false)
            })
            .collect()
    }

    /// All render nodes whose short type name equals `render_type_name`.
    ///
    /// Walks the caller's logical render subtree and matches each node's
    /// [`kind`](flui_foundation::inspect::SnapshotNode::kind) against
    /// `render_type_name` (the short, crate-unqualified type name such as
    /// `"RenderConstrainedBox"` or `"RenderAlign"`). Returns all matching ids
    /// in slab-iteration order (not geometry order). Presentation-owned nodes
    /// above the caller's root are deliberately excluded.
    ///
    /// A kind never carries its type arguments (they are `kind_args`), so a
    /// `RenderViewport<ScrollPosition>` node matches `"RenderViewport"`; a generic suffix in
    /// the query is ignored.
    #[deprecated(
        note = "use `Tester::frame` and `Frame::render_all::<R>` (flui_testing::frame), which \
                selects render objects by type rather than by name"
    )]
    pub fn find_all_by_render_type(&self, render_type_name: &str) -> Vec<RenderId> {
        self.render_ids_named(render_type_name)
    }

    /// Every render node of the caller's logical subtree whose short type name is
    /// `render_type_name`: what the `*_by_render_type` reads and
    /// [`find_semantics_wrappers`](Self::find_semantics_wrappers) select from.
    fn render_ids_named(&self, render_type_name: &str) -> Vec<RenderId> {
        let logical_root = self.current_root();
        self.pipeline_owner.with(|owner| {
            let render_tree = owner.render_tree();
            let mut logical_ids = FxHashSet::default();
            let mut pending = vec![logical_root];
            while let Some(id) = pending.pop() {
                logical_ids.insert(id);
                pending.extend(render_tree.children(id).iter().copied());
            }

            let queried = base_type_name(render_type_name);
            let snapshot_of = inspect::node_snapshotter(owner);
            render_tree
                .iter()
                .filter_map(|(id, _node)| {
                    if !logical_ids.contains(&id) {
                        return None;
                    }
                    (snapshot_of(id).kind == queried).then_some(id)
                })
                .collect()
        })
    }

    /// The composited layer tree from the most recent pumped frame.
    ///
    /// The structural form of [`layer_kinds`](Self::layer_kinds), for the cases
    /// that need parent/child shape rather than a flat list — e.g. walking a
    /// single-child *container chain* and asserting `first_child == last_child`
    /// at every step, which a flattened list cannot express. It is the scene the UI runtime last submitted to its sink, retained
    /// across frames that painted nothing.
    pub fn layer_tree(&self) -> Option<&flui_layer::LayerTree> {
        self.host.ui_runtime().sink().layer_tree()
    }

    /// A typed snapshot of the UI runtime's element tree, its root scopes included: each node
    /// is an element named by the view that created it, linked to its render object.
    ///
    /// # Errors
    ///
    /// [`SnapshotError::Gone`](flui_foundation::inspect::SnapshotError::Gone) when the query
    /// starts at an element that is no longer mounted, and
    /// [`SnapshotError::Busy`](flui_foundation::inspect::SnapshotError::Busy) when called from
    /// code the UI runtime is running, such as a `build`.
    pub fn inspect_elements(
        &self,
        query: flui_foundation::inspect::SnapshotQuery,
    ) -> Result<flui_foundation::inspect::SnapshotNode, flui_foundation::inspect::SnapshotError>
    {
        self.host
            .ui_runtime()
            .ui_runtime()
            .widgets()
            .inspect_elements(query)
    }

    /// A typed snapshot of the committed render tree, each node linked to the semantics node
    /// it contributes while semantics is enabled.
    ///
    /// # Errors
    ///
    /// [`SnapshotError::Gone`](flui_foundation::inspect::SnapshotError::Gone) when the query
    /// starts at a render object that is no longer in the tree, and
    /// [`SnapshotError::Busy`](flui_foundation::inspect::SnapshotError::Busy) while a frame
    /// holds the render tree.
    pub fn inspect_render(
        &self,
        query: flui_foundation::inspect::SnapshotQuery,
    ) -> Result<flui_foundation::inspect::SnapshotNode, flui_foundation::inspect::SnapshotError>
    {
        self.pipeline_owner.inspect_render(query)
    }

    /// A typed snapshot of the last submitted scene, read in place from its retained version as
    /// the agent's `inspect.layer_tree` reads it: a boundary keeps its id across frames that leave it
    /// alone.
    ///
    /// # Errors
    ///
    /// [`SnapshotError::Empty`](flui_foundation::inspect::SnapshotError::Empty) before a scene
    /// was submitted.
    pub fn inspect_layers(
        &self,
        query: flui_foundation::inspect::SnapshotQuery,
    ) -> Result<flui_foundation::inspect::SnapshotNode, flui_foundation::inspect::SnapshotError>
    {
        let version = self
            .host
            .ui_runtime()
            .sink()
            .version()
            .ok_or(flui_foundation::inspect::SnapshotError::Empty)?;
        flui_foundation::inspect::snapshot(version, query)
    }

    /// Every draw operation in the last submitted scene's picture layers, in
    /// layer order, each with its recorded transform: what a paint test
    /// samples at a virtual time. A picture the raster side moves is the one it shows now.
    pub fn draw_ops(&self) -> Vec<flui_painting::DrawCommandBuf> {
        let Some(tree) = self.layer_tree() else {
            return Vec::new();
        };
        let is_replaced = |node: &flui_layer::LayerNode| {
            let parent = node.parent().and_then(|parent| tree.get(parent));
            // The one command under it bounds it and is not drawn.
            parent
                .is_some_and(|parent| matches!(parent.layer(), flui_layer::Layer::PictureMotion(_)))
        };
        let mut ops = Vec::new();
        for (_, node) in tree.iter().filter(|(_, node)| !is_replaced(node)) {
            match node.layer() {
                flui_layer::Layer::Picture(picture) => {
                    ops.extend(picture.picture().iter().map(|command| command.to_buf()));
                }
                flui_layer::Layer::PictureMotion(moving) => {
                    let shown = self.host.ui_runtime().shown_at();
                    let at = shown.unwrap_or(flui_layer::TrackTime::REST);
                    ops.extend(moving.picture_at(at).iter().map(|command| command.to_buf()));
                }
                _ => {}
            }
        }
        ops
    }

    /// Whether the immediately preceding harness frame repainted.
    pub fn did_paint_last_frame(&self) -> bool {
        self.host.did_paint_last_frame()
    }

    /// Number of harness frames the sink presented, a republished version
    /// included.
    pub fn painted_frame_count(&self) -> u64 {
        self.host.ui_runtime().sink().submits()
    }

    /// The window's frame sink: the version the last presented frame showed
    /// and the texture frames it took ([`crate::host::HeadlessSink::textures`]).
    #[must_use]
    pub fn sink(&self) -> &crate::host::HeadlessSink {
        self.host.ui_runtime().sink()
    }

    /// Leave the next `frames` frames unshown for the reason `how` names; see
    /// [`HeadlessHost::leave_unshown`](crate::host::HeadlessHost::leave_unshown).
    pub fn leave_unshown(&mut self, frames: u32, how: crate::host::UnshownFrame) {
        self.host.ui_runtime_mut().leave_unshown(frames, how);
    }

    /// Drop every frame while `fails` is set; see
    /// [`HeadlessHost::fail_frames_while`](crate::host::HeadlessHost::fail_frames_while).
    pub fn fail_frames_while(&self, fails: Rc<std::cell::Cell<bool>>) {
        let host = self.host.ui_runtime();
        host.fail_frames_while(host.primary_window(), fails);
    }

    /// The kinds of every layer the most recent pumped frame composited, in
    /// depth-first pre-order from the root.
    ///
    /// Layers exist only as a product of **paint**, so this answers questions
    /// the render tree structurally cannot: whether a widget forced a clip, a
    /// transform, or an opacity layer into the composited output, and how many.
    /// `find_all_by_render_type` reports what was *built*; this reports what was
    /// *composited*, and the two deliberately disagree — a `Transform` whose
    /// matrix collapses to identity has a render object and no
    /// `TransformLayer`.
    ///
    /// The mount is itself a frame, so the
    /// layers are there from [`lay_out`] on; a later frame over a tree with
    /// nothing dirty composites nothing new, and the last scene stands.
    pub fn layer_kinds(&self) -> Vec<&'static str> {
        self.layer_tree().map_or_default(inspect::layer_structure)
    }

    /// The transform matrix of every `Layer::Transform` in the most recent
    /// pumped frame's layer tree, in the same depth-first pre-order as
    /// [`layer_kinds`](Self::layer_kinds).
    pub fn transform_layer_matrices(&self) -> Vec<Matrix4> {
        self.layer_tree()
            .map_or_default(inspect::transform_matrices)
    }

    /// The rounded rectangle of every `Layer::ClipRRect` in the most recent
    /// pumped frame's layer tree, in the same depth-first pre-order as
    /// [`layer_kinds`](Self::layer_kinds).
    pub fn clip_rrect_layers(&self) -> Vec<RRect> {
        self.layer_tree().map_or_default(inspect::clip_rrects)
    }

    /// The unique render node whose short type name equals `render_type_name`.
    ///
    /// # Panics
    ///
    /// Panics when no node matches (likely a wrong type name or the widget is
    /// not yet mounted) or when more than one node matches (use
    /// `Frame::render_all::<R>` (`flui_testing::frame`) when
    /// duplicates are expected).
    #[deprecated(
        note = "use `Tester::frame` and `Frame::only::<R>` or `Frame::geometry::<R>` \
                (flui_testing::frame), which select render objects by type rather than by name"
    )]
    pub fn find_by_render_type(&self, render_type_name: &str) -> RenderId {
        let matches = self.render_ids_named(render_type_name);
        match matches.as_slice() {
            [id] => *id,
            [] => {
                panic!("find_by_render_type: no render node named {render_type_name:?} in the tree")
            }
            _ => panic!(
                "find_by_render_type: {} render nodes named {render_type_name:?}; \
                 read `Frame::render_all::<R>` when duplicates are expected",
                matches.len()
            ),
        }
    }

    /// The unique render node whose short type name equals
    /// `render_type_name`, or `None` when nothing matches.
    ///
    /// The value-returning sibling of
    /// [`find_by_render_type`](Self::find_by_render_type): callers that
    /// assert "not (yet) mounted" need the no-match case to be a value, not
    /// a panic.
    ///
    /// # Panics
    ///
    /// Panics when more than one node matches (use
    /// `Frame::render_all::<R>` (`flui_testing::frame`) when
    /// duplicates are expected).
    #[deprecated(
        note = "use `Tester::frame` and `Frame::only::<R>` (flui_testing::frame), which selects \
                by type rather than by name and names how many it found"
    )]
    pub fn try_find_by_render_type(&self, render_type_name: &str) -> Option<RenderId> {
        let matches = self.render_ids_named(render_type_name);
        match matches.as_slice() {
            [id] => Some(*id),
            [] => None,
            _ => panic!(
                "try_find_by_render_type: {} render nodes named {render_type_name:?}; \
                 read `Frame::render_all::<R>` when duplicates are expected",
                matches.len()
            ),
        }
    }

    /// Find the unique `RenderParagraph` node that contains `text` as its
    /// plain-text content.
    ///
    /// Reads the `"text"` field `RenderParagraph` publishes through `Inspect`.
    /// Returns `None` when no paragraph matches.
    ///
    /// # Panics
    ///
    /// Panics when more than one `RenderParagraph` emits the same `text`.
    pub fn find_text(&self, text: &str) -> Option<RenderId> {
        let mut matches = self.find_all_text(text).into_iter();
        let found = matches.next();
        assert!(
            matches.next().is_none(),
            "find_text: multiple RenderParagraph nodes contain {text:?}"
        );
        found
    }

    /// Find every `RenderParagraph` node whose plain-text content equals
    /// `text`.
    ///
    /// The multi-match counterpart to [`Self::find_text`], which panics on
    /// more than one match — use this instead when a scene legitimately
    /// repeats the same text content (e.g. `findsNWidgets(n)`-style oracle
    /// assertions counting sibling items). `find_text`'s own single-match
    /// behavior is unchanged. Returns an empty `Vec` when nothing matches.
    pub fn find_all_text(&self, text: &str) -> Vec<RenderId> {
        self.pipeline_owner.with(|owner| {
            let snapshot_of = inspect::node_snapshotter(owner);
            owner
                .render_tree()
                .iter()
                .filter_map(|(id, _node)| {
                    let node = snapshot_of(id);
                    (inspect::paragraph_text(&node).as_deref() == Some(text)).then_some(id)
                })
                .collect()
        })
    }

    /// Hit-test at a root-local position for a pointer of `kind` and return
    /// the canonical data-only path, as the UI runtime's input path would
    /// route it.
    ///
    /// Hit-testing runs inside the UI runtime's owner scope: production
    /// (`UiRuntime::enter` around every addressed event) hit-tests and
    /// dispatches from inside the same entry, and hit-testing itself can
    /// resolve lane-registered owner-local state (`ClipPath`'s custom path
    /// clipper via `resolve_path_clip_target`), which falls back to the
    /// default (whole-box) clip outside an active lane.
    pub fn hit_test_pointer(
        &self,
        position: Offset,
        kind: flui_interaction::events::PointerKind,
    ) -> flui_interaction::pointer::HitTestResult {
        use flui_interaction::pointer::HitTestResult;

        self.host.ui_runtime().enter(|_| {
            let mut result = HitTestResult::new();
            self.pipeline_owner.with(|owner| {
                owner.hit_test(position, kind, &mut result);
                result
            })
        })
    }

    /// The platform reported the pointer leaving the hosting window
    /// (`CursorLeft`): sweep hover state — every hovered
    /// `MouseRegion` gets its `on_exit`, and the cursor resets.
    pub fn dispatch_window_hover_left(&self) {
        self.host.ui_runtime().dispatch_hover_left();
    }

    /// Replay a script's pointer contacts on this tree: before each step a
    /// frame advances virtual time by the gap since the previous step, so
    /// deadlines fire and animations tick, then the step's event goes through
    /// the UI runtime's input path. The frame after the last step is the
    /// caller's.
    pub fn replay(&mut self, script: &crate::replay::PointerScript) {
        self.replay_with(script, |_, _| {});
    }

    /// [`replay`](Self::replay), calling `after_step` with each step's index
    /// once its event was dispatched, for a test that observes the tree in
    /// the middle of a contact.
    pub fn replay_with(
        &mut self,
        script: &crate::replay::PointerScript,
        mut after_step: impl FnMut(&mut Self, usize),
    ) {
        let mut previous = Duration::ZERO;
        for (index, step) in script.steps().iter().enumerate() {
            self.pump_for(step.at().saturating_sub(previous));
            previous = step.at();
            if let flui_runtime::HostInput::Platform(flui_platform::PlatformInput::Pointer(event)) =
                step.to_input(EventTime::from_nanos(0))
            {
                dispatch_synthetic_pointer(&self.host, event);
            }
            after_step(self, index);
        }
    }

    /// Dispatch an already-constructed pointer event through the UI runtime's
    /// input path, as platform input arrives.
    pub fn dispatch_pointer_event(&self, event: &PointerEvent) {
        self.host.dispatch_pointer(event);
    }

    /// Dispatch a key event through the UI runtime's input path, as platform
    /// input arrives: the runtime sees it before focus does.
    pub fn dispatch_key(&self, event: flui_platform::input::keyboard::KeyEvent) {
        self.host.dispatch_key(event);
    }

    /// Dispatch an input-method event through the UI runtime's input path,
    /// as a push-model platform input method delivers one: the focused text
    /// field composes, commits or cancels with it.
    pub fn dispatch_ime(&self, event: flui_platform::ImeEvent) {
        self.host.dispatch_ime(event);
    }

    /// Advance the UI runtime's virtual clock by `dt` before a synthetic Move
    /// that records a new velocity sample.
    ///
    /// Synthetic readings carry the UI runtime clock's elapsed time as their
    /// hardware timestamp. Advancing that clock explicitly,
    /// instead of spin-waiting on `Instant::now()` to tick, means consecutive
    /// samples get a fixed, deterministic spacing no matter how much real
    /// wall-clock time the test process happens to be scheduled between
    /// dispatch calls — the previous spin-wait's spacing was exactly that
    /// real, unscheduled gap, which a loaded CI runner could stretch far
    /// past a plausible pointer-report interval and corrupt the fling
    /// velocity's least-squares fit.
    ///
    /// Only a Move needs this: `DragGestureRecognizer::handle_down` always
    /// resets the velocity tracker before recording its own sample, so a Down
    /// has no predecessor sample to space apart from, and advancing the clock
    /// there would only cost deadline-timing tests (long-press/double-tap
    /// window boundaries) virtual time they did not ask to spend.
    fn advance_pointer_clock(&self, dt: Duration) {
        self.host.advance(dt);
    }

    /// Allocate a fresh pointer id for a new contact and remember it.
    fn begin_contact(&self) -> PointerId {
        self.contacts.begin()
    }

    /// Resolve the pointer id of the in-flight contact.
    fn current_contact(&self) -> PointerId {
        self.contacts.current()
    }

    /// Hit-test at root-local `(x, y)` and dispatch a synthetic pointer-down
    /// event there: a finger touches, as a platform pointer-down reaching the
    /// framework (`UiRuntime::handle_input_addressed` → hit_test → dispatch).
    /// The contact's moves, release and cancel stay a touch;
    /// [`dispatch_pointer_down_with_kind`](Self::dispatch_pointer_down_with_kind)
    /// presses with another device.
    ///
    /// See [`hit_test_pointer`](Self::hit_test_pointer) for why hit-testing runs inside
    /// the lane scope alongside dispatch. Spends no virtual clock time — see
    /// `advance_pointer_clock`.
    pub fn dispatch_pointer_down(&self, x: f64, y: f64) {
        self.dispatch_pointer_down_with_kind(x, y, PointerKind::Touch);
    }

    /// As [`dispatch_pointer_down`](Self::dispatch_pointer_down), with a
    /// caller-chosen device kind (e.g. `PointerKind::Mouse` for a cursor or a
    /// selection drag). The contact's moves, release and cancel keep `kind`.
    pub fn dispatch_pointer_down_with_kind(&self, x: f64, y: f64, kind: PointerKind) {
        self.contact_kind.set(kind);
        let event = make_down_event_for_id(self.begin_contact(), offset(x, y), kind)
            .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// As [`dispatch_pointer_down`](Self::dispatch_pointer_down), but a
    /// pointer-up — to assert `on_pointer_up` routing.
    pub fn dispatch_pointer_up(&self, x: f64, y: f64) {
        let event = make_up_event_for_id(
            self.current_contact(),
            offset(x, y),
            self.contact_kind.get(),
        )
        .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
        self.contacts.end();
    }

    /// A contact move to `(x, y)` — to drive slop / drag handling. Advances
    /// the virtual clock by the default [`POINTER_SAMPLE_INTERVAL`] first; use
    /// [`dispatch_pointer_move_after`](Self::dispatch_pointer_move_after) when
    /// a test needs to assert against an explicit sample spacing instead.
    pub fn dispatch_pointer_move(&self, x: f64, y: f64) {
        self.dispatch_pointer_move_after(x, y, POINTER_SAMPLE_INTERVAL);
    }

    /// As [`dispatch_pointer_move`](Self::dispatch_pointer_move), but advances
    /// the virtual clock by a caller-chosen `dt` instead of the default
    /// sample interval — for a test that builds velocity and needs to say
    /// explicitly how far apart its samples are (each synthetic move is
    /// stamped with an explicit timestamp rather than the wall clock).
    pub fn dispatch_pointer_move_after(&self, x: f64, y: f64, dt: Duration) {
        self.advance_pointer_clock(dt);
        let event = make_move_event_for_id(
            self.current_contact(),
            offset(x, y),
            self.contact_kind.get(),
        )
        .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// A mouse hover move to `(x, y)` with no active contact.
    pub fn dispatch_pointer_hover(&self, x: f64, y: f64) {
        self.dispatch_pointer_hover_with_kind(x, y, PointerKind::Mouse);
    }

    /// As [`dispatch_pointer_hover`](Self::dispatch_pointer_hover), but for a
    /// caller-chosen device kind (e.g. `PointerKind::Pen` for stylus tests) —
    /// the same construction, parameterised instead of hardcoded to `Mouse`.
    /// A hover has no tracked contact, so it never reaches
    /// `DragGestureRecognizer::handle_move`'s velocity sampling and spends no
    /// virtual clock time.
    pub fn dispatch_pointer_hover_with_kind(&self, x: f64, y: f64, kind: PointerKind) {
        let mut event = make_move_event_for_id(
            PointerId::new(std::num::NonZeroU64::MIN),
            offset(x, y),
            kind,
        )
        .expect("headless pointer positions must be finite");
        let PointerEvent::Move(update) = &mut event else {
            unreachable!("the test move constructor must produce PointerEvent::Move");
        };
        update.buttons = PointerButtons::NONE;
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// A mouse-wheel / trackpad pointer-scroll at `(x, y)` with a PIXEL
    /// delta of `(dx, dy)` in the normalized cross-backend convention:
    /// positive `dy` = content scrolls down (the oracle's `scrollDelta`).
    /// This helper authors pixel units directly so tests state exact offsets.
    /// Routed by hit test like every other contactless event.
    pub fn dispatch_scroll(&self, x: f64, y: f64, dx: f64, dy: f64) {
        let event = flui_interaction::events::make_scroll_event(offset(x, y), offset(dx, dy))
            .expect("headless scroll positions and deltas must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// As [`dispatch_scroll`](Self::dispatch_scroll), with a modifier chord
    /// held — for the ctrl+wheel zoom-vs-scroll contract.
    pub fn dispatch_scroll_with_modifiers(
        &self,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        modifiers: flui_interaction::events::Modifiers,
    ) {
        let event = flui_interaction::events::make_scroll_event_with_modifiers(
            offset(x, y),
            offset(dx, dy),
            modifiers,
        )
        .expect("headless scroll positions and deltas must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// Cancel the in-flight contact on its cached Down route.
    pub fn dispatch_pointer_cancel(&self) {
        let event = make_cancel_event_for_id(self.current_contact(), self.contact_kind.get());
        dispatch_synthetic_pointer(&self.host, event);
        self.contacts.end();
    }

    /// Hit-test at root-local `(x, y)` and dispatch a synthetic secondary-button
    /// (right-click) pointer-down event — the headless analogue of a right-mouse
    /// button press reaching the framework. Used by `GestureDetector` tests to
    /// assert `on_secondary_tap` fires on right-click.
    /// Spends no virtual clock time — see `advance_pointer_clock`.
    pub fn dispatch_secondary_down(&self, x: f64, y: f64) {
        use flui_interaction::events::pointer::PointerButton;

        self.contact_kind.set(PointerKind::Mouse);
        let event = make_down_event_for_id_with_button(
            self.begin_contact(),
            offset(x, y),
            PointerKind::Mouse,
            PointerButton::SECONDARY,
        )
        .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
    }

    /// As [`dispatch_secondary_down`](Self::dispatch_secondary_down), but a
    /// secondary-button pointer-up — to complete the right-click gesture.
    pub fn dispatch_secondary_up(&self, x: f64, y: f64) {
        use flui_interaction::events::pointer::PointerButton;

        let event = make_up_event_for_id_with_button(
            self.current_contact(),
            offset(x, y),
            PointerKind::Mouse,
            PointerButton::SECONDARY,
        )
        .expect("headless pointer positions must be finite");
        dispatch_synthetic_pointer(&self.host, event);
        self.contacts.end();
    }
}

/// Whether a laid out box reports a clip for a child it shows.
fn clips_a_child(node: &RenderNode) -> bool {
    node.as_box().is_some_and(|entry| {
        entry.state().geometry().is_some_and(|size| {
            (0..node.children().len()).any(|slot| {
                entry
                    .render_object()
                    .describe_approximate_paint_clip(slot, size)
                    .is_some()
            })
        })
    })
}

/// Drives a lazy sliver adaptor's (`SliverList`/`SliverGrid`) request ->
/// service -> re-layout settle sequence to completion: two ticks.
///
/// Lazy children build **after** paint, not during layout
/// (`SliverChildBuilderDelegate`'s "First-frame settling" doc,
/// `crates/flui-widgets/src/scroll/sliver_list.rs`) — so a triggering change
/// (initial mount, a root swap via [`LaidOut::pump_widget`], or a
/// scroll-position change) needs one tick to emit build requests for the
/// newly-demanded residents and a second to re-lay-out with them actually
/// built. Call this after every such change, not only the initial mount —
/// this is the one settle helper every lazy-sliver parity test shares
/// (previously duplicated verbatim across `viewport_test.rs`,
/// `sliver_list_test.rs`, and `sliver_list_constructors_test.rs`).
pub fn settle_lazy(laid: &mut LaidOut) {
    laid.tick();
    laid.tick();
}

/// Convenience: a `Size` in logical pixels.
pub fn size(width: f64, height: f64) -> Size {
    Size::new(width, height)
}

/// Convenience: an `Offset` in logical pixels.
pub fn offset(dx: f64, dy: f64) -> Offset {
    Offset::new(dx, dy)
}

/// The part of `type_name` before its first `<`, if any — the base name
/// ignoring generic parameters (`RenderViewport<ScrollPosition>` ->
/// `RenderViewport`; `RenderConstrainedBox` -> `RenderConstrainedBox`
/// unchanged), so a query may name a kind with or without its type arguments.
fn base_type_name(type_name: &str) -> &str {
    type_name.split('<').next().unwrap_or(type_name)
}

/// The accessibility tree the pipeline last assembled, translated as a
/// platform adapter receives it; `None` until semantics is on and a frame ran.
fn a11y_tree(pipeline: &PipelineCell) -> Option<crate::a11y::A11yTree> {
    let update = pipeline.with(|owner| {
        owner
            .semantics_owner()
            .and_then(|semantics| semantics.to_accesskit_tree_update(None))
    })?;
    Some(crate::a11y::A11yTree::new(update))
}

/// `color` as a render node's colour field reads back, so a test compares typed values:
/// `assert_eq!(laid.render_node(id).get::<Rgba>("color"), Ok(rgba(expected)))`.
pub fn rgba(color: flui_painting::styling::Color) -> flui_foundation::inspect::Rgba {
    use flui_foundation::inspect::{ToValue, Value};

    match color.to_value() {
        Value::Color(rgba) => rgba,
        other => unreachable!("BUG: a Color describes itself as a colour, not {other:?}"),
    }
}
