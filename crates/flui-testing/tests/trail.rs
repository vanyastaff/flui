//! What the trail and its log say of the code that runs in a window (ADR-0496), and what of the
//! application runs whatever the log's subscriber does.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use flui_foundation::PresentationId;
use flui_foundation::trail::{Query, Ran, TRAIL_TARGET, Trail, WindowTrail, is_framework_type};
use flui_testing::log_capture::{capture, disarm_interest_cache};
use flui_view::__runtime::BuildOwner;
use flui_view::handler::Handler;
use tracing::subscriber::Interest;
use tracing::{Level, Metadata, span};

/// A window's owner whose graph adds to the trail beside it.
fn followed() -> (BuildOwner, Trail) {
    let owner = BuildOwner::new();
    let trail = Trail::new();
    owner.set_trail(WindowTrail::new(trail.clone(), PresentationId::new(1)));
    (owner, trail)
}

/// The lines of this file whose handlers `trail` names, in order.
fn handlers(trail: &Trail) -> Vec<u32> {
    let reading = trail.read(&Query {
        since: 0,
        until: None,
        window: None,
        framework: false,
        max_entries: usize::MAX,
    });
    let entries = reading.entries.iter();
    entries
        .filter(|entry| matches!(entry.ran, Ran::Handler { .. }))
        .map(|entry| entry.place.as_ref().expect("a place").line)
        .collect()
}

/// A closure the application opens a write with, as a timer of its own does, is a handler: named
/// before it runs, so one that panics before its first write is in the trail.
#[test]
fn a_write_the_application_opens_is_named_before_it_runs() {
    let (owner, trail) = followed();
    let source = owner.writer_source();

    let line = line!() + 1;
    source.write(|_ctx| assert_eq!(handlers(&trail), [line], "named as it runs"));
    assert_eq!(handlers(&trail), [line], "and once");

    let line = line!() + 2;
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        source.write(|_ctx| panic!("before any write"));
    }));
    assert!(panicked.is_err());
    assert_eq!(handlers(&trail).last(), Some(&line));
}

/// A person who asks for the trail's target reads the application's code at DEBUG, with its place,
/// and the framework's own a level below.
#[test]
fn the_log_says_the_applications_code_at_debug_and_the_frameworks_at_trace() {
    let owner = BuildOwner::new();
    let source = owner.writer_source();
    let line = line!() + 2;
    let ((), log) = capture(|| {
        source.write(|ctx| {
            // Any function of the framework is one of its callbacks by name.
            let _ = Handler::new(is_framework_type).enter(ctx);
        });
    });

    let said = log
        .records()
        .iter()
        .filter(|record| record.target == TRAIL_TARGET);
    let said: Vec<_> = said
        .map(|record| (record.level, record.message.as_str()))
        .collect();
    let [(Level::DEBUG, own), (Level::TRACE, frameworks)] = said[..] else {
        panic!("one line each, not {said:?}");
    };
    assert!(
        own.starts_with("handler ") && own.contains("the_log_says"),
        "{own}"
    );
    assert_eq!(
        frameworks,
        "handler flui_foundation::trail::is_framework_type"
    );
    let place = log.records().iter().find(|record| record.message == own);
    let place = place
        .and_then(|record| record.field("at"))
        .expect("a place");
    assert!(place.contains(&format!("trail.rs:{line}:")), "{place}");
}

/// Panics as it is asked whether it takes an event of the trail.
struct PanicsWhenAsked;

impl tracing::Subscriber for PanicsWhenAsked {
    /// Asked at each event, not once as the callsite is registered: `tracing` registers it under a
    /// lock of the process, which a panic there would poison for every other test.
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        assert_ne!(metadata.target(), TRAIL_TARGET, "a filter that panics");
        false
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}

    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}

    fn event(&self, _: &tracing::Event<'_>) {}

    fn enter(&self, _: &span::Id) {}

    fn exit(&self, _: &span::Id) {}
}

/// A subscriber that panics as it is asked keeps the handler neither from running nor from the
/// trail.
#[test]
fn a_subscriber_that_panics_keeps_no_handler_from_running() {
    disarm_interest_cache();
    let (owner, trail) = followed();
    let source = owner.writer_source();
    let ran = Cell::new(false);
    let line = line!() + 2;
    tracing::subscriber::with_default(PanicsWhenAsked, || {
        source.write(|_ctx| ran.set(true));
    });
    assert!(ran.get(), "the application's code ran");
    assert_eq!(handlers(&trail), [line]);
}
