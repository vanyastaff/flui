//! [`DropTarget`] — the receiving end of a drag-and-drop session (ADR-0211).
//!
//! A drop target registers one [`DropReceiver`] for its whole life and tags
//! its render node with the receiver's interaction-lane ticket, so a drag's
//! hit test finds it, whether the drag is a [`Draggable`](crate::Draggable)'s
//! in this window, another presentation's or another application's through
//! the operating system. It answers each enter and move with what a drop
//! would do, takes the drop only when it accepted the drag's last move, may
//! spring-load while a drag hovers, and leaves edge autoscroll to the
//! scrollable around it.
//!
//! The paste key ([`PasteTextIntent`]) with the target focused, or the paste
//! of its [`DropCommands`], which performs that intent, drops the
//! transfer a cut or copy holds, through the same receiver: the keyboard's
//! and assistive technology's drop.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Point};
use flui_foundation::{CreationSite, TextDirection};
use flui_interaction::drag::{
    DragAndDrop, DragIdentity, DragPoint, DragView, DropReceiver, DropReceiverSlot, SpringLoading,
};
use flui_interaction::pointer::{HitMetadata, HitTestBehavior, LocalPayloadTarget};
use flui_objects::RenderMetadata;
use flui_platform::transfer::data::{DropFeedback, TransferActions};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{
    Child, EventContext, EventOutcome, RebuildHandle, RenderObjectContext, RenderView,
    WriterSource, impl_render_view,
};

use super::actions::{Action, ActionOutcome, Actions, PasteTextIntent};
use super::gesture_alternatives::{
    AlternativeKind, CommandAppearance, GestureAlternatives, GestureAlternativesError,
};
use crate::localization::Directionality;
use flui_view::handler::Handler;

/// Whether drags hover a [`DropTarget`], and what a drop would do: what its
/// builder shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DropHover {
    /// No drag is over the target.
    #[default]
    Idle,
    /// Drags are over the target and it would take none of them.
    Declined,
    /// A drag is over the target that a drop would take with this action.
    Accepting(TransferActions),
}

/// Answers whether a drop of the drag would be taken, and with which actions;
/// asked at every enter and move.
type AcceptFn = Rc<dyn Fn(&DragView<'_>) -> Option<TransferActions>>;
/// Called with the drop.
type DropFn = Rc<dyn Fn(&mut EventContext<'_>, &DragView<'_>, DragPoint, TransferActions)>;
/// Told that a drag left the target without dropping, as the drag machinery
/// reports it, outside any write.
type LeaveFn = Rc<dyn Fn(&DragView<'_>)>;
/// Called when a hover spring-loads the target.
type SpringFn = Rc<dyn Fn(&mut EventContext<'_>, &DragView<'_>)>;

/// A widget that receives drops: from a [`Draggable`](crate::Draggable), from
/// another window of the app, or from another application.
///
/// `accept` answers, for each enter and move, the actions a drop would take
/// (`None` to decline); the drag's own allowance narrows the answer, and a
/// drop lands only on the target that accepted the last move. The builder
/// shows the target from its [`DropHover`].
///
/// Its [`DropCommands`] are the drop's keyboard, assistive and single-pointer
/// paths: a paste, which this widget answers by dropping the transfer a cut
/// or copy holds.
#[doc(alias = "DragTarget")]
#[derive(Clone, StatefulView)]
pub struct DropTarget {
    /// `None` only for the crate's own targets, whose commands the widget
    /// around them mounts.
    alternatives: Option<GestureAlternatives>,
    accept: AcceptFn,
    builder: Rc<dyn Fn(DropHover) -> BoxedView>,
    on_drop: Option<DropFn>,
    on_leave: Option<LeaveFn>,
    spring_loading: Option<SpringLoading>,
    on_spring_loaded: Option<SpringFn>,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for DropTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DropTarget")
            .field("spring_loading", &self.spring_loading)
            .finish_non_exhaustive()
    }
}

/// The drop's command without a pointer path: a paste, and how one pointer
/// reaches it.
///
/// The widget pairs it with [`PasteTextIntent`], so every alternative
/// performs the drop a pointer would.
#[derive(Clone, Debug)]
pub struct DropCommands {
    paste: CommandAppearance,
    alternative: AlternativeKind,
}

impl DropCommands {
    /// A paste shown as `paste`, reached by a control beside the content.
    #[must_use]
    pub fn new(paste: CommandAppearance) -> Self {
        Self {
            paste,
            alternative: AlternativeKind::default(),
        }
    }

    /// Reach the paste with one pointer as `alternative` says; a control
    /// after the content by default.
    #[must_use]
    pub fn alternative(mut self, alternative: AlternativeKind) -> Self {
        self.alternative = alternative;
        self
    }

    fn alternatives(self) -> Result<GestureAlternatives, GestureAlternativesError> {
        GestureAlternatives::of_kind(self.alternative, self.paste.performing(PasteTextIntent), [])
    }
}

impl DropTarget {
    /// A target answering each drag with `accept`, shown by `builder`, reached
    /// without a pointer path through `commands`.
    ///
    /// # Errors
    ///
    /// [`GestureAlternativesError::EmptyLabel`] for a paste without a label.
    #[track_caller]
    pub fn try_new(
        commands: DropCommands,
        accept: impl Fn(&DragView<'_>) -> Option<TransferActions> + 'static,
        builder: impl Fn(DropHover) -> BoxedView + 'static,
    ) -> Result<Self, GestureAlternativesError> {
        Ok(Self {
            alternatives: Some(commands.alternatives()?),
            accept: Rc::new(accept),
            builder: Rc::new(builder),
            on_drop: None,
            on_leave: None,
            spring_loading: None,
            on_spring_loaded: None,
            site: CreationSite::here(),
        })
    }

    /// A target without commands of its own: the widget around it mounts the
    /// alternatives its drops need (a reorderable row's moves).
    #[track_caller]
    pub(crate) fn bare(
        accept: impl Fn(&DragView<'_>) -> Option<TransferActions> + 'static,
        builder: impl Fn(DropHover) -> BoxedView + 'static,
    ) -> Self {
        Self {
            alternatives: None,
            accept: Rc::new(accept),
            builder: Rc::new(builder),
            on_drop: None,
            on_leave: None,
            spring_loading: None,
            on_spring_loaded: None,
            site: CreationSite::here(),
        }
    }

    /// Name what receives the drop ("Done"), for the labels the alternatives
    /// make themselves, such as the menu control's.
    #[must_use]
    pub fn target(mut self, name: impl Into<String>) -> Self {
        self.alternatives = self
            .alternatives
            .map(|alternatives| alternatives.target(name));
        self
    }

    /// The alternatives the widget built from its [`DropCommands`].
    #[must_use]
    pub fn alternatives(&self) -> &GestureAlternatives {
        self.alternatives
            .as_ref()
            .expect("BUG: every public constructor builds a drop target's alternatives")
    }

    /// Called with a drop this target accepted: the drag, where it was
    /// dropped and the action it was dropped with. A paste is dropped at the
    /// target's reading-start top corner.
    #[must_use]
    #[track_caller]
    pub fn on_drop<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &DragView<'_>, DragPoint, TransferActions) -> R + 'static,
        R: EventOutcome,
    {
        let handler = Handler::new(callback);
        self.on_drop = Some(Rc::new(move |ctx, drag, at, action| {
            handler.enter(ctx)(ctx, drag, at, action).report();
        }));
        self
    }

    /// Told when a drag leaves the target without dropping on it, or ends
    /// while over it: for a widget that tracks which of its targets a drag is
    /// over (a reorderable row's preview).
    pub(crate) fn on_leave(mut self, callback: impl Fn(&DragView<'_>) + 'static) -> Self {
        self.on_leave = Some(Rc::new(callback));
        self
    }

    /// Spring-load: once a drag has hovered the target for `policy`'s delay,
    /// `callback` runs, once per hover (it opens a folder, switches a tab).
    #[must_use]
    #[track_caller]
    pub fn spring_loaded<F, R>(mut self, policy: SpringLoading, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &DragView<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.spring_loading = Some(policy);
        let handler = Handler::new(callback);
        self.on_spring_loaded = Some(Rc::new(move |ctx, drag| {
            handler.enter(ctx)(ctx, drag).report();
        }));
        self
    }
}

/// What the receiver reads of its view, refreshed by each build.
#[derive(Clone)]
struct TargetConfig {
    accept: AcceptFn,
    on_drop: Option<DropFn>,
    on_leave: Option<LeaveFn>,
    spring_loading: Option<SpringLoading>,
    on_spring_loaded: Option<SpringFn>,
}

impl TargetConfig {
    fn of(view: &DropTarget) -> Self {
        Self {
            accept: Rc::clone(&view.accept),
            on_drop: view.on_drop.clone(),
            on_leave: view.on_leave.clone(),
            spring_loading: view.spring_loading,
            on_spring_loaded: view.on_spring_loaded.clone(),
        }
    }
}

/// One drop target's receiver: one registration for the target's life, so
/// the drag machinery sees one receiver however often the target rebuilds.
struct TargetReceiver {
    config: RefCell<TargetConfig>,
    hovers: RefCell<Vec<(Option<DragIdentity>, Option<TransferActions>)>>,
    rebuild_handle: RebuildHandle,
    writer: WriterSource,
}

impl TargetReceiver {
    fn hover(&self) -> DropHover {
        let hovers = self.hovers.borrow();
        if let Some(action) = hovers.iter().find_map(|(_, accept)| *accept) {
            DropHover::Accepting(action)
        } else if hovers.is_empty() {
            DropHover::Idle
        } else {
            DropHover::Declined
        }
    }

    fn rebuild(&self) {
        self.rebuild_handle
            .schedule(flui_view::RebuildReason::StateChange);
    }

    #[track_caller]
    fn write(&self, invoke: impl FnOnce(&mut EventContext<'_>)) {
        self.writer.write(invoke);
    }

    /// Ask `accept`, narrowed by what the drag allows here, and record the
    /// hover's standing.
    fn answer(&self, drag: &DragView<'_>) -> DropFeedback {
        let accept = Rc::clone(&self.config.borrow().accept);
        let answer = accept(drag)
            .map(|actions| actions & drag.allowed())
            .filter(|actions| !actions.is_empty());
        let key = drag.identity();
        let changed = {
            let mut hovers = self.hovers.borrow_mut();
            if let Some((_, standing)) = hovers.iter_mut().find(|(hovering, _)| *hovering == key) {
                std::mem::replace(standing, answer) != answer
            } else {
                hovers.push((key, answer));
                true
            }
        };
        if changed {
            self.rebuild();
        }
        DropFeedback { accept: answer }
    }

    fn forget(&self, drag: &DragView<'_>) {
        let key = drag.identity();
        self.hovers
            .borrow_mut()
            .retain(|(hovering, _)| *hovering != key);
        self.rebuild();
    }
}

impl DropReceiver for TargetReceiver {
    fn drag_entered(&self, drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        self.answer(drag)
    }

    fn drag_moved(&self, drag: &DragView<'_>, _at: DragPoint) -> DropFeedback {
        self.answer(drag)
    }

    fn drag_left(&self, drag: &DragView<'_>) {
        self.forget(drag);
        let on_leave = self.config.borrow().on_leave.clone();
        if let Some(on_leave) = on_leave {
            on_leave(drag);
        }
    }

    fn dropped(&self, drag: &DragView<'_>, at: DragPoint, action: TransferActions) {
        self.forget(drag);
        let on_drop = self.config.borrow().on_drop.clone();
        if let Some(on_drop) = on_drop {
            self.write(|ctx| on_drop(ctx, drag, at, action));
        }
    }

    fn spring_loading(&self) -> Option<SpringLoading> {
        self.config.borrow().spring_loading
    }

    fn spring_loaded(&self, drag: &DragView<'_>) {
        let callback = self.config.borrow().on_spring_loaded.clone();
        if let Some(callback) = callback {
            self.write(|ctx| callback(ctx, drag));
        }
    }
}

/// Where a paste drops: the target's node, the tree that knows its geometry,
/// the reading direction, and the ticket its receiver is registered under.
#[derive(Default)]
struct PastePlace {
    node: Cell<Option<flui_foundation::RenderId>>,
    pipeline: RefCell<Option<flui_rendering::pipeline::PipelineCell>>,
    direction: Cell<Option<TextDirection>>,
    ticket: RefCell<Option<LocalPayloadTarget>>,
    drag_and_drop: RefCell<Option<DragAndDrop>>,
}

impl PastePlace {
    /// The target's reading-start top corner: its top-left, or its top-right
    /// in a right-to-left locale.
    fn point(&self) -> DragPoint {
        let geometry = self.node.get().zip(self.pipeline.borrow().clone());
        let rtl = self.direction.get() == Some(TextDirection::Rtl);
        let local = geometry
            .as_ref()
            .and_then(|(node, pipeline)| pipeline.try_with(|owner| owner.box_size(*node)).flatten())
            .map_or(Offset::ZERO, |size| {
                Offset::new(if rtl { size.width } else { 0.0 }, 0.0)
            });
        let global = geometry
            .and_then(|(node, pipeline)| {
                pipeline
                    .try_with(|owner| {
                        owner.local_to_global(node, Point::new(local.dx, local.dy), None)
                    })
                    .flatten()
            })
            .map_or(local, |point| Offset::new(point.x, point.y));
        DragPoint {
            global,
            local,
            time: None,
        }
    }
}

/// Persistent state of a [`DropTarget`]: its receiver, registered once, and
/// where a paste drops.
pub struct DropTargetState {
    receiver: Rc<TargetReceiver>,
    paste: Rc<PastePlace>,
}

impl std::fmt::Debug for DropTargetState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DropTargetState")
            .field("hover", &self.receiver.hover())
            .finish_non_exhaustive()
    }
}

impl StatefulView for DropTarget {
    type State = DropTargetState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        DropTargetState {
            receiver: Rc::new(TargetReceiver {
                config: RefCell::new(TargetConfig::of(self)),
                hovers: RefCell::new(Vec::new()),
                rebuild_handle: ctx.rebuild_handle(),
                writer: ctx.writer_source(),
            }),
            paste: Rc::new(PastePlace::default()),
        }
    }
}

impl DropTargetState {
    fn acquire(&self, ctx: &dyn LifecycleContext) {
        *self.paste.pipeline.borrow_mut() = ctx.pipeline_owner();
        *self.paste.drag_and_drop.borrow_mut() = ctx.drag_and_drop();
    }
}

impl ViewState<DropTarget> for DropTargetState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.acquire(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.acquire(ctx);
    }

    fn build(&self, view: &DropTarget, ctx: &dyn BuildContext) -> impl IntoView {
        let _prev = self.receiver.config.replace(TargetConfig::of(view));
        self.paste.direction.set(Directionality::maybe_of(ctx));
        let paste = Paste {
            place: Rc::clone(&self.paste),
        };
        let anchor = ReceiverAnchor {
            receiver: Rc::clone(&self.receiver),
            ticket: Rc::clone(&self.paste),
            child: Child::some(PasteProbe {
                place: Rc::clone(&self.paste),
                child: (view.builder)(self.receiver.hover()),
            }),
        };
        match &view.alternatives {
            Some(alternatives) => Actions::new(alternatives.clone().child(anchor))
                .action(paste)
                .boxed(),
            None => anchor.boxed(),
        }
    }
}

/// Answers the paste key and command by dropping the held transfer here.
struct Paste {
    place: Rc<PastePlace>,
}

impl Action<PasteTextIntent> for Paste {
    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &PasteTextIntent) -> ActionOutcome {
        let drag_and_drop = self.place.drag_and_drop.borrow().clone();
        let ticket = self.place.ticket.borrow().clone();
        let (Some(drag_and_drop), Some(ticket)) = (drag_and_drop, ticket) else {
            return ActionOutcome::NotPerformed;
        };
        match drag_and_drop.paste(ticket, self.place.point()) {
            Some(_) => ActionOutcome::Performed,
            None => ActionOutcome::NotPerformed,
        }
    }
}

/// Registers the receiver in the owner lane and tags its node with the
/// lane's ticket, so a drag's hit test finds it. Translucent, so targets
/// under it are found too.
#[derive(Clone)]
struct ReceiverAnchor {
    receiver: Rc<TargetReceiver>,
    ticket: Rc<PastePlace>,
    child: Child,
}

impl ReceiverAnchor {
    /// A box that carries the receiver's ticket, registered here; without an owner lane it
    /// carries none.
    fn publish(&self, ctx: &RenderObjectContext<'_>) -> RenderMetadata {
        let slot = DropReceiverSlot(Rc::clone(&self.receiver) as Rc<dyn DropReceiver>);
        let payload: Rc<dyn Any> = Rc::new(slot);
        let target = match ctx.register_local_payload(payload) {
            Ok(target) => {
                *self.ticket.ticket.borrow_mut() = Some(target.clone());
                Some(HitMetadata::new(target))
            }
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "drop target mounted without an owner lane; drags cannot find it yet"
                );
                None
            }
        };
        RenderMetadata::new(target, HitTestBehavior::Translucent)
    }
}

impl RenderView for ReceiverAnchor {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderMetadata>;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        Mounted::new(self.publish(ctx))
    }

    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        // The receiver is the state's own for its whole life, so the ticket
        // registered at mount still names it.
        if render_object
            .configuration()
            .metadata_as::<LocalPayloadTarget>()
            .is_none()
        {
            return render_object.update(&mut self.publish(ctx));
        }
        flui_rendering::RenderUpdateImpact::NONE
    }

    fn did_unmount_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) {
        if let Some(target) = render_object
            .configuration()
            .metadata_as::<LocalPayloadTarget>()
            .cloned()
            && let Err(error) = ctx.unregister_local_payload(target)
        {
            tracing::debug!(?error, "drop target receiver was already unregistered");
        }
        *self.ticket.ticket.borrow_mut() = None;
        let _ = render_object.update(&mut RenderMetadata::new(None, HitTestBehavior::Translucent));
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ReceiverAnchor);

/// Learns the target's render node for a paste's geometry: mounted under the
/// anchor, the nearest render object above it is the anchor's.
#[derive(Clone)]
struct PasteProbe {
    place: Rc<PastePlace>,
    child: BoxedView,
}

impl View for PasteProbe {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

impl StatefulView for PasteProbe {
    type State = PasteProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        PasteProbeState {
            place: Rc::clone(&self.place),
        }
    }
}

struct PasteProbeState {
    place: Rc<PastePlace>,
}

impl ViewState<PasteProbe> for PasteProbeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.place.node.set(ctx.find_render_object());
    }

    fn build(&self, view: &PasteProbe, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}
