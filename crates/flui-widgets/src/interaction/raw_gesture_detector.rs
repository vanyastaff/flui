//! [`RawGestureDetector`] — mounts recognizers built by
//! [`GestureRecognizerFactory`] values and keeps each one alive across
//! rebuilds, reconfiguring it in place.

use std::{any::Any, any::TypeId, cell::RefCell, rc::Rc};

use smallvec::SmallVec;

use flui_foundation::geometry::Axis;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{CreationSite, ViewKey};
use flui_interaction::gesture::PointerGestures;
use flui_interaction::pointer::HitTestBehavior;
use flui_interaction::pointer::{EventPropagation, PanZoomDispatch, SmartZoomDispatch};
use flui_interaction::{
    events::{PointerEvent, PointerEventExt},
    gesture::{
        GestureArena, GestureRecognizer, GestureSettingsProvider, RecognizerSet, cancel_all,
    },
    pointer::PointerDispatch,
};
use flui_platform::input::pointer::PointerKind;
use flui_view::WriterSource;
use flui_view::prelude::*;

use super::listener::PanZoomClaimCallback;
use crate::Listener;
use flui_view::environment::{GestureArenaScope, GesturePolicy, MediaQuery};

/// Builds one kind of recognizer for a [`RawGestureDetector`] and carries its
/// configuration.
///
/// The detector calls [`create`](Self::create) once, when the factory first
/// appears in its list, and [`update`](Self::update) with the live recognizer
/// on every later rebuild that lists a factory of the same type and key. A
/// rebuild therefore reconfigures the recognizer without replacing it, and a
/// contact the recognizer is tracking continues under the new configuration.
///
/// A recognizer that reads its configuration at event time keeps it in a
/// `Cell`/`RefCell` that `update` replaces; it releases that borrow before it
/// invokes a callback taken from it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a gesture recognizer factory",
    label = "`RawGestureDetector` mounts recognizers only through a factory",
    note = "implement `GestureRecognizerFactory`: `create` builds the recognizer once, `update` reconfigures it on each rebuild"
)]
pub trait GestureRecognizerFactory: 'static {
    /// The recognizer this factory builds and reconfigures.
    type Recognizer: GestureRecognizer + 'static;

    /// Build the recognizer against the detector's arena, settings and writer.
    fn create(&self, ctx: &RecognizerContext) -> Rc<Self::Recognizer>;

    /// Apply this factory's configuration to the recognizer an earlier factory
    /// of the same type and key created.
    fn update(&self, recognizer: &Self::Recognizer);
}

/// What a [`GestureRecognizerFactory`] builds a recognizer against: the
/// presentation's arena, the scope's gesture settings and the owner's writer
/// for signal writes from recognizer callbacks.
#[derive(Debug, Clone)]
pub struct RecognizerContext {
    policy: GesturePolicy,
    writer: WriterSource,
}

impl RecognizerContext {
    /// The arena of the enclosing [`GestureArenaScope`], checked against its
    /// settings.
    #[must_use]
    pub fn arena(&self) -> &GestureArena {
        self.policy.arena()
    }

    /// The scope's gesture settings; read them per pointer kind at admission.
    #[must_use]
    pub fn settings(&self) -> &GestureSettingsProvider {
        self.policy.settings()
    }

    /// The owner's writer: a recognizer callback opens a write through it to
    /// update signals.
    #[must_use]
    pub fn writer(&self) -> &WriterSource {
        &self.writer
    }
}

/// A recognizer built by a factory and kept by the detector's state.
pub(super) trait LiveRecognizer: Any {
    fn recognizer(&self) -> &dyn GestureRecognizer;
    fn attach(self: Rc<Self>, set: &mut RecognizerSet, admission: Option<&ContactAdmission>);
}

impl<R: GestureRecognizer + 'static> LiveRecognizer for R {
    fn recognizer(&self) -> &dyn GestureRecognizer {
        self
    }

    fn attach(self: Rc<Self>, set: &mut RecognizerSet, admission: Option<&ContactAdmission>) {
        match admission {
            Some(admission) => {
                let admission = admission.clone();
                set.attach_when(&self, move |dispatch| admission.admits(dispatch));
            }
            None => set.attach(&self),
        }
    }
}

/// Decides, from its Down, whether a contact reaches a detector's
/// recognizers at all; later events of an admitted contact always do. A
/// refused contact reaches whatever else it hits, as if the detector were not
/// there.
///
/// [`RawGestureDetector::admission`], [`GestureDetector::admission`] and
/// [`AnchoredDrag::admission`] take one.
///
/// [`GestureDetector::admission`]: crate::GestureDetector::admission
/// [`AnchoredDrag::admission`]: crate::AnchoredDrag::admission
#[derive(Clone)]
pub struct ContactAdmission(flui_interaction::gesture::DownAdmission);

impl ContactAdmission {
    /// Admit the contacts whose Down `admit` accepts.
    #[must_use]
    pub fn new(admit: impl Fn(PointerDispatch<'_>) -> bool + 'static) -> Self {
        Self(Rc::new(admit))
    }

    /// Every contact but a touch that goes down in the window's
    /// system-gesture strip at either end of `axis`, which belongs to the
    /// operating system's edge swipe (going back, switching apps) and to a
    /// navigator's swipe back. A widget that drags along `axis` and never
    /// excludes system gestures over itself, such as a swiped row, leaves the
    /// strip to the operating system this way on every platform.
    ///
    /// The strip is the gesture settings' `swipe_edge_width` for touch, read
    /// at `ctx` with the window's size; without a [`MediaQuery`] the size is
    /// unknown and every contact is admitted.
    #[must_use]
    pub fn outside_system_edges(ctx: &dyn BuildContext, axis: Axis) -> Self {
        let window = MediaQuery::size_of(ctx);
        let settings = GestureArenaScope::settings_or_default_of(ctx);
        Self::new(move |dispatch| {
            let PointerEvent::Down(_) = dispatch.global else {
                return true;
            };
            if dispatch.global.pointer_kind() != Some(PointerKind::Touch) {
                return true;
            }
            let (Some(window), Some(position)) = (window, dispatch.global.position()) else {
                return true;
            };
            let strip = settings.snapshot_for(PointerKind::Touch).swipe_edge_width();
            let (along, extent) = match axis {
                Axis::Horizontal => (position.dx, window.width),
                Axis::Vertical => (position.dy, window.height),
            };
            !(strip > 0.0 && (along < strip || along > extent - strip))
        })
    }

    /// Whether the contact whose Down `dispatch` carries is admitted.
    pub(crate) fn admits(&self, dispatch: PointerDispatch<'_>) -> bool {
        (self.0)(dispatch)
    }
}

impl std::fmt::Debug for ContactAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactAdmission").finish_non_exhaustive()
    }
}

/// A factory with its recognizer type erased, so one detector holds several.
pub(super) trait ErasedFactory {
    fn factory_type(&self) -> TypeId;
    fn create_live(self: Rc<Self>, ctx: &RecognizerContext) -> Rc<dyn LiveRecognizer>;
    fn update_live(&self, live: &dyn LiveRecognizer);
}

#[diagnostic::do_not_recommend]
impl<F: GestureRecognizerFactory> ErasedFactory for F {
    fn factory_type(&self) -> TypeId {
        TypeId::of::<F>()
    }

    fn create_live(self: Rc<Self>, ctx: &RecognizerContext) -> Rc<dyn LiveRecognizer> {
        GestureRecognizerFactory::create(&*self, ctx)
    }

    fn update_live(&self, live: &dyn LiveRecognizer) {
        let recognizer = (live as &dyn Any).downcast_ref::<F::Recognizer>().expect(
            "BUG: a live recognizer is matched only to a factory of the type that created it",
        );
        GestureRecognizerFactory::update(self, recognizer);
    }
}

#[derive(Clone)]
pub(crate) struct FactoryEntry {
    key: Option<Rc<dyn ViewKey>>,
    factory: Rc<dyn ErasedFactory>,
}

impl FactoryEntry {
    /// A recognizer identified by its factory's type.
    pub(crate) fn new(factory: impl GestureRecognizerFactory) -> Self {
        Self {
            key: None,
            factory: Rc::new(factory),
        }
    }

    /// A recognizer whose factory is a value its owner already shares: the
    /// entry names it and allocates nothing.
    pub(super) fn shared(factory: Rc<dyn ErasedFactory>) -> Self {
        Self { key: None, factory }
    }

    /// A shared factory that also names its group by `key`: a change of key
    /// replaces the recognizer, as for [`keyed`](Self::keyed).
    pub(super) fn shared_keyed(key: impl ViewKey, factory: Rc<dyn ErasedFactory>) -> Self {
        Self {
            key: Some(Rc::new(key)),
            factory,
        }
    }

    /// A recognizer identified by its factory's type and `key`.
    pub(crate) fn keyed(key: impl ViewKey, factory: impl GestureRecognizerFactory) -> Self {
        Self {
            key: Some(Rc::new(key)),
            factory: Rc::new(factory),
        }
    }
}

/// The factories an owner named on its last build, handed out again while their keys stand.
///
/// For an owner whose factory reads nothing but what its key says and what the owner shares for its
/// whole life: a rebuild that names the recognizers it already has then allocates nothing for them.
/// One factory of each type is kept.
#[derive(Default)]
pub(super) struct KeptFactories {
    entries: RefCell<SmallVec<[FactoryEntry; 1]>>,
}

impl KeptFactories {
    /// The factory of type `F` identified by `key`: the kept one, or what `make` builds.
    pub(super) fn entry<F: GestureRecognizerFactory>(
        &self,
        key: impl ViewKey,
        make: impl FnOnce() -> F,
    ) -> FactoryEntry {
        let at = self
            .entries
            .borrow()
            .iter()
            .position(|entry| entry.factory.factory_type() == TypeId::of::<F>());
        if let Some(at) = at {
            let entry = self.entries.borrow()[at].clone();
            if entry
                .key
                .as_ref()
                .is_some_and(|current| current.key_eq(&key))
            {
                return entry;
            }
        }
        let made = FactoryEntry::keyed(key, make());
        let replaced = {
            let mut entries = self.entries.borrow_mut();
            match at {
                Some(at) => Some(std::mem::replace(&mut entries[at], made.clone())),
                None => {
                    entries.push(made.clone());
                    None
                }
            }
        };
        drop(replaced);
        made
    }
}

struct Slot {
    factory_type: TypeId,
    key: Option<Rc<dyn ViewKey>>,
    live: Rc<dyn LiveRecognizer>,
}

impl Slot {
    fn matches(&self, entry: &FactoryEntry) -> bool {
        self.factory_type == entry.factory.factory_type()
            && match (&self.key, &entry.key) {
                (None, None) => true,
                (Some(current), Some(incoming)) => current.key_eq(&**incoming),
                _ => false,
            }
    }
}

/// Mounts the recognizers its factories build on its child and keeps them
/// across rebuilds.
///
/// Each [`GestureRecognizerFactory`] is identified by its type and an optional
/// key ([`recognizer_with_key`](Self::recognizer_with_key)). On a rebuild a
/// factory whose type and key match a live recognizer reconfigures it through
/// [`update`](GestureRecognizerFactory::update); a contact in progress keeps
/// its recognizer, its arena membership and its accumulated state. A factory
/// that no longer appears cancels its recognizer; a new one creates its own.
/// Several factories of one type and key pair with the live recognizers in
/// list order.
///
/// Recognizers join the presentation arena of the enclosing
/// [`GestureArenaScope`] and receive the pointer stream in list order, so the
/// first factory's recognizer is the arena's front member. A scope whose
/// gesture settings change, or that hands the detector an arena handle
/// admitting elsewhere (another arena, composition branch or `PanClaim`
/// region), rebuilds every recognizer: the new ones are committed before the
/// old ones are cancelled.
///
/// The default hit behavior is [`DeferToChild`](HitTestBehavior::DeferToChild).
#[derive(Clone, StatefulView)]
pub struct RawGestureDetector {
    factories: SmallVec<[FactoryEntry; 1]>,
    behavior: HitTestBehavior,
    /// Recognizers receive contacts only; native pan-zoom reaches them through
    /// `pan_zoom_claim`'s leaf-first walk instead.
    contact_input: bool,
    pan_zoom_claim: Option<PanZoomClaimCallback>,
    smart_zoom_claim: Option<SmartZoomClaim>,
    admission: Option<ContactAdmission>,
    told_gestures: PointerGestures,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

/// The arbitrated smart zoom handler a detector registers beside its
/// recognizers; it writes through the owner's writer.
type SmartZoomClaim = Rc<dyn Fn(SmartZoomDispatch, &WriterSource) -> EventPropagation>;

impl Default for RawGestureDetector {
    #[track_caller]
    fn default() -> Self {
        Self {
            factories: SmallVec::new(),
            behavior: HitTestBehavior::DeferToChild,
            contact_input: false,
            pan_zoom_claim: None,
            smart_zoom_claim: None,
            admission: None,
            told_gestures: PointerGestures::ALL,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for RawGestureDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawGestureDetector")
            .field("factories", &self.factories.len())
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl RawGestureDetector {
    /// A detector with no recognizers.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a recognizer, identified by its factory's type.
    #[must_use]
    pub fn recognizer(mut self, factory: impl GestureRecognizerFactory) -> Self {
        self.factories.push(FactoryEntry::new(factory));
        self
    }

    /// Add a recognizer identified by its factory's type and `key`, so that
    /// several recognizers of one type keep their identities when the list is
    /// reordered.
    #[must_use]
    pub fn recognizer_with_key(
        mut self,
        key: impl ViewKey,
        factory: impl GestureRecognizerFactory,
    ) -> Self {
        self.factories.push(FactoryEntry::keyed(key, factory));
        self
    }

    /// Add a recognizer by the entry its owner keeps.
    #[must_use]
    pub(super) fn entry(mut self, entry: FactoryEntry) -> Self {
        self.factories.push(entry);
        self
    }

    /// Say why nothing but the gesture can do what it does: drawing by hand, a signature. An audit of the
    /// screen then asks for no other way (`audit.screen`'s `no_alternative`), of this one alone and of nothing
    /// within it. Where another way can be, offer it instead: an action of the element
    /// ([`Semantics::on_increment`](crate::Semantics::on_increment),
    /// [`Semantics::custom_action`](crate::Semantics::custom_action)) or a
    /// [`GestureAlternatives`](crate::GestureAlternatives).
    #[must_use]
    pub fn essential_gestures(mut self, why: &'static str) -> Self {
        // For the reader of the call: held, it would cost every detector its place.
        let _ = why;
        self.told_gestures = PointerGestures::NONE;
        self
    }

    /// Say what else on the screen does what the gestures do: the button that opens the drawer a strip of the edge
    /// is swiped for. An audit takes the word, of this detector alone, and asks for no other way. An action of
    /// the element or of one around it needs no word: the audit finds it by itself.
    #[must_use]
    pub fn gestures_offered_by(mut self, what: &'static str) -> Self {
        // As in `essential_gestures`.
        let _ = what;
        self.told_gestures = PointerGestures::NONE;
        self
    }

    /// Answer an audit as `told` says: a recognizer stays mounted while
    /// its owner passes over what it tells.
    #[must_use]
    pub(crate) fn told_gestures(mut self, told: PointerGestures) -> Self {
        self.told_gestures = told;
        self
    }

    /// Set how the detector participates in hit-testing.
    #[must_use]
    pub fn behavior(mut self, behavior: HitTestBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Set the child the gestures are detected on.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Route native pan-zoom through `claim`'s leaf-first walk, and only
    /// contacts to the recognizers, so a native pinch reaches one detector.
    #[must_use]
    pub(crate) fn pan_zoom_claim(
        mut self,
        claim: impl Fn(PanZoomDispatch<'_>) -> EventPropagation + 'static,
    ) -> Self {
        self.pan_zoom_claim = Some(Rc::new(claim));
        self
    }

    /// Take part in the platform smart zoom's leaf-first walk through
    /// `claim`, which writes through the detector's writer.
    #[must_use]
    pub(crate) fn smart_zoom_claim(
        mut self,
        claim: impl Fn(SmartZoomDispatch, &WriterSource) -> EventPropagation + 'static,
    ) -> Self {
        self.smart_zoom_claim = Some(Rc::new(claim));
        self
    }

    /// Deliver only contacts to the recognizers: scroll signals, hover and
    /// native pan-zoom stay with the listener's own handlers.
    #[must_use]
    pub(crate) fn contact_input(mut self) -> Self {
        self.contact_input = true;
        self
    }

    /// Hand a contact to the recognizers only when `admission` accepts its
    /// Down; a refused contact reaches whatever else is hit.
    #[must_use]
    pub fn admission(mut self, admission: ContactAdmission) -> Self {
        self.admission = Some(admission);
        self
    }
}

/// The live recognizers of one element: built from a list of factories,
/// kept across rebuilds and reconfigured in place.
///
/// [`RawGestureDetector`] owns one, and so does every other element that
/// mounts recognizers of its own (ADR-0322 §1). The owner forwards its
/// lifecycle hooks with the factories in force, which it keeps itself (a
/// node's tap slot is its factory, so the host holds no second copy), and
/// routes the pointer stream to [`recognizer_set`](Self::recognizer_set).
#[derive(Default)]
pub(crate) struct RecognizerHost {
    context: Option<RecognizerContext>,
    slots: SmallVec<[Slot; 1]>,
}

/// The live recognizers of a mounted [`RawGestureDetector`].
pub struct RawGestureDetectorState {
    /// The factories of the latest view, which the hooks without a view
    /// build from.
    factories: SmallVec<[FactoryEntry; 1]>,
    host: RecognizerHost,
}

impl std::fmt::Debug for RawGestureDetectorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawGestureDetectorState")
            .field("recognizers", &self.host.slots.len())
            .finish_non_exhaustive()
    }
}

impl StatefulView for RawGestureDetector {
    type State = RawGestureDetectorState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RawGestureDetectorState {
            factories: SmallVec::from(self.factories.as_slice()),
            host: RecognizerHost::default(),
        }
    }
}

fn context_of(ctx: &dyn LifecycleContext) -> RecognizerContext {
    RecognizerContext {
        policy: GesturePolicy::of(ctx),
        writer: ctx.writer_source(),
    }
}

fn create_slots(factories: &[FactoryEntry], ctx: &RecognizerContext) -> SmallVec<[Slot; 1]> {
    factories
        .iter()
        .map(|entry| Slot {
            factory_type: entry.factory.factory_type(),
            key: entry.key.clone(),
            live: Rc::clone(&entry.factory).create_live(ctx),
        })
        .collect()
}

fn cancel_slots(slots: &[Slot]) {
    cancel_all(slots.iter().map(|slot| slot.live.recognizer()));
}

impl RecognizerHost {
    /// What the recognizers were built with, once [`init`](Self::init) ran.
    pub(crate) fn context(&self) -> Option<&RecognizerContext> {
        self.context.as_ref()
    }

    /// The live recognizers as the attachments a pointer handler delivers
    /// to, in list order. With `admission`, a contact reaches them only when
    /// it accepts the contact's Down.
    pub(crate) fn recognizer_set(&self, admission: Option<&ContactAdmission>) -> RecognizerSet {
        let mut set = RecognizerSet::default();
        for slot in &self.slots {
            Rc::clone(&slot.live).attach(&mut set, admission);
        }
        set
    }

    /// The owner's `init_state`: build a recognizer per factory.
    pub(crate) fn init(&mut self, ctx: &dyn LifecycleContext, factories: &[FactoryEntry]) {
        let ctx = context_of(ctx);
        self.slots = create_slots(factories, &ctx);
        self.context = Some(ctx);
    }

    /// The owner's `did_change_dependencies`: a changed gesture policy
    /// rebuilds every recognizer from the factories in force, which are
    /// asked for only then.
    pub(crate) fn dependencies_changed<F: AsRef<[FactoryEntry]>>(
        &mut self,
        ctx: &dyn LifecycleContext,
        factories: impl FnOnce() -> F,
    ) {
        let incoming = context_of(ctx);
        let changed = self
            .context
            .as_ref()
            .is_some_and(|current| current.policy != incoming.policy);
        if !changed {
            self.context = Some(incoming);
            return;
        }
        // The replacements are committed before the outgoing recognizers'
        // cancellation runs their callbacks.
        let replacements = create_slots(factories().as_ref(), &incoming);
        self.context = Some(incoming);
        let outgoing = std::mem::replace(&mut self.slots, replacements);
        cancel_slots(&outgoing);
    }

    /// The owner's `did_update_view`: follow a new list of factories. The
    /// owner drops the factories this list replaces.
    pub(crate) fn update(&mut self, factories: &[FactoryEntry]) {
        let mut failure = FirstPanic::new();
        let Some(ctx) = &self.context else {
            return;
        };
        // The usual rebuild names the recognizers it already has, in their
        // order: nothing is created or retired, and nothing is allocated.
        // The pairing below gives each factory the first unclaimed match,
        // which is then the slot at its own index.
        let unchanged = factories.len() == self.slots.len()
            && self
                .slots
                .iter()
                .zip(factories)
                .all(|(slot, entry)| slot.matches(entry));
        if unchanged {
            for (entry, slot) in factories.iter().zip(&self.slots) {
                failure.contain(|| entry.factory.update_live(&*slot.live));
            }
            failure.resume();
            return;
        }
        // Pair each incoming factory with the first unclaimed live recognizer
        // of its type and key; no user code runs here.
        let mut claimed = vec![false; self.slots.len()];
        let pairing: Vec<Option<usize>> = factories
            .iter()
            .map(|entry| {
                let index = self
                    .slots
                    .iter()
                    .enumerate()
                    .position(|(index, slot)| !claimed[index] && slot.matches(entry))?;
                claimed[index] = true;
                Some(index)
            })
            .collect();
        // Factories without a live recognizer create one before anything is
        // committed: a panicking `create` leaves the mounted set intact.
        let mut created: Vec<Option<Rc<dyn LiveRecognizer>>> = factories
            .iter()
            .zip(&pairing)
            .map(|(entry, paired)| {
                paired
                    .is_none()
                    .then(|| Rc::clone(&entry.factory).create_live(ctx))
            })
            .collect();

        let mut outgoing: Vec<Option<Slot>> = std::mem::take(&mut self.slots)
            .into_iter()
            .map(Some)
            .collect();
        let mut updates = Vec::new();
        for (index, entry) in factories.iter().enumerate() {
            let slot = match pairing[index] {
                Some(paired) => {
                    updates.push(index);
                    outgoing[paired]
                        .take()
                        .expect("BUG: each live recognizer is paired at most once")
                }
                None => Slot {
                    factory_type: entry.factory.factory_type(),
                    key: entry.key.clone(),
                    live: created[index]
                        .take()
                        .expect("BUG: an unpaired factory created its recognizer"),
                },
            };
            self.slots.push(slot);
        }
        // A retired recognizer's callbacks may panic on cancellation, and a
        // factory's update may panic too: every kept recognizer is still
        // updated, and the first failure is resumed after the last.
        let retired: Vec<Slot> = outgoing.into_iter().flatten().collect();
        failure.contain(|| cancel_slots(&retired));
        failure.contain(|| drop(retired));
        for index in updates {
            failure.contain(|| {
                factories[index]
                    .factory
                    .update_live(&*self.slots[index].live);
            });
        }
        failure.resume();
    }

    /// The owner's `dispose`: cancel every recognizer.
    pub(crate) fn dispose(&mut self) {
        let outgoing = std::mem::take(&mut self.slots);
        cancel_slots(&outgoing);
    }
}

impl ViewState<RawGestureDetector> for RawGestureDetectorState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.host.init(ctx, &self.factories);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let factories = &self.factories;
        self.host.dependencies_changed(ctx, || factories);
    }

    fn did_update_view(&mut self, _old_view: &RawGestureDetector, new_view: &RawGestureDetector) {
        // The factories the view replaces drop first; their captures are
        // user code, and one that panics leaves the host to follow the new
        // list all the same. The list keeps its room.
        let mut failure = FirstPanic::new();
        for outgoing in self.factories.drain(..) {
            failure.contain(|| drop(outgoing));
        }
        self.factories.extend(new_view.factories.iter().cloned());
        failure.contain(|| self.host.update(&self.factories));
        failure.resume();
    }

    fn build(&self, view: &RawGestureDetector, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut listener = Listener::new()
            .behavior(view.behavior)
            .told_gestures(view.told_gestures);
        if view.contact_input {
            listener = listener.contact_recognizers();
        }
        if let Some(claim) = view.pan_zoom_claim.clone() {
            listener = listener.shared_pan_zoom_claim(claim);
        }
        // Without a context (no lane yet) there is no writer to answer with.
        if let (Some(claim), Some(ctx)) = (view.smart_zoom_claim.clone(), self.host.context()) {
            let writer = ctx.writer().clone();
            listener = listener.on_smart_zoom_claim(move |dispatch| claim(dispatch, &writer));
        }
        let listener = listener.recognizers(self.host.recognizer_set(view.admission.as_ref()));
        match view.child.clone().into_inner() {
            Some(child) => listener.child(child),
            None => listener,
        }
    }

    fn dispose(&mut self) {
        self.host.dispose();
    }
}
