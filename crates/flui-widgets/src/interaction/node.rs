//! [`InteractiveNode`]: one element for the behaviours of a control.
//!
//! A control built from the public wrappers mounts an element and a render
//! object for each of them: `Semantics`, `GestureDetector` (three elements
//! of its own), `Actions`, `Focus` (three more) and `FocusRing`. The wrappers
//! stay the way an application composes behaviour around its own widgets; a
//! control of this crate, which always wants the same set, mounts this node
//! instead: one element with one [`RenderInteractive`] (ADR-0322 §1).
//!
//! The node restates none of the wrappers' logic. Its state owns the hosts
//! they run on (`FocusHost`, `RecognizerHost`) and drives the parts of
//! its render object with the views that drive them alone ([`Listener`],
//! [`Semantics`]), so a control on the node behaves as the same control
//! composed from wrappers does: the same recognizers in the arena, the same
//! focus node, the same semantics.
//!
//! It is not an authoring surface. It has no styling and no layout. It is
//! public only because the official catalogs (`flui-material`,
//! `flui-cupertino`) are separate crates: they reach it as
//! `flui_widgets::__private::node`, doc-hidden, in
//! no prelude, outside the API contract, and may change in any release
//! (ADR-0322 §1). Applications compose the public wrappers.

use std::any::TypeId;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_interaction::events::{Cursor, CursorIcon};
use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::{CursorRequest, HitTestBehavior};
use flui_interaction::{
    gesture::{TapDetails, TapDownDetails, TapUpDetails},
    pointer::PointerDispatch,
};
use flui_objects::{
    FocusRingStyle, RenderInteractive, RenderMouseRegion, RenderSemanticsAnnotations,
    SubtreeAnchor, SurfaceOutline,
};
use flui_platform::TargetPlatform;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::delegates::CustomPainter;
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_view::ConfiguredView as _;
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;
use flui_view::{
    ProvidedSlot, RenderObjectContext, RenderUpdate, RenderViewState, StatefulRenderView,
    impl_stateful_render_view,
};
use smallvec::SmallVec;

use super::actions::{
    Action, ActionChain, ActionOutcome, EnclosingActions, ErasedAction, FocusRecord, Intent,
    layered_chain, shared_action,
};
use super::focus::render_box_position;
use super::focus_host::{FocusConfig, FocusEdges, FocusHost};
use super::focus_ring::DefaultFocusRingStyle;
use super::gesture_detector::{PressCallbacks, PressShape, PressSource, TapSlot, click_callback};
use super::listener::{ContactCallbacks, pointer_callback, release_targets};
pub use super::press::Pressable;
use super::raw_gesture_detector::{FactoryEntry, RecognizerHost};
use crate::widget_state::{WidgetStates, WidgetStatesController};
use crate::{Listener, MouseRegion, Semantics};
pub use flui_objects::PaintOrder;
use flui_semantics::arguments::{ArgumentForms, ArgumentValues, WrongArguments};
use flui_semantics::{SemanticsAnchor, SemanticsRole, Toggled};
use flui_view::handler::{event_callback, value_callback};

/// The behaviours of a control around its child, in one element.
///
/// Every part is optional and an absent one costs nothing: no recognizer, no
/// focus node, no semantics configuration, no ring.
#[derive(Clone)]
pub struct InteractiveNode {
    behavior: HitTestBehavior,
    /// The switch of ADR-0322 §2: `Disabled` and the semantics' `enabled`
    /// read it alone; the parts that operate the control also need a press.
    enabled: bool,
    /// The presses and the raw contact ends: the control's value, shared,
    /// so a control that only taps hands the one it already holds.
    press: Option<Rc<dyn NodePress>>,
    focus: Option<FocusConfig>,
    /// Shared: few nodes draw, and the view of one that does not holds a word for it.
    drawing: Option<Rc<(Rc<dyn CustomPainter>, PaintOrder)>>,
    focus_ring: Option<RingOutline>,
    /// Shared, so a clone of the view copies no list.
    /// `None` while the node binds nothing, so such a node holds no list.
    actions: Option<Rc<Vec<(TypeId, ErasedAction)>>>,
    semantics: Option<Description>,
    /// Where the node writes the interaction states it owns (ADR-0322 §3).
    states: Option<WidgetStatesController>,
    /// `None` leaves the cursor to what lies beneath, enabled or not.
    cursor: Option<ControlCursor>,
    child: BoxedView,
}

/// The outline a node's focus ring follows, in the room of a pointer: every
/// copy of the view in the tree holds it, and four corners are eight numbers.
#[derive(Clone)]
enum RingOutline {
    /// The box itself.
    Box,
    /// The box with half circles for ends.
    Stadium,
    /// An outline with corners of its own.
    Other(Rc<SurfaceOutline>),
}

impl RingOutline {
    fn of(outline: SurfaceOutline) -> Self {
        match outline {
            SurfaceOutline::RECTANGLE => Self::Box,
            SurfaceOutline::Stadium => Self::Stadium,
            other => Self::Other(Rc::new(other)),
        }
    }

    fn surface(&self) -> SurfaceOutline {
        match self {
            Self::Box => SurfaceOutline::RECTANGLE,
            Self::Stadium => SurfaceOutline::Stadium,
            Self::Other(outline) => **outline,
        }
    }
}

/// What a control says of itself to assistive technology: a configuration of
/// a role. A view holds this in place of the [`Semantics`] it stands for,
/// which the node builds only while its window collects semantics
/// (ADR-0322 §8), so the view stays small in every copy the tree keeps.
///
/// It holds only what the control declares about itself: its role, name,
/// toggle and selection state, anchor and the node it forms. Labels, hints
/// and actions come from its children and from the node's own parts, never
/// from here.
///
/// It is an annotation, as Flutter's `Semantics` is by default: it forms a
/// node only where its parent asks for explicit children, and otherwise joins
/// the annotation above it, so `Semantics::label` around the control names
/// the control's own node (ADR-0407). A control whose Flutter counterpart is
/// a container says [`container`](Self::container).
#[derive(Clone, Debug)]
pub struct Description {
    role: SemanticsRole,
    toggled: Option<Toggled>,
    selected: Option<bool>,
    form: NodeForm,
    /// What names the node, which few controls set: shared and absent
    /// otherwise, so the view of every other control stays small.
    names: Option<Rc<Names>>,
}

/// The node a [`Description`] forms, as `Semantics` spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodeForm {
    /// Joins the annotation above it unless its parent asks for explicit
    /// children: `Semantics` with `container` off.
    Annotation,
    /// A node of its own beside other content: `Semantics::container(true)`.
    Container,
    /// A node of its own that folds every node beneath it into itself:
    /// [`MergeSemantics`](crate::MergeSemantics).
    Merge,
}

/// The names a [`Description`] gives its node.
#[derive(Clone, Debug, Default)]
struct Names {
    identifier: Option<Arc<str>>,
    anchor: Option<SemanticsAnchor>,
    /// The hint, as [`Semantics::hint`] gives it: a tab's place among the
    /// tabs (ADR-0550 §8).
    hint: Option<Rc<str>>,
}

impl Description {
    /// An annotation of `role`, which says nothing more: it forms a node where
    /// its parent asks for explicit children and otherwise joins the
    /// annotation above it, as `Semantics` with `container` off does.
    #[must_use]
    pub fn new(role: SemanticsRole) -> Self {
        Self::of(role, NodeForm::Annotation)
    }

    /// A node of `role` of its own beside the content around it, as
    /// `Semantics::container(true)` is: a control whose Flutter counterpart
    /// is a container (`ButtonStyleButton`, `RawMaterialButton`, `RawChip`).
    /// It stays apart from the content beside it, and a `Semantics` that
    /// holds only the control still names its node (ADR-0407 §2).
    #[must_use]
    pub fn container(role: SemanticsRole) -> Self {
        Self::of(role, NodeForm::Container)
    }

    /// A node of `role` of its own that folds every node beneath it into
    /// itself, as a [`MergeSemantics`](crate::MergeSemantics) around the
    /// control does: a tab or a destination is one node with its icon's and
    /// label's text.
    #[must_use]
    pub fn merging(role: SemanticsRole) -> Self {
        Self::of(role, NodeForm::Merge)
    }

    fn of(role: SemanticsRole, form: NodeForm) -> Self {
        Self {
            role,
            toggled: None,
            selected: None,
            form,
            names: None,
        }
    }

    /// The names to write, allocated on the first one a control sets.
    fn names_mut(&mut self) -> &mut Names {
        Rc::make_mut(self.names.get_or_insert_with(Rc::default))
    }

    /// Name the node by the identifier its author gave the control
    /// (ADR-0240); `None` leaves it unnamed.
    #[must_use]
    pub fn identifier(mut self, identifier: Option<Arc<str>>) -> Self {
        if identifier.is_some() || self.names.is_some() {
            self.names_mut().identifier = identifier;
        }
        self
    }

    /// Report the control's toggle state, as [`Semantics::toggled`] does.
    #[must_use]
    pub fn toggled(mut self, state: Toggled) -> Self {
        self.toggled = Some(state);
        self
    }

    /// Report whether the control is the selected one of its group, as
    /// [`Semantics::selected`] does: a tab, a navigation destination.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// Name the node by `anchor`, as [`Semantics::anchor`] does.
    #[must_use]
    pub fn anchor(mut self, anchor: SemanticsAnchor) -> Self {
        self.names_mut().anchor = Some(anchor);
        self
    }

    /// Describe the node by `hint`, as [`Semantics::hint`] does: what the
    /// control is beside its name, such as a tab's place among the tabs.
    #[must_use]
    pub fn hint(mut self, hint: impl Into<Rc<str>>) -> Self {
        self.names_mut().hint = Some(hint.into());
        self
    }

    fn build(&self) -> Semantics {
        let names = self.names.as_deref();
        let mut semantics = Semantics::new()
            .container(self.form != NodeForm::Annotation)
            .role(self.role)
            .identifier_if(names.and_then(|names| names.identifier.as_ref()));
        if let Some(state) = self.toggled {
            semantics = semantics.toggled(state);
        }
        if let Some(selected) = self.selected {
            semantics = semantics.selected(selected);
        }
        if let Some(hint) = names.and_then(|names| names.hint.as_deref()) {
            semantics = semantics.hint(hint);
        }
        if let Some(anchor) = names.and_then(|names| names.anchor.as_ref()) {
            semantics = semantics.anchor(anchor.clone());
        }
        if self.form == NodeForm::Merge {
            semantics = semantics.merging_descendants();
        }
        semantics
    }
}

// Every interactive control holds a description in its view; the names few
// controls set stay behind one pointer so that copy stays at two words.
const _: () = assert!(std::mem::size_of::<Description>() <= 16);

impl std::fmt::Debug for InteractiveNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InteractiveNode")
            .field("behavior", &self.behavior)
            .field("enabled", &self.enabled)
            .field("press", &self.press.is_some())
            .field("focus", &self.focus.is_some())
            .field(
                "actions",
                &self.actions.as_ref().map_or(0, |actions| actions.len()),
            )
            .field("semantics", &self.semantics.is_some())
            .field("states", &self.states.is_some())
            .field("drawing", &self.drawing.is_some())
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

/// What a node's pointer part reads of its control: the presses its press
/// group mounts and, for a control that follows the contact itself, the
/// raw ends of that contact.
pub(super) trait NodePress: PressSource {
    /// The raw ends of a contact the control observes, delivered before the
    /// recognizers see the same event, as a [`Listener`] delivers them.
    fn contact(&self) -> Option<&ContactCallbacks> {
        None
    }
}

/// One intent type bound to an action, for [`InteractiveNode::bindings`].
pub struct ActionBinding((TypeId, ErasedAction));

impl ActionBinding {
    /// Intent type `T` bound to `action`. A control binds one action to
    /// several intent types, so the binding shares it: each names the same
    /// action, and none holds a copy.
    #[must_use]
    pub fn shared<T: Intent, A: Action<T> + 'static>(action: &Rc<A>) -> Self {
        Self(shared_action::<T, A>(action))
    }
}

impl std::fmt::Debug for ActionBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ActionBinding").field(&self.0.0).finish()
    }
}

/// The bindings a control declares on its [`InteractiveNode`], in one list
/// of exactly their length. A control whose actions live in its state
/// builds them once and hands a clone to each build, which shares the list.
#[derive(Clone)]
pub struct ActionBindings(Rc<Vec<(TypeId, ErasedAction)>>);

impl ActionBindings {
    /// The list of `bindings`, in their order: a later binding of an intent
    /// type wins over an earlier one.
    #[must_use]
    pub fn new<const N: usize>(bindings: [ActionBinding; N]) -> Self {
        Self(Rc::new(
            bindings
                .into_iter()
                .map(|binding| binding.0)
                .collect::<Vec<(TypeId, ErasedAction)>>(),
        ))
    }
}

impl std::fmt::Debug for ActionBindings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(intent, _)| intent))
            .finish()
    }
}

/// The tap family, the secondary tap, the long press and the double tap of a control on an
/// [`InteractiveNode`]: the slots of [`GestureDetector`](crate::GestureDetector)
/// of those families, mounted as the same press group, so the control
/// competes in the gesture arena exactly as a detector with these slots
/// does. A control that follows the contact past the recognizer (a ripple
/// that ends at the last button's release) adds the raw ends a [`Listener`]
/// reports.
#[derive(Clone, Default)]
pub struct ControlTap {
    press: PressCallbacks,
    /// What [`on_press`](Self::on_press) was given, which the tap among the callbacks presses.
    target: Option<Rc<dyn Pressable>>,
    contact: Option<Rc<ContactCallbacks>>,
}

const _: () = assert!(std::mem::size_of::<ControlTap>() <= 56);

impl std::fmt::Debug for ControlTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlTap")
            .field("tap", &self.press.tap.is_some())
            .field("tap_down", &self.press.tap_down().is_some())
            .field("tap_up", &self.press.tap_up().is_some())
            .field("tap_cancel", &self.press.tap_cancel().is_some())
            .field("long_press", &self.press.long_press().is_some())
            .field("double_tap", &self.press.double_tap().is_some())
            .field("secondary_tap", &self.press.secondary_tap().is_some())
            .finish_non_exhaustive()
    }
}

impl ControlTap {
    /// No callback yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn contact_mut(&mut self) -> &mut ContactCallbacks {
        Rc::make_mut(self.contact.get_or_insert_with(Default::default))
    }

    /// Press `target` on a tap, and for assistive technology and an agent, whose click may give the arguments it
    /// takes and is answered with what it did.
    #[must_use]
    pub fn on_press(mut self, target: Rc<dyn Pressable>) -> Self {
        let tapped = Rc::clone(&target);
        self.press.tap = Some(Rc::new(move |ctx| {
            // A press that is given nothing has nothing to refuse, and a contact is told nothing.
            let _ = tapped.press(ctx, &ArgumentValues::default());
        }));
        self.target = Some(target);
        self
    }

    /// As [`GestureDetector::on_tap`](crate::GestureDetector::on_tap).
    #[must_use]
    #[track_caller]
    pub fn on_tap<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.tap = Some(event_callback(callback));
        self.target = None;
        self
    }

    /// As [`GestureDetector::on_tap_down`](crate::GestureDetector::on_tap_down).
    #[must_use]
    #[track_caller]
    pub fn on_tap_down<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, TapDownDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().tap_down = Some(value_callback(callback));
        self
    }

    /// As [`GestureDetector::on_tap_up`](crate::GestureDetector::on_tap_up).
    #[must_use]
    #[track_caller]
    pub fn on_tap_up<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, TapUpDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().tap_up = Some(value_callback(callback));
        self
    }

    /// As [`GestureDetector::on_tap_cancel`](crate::GestureDetector::on_tap_cancel).
    #[must_use]
    #[track_caller]
    pub fn on_tap_cancel<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, TapDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().tap_cancel = Some(value_callback(callback));
        self
    }

    /// As [`GestureDetector::on_long_press`](crate::GestureDetector::on_long_press):
    /// the press group gains the long press, and assistive technology is
    /// offered it as *show context menu*.
    #[must_use]
    #[track_caller]
    pub fn on_long_press<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().long_press = Some(event_callback(callback));
        self
    }

    /// As [`GestureDetector::on_double_tap`](crate::GestureDetector::on_double_tap):
    /// the press group gains the double tap, so a lone tap waits for the
    /// double-tap timeout before it fires, as it does on a detector with both.
    #[must_use]
    #[track_caller]
    pub fn on_double_tap<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().double_tap = Some(event_callback(callback));
        self
    }

    /// As [`GestureDetector::on_secondary_tap`](crate::GestureDetector::on_secondary_tap):
    /// a press and release of the secondary button within the tap slop.
    #[must_use]
    #[track_caller]
    pub fn on_secondary_tap<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().secondary_tap = Some(event_callback(callback));
        self
    }

    /// As [`Listener::on_pointer_up`].
    #[must_use]
    #[track_caller]
    pub fn on_pointer_up<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.contact_mut().up = Some(pointer_callback(callback));
        self
    }

    /// As [`Listener::on_pointer_move`].
    #[must_use]
    #[track_caller]
    pub fn on_pointer_move<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.contact_mut().moved = Some(pointer_callback(callback));
        self
    }

    /// As [`Listener::on_pointer_cancel`].
    #[must_use]
    #[track_caller]
    pub fn on_pointer_cancel<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PointerDispatch<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.contact_mut().cancel = Some(pointer_callback(callback));
        self
    }
}

impl PressSource for ControlTap {
    fn click(
        &self,
        ctx: &mut EventContext<'_>,
        given: &ArgumentValues,
    ) -> Result<ActionOutcome, WrongArguments> {
        match &self.target {
            Some(target) => target.press(ctx, given),
            None => click_callback(self.press.tap.clone(), ctx, given),
        }
    }

    fn click_arguments(&self) -> ArgumentForms {
        let target = self.target.as_deref();
        target.map_or_default(Pressable::arguments)
    }

    fn callbacks(&self) -> PressCallbacks {
        self.press.clone()
    }

    fn shape(&self) -> PressShape {
        self.press.shape()
    }
}

impl NodePress for ControlTap {
    fn contact(&self) -> Option<&ContactCallbacks> {
        let contact = self.contact.as_deref()?;
        (contact.up.is_some() || contact.moved.is_some() || contact.cancel.is_some())
            .then_some(contact)
    }
}

/// The cursor a control shows while it can be operated: a system icon, or
/// `None` to leave the cursor to what lies behind it. A control that cannot
/// be operated applies no cursor (ADR-0322 §2). It is read when the node
/// builds, so it follows the switch and not the hover or press, which
/// change with no build.
///
/// Flutter resolves a `WidgetStateMouseCursor` against the states; its
/// catalogs' defaults read only `disabled`, the one state a build knows.
/// Where such a default shows the arrow over a disabled control, FLUI leaves
/// the cursor to what lies behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlCursor(Option<CursorIcon>);

// The view of every control on the node holds one, beside its switch.
const _: () = assert!(std::mem::size_of::<Option<ControlCursor>>() == 1);

/// Whether the build targets a browser, where controls show the pointing
/// hand: Flutter's `kIsWeb`. FLUI builds wasm32 only for the browser host.
const ON_THE_WEB: bool = cfg!(target_arch = "wasm32");

impl ControlCursor {
    /// `icon` over the control while it can be operated; `None` leaves the
    /// cursor to what lies behind it.
    #[must_use]
    pub const fn new(icon: Option<CursorIcon>) -> Self {
        Self(icon)
    }

    /// Flutter's `WidgetStateMouseCursor.adaptiveClickable`, which an
    /// `InkWell` shows (`flutter/flutter@3.50.1
    /// packages/flutter/lib/src/widgets/widget_state.dart:417-440`): the
    /// pointing hand over an operable control on the web, and the arrow on
    /// every other platform, as desktop platforms show no hand over a
    /// button.
    pub const ADAPTIVE_CLICKABLE: Self = Self::adaptive_clickable(ON_THE_WEB);

    /// `CupertinoButton`'s cursor (`flutter/flutter@3.50.1
    /// packages/flutter/lib/src/cupertino/button.dart:331-336`): the pointing
    /// hand over an operable control on the web, and otherwise the cursor of
    /// what lies behind it.
    pub const CLICKABLE_ON_THE_WEB: Self = Self::clickable_on_the_web(ON_THE_WEB);

    const fn adaptive_clickable(web: bool) -> Self {
        Self::new(Some(if web {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        }))
    }

    const fn clickable_on_the_web(web: bool) -> Self {
        Self::new(if web { Some(CursorIcon::Pointer) } else { None })
    }

    /// What the window is asked to show over a control that can be
    /// operated or not.
    fn request(self, operable: bool) -> CursorRequest {
        match self.0 {
            Some(icon) if operable => CursorRequest::Show(Cursor::Icon(icon)),
            _ => CursorRequest::Defer,
        }
    }
}

impl InteractiveNode {
    /// A node around `child` with no behaviour: hit where its child is, and
    /// transparent to everything else.
    pub fn new(child: impl IntoView) -> Self {
        Self {
            behavior: HitTestBehavior::DeferToChild,
            enabled: true,
            press: None,
            focus: None,
            drawing: None,
            focus_ring: None,
            actions: None,
            semantics: None,
            states: None,
            cursor: None,
            child: child.into_view().boxed(),
        }
    }

    /// Where the node is hit, as [`Listener::behavior`] says.
    #[must_use]
    pub fn behavior(mut self, behavior: HitTestBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Whether the control is enabled: the switch of its parts
    /// (ADR-0322 §2). While `false` no recognizer joins an arena, the focus
    /// node cannot take focus and gives up the focus it holds, every bound
    /// action answers `is_enabled` `false` and stays declared, and the
    /// semantics say disabled and offer no action. The node is still hit
    /// where it was, so a disabled control covers what is beneath it. The
    /// switch alone writes `Disabled` and the semantics' `enabled`; a control
    /// that is enabled but given no press is not disabled, yet takes no
    /// focus, binds nothing live and tracks no pointer.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Whether the control can be operated: enabled and given a press. A
    /// control that is enabled but has no handler (a list tile without a
    /// tap) is not disabled, so it says nothing of `Disabled`, yet nothing
    /// operates it: it takes no focus, its bindings are switched off, and it
    /// tracks no pointer, as an `InkWell` without callbacks.
    fn operable(&self) -> bool {
        self.enabled && self.press.is_some()
    }

    /// The tap the pointer part answers: the control's, while enabled. The
    /// recognizer and the click the semantics offer both follow it, so a
    /// disabled control has neither, and a contact in flight when the switch
    /// turns ends in nothing.
    fn live_press(&self) -> Option<&Rc<dyn NodePress>> {
        self.press.as_ref().filter(|_| self.enabled)
    }

    /// [`live_press`](Self::live_press) as the tap slot reads it.
    fn live_tap(&self) -> Option<Rc<dyn PressSource>> {
        self.live_press()
            .map(|press| Rc::clone(press) as Rc<dyn PressSource>)
    }

    /// The focus part's configuration: the control's own, conjoined with
    /// whether the control can be operated.
    fn focus_config(&self) -> Option<FocusConfig> {
        self.focus.as_ref().map(|config| {
            let mut config = config.clone();
            config.can_request_focus =
                Some(config.can_request_focus.unwrap_or(true) && self.operable());
            config
        })
    }

    /// The focus edges the focus part reports to: the control's own, after
    /// the states the node writes, which the focus part writes itself.
    fn focus_edges(&self) -> FocusEdges {
        let own = self
            .focus
            .as_ref()
            .map_or_else(FocusEdges::default, FocusConfig::edges);
        FocusEdges {
            states: self.states.clone(),
            ..own
        }
    }

    /// The bindings the node declares: its own while the control can be
    /// operated, and the same types switched off otherwise, so an intent
    /// stops at the control and does not activate an enclosing one.
    fn declared_actions(&self) -> Option<Rc<Vec<(TypeId, ErasedAction)>>> {
        let actions = self.actions.as_ref()?;
        if self.operable() {
            return Some(Rc::clone(actions));
        }
        Some(Rc::new(
            actions
                .iter()
                .map(|(intent, action)| (*intent, action.switched_off()))
                .collect::<Vec<(TypeId, ErasedAction)>>(),
        ))
    }

    /// Whether the node declares what `other` declares: the same list of
    /// bindings, by identity, switched the same way.
    fn declares_as(&self, other: &Self) -> bool {
        let same_list = match (&self.actions, &other.actions) {
            (Some(own), Some(other)) => Rc::ptr_eq(own, other),
            (None, None) => true,
            _ => false,
        };
        same_list && self.operable() == other.operable()
    }

    /// Answer the presses `tap` sets, recognized as a
    /// [`GestureDetector`](crate::GestureDetector) with those slots
    /// recognizes it, and observe the raw contact ends it asks for. A control
    /// that keeps its tap across builds hands the `Rc` it holds, so a rebuild
    /// allocates nothing for it.
    #[must_use]
    pub fn tap(self, tap: impl Into<Rc<ControlTap>>) -> Self {
        let tap: Rc<ControlTap> = tap.into();
        self.press(tap)
    }

    /// [`tap`](Self::tap) from a value the control already shares: a button
    /// hands its press action, which answers the tap too, and allocates
    /// nothing for it.
    #[must_use]
    pub(super) fn press(mut self, press: Rc<dyn NodePress>) -> Self {
        self.press = Some(press);
        self
    }

    /// Host a focus node of its own, labelled `debug_label`, as a
    /// [`Focus`](crate::Focus) does.
    #[must_use]
    pub fn focusable(self, debug_label: &'static str) -> Self {
        self.focus(FocusConfig::labelled(debug_label))
    }

    /// Host `node` instead of a focus node of its own, as
    /// [`Focus::focus_node`](crate::Focus::focus_node) does: the node
    /// attaches it, and still conjoins its `can_request_focus` with the
    /// switch.
    #[must_use]
    pub fn focus_node(self, node: Rc<FocusNode>) -> Self {
        let mut config = FocusConfig::new();
        config.host_managed(node);
        self.focus(config)
    }

    /// Host a focus node configured by `config`, as [`Focus`](crate::Focus)
    /// does: the node publishes it to the subtree, and its semantics say
    /// whether it can take focus and whether it has it.
    ///
    /// Whether the node hosts a focus node is decided when it mounts. A
    /// control that stops taking focus says so in the configuration
    /// (`can_request_focus`), and keeps the node.
    #[must_use]
    pub(crate) fn focus(mut self, config: FocusConfig) -> Self {
        self.focus = Some(config);
        self
    }

    /// Draw with `painter` in the node's box, under the child or over it as `order` says, and
    /// under the focus ring, with no element or render object of its own. The control's colours,
    /// shape and states stay in the painter: the node asks it for a picture and nothing else
    /// (ADR-0593 §2).
    #[must_use]
    pub fn drawing(mut self, painter: Rc<dyn CustomPainter>, order: PaintOrder) -> Self {
        self.drawing = Some(Rc::new((painter, order)));
        self
    }

    /// Draw the focus ring over the child while the hosted focus node has
    /// visible focus, in the inherited [`DefaultFocusRingStyle`], just inside
    /// `outline`: the shape the control paints.
    #[must_use]
    pub fn focus_ring(mut self, outline: SurfaceOutline) -> Self {
        self.focus_ring = Some(RingOutline::of(outline));
        self
    }

    /// Bind each intent type of `bindings` to its action for the hosted
    /// focus node and the subtree, as an [`Actions`](crate::Actions) around
    /// a `Focus` does. The bindings replace the ones the node held.
    ///
    /// A control that keeps its [`ActionBindings`] across builds hands the
    /// same ones to each: the node then keeps the chain it layered them in,
    /// and a rebuild allocates nothing for them.
    #[must_use]
    pub fn bindings(mut self, bindings: &ActionBindings) -> Self {
        self.actions = (!bindings.0.is_empty()).then(|| Rc::clone(&bindings.0));
        self
    }

    /// Describe the node to assistive technology as `description` says, as
    /// a [`Semantics`] around the control does.
    #[must_use]
    pub fn semantics(mut self, semantics: Description) -> Self {
        self.semantics = Some(semantics);
        self
    }

    /// Write the interaction states the node owns to `controller`
    /// (ADR-0322 §3): `Hovered` while a pointer is inside it, `Pressed`
    /// from its tap's down (ADR-0595) to its up or cancellation,
    /// `Focused` while its focus node or a descendant of it holds the focus,
    /// `FocusVisible` while that focus is shown, and `Disabled` while the
    /// switch is off. No other part of the tree writes them for the control.
    /// The node clears them from a controller it stops writing to, by a
    /// swap or by unmounting.
    #[must_use]
    pub fn states(mut self, controller: WidgetStatesController) -> Self {
        self.states = Some(controller);
        self
    }

    /// Show `cursor` over the control while it can be operated, as a
    /// `MouseRegion` with that cursor around it does; a control that cannot
    /// be operated applies none. A switch that turns, or a press that comes
    /// or goes, changes the cursor the window shows at the next hit.
    #[must_use]
    pub fn cursor(mut self, cursor: ControlCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// What the mouse part asks the window to show.
    fn cursor_request(&self) -> CursorRequest {
        self.cursor.map_or(CursorRequest::Defer, |cursor| {
            cursor.request(self.operable())
        })
    }
}

/// The states a node writes to its controller.
const WRITTEN: WidgetStates = WidgetStates::HOVERED
    .union(WidgetStates::PRESSED)
    .union(WidgetStates::FOCUSED)
    .union(WidgetStates::FOCUS_VISIBLE)
    .union(WidgetStates::DISABLED);

/// The hosts of a mounted [`InteractiveNode`].
pub struct InteractiveNodeState {
    tap: TapSlot,
    recognizers: RecognizerHost,
    focus: Option<FocusHost>,
    /// The chain in force at the node. While `layered`, it is the node's
    /// own bindings (the list a view gave, kept while each later view gives
    /// the same list), hung under the chain
    /// above the node, and the node publishes it; otherwise the node binds
    /// nothing, this is the chain above it, and the node publishes none.
    /// One field for the three, since a layered link holds the other two.
    actions: Option<ActionChain>,
    layered: bool,
    /// The platform convention the node is built under, recorded with the
    /// chain on the focus node. `None` before `init_state`.
    platform: Option<TargetPlatform>,
    /// The ring style provided above the node, shared with its provider:
    /// a control holds no copy, and none at all under no provider.
    ring_style: Option<Rc<FocusRingStyle>>,
    /// Names the render object, for the focus node to measure.
    anchor: SubtreeAnchor,
    /// The controller the node writes its states to, and the switch it
    /// writes `Disabled` from.
    states: Option<WidgetStatesController>,
    enabled: bool,
    /// Whether the control can be operated: enabled and given a press. A
    /// press and a hover need it; `Disabled` reads `enabled` alone.
    operable: bool,
    /// The controller the mouse part's registered callbacks write to: the
    /// update that finds the same one registers nothing again. Set only by
    /// `update_render_object`, which takes the state shared, and only when
    /// the lane took the callbacks; it is not cleared at unmount, after
    /// which no update reads it.
    mouse_writes_to: Cell<Option<WidgetStatesController>>,
}

impl std::fmt::Debug for InteractiveNodeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InteractiveNodeState")
            .field("tap", &self.tap.is_set())
            .field("focus", &self.focus.is_some())
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl InteractiveNodeState {
    /// Bring the controller to what the node is now: all five states are
    /// the node's, so a controller that arrives holding one of them keeps
    /// only what is true of this control. `carried` is what the node's
    /// controller held before, the same one or the one this replaces: a
    /// press and a hover follow their contact and their pointer. The focus
    /// states come from the focus node, so a controller given to a control
    /// that already holds focus starts right; a control that cannot be
    /// operated (disabled, or with no press) has no
    /// contact and tracks no pointer, so nothing of it is pressed or hovers
    /// it. `Disabled` is the switch alone: a control with no press is not
    /// disabled.
    fn write_states(&self, carried: WidgetStates) {
        let Some(states) = &self.states else {
            return;
        };
        let node = self.focus_node();
        let mut values = WidgetStates::NONE;
        if !self.enabled {
            values |= WidgetStates::DISABLED;
        }
        // What `Focus::on_focus_change` reports, and so what the handler
        // writes: the focus of the node or of a descendant.
        if node.is_some_and(|node| node.has_focus()) {
            values |= WidgetStates::FOCUSED;
        }
        if node.is_some_and(|node| node.has_visible_focus()) {
            values |= WidgetStates::FOCUS_VISIBLE;
        }
        // `Pressed` follows its sources (the contact and the activation
        // holds, which the controller counts) at their edges; a write here
        // keeps it, and a control that cannot be operated is not pressed.
        if self.operable && (carried.contains(WidgetStates::PRESSED) || states.held_pressed()) {
            values |= WidgetStates::PRESSED;
        }
        if carried.contains(WidgetStates::HOVERED) && self.operable {
            values |= WidgetStates::HOVERED;
        }
        states.write(WRITTEN, values);
    }

    /// Disposes the recognizers, the tap and the focus part, then clears
    /// what the node wrote to its controller: a shared controller keeps no
    /// state of a control that is gone. Each step is contained in `failure`,
    /// so one that panics leaves the rest to run.
    fn dispose_hosts(&mut self, failure: &mut FirstPanic) {
        failure.contain(|| self.recognizers.dispose());
        // A request from assistive technology that arrives late finds no
        // callback; the outgoing closure is user code.
        failure.contain(|| self.tap.set(None, None));
        if let Some(focus) = &mut self.focus {
            failure.contain(|| focus.dispose());
        }
        if let Some(states) = self.states.take() {
            let _inside: u32 = states.take_pointers_inside();
            let _contact: bool = states.take_contact_pressed();
            failure.contain(|| states.write(WRITTEN, WidgetStates::NONE));
        }
    }

    /// The chain above the node.
    fn ambient_actions(&self) -> Option<ActionChain> {
        if self.layered {
            self.actions
                .as_ref()
                .and_then(ActionChain::enclosing)
                .cloned()
        } else {
            self.actions.clone()
        }
    }

    /// The node's own chain, which it publishes: `None` while it binds
    /// nothing.
    fn own_chain(&self) -> Option<&ActionChain> {
        self.actions.as_ref().filter(|_| self.layered)
    }

    /// Hang `own` under `ambient`, or take `ambient` as the chain in force
    /// when the node binds nothing. Returns the chain this replaces, for the
    /// caller to drop: its actions are user code.
    fn layer_actions(
        &mut self,
        ambient: Option<ActionChain>,
        own: Option<Rc<Vec<(TypeId, ErasedAction)>>>,
    ) -> Option<ActionChain> {
        self.layered = own.is_some();
        let next = match own {
            Some(own) => Some(layered_chain(ambient, own)),
            None => ambient,
        };
        std::mem::replace(&mut self.actions, next)
    }

    /// What the hosted focus node records: the chain in force at the node
    /// and the platform convention (ADR-0079).
    fn focus_record(&self) -> Option<FocusRecord> {
        Some(FocusRecord::new(self.actions.clone()?, self.platform?))
    }

    fn read_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let ambient = EnclosingActions::depend_on(ctx);
        self.platform = Some(PlatformConvention::of(ctx));
        self.ring_style = DefaultFocusRingStyle::shared(ctx);
        // The node's link is rehung under the chain now above it: in place
        // while nothing else holds it yet, as at `init_state`.
        let outgoing = match self.actions.as_mut().filter(|_| self.layered) {
            Some(own) => own.rehang(ambient),
            None => std::mem::replace(&mut self.actions, ambient),
        };
        drop(outgoing);
    }

    fn focus_node(&self) -> Option<&Rc<FocusNode>> {
        self.focus.as_ref().map(FocusHost::node)
    }

    /// The listener that drives the pointer part: the recognizers, fed
    /// contacts only, as a `GestureDetector` feeds them.
    fn listener(&self, view: &InteractiveNode) -> Listener {
        let listener = Listener::new()
            .behavior(view.behavior)
            .contact_recognizers()
            .recognizers(self.recognizers.recognizer_set(None));
        // The raw ends follow the switch with the tap: a disabled control
        // observes no contact.
        match view.live_press().and_then(|press| press.contact()) {
            Some(contact) => listener.contact_callbacks(contact),
            None => listener,
        }
    }

    /// The semantics that drive the semantics part, assembled in one order
    /// (ADR-0322 §6): the view's properties, then the activation its tap
    /// recognizer gives, then the focus state a `Focus` annotates its
    /// subtree with. A node that cannot take focus says nothing about focus,
    /// and a node with none of the three has no semantics part.
    fn semantics(&self, view: &InteractiveNode) -> Option<Semantics> {
        // The description never carries the switch itself (ADR-0322 §2).
        let mut semantics = view
            .semantics
            .as_ref()
            .map(|described| described.build().enabled(view.enabled));
        if self.tap.is_set() {
            // A detector with these slots offers the same two actions.
            let mut actions = semantics.unwrap_or_default();
            if self.tap.taps() {
                actions = actions.on_click_with(self.tap.click_arguments(), self.tap.click());
            }
            if self.tap.long_presses() {
                actions = actions.on_show_context_menu(self.tap.show_context_menu());
            }
            semantics = Some(actions);
        }
        let focus = self
            .focus
            .as_ref()
            .filter(|focus| focus.node().can_request_focus());
        if let Some(focus) = focus {
            let annotated = semantics
                .unwrap_or_default()
                .focusable(true)
                .stands_for(focus.node())
                .focused(focus.node().has_primary_focus());
            semantics = Some(match focus.assistive_focus_request() {
                Some(request) => annotated.on_focus(move |_ctx| request()),
                None => annotated,
            });
        }
        semantics
    }

    /// What the render object is configured with, over the `shown` one, whose
    /// registered targets and routes are carried over.
    fn configure(
        &self,
        view: &InteractiveNode,
        ctx: &RenderObjectContext<'_>,
        shown: Option<&RenderInteractive>,
    ) -> RenderInteractive {
        let pointer = self
            .listener(view)
            .configure(ctx, shown.map(RenderInteractive::pointer));
        let ring = view.focus_ring.as_ref().filter(|_| {
            self.focus_node()
                .is_some_and(|node| node.has_visible_focus())
        });
        let style = self.ring_style.as_deref().copied();
        let (painter, order) = view.drawing.as_deref().cloned().unzip();
        RenderInteractive::new(pointer)
            .with_semantics(self.semantics_part(
                view,
                ctx,
                shown.and_then(RenderInteractive::semantics),
            ))
            .with_mouse(self.mouse_part(view, ctx, shown.and_then(RenderInteractive::mouse)))
            .with_anchor(self.focus.is_some().then(|| self.anchor.clone()))
            .with_drawing(painter, order.unwrap_or_default())
            .with_focus_ring(
                ring.map(|outline| (style.unwrap_or(FocusRingStyle::BUILT_IN), outline.surface())),
            )
    }

    fn semantics_part(
        &self,
        view: &InteractiveNode,
        ctx: &RenderObjectContext<'_>,
        shown: Option<&RenderSemanticsAnnotations>,
    ) -> Option<RenderSemanticsAnnotations> {
        // Nothing reads a description while the window collects no semantics
        // (ADR-0322 §8): the part is not built, and neither are the handlers
        // it would offer. A window that starts collecting marks every
        // element dirty, so the part is there before the tree is assembled.
        let next = ctx
            .collects_semantics()
            .then(|| self.semantics(view))
            .flatten()
            .map(|semantics| semantics.configure(ctx, shown));
        if let (None, Some(part)) = (&next, shown) {
            crate::semantics::release_part(ctx, part);
        }
        next
    }

    fn mouse_part(
        &self,
        view: &InteractiveNode,
        ctx: &RenderObjectContext<'_>,
        shown: Option<&RenderMouseRegion>,
    ) -> Option<RenderMouseRegion> {
        // The mouse part exists for a reader of `Hovered`, while the control
        // can be operated: a disabled control, or one with no press, tracks
        // no pointer (ADR-0322 §2). It exists too for a cursor the control
        // asks for, operable or not.
        let hover = view.states.as_ref().filter(|_| view.operable());
        let cursor = view.cursor_request();
        let wants_part = hover.is_some() || cursor != CursorRequest::Defer;
        let bound = self.mouse_writes_to.take();
        let region = || {
            hover
                .map_or_else(MouseRegion::new, MouseRegion::hovering)
                .cursor_request(cursor.clone())
        };
        match shown {
            // The part's callbacks already write to this controller, through
            // the owner's writer, which an element keeps while it is mounted:
            // registering them again would only allocate. A part whose
            // callbacks the lane did not take is not recorded, so the next
            // update tries again. A mouse part's update invalidates nothing,
            // and its cursor is read at the next hit.
            Some(part)
                if hover.is_some_and(|states| {
                    bound.as_ref().is_some_and(|bound| bound.is_same(states))
                }) =>
            {
                self.mouse_writes_to.set(bound);
                Some(part.clone().with_cursor(cursor))
            }
            _ if wants_part => {
                // A part with no reader of `Hovered` (a control that cannot
                // be operated but asks for a cursor) keeps no target: the
                // tracker then counts no pointer inside it, and a reader that
                // returns under a pointer that stayed is entered at the next
                // hit, as a part created then would be.
                let kept = shown.filter(|_| hover.is_some());
                if let (Some(part), None) = (shown, kept) {
                    super::mouse_region::release_part(ctx, part);
                }
                let (part, installed) = region().part(ctx, kept);
                self.mouse_writes_to
                    .set(hover.filter(|_| installed).cloned());
                Some(part)
            }
            _ => {
                if let Some(part) = shown {
                    super::mouse_region::release_part(ctx, part);
                }
                None
            }
        }
    }
}

impl StatefulRenderView for InteractiveNode {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderInteractive>;
    type State = InteractiveNodeState;

    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        let tap = TapSlot::new(self.live_tap(), self.states.as_ref());
        InteractiveNodeState {
            recognizers: RecognizerHost::default(),
            tap,
            focus: self
                .focus_config()
                .as_ref()
                .map(|config| FocusHost::new(config, self.focus_edges(), ctx)),
            // Hung under nothing until `init_state` reads the chain above:
            // the link is rehung there in place, so mounting allocates it
            // once.
            layered: self.actions.is_some(),
            actions: self.declared_actions().map(|own| layered_chain(None, own)),
            platform: None,
            ring_style: None,
            anchor: SubtreeAnchor::new(),
            states: self.states.clone(),
            enabled: self.enabled,
            operable: self.operable(),
            mouse_writes_to: Cell::new(None),
        }
    }

    fn create_render_object(
        &self,
        state: &Self::State,
        ctx: &RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        Mounted::new(state.configure(self, ctx, None))
    }

    fn did_unmount_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) {
        let last = render_object.configuration();
        release_targets(ctx, last.pointer().targets());
        if let Some(part) = last.mouse() {
            super::mouse_region::release_part(ctx, part);
        }
        if let Some(part) = last.semantics() {
            crate::semantics::release_part(ctx, part);
        }
    }
}

impl RenderViewState<InteractiveNode> for InteractiveNodeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.read_dependencies(ctx);
        self.recognizers.init(ctx, self.tap.factory().as_slice());
        let record = self.focus_record();
        if let Some(focus) = &mut self.focus {
            let rect_anchor = self.anchor.clone();
            let id_anchor = self.anchor.clone();
            focus.init(
                ctx,
                render_box_position(move || rect_anchor.get(), ctx),
                Rc::new(move || id_anchor.get()),
                record,
            );
        }
        // A controller that arrives counts no pointer and no contact of
        // another control.
        if let Some(states) = &self.states {
            states.set_pointers_inside(0);
            let _contact: bool = states.take_contact_pressed();
        }
        self.write_states(WidgetStates::NONE);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.read_dependencies(ctx);
        let tap = &self.tap;
        self.recognizers.dependencies_changed(ctx, || {
            tap.factory()
                .into_iter()
                .collect::<SmallVec<[FactoryEntry; 1]>>()
        });
        let record = self.focus_record();
        if let Some(focus) = &mut self.focus {
            focus.dependencies_changed(ctx, record);
        }
    }

    /// The recognizers follow the new view first; a callback of a retired
    /// one that panics does not leave the focus node on the old
    /// configuration.
    fn did_update_view(&mut self, old: &InteractiveNode, new: &InteractiveNode) {
        let mut failure = FirstPanic::new();
        failure.contain(|| {
            // Keep `self.tap` pointing at the outgoing controller while
            // retiring recognizers so any `on_tap_cancel` clears its
            // `contact_pressed` flag before state migrates to `new.states`.
            self.tap.set(new.live_tap(), self.states.as_ref());
            self.recognizers.update(self.tap.factory().as_slice());
        });
        // A view that declares what the old one did keeps the chain the
        // node layered; the dependencies hang it under a new enclosing one.
        if !new.declares_as(old) {
            // The replaced bindings drop here; an action is user code.
            let ambient = self.ambient_actions();
            failure.contain(|| drop(self.layer_actions(ambient, new.declared_actions())));
        }
        let record = self.focus_record();
        if let (Some(focus), Some(config)) = (&mut self.focus, &new.focus_config()) {
            failure.contain(|| {
                focus.update(config, new.focus_edges());
                focus.record(record);
            });
        }
        // A controller the node stops writing to keeps none of its states;
        // a controller's listener is user code.
        let carried = self
            .states
            .as_ref()
            .map_or(WidgetStates::NONE, WidgetStatesController::value);
        // The count of pointers inside follows the hover to the controller
        // given, and starts over when the mouse part goes: its exits are
        // not waited for.
        let inside = self
            .states
            .as_ref()
            .map_or(0, WidgetStatesController::take_pointers_inside);
        // So does a contact that is down, which its up ends on the new one.
        let contact = self
            .states
            .as_ref()
            .is_some_and(WidgetStatesController::take_contact_pressed);
        let replaced = self.states.take().filter(|old| {
            !new.states
                .as_ref()
                .is_some_and(|states| states.is_same(old))
        });
        if let Some(replaced) = replaced {
            failure.contain(|| replaced.write(WRITTEN, WidgetStates::NONE));
        }
        if let Some(states) = &new.states {
            states.set_pointers_inside(if new.operable() { inside } else { 0 });
            if contact && new.operable() {
                failure.contain(|| states.set_contact_pressed(true));
            }
        }
        self.states.clone_from(&new.states);
        self.tap.set(new.live_tap(), self.states.as_ref());
        self.enabled = new.enabled;
        self.operable = new.operable();
        failure.contain(|| self.write_states(carried));
        failure.resume();
    }

    fn update_render_object(
        &self,
        view: &InteractiveNode,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Mounted<RenderInteractive>,
    ) -> RenderUpdateImpact {
        let mut next = self.configure(view, ctx, Some(render_object.configuration()));
        render_object.update(&mut next)
    }

    fn lend_update(
        &self,
        view: &InteractiveNode,
        apply: &mut dyn FnMut(&mut RenderUpdate<'_, Mounted<RenderInteractive>>),
    ) {
        // Outlives `apply`, with what the update replaced in it.
        let mut next = None;
        apply(&mut |ctx, render_object| {
            let next = next.insert(self.configure(view, ctx, Some(render_object.configuration())));
            render_object.update(next)
        });
    }

    fn provide(
        &self,
        _view: &InteractiveNode,
        _ctx: &dyn BuildContext,
        values: &mut ProvidedSlot<'_>,
    ) {
        if let Some(focus) = &self.focus {
            focus.provide(values);
        }
        if let Some(chain) = self.own_chain() {
            values.value(EnclosingActions::new(chain.clone()));
        }
    }

    fn child(
        &self,
        view: &InteractiveNode,
        _ctx: &dyn BuildContext,
    ) -> impl Into<flui_view::Child> {
        view.child.clone()
    }

    /// A recognizer's cancellation runs its callbacks. One that panics does
    /// not keep the focus node attached: both hosts are disposed, and the
    /// first failure is raised after the second.
    ///
    /// The whole teardown runs inside the controller's
    /// [`while_disposing`](WidgetStatesController::while_disposing): a
    /// cancelled contact clearing `Pressed`, the focus node's blur clearing
    /// `Focused` and the last clear below all reach its listeners as this
    /// control's teardown, never as an interaction.
    fn dispose(&mut self) {
        let mut failure = FirstPanic::new();
        match self.states.clone() {
            Some(states) => states.while_disposing(|| self.dispose_hosts(&mut failure)),
            None => self.dispose_hosts(&mut failure),
        }
        failure.resume();
    }
}

impl_stateful_render_view!(InteractiveNode);

/// The node's switch is reachable from a mounted tree through `RawButton`,
/// whose disabled form has no press callback to begin with, and through
/// Material's `InkWell`, whose crate-private `enabled` keeps a handler on a
/// disabled `ListTile`.
/// The pointer and action rows of the switch, for a control that keeps its
/// callback while disabled, are checked here on the view.
#[cfg(test)]
mod switch_tests {
    use std::any::TypeId;
    use std::rc::Rc;

    use flui_view::EventContext;

    use super::InteractiveNode;
    use crate::{Action, ActionOutcome, ActivateIntent, SizedBox};

    struct Willing;

    impl Action<ActivateIntent> for Willing {
        fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
            ActionOutcome::Performed
        }
    }

    fn node(enabled: bool) -> InteractiveNode {
        InteractiveNode::new(SizedBox::new(10.0, 10.0))
            .tap(super::ControlTap::new().on_tap(|_ctx| {}))
            .bindings(&super::ActionBindings::new([
                super::ActionBinding::shared::<ActivateIntent, Willing>(&Rc::new(Willing)),
            ]))
            .enabled(enabled)
    }

    #[test]
    fn a_disabled_node_answers_no_tap_though_it_holds_the_callback() {
        assert!(node(true).live_tap().is_some());
        assert!(node(false).live_tap().is_none());
    }

    #[test]
    fn a_disabled_node_declares_its_bindings_switched_off() {
        for (enabled, runs) in [(true, true), (false, false)] {
            let declared = node(enabled)
                .declared_actions()
                .expect("a node with a binding declares it");
            let [(intent, action)] = declared.as_slice() else {
                panic!("one binding stays declared, enabled or not");
            };
            assert_eq!(*intent, TypeId::of::<ActivateIntent>());
            assert_eq!(action.is_enabled(&ActivateIntent), runs);
        }
    }

    /// An enabled node given no press cannot be operated: its bindings stay
    /// declared and switched off, as a disabled node's, and it takes no
    /// focus.
    ///
    /// Red-check: gate the bindings on the switch alone, and the enabled
    /// node without a press declares them live.
    /// ```diff
    /// src/interaction/node.rs
    /// -        if self.operable() {
    /// +        if self.enabled {
    /// ```
    #[test]
    fn an_enabled_node_without_a_press_binds_nothing_live() {
        let pressless = InteractiveNode::new(SizedBox::new(10.0, 10.0))
            .bindings(&super::ActionBindings::new([
                super::ActionBinding::shared::<ActivateIntent, Willing>(&Rc::new(Willing)),
            ]))
            .focusable("pressless")
            .enabled(true);
        let declared = pressless
            .declared_actions()
            .expect("a node with a binding declares it");
        let [(_, action)] = declared.as_slice() else {
            panic!("one binding stays declared");
        };
        assert!(!action.is_enabled(&ActivateIntent));
        let focus = pressless.focus_config().expect("a focusable node");
        assert_eq!(focus.can_request_focus, Some(false));
    }
}

/// The web half of the catalogs' cursors, which a test on a native host
/// cannot mount.
#[cfg(test)]
mod cursor_tests {
    use flui_interaction::events::{Cursor, CursorIcon};
    use flui_interaction::pointer::CursorRequest;

    use super::ControlCursor;

    #[test]
    fn the_catalog_cursors_show_the_hand_only_on_the_web_and_only_when_operable() {
        let shown = |icon| CursorRequest::Show(Cursor::Icon(icon));
        let rows = [
            (
                "adaptive, web",
                ControlCursor::adaptive_clickable(true),
                shown(CursorIcon::Pointer),
            ),
            (
                "adaptive, native",
                ControlCursor::adaptive_clickable(false),
                shown(CursorIcon::Default),
            ),
            (
                "on the web, web",
                ControlCursor::clickable_on_the_web(true),
                shown(CursorIcon::Pointer),
            ),
            (
                "on the web, native",
                ControlCursor::clickable_on_the_web(false),
                CursorRequest::Defer,
            ),
        ];
        for (case, cursor, operable) in rows {
            assert_eq!(cursor.request(true), operable, "{case}: operable");
            assert_eq!(
                cursor.request(false),
                CursorRequest::Defer,
                "{case}: inoperable"
            );
        }
    }
}

#[cfg(test)]
mod control_tap_tests {
    use super::ControlTap;

    /// A tap's debug form names each press it has a slot for, so a node printed in a failing
    /// test shows which recognizers it mounts.
    #[test]
    fn a_tap_prints_the_presses_it_has() {
        let printed = |tap: ControlTap| format!("{tap:?}");
        let none = printed(ControlTap::new());
        assert!(none.starts_with("ControlTap {"), "{none}");
        assert!(none.contains("double_tap: false"), "{none}");
        assert!(none.contains("secondary_tap: false"), "{none}");
        let double = printed(ControlTap::new().on_double_tap(|_| {}));
        assert!(double.contains("double_tap: true"), "{double}");
        assert!(double.contains("secondary_tap: false"), "{double}");
        let secondary = printed(ControlTap::new().on_secondary_tap(|_| {}));
        assert!(secondary.contains("secondary_tap: true"), "{secondary}");
        assert!(secondary.contains("double_tap: false"), "{secondary}");
    }
}
