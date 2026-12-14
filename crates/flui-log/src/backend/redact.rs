//! The redaction stage that sits in front of every device sink.
//!
//! [`RedactLayer`] wraps a sink and re-records events, span attributes, and
//! late span records with each field classified by
//! [`FieldPrivacy::classify`](crate::privacy::FieldPrivacy::classify) before
//! the sink sees them. The sink itself stays policy-free: logcat and the Apple
//! layer render whatever values arrive, and what arrives for a private field
//! is the [`REDACTED_VALUE`] placeholder rather than the value.
//!
//! Enforcing the policy *here*, rather than inside each sink's renderer, is
//! what makes it one mechanism instead of a per-sink convention: a new device
//! sink gets the contract by being constructed wrapped, and a field can only
//! bypass classification by not being a `tracing` field at all.
//!
//! A payload is classified first by name, kind and origin alone, rendering
//! nothing. When no field is private the original event or attribute set is
//! forwarded untouched — typed values, message `Arguments`, and parent linkage
//! all reach the sink exactly as recorded, and each value is rendered once, by
//! the sink. Synthesis happens only on the paths where a value must be
//! replaced, and the synthesized payload keeps the original callsite metadata,
//! field order, scalar types, and explicit / contextual / root parent kind.
//!
//! Compiled on **every** target for the same reason as [`super::record`]: only
//! the sinks it wraps are target-gated, so the behaviour is covered by unit
//! tests that run on the ordinary CI host.

// Wrapped only by the Android and Apple sinks in a shipped build; the unit
// tests exercise it on every target. Same reasoning as `logcat.rs`.
#![cfg_attr(
    not(any(
        target_os = "android",
        target_os = "ios",
        all(target_os = "macos", feature = "apple-unified-logging")
    )),
    allow(
        dead_code,
        reason = "compiled on every target so the logic stays testable"
    )
)]

use core::fmt;
use std::borrow::Cow;
use std::thread::ThreadId;

use flui_foundation::sync::CrossThreadMutex;
use tracing::callsite::Identifier;
use tracing::field::{DebugValue, Field, Value, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Metadata, Subscriber};
use tracing_log::NormalizeEvent as _;
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use crate::privacy::{EventOrigin, FieldKind, FieldPrivacy, REDACTED_VALUE};

/// Capacity of the synthesized value set.
///
/// `tracing`'s macros stop well short of this many fields per callsite. If a
/// hand-built event with a redacted field somehow exceeds it, the tail fields
/// are dropped from the forwarded payload — the same shape of loss policy as
/// logcat's NUL truncation: losing the tail is a smaller loss than losing the
/// event, and forwarding the original instead would leak what was meant to be
/// redacted.
const MAX_FIELDS: usize = 32;

/// Upper bound on threads with an in-flight `event_enabled` handoff on one layer.
const MAX_PREPARED_THREADS: usize = 16;

type PreparedEntry = (ThreadId, Identifier, Vec<(Field, Recorded)>);

/// Redacts private fields before `inner` can observe them.
///
/// See the module docs for the contract. The wrapper forwards every other
/// `Layer` callback verbatim, so filtering, span lifecycle, and downcasting
/// behave as if the sink were installed bare.
pub(crate) struct RedactLayer<L> {
    inner: L,
    prepared: CrossThreadMutex<Vec<PreparedEntry>>,
}

impl<L> RedactLayer<L> {
    pub(crate) fn new(inner: L) -> Self {
        Self {
            inner,
            prepared: CrossThreadMutex::new(Vec::new()),
        }
    }
}

// Manual impl: the wrapped sink (e.g. `tracing_oslog::OsLogger`) does not
// implement `Debug`, and the wrapper's identity is what matters here.
impl<L> fmt::Debug for RedactLayer<L> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RedactLayer")
            .finish_non_exhaustive()
    }
}

/// A rendered stand-in that prints without `Debug` quoting.
///
/// Public dynamic values that originally arrived through `record_debug` are
/// replayed through `record_debug` again via this adapter, so a sink cannot
/// tell redaction was in the path; replaying them as strings would change the
/// sink's quoting. `Cow` so the redaction placeholder — the common case on a
/// private-by-default sink — borrows the static literal instead of allocating
/// per redacted field.
struct PreRendered(Cow<'static, str>);

impl fmt::Debug for PreRendered {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One field's value, owned so it can outlive the borrowed visit and be
/// replayed into the synthesized value set with its original `Visit` callback.
enum Recorded {
    I64(i64),
    I128(i128),
    U64(u64),
    U128(u128),
    F64(f64),
    Bool(bool),
    /// Public text that arrived through `record_str`.
    Str(String),
    /// Public text that arrived through `record_debug` (including the
    /// message), or the redaction placeholder.
    Debugged(DebugValue<PreRendered>),
}

impl Recorded {
    fn redacted() -> Self {
        Self::Debugged(tracing::field::debug(PreRendered(Cow::Borrowed(
            REDACTED_VALUE,
        ))))
    }

    fn as_value(&self) -> &dyn Value {
        match self {
            Self::I64(value) => value,
            Self::I128(value) => value,
            Self::U64(value) => value,
            Self::U128(value) => value,
            Self::F64(value) => value,
            Self::Bool(value) => value,
            Self::Str(value) => value,
            Self::Debugged(value) => value,
        }
    }
}

/// Classifies a payload's fields by name, kind and origin without rendering a
/// single value.
///
/// The first of the two passes over a payload. Most payloads hold no private
/// field and reach the sink untouched, so their values are rendered once, by
/// the sink; only a payload this pass finds a private field in is visited
/// again by [`ClassifyingVisitor`], which renders the public values it must
/// replay. A `Debug` implementation therefore runs once per value whichever
/// path the payload takes.
///
/// It overrides the same `Visit` callbacks as [`ClassifyingVisitor`], so both
/// passes see the same kind for every field.
struct PrivacyScan {
    origin: EventOrigin,
    found_private: bool,
}

impl PrivacyScan {
    /// Whether `record` reports a field that classifies as private.
    fn finds_private(origin: EventOrigin, record: impl FnOnce(&mut Self)) -> bool {
        let mut scan = Self {
            origin,
            found_private: false,
        };
        record(&mut scan);
        scan.found_private
    }

    fn note(&mut self, field: &Field, kind: FieldKind) {
        if !self.found_private {
            self.found_private =
                FieldPrivacy::classify(field.name(), kind, self.origin) == FieldPrivacy::Private;
        }
    }
}

impl Visit for PrivacyScan {
    fn record_i64(&mut self, field: &Field, _value: i64) {
        self.note(field, FieldKind::Scalar);
    }

    fn record_i128(&mut self, field: &Field, _value: i128) {
        self.note(field, FieldKind::Scalar);
    }

    fn record_u64(&mut self, field: &Field, _value: u64) {
        self.note(field, FieldKind::Scalar);
    }

    fn record_u128(&mut self, field: &Field, _value: u128) {
        self.note(field, FieldKind::Scalar);
    }

    fn record_f64(&mut self, field: &Field, _value: f64) {
        self.note(field, FieldKind::Scalar);
    }

    fn record_bool(&mut self, field: &Field, _value: bool) {
        self.note(field, FieldKind::Scalar);
    }

    fn record_str(&mut self, field: &Field, _value: &str) {
        self.note(field, FieldKind::Dynamic);
    }

    // `record_error` and `record_bytes` funnel here through `Visit`'s default
    // methods, as they do for `ClassifyingVisitor`.
    fn record_debug(&mut self, field: &Field, _value: &dyn fmt::Debug) {
        self.note(field, FieldKind::Dynamic);
    }
}

/// Records every field of a payload [`PrivacyScan`] found a private field in,
/// with each private value replaced by the placeholder.
struct ClassifyingVisitor {
    origin: EventOrigin,
    entries: Vec<(Field, Recorded)>,
}

impl ClassifyingVisitor {
    fn for_origin(origin: EventOrigin) -> Self {
        Self {
            origin,
            entries: Vec::new(),
        }
    }

    fn scalar(&mut self, field: &Field, value: Recorded) {
        let recorded = match FieldPrivacy::classify(field.name(), FieldKind::Scalar, self.origin) {
            FieldPrivacy::Public => value,
            FieldPrivacy::Private => Recorded::redacted(),
        };
        self.entries.push((field.clone(), recorded));
    }

    /// `render` is deferred so a redacted value is never even formatted.
    fn dynamic(&mut self, field: &Field, render: impl FnOnce() -> Recorded) {
        let recorded = match FieldPrivacy::classify(field.name(), FieldKind::Dynamic, self.origin) {
            FieldPrivacy::Public => render(),
            FieldPrivacy::Private => Recorded::redacted(),
        };
        self.entries.push((field.clone(), recorded));
    }
}

impl Visit for ClassifyingVisitor {
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.scalar(field, Recorded::I64(value));
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.scalar(field, Recorded::I128(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.scalar(field, Recorded::U64(value));
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.scalar(field, Recorded::U128(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.scalar(field, Recorded::F64(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.scalar(field, Recorded::Bool(value));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.dynamic(field, || Recorded::Str(value.to_owned()));
    }

    // `record_error` and `record_bytes` funnel here through `Visit`'s default
    // methods, so every free-form representation lands in the dynamic bucket.
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.dynamic(field, || {
            Recorded::Debugged(tracing::field::debug(PreRendered(Cow::Owned(format!(
                "{value:?}"
            )))))
        });
    }
}

/// Build the synthesized value set over `metadata`'s field set and hand it to
/// `then`.
///
/// The value set borrows the classified entries, so it can only exist inside a
/// callback.
fn with_value_set<R>(
    metadata: &'static Metadata<'static>,
    entries: &[(Field, Recorded)],
    then: impl FnOnce(&tracing::field::ValueSet<'_>) -> R,
) -> R {
    let (pad_field, _) = entries
        .first()
        .expect("BUG: a payload was synthesized although no field was classified");

    // Unused slots pair a real field with `None`, which `ValueSet` skips.
    let pairs: [(&Field, Option<&dyn Value>); MAX_FIELDS] =
        core::array::from_fn(|index| match entries.get(index) {
            Some((field, value)) => (field, Some(value.as_value())),
            None => (pad_field, None),
        });

    then(&metadata.fields().value_set(&pairs))
}

fn classify_event(event: &Event<'_>) -> Option<Vec<(Field, Recorded)>> {
    // `is_log` matches on the bridge's callsite identity, so a first-party
    // event cannot impersonate its way to a different message default.
    let origin = if event.is_log() {
        EventOrigin::LogBridge
    } else {
        EventOrigin::Native
    };
    if !PrivacyScan::finds_private(origin, |scan| event.record(scan)) {
        return None;
    }
    let mut visitor = ClassifyingVisitor::for_origin(origin);
    event.record(&mut visitor);
    Some(visitor.entries)
}

fn dispatch_redacted_event<S, R>(
    event: &Event<'_>,
    entries: &[(Field, Recorded)],
    context: Context<'_, S>,
    call: impl FnOnce(&Event<'_>, Context<'_, S>) -> R,
) -> R
where
    S: Subscriber,
{
    with_value_set(event.metadata(), entries, |values| {
        if event.is_contextual() {
            call(&Event::new(event.metadata(), values), context)
        } else {
            // An explicit parent is preserved; `None` reconstructs a root
            // event (`Event::new_child_of(None, ..)` builds `Parent::Root`).
            call(
                &Event::new_child_of(event.parent().cloned(), event.metadata(), values),
                context,
            )
        }
    })
}

impl<S, L> Layer<S> for RedactLayer<L>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    L: Layer<S>,
{
    fn on_register_dispatch(&self, subscriber: &tracing::Dispatch) {
        self.inner.on_register_dispatch(subscriber);
    }

    fn on_layer(&mut self, subscriber: &mut S) {
        self.inner.on_layer(subscriber);
    }

    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        self.inner.register_callsite(metadata)
    }

    fn enabled(&self, metadata: &Metadata<'_>, context: Context<'_, S>) -> bool {
        self.inner.enabled(metadata, context)
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        self.inner.max_level_hint()
    }

    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        // Spans cannot arrive through the `log` bridge — `log` has no spans —
        // so span payloads are always first-party.
        if !PrivacyScan::finds_private(EventOrigin::Native, |scan| attributes.record(scan)) {
            self.inner.on_new_span(attributes, id, context);
            return;
        }

        let mut visitor = ClassifyingVisitor::for_origin(EventOrigin::Native);
        attributes.record(&mut visitor);

        with_value_set(attributes.metadata(), &visitor.entries, |values| {
            let redacted = if attributes.is_contextual() {
                Attributes::new(attributes.metadata(), values)
            } else if let Some(parent) = attributes.parent() {
                Attributes::child_of(parent.clone(), attributes.metadata(), values)
            } else {
                Attributes::new_root(attributes.metadata(), values)
            };
            self.inner.on_new_span(&redacted, id, context);
        });
    }

    fn on_record(&self, span: &Id, values: &Record<'_>, context: Context<'_, S>) {
        if !PrivacyScan::finds_private(EventOrigin::Native, |scan| values.record(scan)) {
            self.inner.on_record(span, values, context);
            return;
        }

        // `Record` carries no metadata; the span's own field set is the one
        // its fields belong to. A missing span cannot be synthesized against,
        // and forwarding the original would leak the value that was just
        // classified private — so the record is dropped, mirroring the
        // "loss beats leak" policy above.
        let Some(metadata) = context.span(span).map(|span_ref| span_ref.metadata()) else {
            return;
        };

        let mut visitor = ClassifyingVisitor::for_origin(EventOrigin::Native);
        values.record(&mut visitor);

        with_value_set(metadata, &visitor.entries, |value_set| {
            self.inner.on_record(span, &Record::new(value_set), context);
        });
    }

    fn on_follows_from(&self, span: &Id, follows: &Id, context: Context<'_, S>) {
        self.inner.on_follows_from(span, follows, context);
    }

    fn event_enabled(&self, event: &Event<'_>, context: Context<'_, S>) -> bool {
        let tid = std::thread::current().id();
        self.prepared
            .lock()
            .retain(|(thread_id, _, _)| *thread_id != tid);
        let Some(entries) = classify_event(event) else {
            return self.inner.event_enabled(event, context);
        };
        let enabled = dispatch_redacted_event(event, &entries, context, |redacted, ctx| {
            self.inner.event_enabled(redacted, ctx)
        });
        if enabled {
            let callsite = event.metadata().callsite();
            let mut prepared = self.prepared.lock();
            prepared.retain(|(thread_id, _, _)| *thread_id != tid);
            if prepared.len() >= MAX_PREPARED_THREADS {
                prepared.remove(0);
            }
            prepared.push((tid, callsite, entries));
        }
        enabled
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let tid = std::thread::current().id();
        let callsite = event.metadata().callsite();
        let prepared = {
            let mut slots = self.prepared.lock();
            slots
                .iter()
                .position(|(thread_id, site, _)| *thread_id == tid && *site == callsite)
                .map(|idx| slots.remove(idx).2)
        };
        let entries = if let Some(entries) = prepared {
            entries
        } else {
            let Some(entries) = classify_event(event) else {
                self.inner.on_event(event, context);
                return;
            };
            entries
        };
        dispatch_redacted_event(event, &entries, context, |redacted, ctx| {
            self.inner.on_event(redacted, ctx);
        });
    }

    fn on_enter(&self, id: &Id, context: Context<'_, S>) {
        self.inner.on_enter(id, context);
    }

    fn on_exit(&self, id: &Id, context: Context<'_, S>) {
        self.inner.on_exit(id, context);
    }

    fn on_close(&self, id: Id, context: Context<'_, S>) {
        self.inner.on_close(id, context);
    }

    fn on_id_change(&self, old: &Id, new: &Id, context: Context<'_, S>) {
        self.inner.on_id_change(old, new, context);
    }

    #[expect(
        unsafe_code,
        reason = "forwards tracing-subscriber's type-erased layer lookup without changing the pointer"
    )]
    unsafe fn downcast_raw(&self, id: core::any::TypeId) -> Option<*const ()> {
        // SAFETY: the inner layer owns the downcast contract; this wrapper
        // returns its pointer unchanged and does not dereference it.
        unsafe { self.inner.downcast_raw(id) }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tracing::span::Id;
    use tracing_subscriber::Registry;
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::*;

    /// What a wrapped sink observed for one field, preserving the `Visit`
    /// callback the value arrived through — the oracle for "scalars stay
    /// typed" and "redaction replaces the value, not the callback".
    #[derive(Debug, Clone, PartialEq)]
    enum Seen {
        I64(i64),
        I128(i128),
        U64(u64),
        U128(u128),
        F64(f64),
        Bool(bool),
        Str(String),
        Debugged(String),
    }

    #[derive(Default)]
    struct SeenVisitor(Vec<(String, Seen)>);

    impl Visit for SeenVisitor {
        fn record_i64(&mut self, field: &Field, value: i64) {
            self.0.push((field.name().to_owned(), Seen::I64(value)));
        }
        fn record_i128(&mut self, field: &Field, value: i128) {
            self.0.push((field.name().to_owned(), Seen::I128(value)));
        }
        fn record_u64(&mut self, field: &Field, value: u64) {
            self.0.push((field.name().to_owned(), Seen::U64(value)));
        }
        fn record_u128(&mut self, field: &Field, value: u128) {
            self.0.push((field.name().to_owned(), Seen::U128(value)));
        }
        fn record_f64(&mut self, field: &Field, value: f64) {
            self.0.push((field.name().to_owned(), Seen::F64(value)));
        }
        fn record_bool(&mut self, field: &Field, value: bool) {
            self.0.push((field.name().to_owned(), Seen::Bool(value)));
        }
        fn record_str(&mut self, field: &Field, value: &str) {
            self.0
                .push((field.name().to_owned(), Seen::Str(value.to_owned())));
        }
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            self.0.push((
                field.name().to_owned(),
                Seen::Debugged(format!("{value:?}")),
            ));
        }
    }

    /// The `(name, value)` pairs one payload delivered to the sink.
    type SeenFields = Vec<(String, Seen)>;

    #[derive(Debug, Clone, PartialEq)]
    struct CapturedEvent {
        fields: SeenFields,
        explicit_parent: Option<Id>,
        is_contextual: bool,
    }

    /// Stand-in sink recording exactly what crossed the redaction stage.
    #[derive(Clone, Default)]
    struct CaptureSink {
        events: Arc<CrossThreadMutex<Vec<CapturedEvent>>>,
        span_attributes: Arc<CrossThreadMutex<Vec<SeenFields>>>,
        span_records: Arc<CrossThreadMutex<Vec<SeenFields>>>,
    }

    impl CaptureSink {
        fn events(&self) -> Vec<CapturedEvent> {
            self.events.lock().clone()
        }
    }

    impl<S> Layer<S> for CaptureSink
    where
        S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    {
        fn on_new_span(&self, attributes: &Attributes<'_>, _id: &Id, _context: Context<'_, S>) {
            let mut visitor = SeenVisitor::default();
            attributes.record(&mut visitor);
            self.span_attributes.lock().push(visitor.0);
        }

        fn on_record(&self, _span: &Id, values: &Record<'_>, _context: Context<'_, S>) {
            let mut visitor = SeenVisitor::default();
            values.record(&mut visitor);
            self.span_records.lock().push(visitor.0);
        }

        fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
            let mut visitor = SeenVisitor::default();
            event.record(&mut visitor);
            self.events.lock().push(CapturedEvent {
                fields: visitor.0,
                explicit_parent: event.parent().cloned(),
                is_contextual: event.is_contextual(),
            });
        }
    }

    /// Run `emit` with a redaction-wrapped capture sink installed
    /// thread-locally, exactly the shape the device sinks are constructed in.
    fn behind_redaction(emit: impl FnOnce()) -> CaptureSink {
        let capture = CaptureSink::default();
        let subscriber = Registry::default().with(RedactLayer::new(capture.clone()));
        tracing::subscriber::with_default(subscriber, emit);
        capture
    }

    fn field<'event>(event: &'event CapturedEvent, name: &str) -> &'event Seen {
        &event
            .fields
            .iter()
            .find(|(field_name, _)| field_name == name)
            .unwrap_or_else(|| panic!("field `{name}` missing from {event:?}"))
            .1
    }

    /// `Seen::Debugged("<private>")` without repeating the literal in every
    /// assertion.
    fn redacted() -> Seen {
        Seen::Debugged(REDACTED_VALUE.to_owned())
    }

    fn the_private_marker_wins_over_the_public_marker() {
        // `a.public.private` ends with `.private`, and only the trailing
        // segment is the marker; deny beats allow when both could match.
        assert_eq!(
            FieldPrivacy::classify("a.public.private", FieldKind::Scalar, EventOrigin::Native),
            FieldPrivacy::Private
        );
    }

    fn a_dynamic_string_field_is_redacted_by_default() {
        let capture = behind_redaction(|| {
            tracing::info!(path = "/home/user/secret.txt", "asset loaded");
        });

        let events = capture.events();
        assert_eq!(events.len(), 1, "exactly one event: {events:?}");
        assert_eq!(*field(&events[0], "path"), redacted());
        assert_eq!(
            *field(&events[0], "message"),
            Seen::Debugged("asset loaded".to_owned()),
            "the message is the format-string analogue and stays published"
        );
    }

    fn a_public_marker_publishes_a_dynamic_field_verbatim() {
        let capture = behind_redaction(|| {
            tracing::info!(phase.public = "commit", detail.public = ?(1, 2), "ok");
        });

        let events = capture.events();
        let event = &events[0];
        assert_eq!(
            *field(event, "phase.public"),
            Seen::Str("commit".to_owned()),
            "an opted-in string must arrive through record_str, unchanged"
        );
        assert_eq!(
            *field(event, "detail.public"),
            Seen::Debugged("(1, 2)".to_owned()),
            "an opted-in debug value must keep its record_debug rendering"
        );
    }

    fn a_bridged_log_message_is_redacted_by_default() {
        // Writes the process-global `log` logger slot — the only unit test in
        // this crate that touches it (the `tests/` bridge scenarios each own a
        // separate process, per the one-slot-scenario-per-binary rule).
        tracing_log::log::set_boxed_logger(Box::new(tracing_log::LogTracer::new()))
            .expect("BUG: no other unit test may claim the `log` logger slot");
        tracing_log::log::set_max_level(tracing_log::log::LevelFilter::Info);

        let capture = behind_redaction(|| {
            tracing_log::log::info!(
                target: "third_party_dep",
                "loading {}",
                "/home/user/secret.txt"
            );
        });

        let events = capture.events();
        assert_eq!(
            events.len(),
            1,
            "the bridged record must arrive: {events:?}"
        );
        let event = &events[0];
        assert_eq!(
            *field(event, "message"),
            redacted(),
            "a bridged message is third-party interpolated text; the \
             fields-not-messages rule does not bind a dependency, so the \
             message is the leak channel and must not publish"
        );
        assert_eq!(
            *field(event, "log.target"),
            Seen::Str("third_party_dep".to_owned()),
            "the normalization fields must keep passing so the logcat tag survives"
        );
    }

    /// A `Debug` value that counts how often it is rendered.
    struct CountsRenders<'count>(&'count core::cell::Cell<u32>);

    impl fmt::Debug for CountsRenders<'_> {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.set(self.0.get() + 1);
            formatter.write_str("rendered")
        }
    }

    fn a_public_debug_value_is_rendered_once_with_no_private_sibling() {
        let renders = core::cell::Cell::new(0);
        let capture = behind_redaction(|| {
            tracing::info!(state.public = ?CountsRenders(&renders), frame = 7_u64, "tick");
        });

        let events = capture.events();
        assert_eq!(events.len(), 1, "exactly one event: {events:?}");
        assert_eq!(
            *field(&events[0], "state.public"),
            Seen::Debugged("rendered".to_owned())
        );
        assert_eq!(
            renders.get(),
            1,
            "a payload with nothing to redact is rendered by the sink alone"
        );
    }

    fn a_public_debug_value_is_rendered_once_beside_a_private_one() {
        let renders = core::cell::Cell::new(0);
        let capture = behind_redaction(|| {
            tracing::info!(state.public = ?CountsRenders(&renders), path = "/home/u", "tick");
        });

        let events = capture.events();
        assert_eq!(events.len(), 1, "exactly one event: {events:?}");
        assert_eq!(*field(&events[0], "path"), redacted());
        assert_eq!(
            *field(&events[0], "state.public"),
            Seen::Debugged("rendered".to_owned())
        );
        assert_eq!(
            renders.get(),
            1,
            "the synthesized payload replays the one rendering the redaction pass made"
        );
    }

    fn event_enabled_redacts_private_fields_before_inner_layer_observes_them() {
        #[derive(Clone, Default)]
        struct EnabledInspectingSink {
            enabled_events: Arc<CrossThreadMutex<Vec<CapturedEvent>>>,
        }
        impl<S> Layer<S> for EnabledInspectingSink
        where
            S: Subscriber + for<'lookup> LookupSpan<'lookup>,
        {
            fn event_enabled(&self, event: &Event<'_>, _context: Context<'_, S>) -> bool {
                let mut visitor = SeenVisitor::default();
                event.record(&mut visitor);
                self.enabled_events.lock().push(CapturedEvent {
                    fields: visitor.0,
                    explicit_parent: event.parent().cloned(),
                    is_contextual: event.is_contextual(),
                });
                true
            }
        }

        let probe = EnabledInspectingSink::default();
        let subscriber = Registry::default().with(RedactLayer::new(probe.clone()));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(path = "/home/alice/.ssh/id_ed25519", "probed");
        });

        let enabled = probe.enabled_events.lock().clone();
        assert_eq!(enabled.len(), 1, "event_enabled observed once: {enabled:?}");
        assert_eq!(
            *field(&enabled[0], "path"),
            redacted(),
            "RedactLayer::event_enabled must not leak unredacted private fields to inner layers"
        );
    }

    #[test]
    fn redaction_contract() {
        crate::test_support::run_cases(&[
            (
                "the private marker wins over the public marker",
                the_private_marker_wins_over_the_public_marker,
            ),
            (
                "a dynamic string field is redacted by default",
                a_dynamic_string_field_is_redacted_by_default,
            ),
            (
                "a public marker publishes a dynamic field verbatim",
                a_public_marker_publishes_a_dynamic_field_verbatim,
            ),
            (
                "a bridged log message is redacted by default",
                a_bridged_log_message_is_redacted_by_default,
            ),
            (
                "a public Debug value is rendered once with no private sibling",
                a_public_debug_value_is_rendered_once_with_no_private_sibling,
            ),
            (
                "a public Debug value is rendered once beside a private one",
                a_public_debug_value_is_rendered_once_beside_a_private_one,
            ),
            (
                "event_enabled redacts private fields before inner layer observes them",
                event_enabled_redacts_private_fields_before_inner_layer_observes_them,
            ),
        ]);
    }
}
