//! [`Intent`], [`Action`], [`CallbackAction`] and the [`Actions`] widget — the
//! typed command layer `Shortcuts` dispatches into.
//!
//! ADR-0023.
//!
//! # Resolution (ADR-0023)
//!
//! Resolution **stops at the first scope that declares the intent's type at
//! all**, enabled or not. A disabled mapping does **not** fall through to an
//! enclosing scope's mapping for the same type. Actions are keyed by
//! [`TypeId`] and **chained at provide time**: each `Actions` widget publishes
//! a link that shares its bindings and names the chain above it, and a lookup
//! walks the links outward from the nearest provider.
//!
//! The erasure (`TypeId` key + `dyn Any` downcast inside the typed wrapper)
//! is the same shape as the one sanctioned `Navigator` pop-result boundary
//! (ADR-0019): the downcast can only be reached through the matching
//! `TypeId`, so it cannot fail.
//!
//! # Deferred, and named
//!
//! An `ActionDispatcher` as a replaceable object, an
//! `Actions` handler hook and a do-nothing action (write `CallbackAction::new(|_ctx, _| ())`
//! until the propagation-control use case arrives). A `Shortcuts` resolves
//! from the primary focus's position, the chain each `Focus` records on its
//! node (ADR-0079).

use std::any::{Any, TypeId};
use std::rc::Rc;

use flui_foundation::{ChangeNotifier, CreationSite};
use flui_interaction::focus::{
    FocusManager, FocusNode, FocusNodeRegistration, KeyEventResult, NodeContext,
};
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::NamedKey;
use flui_view::element::ElementKind;

use flui_view::prelude::*;
use flui_view::{EventContext, EventOutcome, ProvidedSlot, ProvidedValue};

/// `#[derive(Intent)]`: `impl Intent`, with the fields marked `#[argument]` open to a caller (ADR-0526 §1).
pub use flui_macros::Intent;
pub use flui_semantics::ActionOutcome;
use flui_semantics::arguments::{ArgumentForm, ArgumentValues, WrongArguments};
use flui_view::handler::Handler;

use super::page_actions::MarkedContent;

/// Something the user wants to happen, with the operation's parameters as its fields; an [`Action`] bound
/// to its type performs it.
///
/// ```rust
/// # use flui_widgets::Intent;
/// struct SaveIntent;
/// impl Intent for SaveIntent {}
/// ```
///
/// A behavioural widget's gesture performs an `Intent`, never a bare
/// callback, so its keyboard, assistive-technology and single-pointer paths
/// can perform the same one ([`GestureCommand`](crate::GestureCommand),
/// ADR-0216): passing a closure where an intent is expected is a compile
/// error that says so.
///
/// An agent performs it too, and may give some of its fields other values: those its author opens with
/// `#[argument]` in `#[derive(Intent)]`, within the bounds written there (ADR-0526).
///
/// ```rust
/// # use flui_widgets::Intent;
/// # #[derive(Clone)] struct Product;
/// #[derive(Clone, Intent)]
/// struct AddToBasket {
///     product: Product,
///     in_stock: u32,
///     /// How many of them.
///     #[argument(least = 1, most = self.in_stock)]
///     count: u32,
/// }
/// # let apples = AddToBasket { product: Product, in_stock: 12, count: 1 };
/// let arguments = apples.arguments().expect("one of twelve");
/// assert_eq!(arguments[0].name, "count");
/// assert_eq!(arguments[0].kind.to_string(), "1..=12");
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an `Intent`",
    label = "a gesture performs an `Intent`, not a callback",
    note = "declare the operation as a type (`struct Archive; impl Intent for Archive {{}}`) and bind what it does with `Actions`, so its key, assistive-technology and pointer paths perform the same intent"
)]
pub trait Intent: Any {
    /// The fields a call may set, each with what it takes and the value it holds. An intent opens none
    /// unless its `#[derive(Intent)]` marks some `#[argument]`.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] where a field holds a value that is out of its own bounds: the operation is then
    /// offered to nobody, as one whose action is disabled is not.
    fn arguments(&self) -> Result<Vec<ArgumentForm>, WrongArguments> {
        Ok(Vec::new())
    }

    /// The intent with the fields of `given` set to its values, or `None` where it gives none and the
    /// caller performs this one.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] naming every value the intent does not take.
    fn with_arguments(
        &self,
        given: &ArgumentValues,
    ) -> Result<Option<Rc<dyn Intent>>, WrongArguments> {
        given.none_is_known()
    }
}

/// Performs the operation an intent of type `T` describes.
pub trait Action<T: Intent> {
    /// Whether this action can run for `intent` right now. A
    /// disabled action stops resolution **at this scope** — it does not fall
    /// through to an enclosing [`Actions`] scope's mapping for the same
    /// intent type: the
    /// search stops the moment a scope declares the type, enabled or not.
    fn is_enabled(&self, intent: &T) -> bool {
        let _ = intent;
        true
    }

    /// Notifies after [`is_enabled`](Self::is_enabled) may have started
    /// answering differently, with no rebuild in between: an action whose
    /// enablement follows state outside the widget tree (a page view's
    /// position) returns the notifier that state changes through.
    ///
    /// What listens is a control that performs an intent (a button's `performs`),
    /// which is built again as enabled or disabled, and the semantics layer: it
    /// offers a gesture's custom accessibility action only while its action is
    /// enabled, and describes the node again on this signal, so the action appears
    /// or goes without the view rebuilding.
    ///
    /// `None`, the default, means enablement never changes after the action is
    /// bound: it is a fact about the action, not a forgotten override. It is
    /// read once, when the action is bound with [`Actions::action`].
    fn enablement_changes(&self) -> Option<ChangeNotifier> {
        None
    }

    /// Perform the operation inside the dispatch that resolved it:
    /// `ctx` is the key event's [`EventContext`], so an action writes signals the
    /// same way every other event callback does (ADR-0086). The
    /// [`ActionOutcome`] reaches the key path through
    /// [`to_key_event_result`](Self::to_key_event_result).
    fn invoke(&self, ctx: &mut EventContext<'_>, intent: &T) -> ActionOutcome;

    /// What a key event that invoked this action reports.
    ///
    /// **The only method that answers this**, and it reads the outcome, so it
    /// cannot contradict what `invoke` actually did. (Two methods that had to
    /// agree would disagree the moment an action's key result depends on its
    /// work, as the focus-traversal actions' does.)
    ///
    /// The default consumes the key when the action did what was asked. When it did not, no handler
    /// further out in this view hears the key either, since the binding that resolved it is the
    /// nearest, and the platform gets it unconsumed for its own default ([`KeyEventResult::SkipRemainingHandlers`]).
    fn to_key_event_result(&self, intent: &T, outcome: ActionOutcome) -> KeyEventResult {
        let _ = intent;
        match outcome {
            ActionOutcome::Performed => KeyEventResult::Handled,
            ActionOutcome::NotPerformed => KeyEventResult::SkipRemainingHandlers,
        }
    }
}

/// An [`Action`] from a closure.
///
/// The closure receives the key event's [`EventContext`] and the intent, and may
/// return `()`, a `Result` whose refusal is reported at the dispatch
/// boundary (ADR-0086), or the [`ActionOutcome`]: a closure that did not do it
/// says so, and whoever asked is told:
///
/// ```rust
/// # use flui_view::{Signal, SignalWriteExt};
/// # use flui_widgets::{CallbackAction, Intent};
/// struct SaveIntent;
/// impl Intent for SaveIntent {}
///
/// fn save_action(saves: Signal<u32>) -> CallbackAction<SaveIntent> {
///     CallbackAction::new(move |ctx, _: &SaveIntent| saves.update(ctx, |n| *n += 1))
/// }
/// ```
pub struct CallbackAction<T: Intent> {
    on_invoke: OnInvoke<T>,
}

/// What a [`CallbackAction`] keeps of its closure.
type OnInvoke<T> = Rc<dyn Fn(&mut EventContext<'_>, &T) -> ActionOutcome>;

impl<T: Intent> CallbackAction<T> {
    /// An always-enabled action calling `on_invoke`, which consumes its key unless `on_invoke`
    /// answers [`ActionOutcome::NotPerformed`].
    #[track_caller]
    pub fn new<F, R>(on_invoke: F) -> Self
    where
        F: for<'a> Fn(&mut EventContext<'_>, &'a T) -> R + 'static,
        R: EventOutcome,
    {
        let on_invoke = Handler::new(on_invoke);
        Self {
            on_invoke: Rc::new(move |ctx: &mut EventContext<'_>, intent: &T| {
                on_invoke.enter(ctx)(ctx, intent).report()
            }),
        }
    }
}

impl<T: Intent> std::fmt::Debug for CallbackAction<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackAction")
            .field("intent", &std::any::type_name::<T>())
            .finish_non_exhaustive()
    }
}

impl<T: Intent> Action<T> for CallbackAction<T> {
    fn invoke(&self, ctx: &mut EventContext<'_>, intent: &T) -> ActionOutcome {
        (self.on_invoke)(ctx, intent)
    }
}

// ============================================================================
// Erasure
// ============================================================================

/// How one action type answers one intent type, with both erased: the
/// functions an [`ErasedAction`] reaches its action through. One table
/// exists per pair of types, so binding an action allocates nothing beyond
/// the action itself, and one action bound to several intent types is held
/// once.
struct BindingTable {
    is_enabled: fn(&dyn Any, &dyn Any) -> bool,
    invoke: fn(&dyn Any, &mut EventContext<'_>, &dyn Any) -> ActionOutcome,
    to_key_event_result: fn(&dyn Any, &dyn Any, ActionOutcome) -> KeyEventResult,
    /// The same binding as a disabled control declares it: never enabled.
    /// `None` on a table that is that already.
    switched_off: Option<&'static BindingTable>,
}

/// Names the [`BindingTable`] of action type `A` for intent type `T`.
struct Binding<T, A>(std::marker::PhantomData<fn(&T, &A)>);

impl<T: Intent, A: Action<T> + 'static> Binding<T, A> {
    const TABLE: BindingTable = Self::table(
        |action, intent| bound::<A>(action).is_enabled(typed::<T>(intent)),
        Some(&Self::SWITCHED_OFF),
    );

    const SWITCHED_OFF: BindingTable = Self::table(|_action, _intent| false, None);

    const fn table(
        is_enabled: fn(&dyn Any, &dyn Any) -> bool,
        switched_off: Option<&'static BindingTable>,
    ) -> BindingTable {
        BindingTable {
            is_enabled,
            invoke: |action, ctx, intent| bound::<A>(action).invoke(ctx, typed::<T>(intent)),
            to_key_event_result: |action, intent, outcome| {
                bound::<A>(action).to_key_event_result(typed::<T>(intent), outcome)
            },
            switched_off,
        }
    }
}

/// One `Action<T>` behind `dyn Any` intents, so a heterogeneous map can hold
/// it. Reached only through the matching `TypeId`, so the inner downcast
/// cannot fail.
#[derive(Clone)]
pub(crate) struct ErasedAction {
    action: Rc<dyn Any>,
    table: &'static BindingTable,
    enablement_changes: Option<ChangeNotifier>,
}

/// The typed view of an erased intent. Reached only through the matching
/// `TypeId`, so the downcast cannot fail.
fn typed<T: Intent>(intent: &dyn Any) -> &T {
    let typed = intent.downcast_ref::<T>(); // ADR-0023 — keyed by this intent's TypeId, so only a `T` arrives; same shape as the sanctioned Navigator pop-result boundary.
    typed.expect(
        "BUG: an ErasedAction received an intent of a foreign type; \
         the Actions map must be keyed by the intent's TypeId",
    )
}

/// The typed view of an erased action. A table is paired only with the
/// action type it was made for, so the downcast cannot fail.
fn bound<A: 'static>(action: &dyn Any) -> &A {
    action
        .downcast_ref::<A>()
        .expect("BUG: a binding table was paired with an action of another type")
}

impl ErasedAction {
    fn new<T: Intent, A: Action<T> + 'static>(action: A) -> Self {
        Self::shared::<T, A>(Rc::new(action))
    }

    /// `action` bound to `T` without a copy of its own: the bindings of one
    /// action to several intent types share it.
    fn shared<T: Intent, A: Action<T> + 'static>(action: Rc<A>) -> Self {
        let enablement_changes = action.enablement_changes();
        Self {
            action,
            table: &Binding::<T, A>::TABLE,
            enablement_changes,
        }
    }

    /// This binding as a disabled control declares it: still bound, so the
    /// intent stops here, and never enabled.
    pub(crate) fn switched_off(&self) -> Self {
        Self {
            table: self.table.switched_off.unwrap_or(self.table),
            ..self.clone()
        }
    }

    pub(crate) fn is_enabled(&self, intent: &dyn Any) -> bool {
        (self.table.is_enabled)(&*self.action, intent)
    }

    /// The signal [`Action::enablement_changes`] gave when this was bound.
    pub(crate) fn enablement_changes(&self) -> Option<&ChangeNotifier> {
        self.enablement_changes.as_ref()
    }

    /// Invoke outside a key dispatch: a gesture, a control's press, an
    /// assistive-technology action.
    pub(crate) fn invoke(&self, ctx: &mut EventContext<'_>, intent: &dyn Any) -> ActionOutcome {
        (self.table.invoke)(&*self.action, ctx, intent)
    }

    /// Whether this is the binding `other` is, not merely one like it.
    pub(crate) fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.action, &other.action)
    }

    /// Invoke inside the key event's dispatch, then report what the key
    /// dispatch should do — **one** call, so the key result cannot disagree
    /// with what actually ran.
    pub(crate) fn invoke_for_key(
        &self,
        ctx: &mut EventContext<'_>,
        intent: &dyn Any,
    ) -> KeyEventResult {
        let outcome = (self.table.invoke)(&*self.action, ctx, intent);
        (self.table.to_key_event_result)(&*self.action, intent, outcome)
    }
}

/// The bindings of one scope, in the order they were made.
pub(crate) type Bindings = Rc<Vec<(TypeId, ErasedAction)>>;

/// The bindings in force at one position of the tree: the nearest scope's
/// own, then each enclosing scope's.
///
/// A scope adds one link that shares its binding list and names the chain
/// above it, so layering copies nothing however many bindings the enclosing
/// scopes hold. A lookup walks the links outward and stops at the first that
/// declares the type: a nearer scope's mapping entirely replaces an
/// enclosing scope's mapping for the same type; there is no fallback list to
/// search past it.
#[derive(Clone)]
pub(crate) struct ActionChain(Rc<ChainLink>);

struct ChainLink {
    own: Bindings,
    enclosing: Option<ActionChain>,
}

impl ActionChain {
    /// The action the nearest declaring scope binds to `intent_type`,
    /// enabled or not. A scope that binds the type twice answers with the
    /// later binding.
    pub(crate) fn get(&self, intent_type: TypeId) -> Option<&ErasedAction> {
        let mut link: &ChainLink = &self.0;
        loop {
            let bound = link
                .own
                .iter()
                .rev()
                .find_map(|(bound, action)| (*bound == intent_type).then_some(action));
            if bound.is_some() {
                return bound;
            }
            link = &link.enclosing.as_ref()?.0;
        }
    }

    /// How many scopes of the chain are nearer than the nearest one of
    /// `outer`; `None` where that one is not of this chain.
    pub(crate) fn scopes_to(&self, outer: &Self) -> Option<usize> {
        let links = std::iter::successors(Some(self), |link| link.enclosing());
        links
            .into_iter()
            .position(|link| Rc::ptr_eq(&link.0.own, &outer.0.own))
    }

    /// Whether the nearest scope of the chain itself declares `intent_type`.
    pub(crate) fn binds_nearest(&self, intent_type: TypeId) -> bool {
        self.0.own.iter().any(|(bound, _)| *bound == intent_type)
    }

    /// Whether any scope of the chain declares `intent_type`.
    pub(crate) fn declares(&self, intent_type: TypeId) -> bool {
        self.get(intent_type).is_some()
    }

    /// Whether every scope of `self` and `other` has the same bindings: the same list, not merely
    /// an equal one. A scope built again with the list it had is the same.
    pub(crate) fn is(&self, other: &Self) -> bool {
        let (mut a, mut b) = (&self.0, &other.0);
        loop {
            if Rc::ptr_eq(a, b) {
                return true;
            }
            if !Rc::ptr_eq(&a.own, &b.own) {
                return false;
            }
            match (&a.enclosing, &b.enclosing) {
                (Some(outer_a), Some(outer_b)) => (a, b) = (&outer_a.0, &outer_b.0),
                (None, None) => return true,
                _ => return false,
            }
        }
    }

    /// The chain above the nearest scope.
    pub(crate) fn enclosing(&self) -> Option<&Self> {
        self.0.enclosing.as_ref()
    }

    /// Hang the nearest scope's bindings under `enclosing`. A link nobody
    /// else holds yet is rewritten in place; one already shared is
    /// replaced, so a holder of it keeps the chain it was given. Returns
    /// what the link was hung under before, for the caller to drop.
    pub(crate) fn rehang(&mut self, enclosing: Option<Self>) -> Option<Self> {
        if let Some(link) = Rc::get_mut(&mut self.0) {
            std::mem::replace(&mut link.enclosing, enclosing)
        } else {
            let own = Rc::clone(&self.0.own);
            Some(std::mem::replace(self, layered_chain(enclosing, own)))
        }
    }
}

impl std::fmt::Debug for ActionChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut links = f.debug_list();
        let mut link: Option<&ChainLink> = Some(&self.0);
        while let Some(current) = link {
            links.entry(&current.own.len());
            link = current.enclosing.as_ref().map(|chain| &*chain.0);
        }
        links.finish()
    }
}

/// The action bound to `intent`'s type, if its nearest declaring scope's
/// mapping is enabled. The walk **stops** the moment a scope declares the
/// type, whether or not that mapping is enabled. A
/// disabled nearest mapping therefore returns `None` here rather than
/// falling through to an enclosing scope's mapping for the same type.
pub(crate) fn resolve<'c>(chain: &'c ActionChain, intent: &dyn Any) -> Option<&'c ErasedAction> {
    let action = chain.get(intent.type_id())?;
    action.is_enabled(intent).then_some(action)
}

// ============================================================================
// The widget
// ============================================================================

/// Binds intent types to [`Action`]s for a subtree.
///
/// Resolution stops at the **nearest** scope that declares a mapping for the
/// intent's type — enabled or not: a disabled
/// nearer mapping is not skipped in favor of an enclosing scope's mapping for
/// the same type. A [`Shortcuts`](crate::Shortcuts) dispatches into it from
/// the keyboard, handing the action the key event's [`EventContext`]. There is no
/// invoke-from-build entry point: the only place it could be called from is
/// `build`, which has no event context (ADR-0086).
#[derive(Clone)]
pub struct Actions {
    /// Shared, so a clone of the view and the chain link it publishes copy
    /// no list.
    own: Bindings,
    child: BoxedView,
    of_page: bool,
    site: CreationSite,
}

impl Actions {
    /// An action scope around `child` with no bindings yet.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            own: Rc::default(),
            child: BoxedView::new(child.into_view()),
            of_page: false,
            site: CreationSite::here(),
        }
    }

    /// An action scope around `child` with `bindings`, which a scope built again shares with the
    /// one before, so nobody below takes it for another.
    #[track_caller]
    pub(crate) fn sharing(bindings: Bindings, child: BoxedView) -> Self {
        Self {
            own: bindings,
            of_page: false,
            child,
            site: CreationSite::here(),
        }
    }

    /// Bind intent type `T` to `action`. A binding nearer the invoker
    /// entirely shadows an enclosing one for the same type — even when
    /// `action` turns out disabled, since resolution stops at the
    /// nearest declaring scope regardless of its enabled state.
    #[must_use]
    pub fn action<T: Intent>(mut self, action: impl Action<T> + 'static) -> Self {
        Rc::make_mut(&mut self.own).push(erased_action(action));
        self
    }

    /// Say that these actions are the page's: a [`MenuBar`](crate::MenuBar)
    /// performs their intents with them, by an entry and by its key, also
    /// where no widget below them has the focus, as in a window nobody has
    /// clicked into. They count while their page is the one the user sees: not
    /// under a dialog, and not in a tab of a [`Router`](crate::Router) that is
    /// not shown. A page a [`PageView`](crate::PageView) has scrolled away
    /// counts as shown. An action around the focused widget still comes first.
    ///
    /// Of two such scopes that bind one intent on one page the one that had
    /// the focus last counts, and neither before either had it. Scopes are
    /// marked or not for good: a scope that changes builds its child anew.
    ///
    /// ```
    /// use flui_widgets::prelude::*;
    /// use flui_widgets::{Actions, CallbackAction, Intent, Text};
    ///
    /// #[derive(Debug)]
    /// struct Save;
    /// impl Intent for Save {}
    ///
    /// let editor = Actions::new(Text::new("Chapter one"))
    ///     .action(CallbackAction::new(|_ctx, _: &Save| {}))
    ///     .of_page();
    /// # let _ = editor;
    /// ```
    #[must_use]
    pub fn of_page(mut self) -> Self {
        self.of_page = true;
        self
    }
}

impl std::fmt::Debug for Actions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Actions")
            .field("bindings", &self.own.len())
            .finish_non_exhaustive()
    }
}

impl View for Actions {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatelessView for Actions {
    /// Layer this widget's bindings over the enclosing chain: a lookup stops
    /// at the nearest scope that declares the type at all, so a type this
    /// widget declares is answered here and any other by the chain above.
    /// If `own` binds the same type twice, the later call wins, same as a
    /// duplicate key in a map literal.
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.of_page {
            MarkedContent::new(self.child.clone()).boxed()
        } else {
            self.child.clone()
        }
    }

    fn provide(&self, ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        // A dependency: scopes above may be built again alone, with other bindings.
        values.value(EnclosingActions(layered_chain(
            EnclosingActions::depend_on(ctx),
            Rc::clone(&self.own),
        )));
    }
}

/// `own` layered over `enclosing`: each of `own`'s types replaces the
/// enclosing entry for that type, and every other type keeps it. Later
/// entries in `own` win over earlier ones for the same type.
pub(crate) fn layered_chain(enclosing: Option<ActionChain>, own: Bindings) -> ActionChain {
    ActionChain(Rc::new(ChainLink { own, enclosing }))
}

/// `action` as one entry of a chain, keyed by `T`.
pub(crate) fn erased_action<T: Intent>(action: impl Action<T> + 'static) -> (TypeId, ErasedAction) {
    (TypeId::of::<T>(), ErasedAction::new(action))
}

/// `action` as one entry of a chain, keyed by `T`, sharing the action with
/// the entries that bind it to other intent types.
pub(crate) fn shared_action<T: Intent, A: Action<T> + 'static>(
    action: &Rc<A>,
) -> (TypeId, ErasedAction) {
    (
        TypeId::of::<T>(),
        ErasedAction::shared::<T, A>(Rc::clone(action)),
    )
}

/// What a focused widget records on its node for the `Shortcuts` above it:
/// the action chain at its position, where an intent is resolved, and the
/// platform convention it was built under, which picks the chords of the
/// platform-dependent bindings.
#[derive(Clone)]
pub(crate) struct FocusRecord {
    chain: ActionChain,
    platform: TargetPlatform,
}

impl FocusRecord {
    /// The record of a widget built under `platform` with `chain` above it.
    pub(crate) fn new(chain: ActionChain, platform: TargetPlatform) -> Self {
        Self { chain, platform }
    }

    /// The record of a widget at `ctx` with `chain` above it.
    pub(crate) fn at(ctx: &dyn BuildContext, chain: ActionChain) -> Self {
        Self::new(chain, flui_view::environment::PlatformConvention::of(ctx))
    }

    /// The platform convention the recording widget was built under.
    pub(crate) fn platform(&self) -> TargetPlatform {
        self.platform
    }

    /// Whether `self` and `other` record the same chain and convention, so
    /// recording one over the other changes nothing.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.chain.is(&other.chain) && self.platform == other.platform
    }

    /// Record `self` on `node`, until the returned registration drops.
    pub(crate) fn register_on(&self, node: &Rc<FocusNode>) -> FocusNodeRegistration {
        node.register_context(Rc::new(self.clone()) as NodeContext)
    }
}

/// The record a focused widget left on `node`. `None` for a node no `Focus`
/// or text field hosts, or one with no `Actions` above it. A text field
/// leaves the record itself; a focus host leaves its shared state, which
/// holds it.
fn record_at(node: &FocusNode) -> Option<FocusRecord> {
    let context = node.context()?;
    match context.downcast_ref::<FocusRecord>() {
        Some(record) => Some(record.clone()),
        None => super::focus_host::hosted_record(&context),
    }
}

/// The chain recorded on `node`: the bindings visible at the focused widget's
/// position, which is where a shortcut's intent is resolved.
pub(crate) fn chain_at(node: &FocusNode) -> Option<ActionChain> {
    record_at(node).map(|record| record.chain)
}

/// The platform convention the widget that recorded on `node` was built
/// under.
pub(crate) fn platform_at(node: &FocusNode) -> Option<TargetPlatform> {
    record_at(node).map(|record| record.platform)
}

/// The nearest provider's chain, if any. Resolved at call time, so late reads
/// (a key handler built earlier) still see the tree's current bindings only if
/// they re-read — which is why `Focus` records the chain with a dependency and
/// `Shortcuts` reads the primary focus's record at key time (ADR-0079).
pub(crate) fn ambient_action_chain(ctx: &dyn BuildContext) -> Option<ActionChain> {
    ctx.get::<EnclosingActions, _>(|enclosing| enclosing.0.clone())
}

/// The layered [`ActionChain`] as an element publishes it to its subtree
/// (ADR-0322 §5). Private: `Actions` is the public surface.
#[derive(Clone)]
pub(crate) struct EnclosingActions(ActionChain);

impl EnclosingActions {
    /// `chain`, to publish from an element that layers its own bindings.
    pub(crate) fn new(chain: ActionChain) -> Self {
        Self(chain)
    }

    /// The chain in force at `ctx`, registering a dependency: the reader
    /// rebuilds when an enclosing scope layers another chain.
    pub(crate) fn depend_on(ctx: &dyn BuildContext) -> Option<ActionChain> {
        ctx.depend_on::<Self, _>(|enclosing| enclosing.0.clone())
    }
}

impl std::fmt::Debug for EnclosingActions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnclosingActions")
            .field("chain", &self.0)
            .finish()
    }
}

impl ProvidedValue for EnclosingActions {
    /// An `Actions` built again with other bindings is another chain, so dependents (a
    /// `Shortcuts` that captured the chain into its key handler) re-capture.
    fn update_should_notify(&self, old: &Self) -> bool {
        !self.0.is(&old.0)
    }
}

/// Publishes `chain` to `child`: a widget that keeps its own layered chain
/// (a selection area, whose menu items perform through it) provides it as an
/// `Actions` would.
#[derive(Clone)]
pub(crate) struct ActionScope {
    chain: ActionChain,
    child: BoxedView,
}

impl ActionScope {
    pub(crate) fn new(chain: ActionChain, child: impl IntoView) -> Self {
        Self {
            chain,
            child: BoxedView::new(child.into_view()),
        }
    }
}

impl std::fmt::Debug for ActionScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionScope")
            .field("chain", &self.chain)
            .finish_non_exhaustive()
    }
}

impl View for ActionScope {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

impl StatelessView for ActionScope {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    fn provide(&self, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        values.value(EnclosingActions(self.chain.clone()));
    }
}
// ============================================================================
// Activation intents (ADR-0079)
// ============================================================================

/// "Activate the focused control" — what the default bindings send for Enter
/// and Select on key-down and for Space on its release. A control answers it with an
/// [`Actions`] binding around its `Focus`; nothing answers it at the root, so
/// an unclaimed activation key keeps bubbling.
#[derive(Debug, Clone, Copy, Default)]
pub struct ActivateIntent;
impl Intent for ActivateIntent {}

/// "Activate this button" — the variant a
/// button answers the same way as [`ActivateIntent`], so an app can bind a
/// key to buttons alone.
#[derive(Debug, Clone, Copy, Default)]
pub struct ButtonActivateIntent;
impl Intent for ButtonActivateIntent {}

/// "The activation key went down" — Space's key-down, whose release is the
/// [`ActivateIntent`].
///
/// A control answers it by consuming the key-down (and may show itself
/// pressed until the activation or a focus change), so the press and the
/// release that activates belong to the same control. A control that does
/// not answer it lets the key-down bubble; its activation still comes with
/// the release.
#[derive(Debug, Clone, Copy, Default)]
pub struct ActivationPressIntent;
impl Intent for ActivationPressIntent {}

/// "Open the focused link" — what a paragraph with links binds Enter and
/// Select to on key-down, around its links (ADR-0079, amendment for links).
///
/// A link answers it with its paragraph's link handler
/// ([`Text::on_link`](crate::Text::on_link)). Space is not bound: its
/// release is [`ActivateIntent`], which a link declines, because a link is
/// not a button.
#[derive(Debug, Clone, Copy, Default)]
pub struct ActivateLinkIntent;
impl Intent for ActivateLinkIntent {}

/// "Go back one page": Alt+Left, `BrowserBack` and `GoBack` (Cmd+[,
/// `BrowserBack` and `GoBack` on Apple platforms), and the mouse's back button.
///
/// A navigator answers it by popping its current page; with nothing to pop it
/// declines, and the key reaches the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackIntent;
impl Intent for BackIntent {}

/// "Dismiss what is on top" — Escape.
///
/// Only a dismissible surface (a modal route, a menu) answers it; a text field
/// consumes it without effect, so Escape typed into a field closes nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct DismissIntent;
impl Intent for DismissIntent {}

/// "Show the focused item's context menu": the Menu key and Shift+F10,
/// Control+Enter on Apple platforms.
///
/// A [`GestureAlternatives`](crate::GestureAlternatives) whose single-pointer
/// alternative is a context menu answers it by opening that menu; with
/// nothing answering it, the key reaches the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct ShowContextMenuIntent;
impl Intent for ShowContextMenuIntent {}

// ============================================================================
// Focus traversal intents (ADR-0026)
// ============================================================================

/// "Move focus to the next widget" — what `WidgetsApp` binds Tab to.
#[derive(Debug, Clone, Copy, Default)]
pub struct NextFocusIntent;
impl Intent for NextFocusIntent {}

/// "Move focus to the previous widget", bound to Shift+Tab.
#[derive(Debug, Clone, Copy, Default)]
pub struct PreviousFocusIntent;
impl Intent for PreviousFocusIntent {}

/// Advances the focus through the active scope's traversal order.
///
/// The key result is **what the traversal did**: `Handled` when focus moved, `SkipRemainingHandlers` when it
/// did not (a `Stop` edge with nowhere to go), so the key goes to no handler further up, and the platform
/// may still use it.
#[derive(Debug, Clone)]
pub struct NextFocusAction {
    focus_manager: Rc<FocusManager>,
}

impl NextFocusAction {
    /// Bind traversal to one presentation's focus owner.
    #[must_use]
    pub fn new(focus_manager: Rc<FocusManager>) -> Self {
        Self { focus_manager }
    }
}

impl Action<NextFocusIntent> for NextFocusAction {
    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &NextFocusIntent) -> ActionOutcome {
        ActionOutcome::performed_if(self.focus_manager.focus_next())
    }
}

/// Steps the focus backwards. Same result contract as
/// [`NextFocusAction`].
#[derive(Debug, Clone)]
pub struct PreviousFocusAction {
    focus_manager: Rc<FocusManager>,
}

impl PreviousFocusAction {
    /// Bind reverse traversal to one presentation's focus owner.
    #[must_use]
    pub fn new(focus_manager: Rc<FocusManager>) -> Self {
        Self { focus_manager }
    }
}

impl Action<PreviousFocusIntent> for PreviousFocusAction {
    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &PreviousFocusIntent) -> ActionOutcome {
        ActionOutcome::performed_if(self.focus_manager.focus_previous())
    }
}

// ============================================================================
// Text editing intents (ADR-0023)
// ============================================================================

/// Move focus along one geometric direction after the focused control declines the key.
#[derive(Debug, Clone, Copy)]
pub struct DirectionalFocusIntent(pub flui_interaction::focus::FocusDirection);
impl Intent for DirectionalFocusIntent {}

/// Directional navigation bound to one presentation's focus owner.
#[derive(Debug, Clone)]
pub struct DirectionalFocusAction {
    focus_manager: Rc<FocusManager>,
}
impl DirectionalFocusAction {
    /// Bind directional traversal to this presentation.
    #[must_use]
    pub fn new(focus_manager: Rc<FocusManager>) -> Self {
        Self { focus_manager }
    }
}
impl Action<DirectionalFocusIntent> for DirectionalFocusAction {
    fn invoke(
        &self,
        _ctx: &mut EventContext<'_>,
        intent: &DirectionalFocusIntent,
    ) -> ActionOutcome {
        ActionOutcome::performed_if(self.focus_manager.focus_in_direction(intent.0))
    }
}

/// Copy or cut the focused field's selection, or the focused draggable item.
/// [`DefaultFocusTraversal`](super::shortcuts::DefaultFocusTraversal)
/// binds Ctrl+C, Ctrl+X and Ctrl+Insert (Cmd+C and Cmd+X on Apple platforms); an `EditableText` answers it
/// on its own focus node, and a [`Draggable`](crate::Draggable) by holding its
/// items for a paste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a copy keeps the selection and a cut deletes it"
)]
pub enum CopySelectionTextIntent {
    /// Write the selection to the clipboard and keep it.
    Copy,
    /// Write the selection to the clipboard and delete it.
    Cut,
}
impl Intent for CopySelectionTextIntent {}

/// Paste the clipboard's text over the focused field's selection, or the
/// held drag into the focused [`DropTarget`](crate::DropTarget); bound to
/// Ctrl+V and Shift+Insert (Cmd+V on Apple platforms).
#[derive(Debug, Clone, Copy, Default)]
pub struct PasteTextIntent;
impl Intent for PasteTextIntent {}

/// Select all text in the focused field without changing its contents.
/// Bound to Ctrl+A (Cmd+A on Apple platforms) by [`DefaultFocusTraversal`](super::shortcuts::DefaultFocusTraversal).
/// An active IME composition retains ownership of its selection.
#[derive(Debug, Clone, Copy, Default)]
pub struct SelectAllTextIntent;
impl Intent for SelectAllTextIntent {}

/// Undo or redo an edit of the focused field. Bound to Ctrl+Z and to Ctrl+Shift+Z and Ctrl+Y by
/// [`DefaultFocusTraversal`](super::shortcuts::DefaultFocusTraversal), to Cmd+Z and Cmd+Shift+Z on
/// Apple platforms. With nothing to undo the key is not consumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an edit is taken back or made again"
)]
pub enum TextHistoryIntent {
    /// Take the newest edit back.
    Undo,
    /// Make the edit taken back last again.
    Redo,
}
impl Intent for TextHistoryIntent {}

/// What a Control chord of the Cocoa text system does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppleTextKey {
    /// What this key does.
    Named(NamedKey),
    /// The caret goes a character on in the text, whichever way it reads.
    Step { forward: bool },
    /// The caret goes to an end of its paragraph.
    ParagraphEnd { forward: bool },
    /// The rest of the paragraph is taken out.
    Kill,
    /// What `Kill` took out is put back.
    Yank,
    /// The characters around the caret swap.
    Transpose,
    /// A line break goes after the caret.
    OpenLine,
}

/// Shift+Delete outside macOS and iOS, which only a text field takes for a cut: elsewhere it is
/// a file list's "delete for good", never [`CopySelectionTextIntent::Cut`]. A field takes the key
/// itself; the intent is for a menu bar, which hears the key first.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CutInFieldIntent;
impl Intent for CutInFieldIntent {}

/// A Control chord of the Cocoa text system, which the focused field answers.
/// Bound on macOS and iOS by [`DefaultFocusTraversal`](super::shortcuts::DefaultFocusTraversal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppleTextKeyIntent {
    pub(crate) key: AppleTextKey,
    /// Whether a motion extends the selection.
    pub(crate) extend: bool,
}
impl Intent for AppleTextKeyIntent {}
