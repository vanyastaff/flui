//! Panic-payload text extraction and the `BUG:` internal-invariant classifier.
//!
//! Every `catch_unwind` boundary that reads a caught payload needs the
//! same two decidable operations — pull whatever text the payload carries
//! (or honestly admit it has none), and decide whether that text asserts a
//! FLUI-owned invariant rather than reporting a caller- or application-code
//! failure. This is their one home: a boundary that reads payload text
//! calls these two functions and never downcasts the payload itself, so
//! what one boundary reports is what every boundary reports. Boundaries
//! that only `resume_unwind` or discard the payload have no reason to
//! call either.
//!
//! See `docs/PANIC-POLICY.md`'s "The `BUG:` message convention" for the
//! policy [`is_internal_invariant`] mechanizes.
//!
//! [`os_entry`] is the boundary every OS entry goes through, here below
//! the core host and the capability crates, which both have entries.

use std::any::Any;
use std::cell::Cell;

mod commit;
pub mod location;
mod os_boundary;
pub use commit::{Obligation, Outbox, commit, commit_into};
use location::LocationSlot;
pub use location::PanicLocation;
pub use os_boundary::{AfterPanic, ContainedIvars, contain_os_entry, os_entry};

/// The text of a panic payload, when it has any.
///
/// `panic!("literal")` produces a `&'static str` payload; `panic!("{}", x)`
/// and every other formatted `panic!` produce a `String`; anything else
/// (constructed with [`std::panic::panic_any`]) is opaque and reported as
/// `None` — never guessed at.
#[must_use]
pub fn payload_text(payload: &(dyn Any + Send)) -> Option<&str> {
    payload
        .downcast_ref::<&'static str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
}

/// Whether `text` asserts a FLUI-owned internal invariant rather than a
/// caller- or application-code failure.
///
/// This classifies only — it never decides how a caught panic is routed
/// (contained, re-raised, logged at what level); that stays a per-site
/// decision. It says whether `text` was written for the `BUG:` convention
/// documented in `docs/PANIC-POLICY.md`: every production-path `expect()`
/// that asserts an invariant FLUI itself must maintain is prefixed
/// `"BUG: "`, so a user hitting it knows immediately the fault is FLUI's,
/// not theirs.
#[must_use]
pub fn is_internal_invariant(text: &str) -> bool {
    text.starts_with("BUG:")
}

/// Drop a caught panic payload that is not propagated.
///
/// A payload's destructor is user code that runs after its failure was
/// caught, so it runs under containment (ADR-0281 §3): if it panics, that
/// panic's payload is discarded the same way, and the caller's boundary keeps
/// its answer and its first failure. A field of the payload that panics while
/// another field's destructor unwinds still aborts, as in std (ADR-0281 §1).
pub fn discard_payload(payload: Box<dyn Any + Send>) {
    let mut pending = Some(payload);
    while let Some(payload) = pending.take() {
        let mark = location::mark();
        #[expect(
            clippy::disallowed_methods,
            reason = "the containment primitive owners catch through (ADR-0287)"
        )]
        if let Err(next) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)))
        {
            // Discarded: the claim only ends the records of the destructor's raises.
            let _: LocationSlot = location::claim(mark, &*next);
            pending = Some(next);
        }
    }
}

/// Destroy `value` after a caught failure that stays the first one: its
/// destructor runs contained and a panic it raises is discarded with
/// [`discard_payload`] (ADR-0281 §3).
pub fn drop_contained<T>(value: T) {
    let mark = location::mark();
    #[expect(
        clippy::disallowed_methods,
        reason = "the containment primitive owners catch through (ADR-0287)"
    )]
    if let Err(payload) =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(value)))
    {
        let _: LocationSlot = location::claim(mark, &*payload);
        discard_payload(payload);
    }
}

/// The first panic of a run of callbacks, kept while the rest still run.
///
/// Delivery to several receivers must not stop at the first that panics, and
/// must not hide it: [`contain`](Self::contain) runs each one, the first
/// payload is held, later payloads are discarded under containment
/// ([`discard_payload`]), and
/// [`resume`](Self::resume) raises the first once everything has run.
///
/// It keeps where the held panic was raised when its own catch saw it
/// ([`held_location`](Self::held_location), ADR-0537).
#[derive(Default)]
#[must_use = "call .resume() or .into_caught() so a held panic is not silently dropped"]
pub struct FirstPanic(Option<Box<dyn Any + Send>>, LocationSlot);

impl std::fmt::Debug for FirstPanic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirstPanic")
            .field("held", &self.0.is_some())
            .field("location", &self.1.get())
            .finish()
    }
}

impl FirstPanic {
    /// A collector holding no panic.
    pub const fn new() -> Self {
        Self(None, LocationSlot::none())
    }

    /// Run `body` with a single collector and resume any held panic before
    /// returning.
    pub fn scope<R>(body: impl FnOnce(&mut Self) -> R) -> R {
        let mut first = Self::new();
        let value = body(&mut first);
        first.resume();
        value
    }

    /// Run `run`, holding its panic if it has one and none is held yet.
    pub fn contain<R>(&mut self, run: impl FnOnce() -> R) -> Option<R> {
        let mark = location::mark();
        #[expect(
            clippy::disallowed_methods,
            reason = "the containment primitive owners catch through (ADR-0287)"
        )]
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
            Ok(value) => Some(value),
            Err(payload) => {
                let location = location::claim(mark, &*payload);
                self.hold(payload, location);
                None
            }
        }
    }

    /// Hold `payload` and where it was raised unless an earlier panic is
    /// held; discard it otherwise.
    fn hold(&mut self, payload: Box<dyn Any + Send>, location: LocationSlot) {
        if self.0.is_none() {
            self.0 = Some(payload);
            self.1 = location;
        } else {
            discard_payload(payload);
        }
    }

    /// Drop `value` under this collector's containment, as
    /// [`contain`](Self::contain) runs a callback. A destructor that panics
    /// is a competing failure: its panic is held unless an earlier one is.
    /// One that panics while the thread unwinds aborts, as in std (ADR-0281).
    pub fn retire<T>(&mut self, value: T) {
        self.contain(|| drop(value));
    }

    /// Hold `payload` unless an earlier panic is held; discard it otherwise.
    /// A bare payload comes without where it was raised.
    pub fn record(&mut self, payload: Box<dyn Any + Send>) {
        self.hold(payload, LocationSlot::none());
    }

    /// Hold `later`'s panic, with where it was raised, unless an earlier one
    /// is held here; a panic it held after this one is discarded under
    /// containment.
    pub fn absorb(&mut self, mut later: Self) {
        if let Some(payload) = later.0.take() {
            self.hold(payload, later.1.take());
        }
    }

    /// Whether a panic is held.
    #[must_use]
    pub const fn is_held(&self) -> bool {
        self.0.is_some()
    }

    /// The held panic's payload, to report it before it is resumed or
    /// discarded.
    #[must_use]
    pub fn held(&self) -> Option<&(dyn Any + Send)> {
        self.0.as_deref()
    }

    /// Where the held panic was raised, when its catch could tell
    /// (ADR-0537). Always `None` without `debug_assertions`.
    #[must_use]
    pub fn held_location(&self) -> Option<&PanicLocation> {
        self.1.get()
    }

    /// Fold `next` into `first`: the first payload stays, a later one is
    /// discarded under containment.
    pub fn fold(first: &mut Option<Box<dyn Any + Send>>, next: Option<Box<dyn Any + Send>>) {
        if let Some(payload) = next {
            if first.is_none() {
                *first = Some(payload);
            } else {
                discard_payload(payload);
            }
        }
    }

    /// The held payload, for a caller that cannot raise it (a native callback
    /// boundary) and reports it instead. Its location stays behind: a caller
    /// that resumes or hands on the panic takes [`resume`](Self::resume) or
    /// [`into_caught`](Self::into_caught). Dropping a `FirstPanic` destroys a
    /// held payload under containment ([`discard_payload`]).
    #[must_use]
    pub fn into_payload(mut self) -> Option<Box<dyn Any + Send>> {
        let payload = self.0.take();
        if let Some(payload) = &payload {
            location::record_handed_on(&**payload);
        }
        payload
    }

    /// Raise the held panic, if there is one. Called while the thread is
    /// already unwinding (from a `Drop` an earlier failure runs), the
    /// unwinding failure is the first one: the held panic is discarded
    /// instead of raised, where raising it would abort (ADR-0281 §4).
    pub fn resume(mut self) {
        if let Some(payload) = self.0.take() {
            if std::thread::panicking() {
                discard_payload(payload);
            } else {
                location::record_resume(&self.1, &*payload);
                std::panic::resume_unwind(payload);
            }
        }
    }
    /// The held panic as a [`CaughtPanic`], or `None` when none is held.
    #[must_use]
    pub fn into_caught(mut self) -> Option<CaughtPanic> {
        let location = self.1.take();
        self.0
            .take()
            .map(|payload| CaughtPanic { payload, location })
    }
}

impl From<CaughtPanic> for FirstPanic {
    /// A collector holding `caught`'s panic.
    fn from(caught: CaughtPanic) -> Self {
        let (payload, location) = caught.into_parts();
        Self(Some(payload), location)
    }
}

/// Run `run` contained: its value, or the panic it raised.
///
/// # Errors
///
/// The [`CaughtPanic`] holding `run`'s panic, when it panicked.
pub fn catch<R>(run: impl FnOnce() -> R) -> Result<R, CaughtPanic> {
    let mut failure = FirstPanic::new();
    match failure.contain(run) {
        Some(value) => Ok(value),
        None => Err(failure
            .into_caught()
            .expect("BUG: a contained run that returned nothing holds its panic")),
    }
}

/// A caught panic: it holds its payload until it is raised or taken, and
/// dropping it destroys the payload under containment ([`discard_payload`]).
#[must_use = "dropping a caught panic discards it"]
pub struct CaughtPanic {
    payload: Box<dyn Any + Send>,
    location: LocationSlot,
}

impl CaughtPanic {
    /// The payload, to inspect it before it is raised or dropped.
    #[must_use]
    pub fn payload(&self) -> &(dyn Any + Send) {
        &*self.payload
    }

    /// The payload's text, when it has any ([`payload_text`]).
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        payload_text(self.payload())
    }

    /// Where the panic was raised, when its catch could tell (ADR-0537).
    /// Always `None` without `debug_assertions`.
    #[must_use]
    pub fn location(&self) -> Option<&PanicLocation> {
        self.location.get()
    }

    /// The payload, for a caller that hands it on. Its location stays
    /// behind.
    #[must_use]
    pub fn into_payload(self) -> Box<dyn Any + Send> {
        let (payload, _) = self.into_parts();
        location::record_handed_on(&*payload);
        payload
    }

    fn into_parts(mut self) -> (Box<dyn Any + Send>, LocationSlot) {
        // A box of `()` allocates nothing; it is what `self` drops instead.
        let payload = std::mem::replace(&mut self.payload, Box::new(()));
        (payload, self.location.take())
    }

    /// Resume the panic. Unlike [`FirstPanic::resume`], it never returns:
    /// raised from a destructor while the thread already unwinds, the panic
    /// aborts, as in std (ADR-0281).
    pub fn raise(self) -> ! {
        let (payload, location) = self.into_parts();
        location::record_resume(&location, &*payload);
        std::panic::resume_unwind(payload)
    }
}

impl std::fmt::Debug for CaughtPanic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaughtPanic")
            .field("text", &self.text())
            .field("location", &self.location())
            .finish()
    }
}

impl Drop for CaughtPanic {
    fn drop(&mut self) {
        discard_payload(std::mem::replace(&mut self.payload, Box::new(())));
    }
}

/// Carries the first failure across nested callback delivery and retirement.
///
/// Framework delivery seams borrow this context from their enclosing owner.
/// Opaque ownership retires under containment: after a caught failure a
/// destructor that panics is a competing failure. Call [`Self::finish`] only
/// once all accepted work is delivered.
/// A destructor that panics while the thread unwinds aborts, as in std
/// (ADR-0281).
#[doc(hidden)]
pub struct PanicRecovery {
    incoming: bool,
    first: Option<CapturedFailure>,
    /// Where the first failure was raised, when its catch could tell.
    first_location: LocationSlot,
    blocking_class: Option<FailureClass>,
    /// The text of each panic caught after the first, whose payload is
    /// dropped unreported; [`Self::finish_reporting`] hands it on.
    competing: Vec<String>,
}

/// Authority is fixed when the local payload is captured. A later channel
/// inheritance cannot demote an already authoritative failure.
enum CapturedFailure {
    Authoritative {
        payload: Box<dyn Any + Send>,
        class: FailureClass,
    },
    InheritedAnnotation {
        payload: Box<dyn Any + Send>,
        class: FailureClass,
    },
}

impl CapturedFailure {
    fn payload(&self) -> &(dyn Any + Send) {
        match self {
            Self::Authoritative { payload, .. } | Self::InheritedAnnotation { payload, .. } => {
                payload.as_ref()
            }
        }
    }

    fn class(&self) -> FailureClass {
        match self {
            Self::Authoritative { class, .. } | Self::InheritedAnnotation { class, .. } => *class,
        }
    }

    fn into_parts(self) -> (Box<dyn Any + Send>, FailureClass) {
        match self {
            Self::Authoritative { payload, class }
            | Self::InheritedAnnotation { payload, class } => (payload, class),
        }
    }
}

/// Postcondition proven at a framework callout's actual capture seam.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "each class is a different postcondition a recovery acts on, and a `_` arm would guess one"
)]
pub enum FailureClass {
    /// A required proposal failed before its valid state commit.
    Computation,
    /// State and outgoing delivery debt committed before the failing callout.
    Delivery,
    /// The callout establishes no reliable postcondition for its partial work.
    Unknown,
}

/// The first local annotation and independently accumulated publication restriction.
/// Dropping this receipt destroys its payload under containment ([`discard_payload`]).
/// It cannot resume a payload held under an enclosing owner's earlier failure.
#[doc(hidden)]
pub struct RecoveryFailure {
    captured: Option<CapturedFailure>,
    location: LocationSlot,
    blocking_class: Option<FailureClass>,
}

impl RecoveryFailure {
    /// Borrow the original payload while this receipt owns it.
    ///
    /// # Panics
    ///
    /// Panics if FLUI violates the live receipt's payload ownership invariant.
    #[must_use]
    pub fn payload(&self) -> &(dyn Any + Send) {
        self.captured
            .as_ref()
            .expect("BUG: live failure receipt owns its payload")
            .payload()
    }

    /// The class stamped at the first failure's actual capture seam.
    ///
    /// # Panics
    ///
    /// Panics if FLUI violates the live receipt's payload ownership invariant.
    #[must_use]
    pub fn class(&self) -> FailureClass {
        self.captured
            .as_ref()
            .expect("BUG: live failure receipt owns its provenance")
            .class()
    }

    /// The first blocking failure, independently of the first payload's class.
    #[must_use]
    pub fn blocking_class(&self) -> Option<FailureClass> {
        self.blocking_class
    }

    /// Where the first failure was raised, when its catch could tell
    /// (ADR-0537). Always `None` without `debug_assertions`.
    #[must_use]
    pub fn location(&self) -> Option<&PanicLocation> {
        self.location.get()
    }
}

impl std::fmt::Debug for RecoveryFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveryFailure")
            .field("class", &self.class())
            .field("blocking_class", &self.blocking_class)
            .finish_non_exhaustive()
    }
}

impl Drop for FirstPanic {
    #[inline]
    fn drop(&mut self) {
        if let Some(payload) = self.0.take() {
            discard_payload(payload);
        }
    }
}

impl Drop for RecoveryFailure {
    fn drop(&mut self) {
        if let Some(captured) = self.captured.take() {
            discard_payload(captured.into_parts().0);
        }
    }
}

impl Drop for PanicRecovery {
    fn drop(&mut self) {
        if let Some(captured) = self.first.take() {
            discard_payload(captured.into_parts().0);
        }
    }
}

/// Borrowed failure custody during synchronous framework delivery.
///
/// A notification hands its observers the scope of the delivery that is
/// running them. An observer passes it on unchanged to any notification it
/// forwards (for example `ChangeNotifier::notify_listeners_with_recovery`), so a
/// panic anywhere in the chain is caught once, the first failure stays
/// authoritative, and later work in the same delivery still runs. Use
/// [`run`](Self::run) or [`run_with`](Self::run_with) for user code the
/// observer calls, and [`retire`](Self::retire) for values whose destructors
/// may run user code.
///
/// A scope cannot finish or own the enclosing failure. Channel links live on
/// the call stack, so composing relays does not allocate at any depth.
pub struct RecoveryScope<'scope> {
    owner: &'scope mut PanicRecovery,
    channels: Option<&'scope FailureLatch<'scope>>,
    class: FailureClass,
}

impl std::fmt::Debug for RecoveryScope<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveryScope")
            .field("has_failure", &self.has_failure())
            .finish_non_exhaustive()
    }
}

struct FailureLatch<'scope> {
    signal: &'scope Cell<bool>,
    parent: Option<&'scope Self>,
}

impl std::fmt::Debug for PanicRecovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanicRecovery")
            .field("has_failure", &self.has_failure())
            .finish_non_exhaustive()
    }
}

impl Default for PanicRecovery {
    fn default() -> Self {
        Self::new()
    }
}

impl PanicRecovery {
    #[must_use]
    pub fn new() -> Self {
        Self {
            incoming: std::thread::panicking(),
            first: None,
            first_location: LocationSlot::none(),
            blocking_class: None,
            competing: Vec::new(),
        }
    }

    /// Preserve a failure already held by the enclosing framework owner.
    /// Delivery continues, while outgoing opaque ownership and later payloads
    /// are dropped. This context does not acquire or resume that outer payload.
    pub fn inherit_failure(&mut self) {
        self.incoming = true;
    }

    /// Lend custody without transferring the first failure or its completion.
    pub fn scope(&mut self) -> RecoveryScope<'_> {
        RecoveryScope {
            owner: self,
            channels: None,
            class: FailureClass::Unknown,
        }
    }

    pub fn run(&mut self, action: impl FnOnce()) {
        self.scope().run(action);
    }

    pub fn run_with(&mut self, action: impl FnOnce(&mut RecoveryScope<'_>)) {
        self.scope().run_with(action);
    }

    #[must_use]
    pub fn has_failure(&self) -> bool {
        self.incoming || self.first.is_some()
    }

    /// The class of this operation's first locally captured payload. An earlier
    /// inherited failure remains authoritative at its enclosing owner.
    #[must_use]
    pub fn first_failure_class(&self) -> Option<FailureClass> {
        self.first.as_ref().map(CapturedFailure::class)
    }

    /// The first capture that failed to prove publication safe. This includes
    /// later failures even when an earlier delivery payload is already owned.
    #[must_use]
    pub fn blocking_failure_class(&self) -> Option<FailureClass> {
        self.blocking_class
    }

    /// Transfer the first local annotation after accepted delivery has finished.
    /// Standalone propagation uses [`Self::finish`] instead.
    #[must_use]
    pub fn into_failure(mut self) -> Option<RecoveryFailure> {
        let location = self.first_location.take();
        self.first.take().map(|captured| RecoveryFailure {
            captured: Some(captured),
            location,
            blocking_class: self.blocking_class,
        })
    }

    pub fn retire<T>(&mut self, value: T) {
        self.scope().retire(value);
    }

    /// [`finish`](Self::finish), first handing `report` the text of every
    /// panic caught after the first, when there was one. The report is
    /// contained: if it panics, that payload is dropped and the first
    /// failure is still the one resumed.
    pub fn finish_reporting(mut self, report: impl FnOnce(&[String])) {
        let competing = std::mem::take(&mut self.competing);
        let mark = location::mark();
        #[expect(
            clippy::disallowed_methods,
            reason = "the containment primitive owners catch through (ADR-0287)"
        )]
        if !competing.is_empty()
            && let Err(payload) =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| report(&competing)))
        {
            let _: LocationSlot = location::claim(mark, &*payload);
            discard_payload(payload);
        }
        self.finish();
    }

    pub fn finish(mut self) {
        match self.first.take() {
            Some(CapturedFailure::Authoritative { payload, .. }) => {
                location::record_resume(&self.first_location, &*payload);
                std::panic::resume_unwind(payload);
            }
            Some(CapturedFailure::InheritedAnnotation { payload, .. }) => {
                discard_payload(payload);
            }
            None => {}
        }
    }
}

impl RecoveryScope<'_> {
    /// Execute one classified callout. The result reports this action's unwind,
    /// independently of failures already held by its enclosing owner.
    #[doc(hidden)]
    pub fn run_classified(
        &mut self,
        class: FailureClass,
        action: impl FnOnce(&mut RecoveryScope<'_>),
    ) -> bool {
        let mut child = RecoveryScope {
            owner: self.owner,
            channels: self.channels,
            class,
        };
        let mark = location::mark();
        #[expect(
            clippy::disallowed_methods,
            reason = "the containment primitive owners catch through (ADR-0287)"
        )]
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(&mut child))) {
            Ok(()) => true,
            Err(payload) => {
                let location = location::claim(mark, &*payload);
                child.capture_owned(CapturedFailure::Authoritative { payload, class }, location);
                false
            }
        }
    }

    /// Stamp a payload captured at another framework producer without resuming it.
    /// A bare payload comes without where it was raised.
    #[doc(hidden)]
    pub fn capture_classified(&mut self, class: FailureClass, payload: Box<dyn Any + Send>) {
        self.capture_owned(
            CapturedFailure::Authoritative { payload, class },
            LocationSlot::none(),
        );
    }

    /// Adopt a relay's receipt in capture order, before a later escaped payload.
    /// Inherited annotations never acquire standalone propagation authority.
    /// Earlier blocking evidence remains independent of the first payload.
    #[doc(hidden)]
    pub fn capture_failure(&mut self, mut failure: RecoveryFailure) {
        if self.owner.blocking_class.is_none() {
            self.owner.blocking_class = failure.blocking_class;
        }
        let captured = failure
            .captured
            .take()
            .expect("BUG: live failure receipt owns its captured failure");
        let location = failure.location.take();
        self.capture_owned(captured, location);
    }

    fn capture_owned(&mut self, captured: CapturedFailure, location: LocationSlot) {
        let class = captured.class();
        if class != FailureClass::Delivery && self.owner.blocking_class.is_none() {
            self.owner.blocking_class = Some(class);
        }
        if self.owner.first.is_some() {
            let payload = captured.into_parts().0;
            self.owner.competing.push(
                payload_text(payload.as_ref())
                    .unwrap_or("<non-string panic payload>")
                    .to_owned(),
            );
            discard_payload(payload);
        } else {
            self.owner.first = Some(match captured {
                CapturedFailure::Authoritative { payload, class } if self.owner.incoming => {
                    CapturedFailure::InheritedAnnotation { payload, class }
                }
                first => first,
            });
            self.owner.first_location = location;
        }
        self.mark_active_channels();
    }

    /// Retire ownership whose postcondition is established by its producer.
    #[doc(hidden)]
    pub fn retire_classified<T>(&mut self, class: FailureClass, value: T) {
        self.run_classified(class, |_| drop(value));
    }

    /// A channel's outgoing snapshot belongs to the callout already classified
    /// by its producer. This proof does not apply to arbitrary caller ownership.
    pub(crate) fn retire_callout_capture<T>(&mut self, value: T) {
        self.retire_classified(self.class, value);
    }

    pub(crate) fn inherit_failure(&mut self) {
        self.owner.inherit_failure();
        self.mark_active_channels();
    }

    /// Keep channel retirement aware of failures caught by nested relays.
    /// Only the failure signal is shared, never callback storage or an owner.
    pub(crate) fn with_failure_latch(
        &mut self,
        signal: &Cell<bool>,
        action: impl FnOnce(&mut RecoveryScope<'_>),
    ) {
        if signal.get() {
            self.inherit_failure();
        }
        signal.set(self.has_failure());
        let latch = FailureLatch {
            signal,
            parent: self.channels,
        };
        let mut child = RecoveryScope {
            owner: self.owner,
            channels: Some(&latch),
            class: self.class,
        };
        struct MarkOnUnwind<'a, 'b> {
            channels: Option<&'a FailureLatch<'b>>,
            completed: bool,
        }
        impl Drop for MarkOnUnwind<'_, '_> {
            fn drop(&mut self) {
                if !self.completed {
                    let mut channel = self.channels;
                    while let Some(latch) = channel {
                        latch.signal.set(true);
                        channel = latch.parent;
                    }
                }
            }
        }
        let mut guard = MarkOnUnwind {
            channels: child.channels,
            completed: false,
        };
        action(&mut child);
        guard.completed = true;
    }

    fn mark_active_channels(&self) {
        let mut channel = self.channels;
        while let Some(latch) = channel {
            latch.signal.set(true);
            channel = latch.parent;
        }
    }

    /// Open the outermost scope of a delivery that does not run inside a
    /// foundation channel, such as a custom source notifying its own observers.
    ///
    /// Every panic inside `delivery` is caught; once it returns, the first
    /// failure resumes on the caller.
    pub fn boundary(delivery: impl FnOnce(&mut RecoveryScope<'_>)) {
        let mut recovery = PanicRecovery::new();
        recovery.run_with(delivery);
        recovery.finish();
    }

    /// Run user code, catching a panic into this delivery's custody instead of
    /// unwinding through the caller.
    pub fn run(&mut self, action: impl FnOnce()) {
        self.run_with(|_| action());
    }

    /// [`run`](Self::run) for code that forwards the scope to nested deliveries.
    pub fn run_with(&mut self, action: impl FnOnce(&mut RecoveryScope<'_>)) {
        self.run_classified(self.class, action);
    }

    /// Own `caught` as this delivery's failure, with where it was raised.
    pub(crate) fn capture(&mut self, caught: CaughtPanic) {
        let (payload, location) = caught.into_parts();
        let class = self.class;
        self.capture_owned(CapturedFailure::Authoritative { payload, class }, location);
    }

    /// Whether this delivery, or an enclosing one, already holds a failure.
    #[must_use]
    pub fn has_failure(&self) -> bool {
        self.owner.has_failure()
    }

    /// Drop `value` inside this delivery's custody. A destructor that panics
    /// is a competing failure; one that panics while the thread unwinds
    /// aborts, as in std (ADR-0281).
    pub fn retire<T>(&mut self, value: T) {
        self.run_classified(FailureClass::Unknown, |_| drop(value));
    }
}
