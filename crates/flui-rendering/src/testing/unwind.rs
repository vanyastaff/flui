//! A frame that unwinds out of the pipeline, for a test of what a pass that unwinds leaves: a
//! `tracing` subscriber that panics once. No render object's paint does since a paint panic is
//! contained in its node (ADR-0478); a subscriber is user code the walk reports to outside it.

use std::sync::atomic::{AtomicBool, Ordering};

/// What makes the subscriber of [`unwinds_under`] panic.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum Trigger {
    /// A span with this name opens.
    SpanOpens(&'static str),
    /// An event at this level comes from this module.
    Event {
        /// The module the event comes from.
        target: &'static str,
        /// The event's level.
        level: tracing::Level,
    },
    /// An event whose message begins with this text: one event of a module that reports
    /// several at one level.
    Message(&'static str),
}

/// The paint pass's report of the patch it staged: it comes after the walk and before the pass
/// commits anything, so a panic there leaves the pass uncommitted and its queue kept.
pub const PATCH_STAGED: Trigger = Trigger::Event {
    target: "flui_rendering::pipeline::owner::paint",
    level: tracing::Level::DEBUG,
};

/// A subscriber that panics the first time its trigger fires, and never again: a second panic
/// while the first unwinds would abort.
struct PanicsOnce {
    trigger: Trigger,
    armed: AtomicBool,
}

impl PanicsOnce {
    fn fires(&self) -> bool {
        self.armed.swap(false, Ordering::SeqCst)
    }
}

impl tracing::Subscriber for PanicsOnce {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }
    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        if let Trigger::SpanOpens(name) = self.trigger
            && attributes.metadata().name() == name
            && self.fires()
        {
            panic!("a subscriber that cannot open {name}");
        }
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let fires = match self.trigger {
            Trigger::Event { target, level } => {
                event.metadata().target() == target && *event.metadata().level() == level
            }
            Trigger::Message(text) => {
                let mut message = MessageStart { text, found: false };
                event.record(&mut message);
                message.found
            }
            Trigger::SpanOpens(_) => false,
        };
        if fires && self.fires() {
            panic!(
                "a subscriber that cannot report {:?}",
                event.metadata().name()
            );
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Runs `frame` under a subscriber that panics once on `trigger`, and returns what `frame`
/// returns: a frame whose caller contains the panic, as a UI runtime contains one that escapes
/// a frame segment and drops the frame.
pub fn panics_once_under<R>(trigger: Trigger, frame: impl FnOnce() -> R) -> R {
    let subscriber = PanicsOnce {
        trigger,
        armed: AtomicBool::new(true),
    };
    // A second dispatcher keeps the callsites' interest from being cached against another
    // thread's empty default.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let answer = tracing::subscriber::with_default(subscriber, || {
        tracing::callsite::rebuild_interest_cache();
        frame()
    });
    tracing::callsite::rebuild_interest_cache();
    answer
}

/// Runs `frame` under a subscriber that panics once on `trigger`, and expects that panic to
/// reach the caller.
pub fn unwinds_under<R>(trigger: Trigger, frame: impl FnOnce() -> R) {
    let unwound = panics_once_under(trigger, || flui_foundation::panic::catch(frame));
    match unwound {
        Ok(_) => panic!("the subscriber's panic goes on to the caller"),
        Err(caught) => drop(caught),
    }
}

/// Whether an event's message begins with `text`.
struct MessageStart {
    text: &'static str,
    found: bool,
}

impl tracing::field::Visit for MessageStart {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.found = value.starts_with(self.text);
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.found = format!("{value:?}").starts_with(self.text);
        }
    }
}
