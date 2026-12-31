//! [`LinkedText`]: a text whose links a handler activates.
//!
//! Each link gets a tap recognizer of its own, built against the enclosing
//! arena scope, so two contacts on two links recognize independently and a
//! link competes with the gestures around it like any other tap. Each link
//! is also a focus stop of its own: a [`Focus`] per link hosts a node
//! measured by the link's glyphs, so Tab reaches links in reading order
//! among every other control. The paragraph binds Enter and Select to
//! [`ActivateLinkIntent`], which the focused link answers (ADR-0079,
//! amendment for links); Space's release is [`ActivateIntent`], which a link
//! declines, because a link is not a button. A link with no glyph that is
//! shown takes no focus, whether `max_lines`, an ellipsis or the edge of a
//! clipped paragraph hides it: the paragraph says after layout which links
//! it shows.
//!
//! A link is one link across rebuilds by what it links to and which
//! occurrence of that target it is, not by its place in the text: a link
//! added before the focused one leaves the focus, a press in flight and the
//! accessible node where they were.
//!
//! The recognizers, nodes and handler are owner-local; the render object
//! holds only the lane identities that reach them ([`TextLinkRoute`]): one
//! pointer target per link, and one activation ticket per link that
//! assistive technology clicks and focuses through.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Rect;
use flui_foundation::{CreationSite, ReadingPlace, RenderId, Subscription, ValueKey};
use flui_interaction::events::PointerEvent;
use flui_interaction::focus::{FocusNode, FocusPosition};
use flui_interaction::{
    gesture::{
        GestureRecognizer, PointerGestures, RecognizerSet, TapGestureRecognizer, cancel_all,
    },
    pointer::{
        InteractionDispatchError, LocalPayloadTarget, PointerDispatch, PointerTarget,
        PointerTargetHandler, resolve_local_payload,
    },
};
use flui_objects::{
    RenderParagraph, SemanticsActionRoute, ShownLinksListener, StackFit, SubtreeAnchor,
    TextLinkFocus, TextLinkKey, TextLinkRoute,
};
use flui_painting::typography::TextLink;
use flui_platform::input::keyboard::NamedKey;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_semantics::{ActionCall, ActionOutcome, SemanticsAction, SemanticsActionHandler};
use flui_view::element::ElementKind;
use flui_view::prelude::StatelessView;
use flui_view::{
    BuildContext, EventContext, IntoView, LifecycleContext, RebuildHandle, RebuildReason,
    RenderObjectContext, RenderObjectContextError, StatefulView, View, ViewExt, ViewState,
    WriterSource,
};

use super::text::{ReachedLinks, Text};
use crate::interaction::focus::{box_bounds, in_root};
use crate::interaction::focus_as_asked;
use crate::{
    Action, Actions, ActivateIntent, ActivateLinkIntent, ActivationPressIntent,
    DefaultFocusRingStyle, Focus, Positioned, Shortcuts, SingleActivator, SizedBox, Stack,
};
use flui_view::environment::GesturePolicy;
use flui_view::handler::RefCallback;

/// What a link's tap, key and assistive activation read when they fire: the
/// latest handler and whether the paragraph is still mounted; and where the
/// paragraph's layout says which links it shows.
struct LiveLinks {
    on_link: RefCell<RefCallback<TextLink>>,
    mounted: Cell<bool>,
    /// Each link's [`LinkSlot::shown`], in text order: the paragraph reports
    /// by a link's place in the text.
    shown: RefCell<Vec<Rc<Cell<bool>>>>,
}

impl LiveLinks {
    /// Run the handler for `link` inside `ctx`, with no borrow held while it
    /// runs.
    fn open(&self, ctx: &mut EventContext<'_>, link: &TextLink) -> ActionOutcome {
        if !self.mounted.get() {
            return ActionOutcome::NotPerformed;
        }
        let handler = Rc::clone(&self.on_link.borrow());
        handler(ctx, link);
        ActionOutcome::Performed
    }

    /// Move the focus to `node`, as assistive technology asked.
    fn focus(&self, node: &Rc<FocusNode>) -> ActionOutcome {
        if !self.mounted.get() {
            return ActionOutcome::NotPerformed;
        }
        focus_as_asked(node)
    }

    /// Records which links the paragraph's layout shows, one flag per link
    /// in text order, and answers whether that changed for any of them.
    fn record_shown(&self, shown: &[bool]) -> bool {
        let links = self.shown.borrow();
        let mut changed = false;
        for (link, &shown) in links.iter().zip(shown) {
            changed |= link.replace(shown) != shown;
        }
        changed
    }
}

/// What makes a link the same link across rebuilds: what it links to, and
/// which occurrence of that target it is in the text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LinkIdentity {
    link: TextLink,
    occurrence: usize,
}

/// A [`Text`] whose links open: what [`Text::on_link`] makes.
///
/// It displays the text it was made of and adds what its links need: a tap
/// recognizer and a focus stop each, and Enter and Select bound to open the
/// focused one. A text without links stays a [`Text`] and pays for none of
/// it.
#[derive(Clone)]
pub struct LinkedText {
    text: Text,
    on_link: RefCallback<TextLink>,
}

impl LinkedText {
    pub(super) fn new(text: Text, on_link: RefCallback<TextLink>) -> Self {
        Self { text, on_link }
    }

    /// The identities of its links, in text order.
    fn identities(&self) -> Vec<LinkIdentity> {
        let mut identities: Vec<LinkIdentity> = Vec::new();
        for link in self.text.links() {
            let occurrence = identities
                .iter()
                .filter(|earlier| earlier.link == link)
                .count();
            identities.push(LinkIdentity { link, occurrence });
        }
        identities
    }
}

impl std::fmt::Debug for LinkedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkedText")
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

impl View for LinkedText {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.text.site()
    }

    fn should_skip_rebuild(&self, previous: &Self) -> bool {
        self == previous
    }

    fn uncompared(&self) -> Option<&'static str> {
        None
    }
}

/// Two are equal when they are copies of one: each [`Text::on_link`] allocates its handler and no
/// setter changes the text after it, so one handler belongs to one text and the span tree is not
/// compared.
impl PartialEq for LinkedText {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.on_link, &other.on_link)
    }
}

impl StatefulView for LinkedText {
    type State = LinkedTextState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let live = Rc::new(LiveLinks {
            on_link: RefCell::new(Rc::clone(&self.on_link)),
            mounted: Cell::new(true),
            shown: RefCell::new(Vec::new()),
        });
        let rebuild = ctx.rebuild_handle();
        let mount = Mount {
            policy: GesturePolicy::of(ctx),
            writer: ctx.writer_source(),
            pipeline: ctx.pipeline_owner(),
            shown: shown_links_listener(&live, rebuild.clone()),
            rebuild,
        };
        LinkedTextState {
            live,
            mount,
            anchor: SubtreeAnchor::new(),
            mounting: self.identities(),
            slots: Vec::new(),
            next_key: 0,
        }
    }
}

/// What the state acquired from its context, to build each link's parts.
struct Mount {
    policy: GesturePolicy,
    writer: WriterSource,
    pipeline: Option<PipelineCell>,
    rebuild: RebuildHandle,
    shown: ShownLinksListener,
}

/// One link's owner-local parts, kept while the link keeps its identity.
struct LinkSlot {
    identity: LinkIdentity,
    key: TextLinkKey,
    /// The link's current place in the text, which its focus position and
    /// the paragraph address it by.
    position: Rc<Cell<usize>>,
    tap: Rc<TapGestureRecognizer>,
    node: Rc<FocusNode>,
    measured: Rc<dyn FocusPosition>,
    /// Whether the paragraph's last layout showed the link; a new link
    /// counts as shown until a layout says otherwise.
    shown: Rc<Cell<bool>>,
    /// The lane registrations the render view made for this link, kept
    /// with the link so they follow it when links before it come and go.
    route: Rc<RefCell<Option<TextLinkRoute>>>,
    /// Rebuilds the `LinkedText` when the node's focus or its visibility
    /// changes, so the ring and the link node follow.
    _subscription: Subscription,
}

/// The links' recognizers and focus nodes, one slot per link in text order.
#[doc(hidden)]
pub struct LinkedTextState {
    live: Rc<LiveLinks>,
    mount: Mount,
    /// Where the paragraph publishes its render id, so a link's rect
    /// provider can measure its glyphs.
    anchor: SubtreeAnchor,
    /// The links of the view the element mounts with, which `init_state`
    /// (given no view) makes slots for.
    mounting: Vec<LinkIdentity>,
    slots: Vec<LinkSlot>,
    /// The key the next new link gets; a link keeps its key while it keeps
    /// its identity.
    next_key: u64,
}

impl std::fmt::Debug for LinkedTextState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkedTextState")
            .field("links", &self.slots.len())
            .finish_non_exhaustive()
    }
}

/// `link`'s tap recognizer, in `mount`'s arena.
fn tap(live: &Rc<LiveLinks>, mount: &Mount, link: TextLink) -> Rc<TapGestureRecognizer> {
    let (live, writer) = (Rc::clone(live), mount.writer.clone());
    TapGestureRecognizer::builder(mount.policy.arena().clone())
        .settings(mount.policy.settings().clone())
        .on_tap(move |details| {
            let _ = writer.write_for_press(details.press, |ctx| live.open(ctx, &link));
        })
        .build()
}

impl LinkedTextState {
    /// Give the state a slot per identity, in order: a link keeps the slot
    /// of the same identity, a new one gets a new slot and key, and the
    /// slots no link has any more are retired.
    fn reconcile(&mut self, identities: Vec<LinkIdentity>) {
        let mount = &self.mount;
        let mut outgoing: Vec<Option<LinkSlot>> = std::mem::take(&mut self.slots)
            .into_iter()
            .map(Some)
            .collect();
        let mut slots = Vec::with_capacity(identities.len());
        for (position, identity) in identities.into_iter().enumerate() {
            let kept = outgoing
                .iter_mut()
                .find_map(|slot| slot.take_if(|slot| slot.identity == identity));
            let slot = kept.unwrap_or_else(|| {
                let key = TextLinkKey(self.next_key);
                self.next_key = self
                    .next_key
                    .checked_add(1)
                    .expect("BUG: a paragraph made 2^64 links");
                new_slot(&self.live, &self.anchor, mount, identity, key)
            });
            slot.position.set(position);
            slots.push(slot);
        }
        self.slots = slots;
        *self.live.shown.borrow_mut() = self
            .slots
            .iter()
            .map(|slot| Rc::clone(&slot.shown))
            .collect();
        let retired: Vec<LinkSlot> = outgoing.into_iter().flatten().collect();
        cancel(&retired);
    }

    /// The link holding the primary focus, with the ring while it shows.
    fn link_focus(&self, ctx: &dyn BuildContext) -> Option<TextLinkFocus> {
        // Read on every build, so a new style reaches a ring shown later.
        let style = DefaultFocusRingStyle::of(ctx);
        let link = self
            .slots
            .iter()
            .position(|slot| slot.node.has_primary_focus())?;
        let ring = self.slots[link].node.has_visible_focus().then_some(style);
        Some(TextLinkFocus { link, ring })
    }
}

fn new_slot(
    live: &Rc<LiveLinks>,
    anchor: &SubtreeAnchor,
    mount: &Mount,
    identity: LinkIdentity,
    key: TextLinkKey,
) -> LinkSlot {
    let node = FocusNode::with_debug_label("text link");
    let rebuild = mount.rebuild.clone();
    let subscription = node.subscribe(move || {
        rebuild.schedule(RebuildReason::StateChange);
    });
    let position = Rc::new(Cell::new(0));
    LinkSlot {
        tap: tap(live, mount, identity.link.clone()),
        measured: Rc::new(LinkPosition {
            pipeline: mount.pipeline.clone(),
            anchor: anchor.clone(),
            position: Rc::clone(&position),
        }),
        identity,
        key,
        position,
        node,
        shown: Rc::new(Cell::new(true)),
        route: Rc::new(RefCell::new(None)),
        _subscription: subscription,
    }
}

/// Records which links the paragraph's layout shows and rebuilds the
/// `LinkedText` when that changed, so the stop of a link the layout cut
/// takes no focus.
fn shown_links_listener(live: &Rc<LiveLinks>, rebuild: RebuildHandle) -> ShownLinksListener {
    let live = Rc::downgrade(live);
    ShownLinksListener::new(move |shown| {
        let Some(live) = live.upgrade() else {
            return;
        };
        if live.record_shown(shown) {
            rebuild.schedule(RebuildReason::StateChange);
        }
    })
}

/// Where the link at `position` is in the paragraph `anchor` publishes: measured by its glyphs, or
/// by the paragraph for a link with no glyphs, and read among the paragraph's children where its
/// text stands. Unknown (`None`) while the paragraph is unmounted or the pipeline is busy.
struct LinkPosition {
    pipeline: Option<PipelineCell>,
    anchor: SubtreeAnchor,
    position: Rc<Cell<usize>>,
}

impl LinkPosition {
    /// Asks about the paragraph in `owner`.
    fn read<R>(
        &self,
        owner: &PipelineOwner,
        question: impl FnOnce(RenderId, &RenderParagraph) -> Option<R>,
    ) -> Option<R> {
        let id = self.anchor.get()?;
        // The render object of the `Text` the anchor was handed to, through the storage layer's
        // erasure.
        let paragraph = owner
            .render_tree()
            .get(id)?
            .as_box()?
            .render_object()
            .downcast_ref::<RenderParagraph>()?;
        question(id, paragraph)
    }
}

impl FocusPosition for LinkPosition {
    fn rect(&self) -> Option<Rect<f64>> {
        self.pipeline
            .as_ref()?
            .try_with_layout(|owner| {
                self.read(owner, |id, paragraph| {
                    let own = box_bounds(owner, id)?;
                    // Within the paragraph's box: a last line's glyph box can end a rounding error past it.
                    let bounds = paragraph
                        .link_bounds(self.position.get(), own.size())
                        .and_then(|glyphs| glyphs.intersect(&own))
                        .unwrap_or(own);
                    in_root(owner, id, &bounds)
                })
            })
            .flatten()
    }

    /// Known while the layout is withdrawn too, as every other control's is: the link then stands
    /// where its whole text would put it.
    fn reading_place(&self) -> Option<ReadingPlace> {
        let pipeline = self.pipeline.as_ref()?;
        let shown = pipeline
            .try_with_layout(|owner| self.read(owner, |id, _| Some(box_bounds(owner, id)?.size())))
            .flatten();
        pipeline
            .try_with(|owner| {
                self.read(owner, |id, paragraph| {
                    let mut place = owner.reading_place(id)?;
                    if let Some((slot, nth)) = paragraph.link_place(self.position.get(), shown) {
                        place.enter_content_before(slot, nth);
                    }
                    Some(place)
                })
            })
            .flatten()
    }
}

fn cancel<'a>(slots: impl IntoIterator<Item = &'a LinkSlot>) {
    cancel_all(
        slots
            .into_iter()
            .map(|slot| &*slot.tap as &dyn GestureRecognizer),
    );
}

impl ViewState<LinkedText> for LinkedTextState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        let mounting = std::mem::take(&mut self.mounting);
        self.reconcile(mounting);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let policy = GesturePolicy::of(ctx);
        let mount = &mut self.mount;
        mount.writer = ctx.writer_source();
        if mount.policy == policy {
            return;
        }
        mount.policy = policy;
        // The replacements are committed before the outgoing recognizers'
        // cancellation runs their callbacks; the focus nodes stay, and with
        // them the focus.
        let outgoing: Vec<_> = self
            .slots
            .iter_mut()
            .map(|slot| {
                let replacement = tap(&self.live, mount, slot.identity.link.clone());
                std::mem::replace(&mut slot.tap, replacement)
            })
            .collect();
        cancel_all(outgoing.iter().map(|tap| &**tap as &dyn GestureRecognizer));
    }

    fn did_update_view(&mut self, _old_view: &LinkedText, new_view: &LinkedText) {
        *self.live.on_link.borrow_mut() = Rc::clone(&new_view.on_link);
        let identities = new_view.identities();
        let unchanged = identities.len() == self.slots.len()
            && identities
                .iter()
                .zip(&self.slots)
                .all(|(identity, slot)| *identity == slot.identity);
        if !unchanged {
            self.reconcile(identities);
        }
    }

    fn build(&self, view: &LinkedText, ctx: &dyn BuildContext) -> impl IntoView {
        let routing = LinkRouting {
            live: Rc::clone(&self.live),
            writer: self.mount.writer.clone(),
            shown: self.mount.shown.clone(),
            links: self
                .slots
                .iter()
                .map(|slot| RoutedLink {
                    key: slot.key,
                    link: slot.identity.link.clone(),
                    tap: Rc::clone(&slot.tap),
                    node: Rc::clone(&slot.node),
                    route: Rc::clone(&slot.route),
                })
                .collect(),
        };
        let text = view.text.reached(ReachedLinks {
            routing,
            focus: self.link_focus(ctx),
            anchor: self.anchor.clone(),
        });
        // The text, and beside it one zero-size focus stop per link, keyed
        // by the link: a stop stays with its link, and the text with its
        // element, when links before them come and go.
        let mut children = Vec::with_capacity(self.slots.len() + 1);
        children.push(text.boxed());
        children.extend(self.slots.iter().map(|slot| {
            LinkFocusStop {
                key: ValueKey::new(slot.key.0),
                live: Rc::clone(&self.live),
                link: slot.identity.link.clone(),
                node: Rc::clone(&slot.node),
                measured: Rc::clone(&slot.measured),
                shown: slot.shown.get(),
            }
            .boxed()
        }));
        let open = |key| SingleActivator::named(key).allow_repeats(false);
        Shortcuts::new(Stack::new(children).fit(StackFit::Passthrough))
            .shortcut(open(NamedKey::Enter), ActivateLinkIntent)
            .shortcut(open(NamedKey::Select), ActivateLinkIntent)
    }

    fn dispose(&mut self) {
        // Refuse taps and activations before cancellation can run callbacks.
        self.live.mounted.set(false);
        let outgoing = std::mem::take(&mut self.slots);
        cancel(&outgoing);
    }
}

/// A link's focus stop: a zero-size `Focus` beside the paragraph whose node
/// is measured by the link's glyphs. It answers [`ActivateLinkIntent`] and
/// declines the activation intents; the link's semantics live on the
/// paragraph's link node, so the stop publishes none. A link the layout cut
/// takes no focus.
#[derive(Clone, StatelessView)]
struct LinkFocusStop {
    #[view(key)]
    key: ValueKey<u64>,
    live: Rc<LiveLinks>,
    link: TextLink,
    node: Rc<FocusNode>,
    measured: Rc<dyn FocusPosition>,
    shown: bool,
}

impl StatelessView for LinkFocusStop {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let stop = Actions::new(
            Focus::new(SizedBox::shrink())
                .focus_node(Rc::clone(&self.node))
                .position(Rc::clone(&self.measured))
                .can_request_focus(self.shown)
                .include_semantics(false),
        )
        .action::<ActivateLinkIntent>(OpenLink {
            live: Rc::clone(&self.live),
            link: self.link.clone(),
        })
        .action::<ActivateIntent>(DeclineActivation)
        .action::<ActivationPressIntent>(DeclineActivation);
        Positioned::new(stop).left(0.0).top(0.0)
    }
}

/// Enter or Select on a focused link: opens it.
#[derive(Clone)]
struct OpenLink {
    live: Rc<LiveLinks>,
    link: TextLink,
}

impl Action<ActivateLinkIntent> for OpenLink {
    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ActivateLinkIntent) -> ActionOutcome {
        self.live.open(ctx, &self.link)
    }
}

/// A focused link's answer to the activation intents: declared but disabled,
/// so Space neither opens the link nor reaches a control around it, and the
/// key keeps bubbling.
#[derive(Clone, Copy)]
struct DeclineActivation;

impl Action<ActivateIntent> for DeclineActivation {
    fn is_enabled(&self, _intent: &ActivateIntent) -> bool {
        false
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        ActionOutcome::NotPerformed
    }
}

impl Action<ActivationPressIntent> for DeclineActivation {
    fn is_enabled(&self, _intent: &ActivationPressIntent) -> bool {
        false
    }

    fn invoke(
        &self,
        _ctx: &mut EventContext<'_>,
        _intent: &ActivationPressIntent,
    ) -> ActionOutcome {
        ActionOutcome::NotPerformed
    }
}

/// One link as the paragraph's render view registers it.
#[derive(Clone)]
struct RoutedLink {
    key: TextLinkKey,
    link: TextLink,
    tap: Rc<TapGestureRecognizer>,
    node: Rc<FocusNode>,
    route: Rc<RefCell<Option<TextLinkRoute>>>,
}

/// What the paragraph's render view registers in the owner lane for each
/// link, in text order: the link's recognizer behind a pointer target, and
/// its activation behind a payload ticket. It also hands the paragraph the
/// listener its layout reports shown links to.
#[derive(Clone)]
pub(super) struct LinkRouting {
    live: Rc<LiveLinks>,
    writer: WriterSource,
    shown: ShownLinksListener,
    links: Vec<RoutedLink>,
}

impl std::fmt::Debug for LinkRouting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkRouting")
            .field("links", &self.links.len())
            .finish_non_exhaustive()
    }
}

/// The lane payload one link's assistive actions resolve.
struct LinkActivation {
    live: Rc<LiveLinks>,
    writer: WriterSource,
    link: TextLink,
    node: Rc<FocusNode>,
}

/// Run the click or focus request `target` names on its link, on the owner
/// thread inside its UI runtime. Every failure is a dropped action, never a
/// panic: the platform asked for something the tree can no longer do.
fn run_link_action(target: LocalPayloadTarget, call: &ActionCall) -> ActionOutcome {
    let action = call.action();
    if !matches!(action, SemanticsAction::Click | SemanticsAction::Focus) {
        return ActionOutcome::NotPerformed;
    }
    let payload = match resolve_local_payload(target) {
        Ok(payload) => payload,
        Err(error) => {
            tracing::warn!(
                ?error,
                ?action,
                "a link action was dropped: its handler is owner-local and runs only \
                 inside its ui_runtime"
            );
            return ActionOutcome::NotPerformed;
        }
    };
    let Ok(activation) = payload.downcast::<LinkActivation>() else {
        tracing::error!("BUG: a link activation ticket resolved to a payload of another type");
        return ActionOutcome::NotPerformed;
    };
    if action == SemanticsAction::Focus {
        activation.live.focus(&activation.node)
    } else {
        activation
            .writer
            .write(|ctx| activation.live.open(ctx, &activation.link))
    }
}

/// Hand a link's contacts to its recognizer. A revision corrects a reading
/// recognizers already decided on, so it never reaches one (ADR-0143).
fn pointer_handler(tap: &Rc<TapGestureRecognizer>) -> LinkPointer {
    let mut recognizers = RecognizerSet::default();
    recognizers.attach(tap);
    LinkPointer { recognizers }
}

/// A link's pointer handler: its tap recognizer, hit only over the link's
/// span, takes the contact events and answers a press probe there.
struct LinkPointer {
    recognizers: RecognizerSet,
}

impl PointerTargetHandler for LinkPointer {
    fn deliver(&self, dispatch: PointerDispatch<'_>) {
        if matches!(
            dispatch.local,
            PointerEvent::Down(_)
                | PointerEvent::Move(_)
                | PointerEvent::ButtonChange(_)
                | PointerEvent::Up(_)
                | PointerEvent::Cancel(_)
        ) {
            self.recognizers.dispatch(dispatch);
        }
    }

    fn claims_press(&self, down: PointerDispatch<'_>) -> bool {
        self.recognizers.claims_press(down)
    }

    fn gestures(&self) -> PointerGestures {
        self.recognizers.gestures()
    }
}

impl LinkRouting {
    /// The listener the paragraph reports its shown links to.
    pub(super) fn shown_links_listener(&self) -> &ShownLinksListener {
        &self.shown
    }

    fn activation(&self, routed: &RoutedLink) -> Rc<dyn std::any::Any> {
        Rc::new(LinkActivation {
            live: Rc::clone(&self.live),
            writer: self.writer.clone(),
            link: routed.link.clone(),
            node: Rc::clone(&routed.node),
        })
    }

    /// Register `routed` in the owner lane, or `None` when no lane is active
    /// (a detached mount): the link then stays plain text.
    fn register(
        &self,
        ctx: &RenderObjectContext<'_>,
        routed: &RoutedLink,
    ) -> Option<TextLinkRoute> {
        let pointer = ctx.register_pointer_handler(pointer_handler(&routed.tap));
        let activation = ctx.register_local_payload(self.activation(routed));
        match (pointer, activation) {
            (Ok(pointer), Ok(target)) => {
                let handler_target = target.clone();
                let handler: SemanticsActionHandler = SemanticsActionHandler::new(move |call| {
                    run_link_action(handler_target.clone(), &call)
                });
                Some(
                    TextLinkRoute::new(
                        routed.key,
                        pointer,
                        SemanticsActionRoute::new(target, handler),
                    )
                    .with_focus_node(routed.node.id()),
                )
            }
            (pointer, activation) => {
                tracing::debug!(
                    "a link is not routed: the paragraph is mounted without an owner lane"
                );
                if let Ok(pointer) = pointer {
                    unregister_pointer(ctx, pointer);
                }
                if let Ok(target) = activation {
                    unregister_activation(ctx, target);
                }
                None
            }
        }
    }

    /// Replace `routed`'s handlers under `route`'s registrations, which keeps
    /// the published activation handler. A registration the lane lost is
    /// made anew; one the lane cannot be reached for is kept as it is, so
    /// unmount still releases it.
    fn replace(
        &self,
        ctx: &RenderObjectContext<'_>,
        route: &TextLinkRoute,
        routed: &RoutedLink,
    ) -> Option<TextLinkRoute> {
        let replaced = ctx
            .replace_pointer_handler(route.pointer_target(), pointer_handler(&routed.tap))
            .and_then(|()| {
                ctx.replace_local_payload(route.activation().target(), self.activation(routed))
            });
        match replaced {
            Ok(()) => Some(route.clone()),
            Err(RenderObjectContextError::Interaction(InteractionDispatchError::TargetGone)) => {
                tracing::debug!("a link's lane registration was gone; registering anew");
                release_route(ctx, route);
                self.register(ctx, routed)
            }
            Err(error) => {
                tracing::debug!(?error, "a link's handlers were not replaced");
                Some(route.clone())
            }
        }
    }

    /// The routes for `routing`'s links, in text order. Each link keeps the
    /// registrations it made before, wherever it now is; the paragraph's
    /// `existing` routes no link holds any more are released.
    pub(super) fn sync(
        routing: Option<&Self>,
        ctx: &RenderObjectContext<'_>,
        existing: &[TextLinkRoute],
    ) -> Vec<TextLinkRoute> {
        let mut routes = Vec::new();
        if let Some(routing) = routing {
            for routed in &routing.links {
                let held = routed.route.borrow().clone();
                let route = match held {
                    Some(route) => routing.replace(ctx, &route, routed),
                    None => routing.register(ctx, routed),
                };
                routed.route.borrow_mut().clone_from(&route);
                // Routes stay in text order: past a link that could not be
                // routed, the rest stay plain text too.
                match route {
                    Some(route) => routes.push(route),
                    None => break,
                }
            }
            for routed in routing.links.iter().skip(routes.len()) {
                routed.route.borrow_mut().take();
            }
        }
        for route in existing {
            if !routes
                .iter()
                .any(|kept| kept.pointer_target() == route.pointer_target())
            {
                release_route(ctx, route);
            }
        }
        routes
    }

    /// Remove `routes` from the owner lane and from the links that held
    /// them, as the paragraph unmounts.
    pub(super) fn release(
        routing: Option<&Self>,
        ctx: &RenderObjectContext<'_>,
        routes: &[TextLinkRoute],
    ) {
        for route in routes {
            release_route(ctx, route);
        }
        for routed in routing.iter().flat_map(|routing| &routing.links) {
            routed.route.borrow_mut().take();
        }
    }
}

fn release_route(ctx: &RenderObjectContext<'_>, route: &TextLinkRoute) {
    unregister_pointer(ctx, route.pointer_target());
    unregister_activation(ctx, route.activation().target());
}

fn unregister_pointer(ctx: &RenderObjectContext<'_>, target: PointerTarget) {
    if let Err(error) = ctx.unregister_pointer(target) {
        tracing::debug!(?error, "a link's pointer target was already unregistered");
    }
}

fn unregister_activation(ctx: &RenderObjectContext<'_>, target: LocalPayloadTarget) {
    if let Err(error) = ctx.unregister_local_payload(target) {
        tracing::debug!(?error, "a link's activation was already unregistered");
    }
}
