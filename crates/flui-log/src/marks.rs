//! The layer that adds `mark!` lines to the trail a development agent reads (ADR-0496 §3).
//!
//! [`setup`](crate::setup) installs it beside the platform's sink in a build with debug assertions.
//! An application that installs a subscriber of its own adds [`layer`] to it, or an agent is told
//! that marks are not captured:
//!
//! ```rust,no_run
//! use tracing_subscriber::layer::SubscriberExt as _;
//! use tracing_subscriber::util::SubscriberInitExt as _;
//!
//! tracing_subscriber::registry()
//!     .with(tracing_subscriber::fmt::layer())
//!     .with(flui_log::marks::layer())
//!     .init();
//! ```
//!
//! The layer makes the trail and holds it; whoever serves an agent takes it from the subscriber in
//! force ([`trail`]), so nothing of it is a global of FLUI's.

use std::fmt;

use flui_foundation::trail::{MARK_TARGET, Place, Trail, TrailStep, mark_text};
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{Filtered, Targets};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

/// Adds the events of [`MARK_TARGET`] to its [`Trail`].
#[derive(Debug)]
pub struct Marks {
    trail: Trail,
}

/// The layer, with a trail of its own, taking marks alone whatever another layer's filter admits.
#[must_use]
pub fn layer<S>() -> Filtered<Marks, Targets, S>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    let marks = Targets::new().with_target(MARK_TARGET, LevelFilter::INFO);
    Marks {
        trail: Trail::taking_marks(),
    }
    .with_filter(marks)
}

/// The trail of the layer in the calling thread's subscriber; `None` where it has none.
#[must_use]
pub fn trail() -> Option<Trail> {
    tracing::dispatcher::get_default(|subscriber| {
        subscriber
            .downcast_ref::<Marks>()
            .map(|marks| marks.trail.clone())
    })
}

impl<S: Subscriber> Layer<S> for Marks {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut mark_text = MarkText::default();
        event.record(&mut mark_text);
        let metadata = event.metadata();
        // An event a program writes to the target itself has its place in its own metadata.
        let place = mark_text.place.or_else(|| {
            Some(Place {
                file: metadata.file()?.into(),
                line: metadata.line()?,
                column: 1,
            })
        });
        // The values were written out above, so no code of the application runs in the trail.
        let text = mark_text.text.into();
        self.trail.add(None, place, TrailStep::Mark { text });
    }
}

/// What a mark's event says.
#[derive(Default)]
struct MarkText {
    text: String,
    place: Option<Place>,
}

impl Visit for MarkText {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        match field.name() {
            "message" => self.text = mark_text(format_args!("{value:?}")),
            "at" => self.place = Place::parse(&mark_text(format_args!("{value:?}"))),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::trail::{Query, TrailStep};
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::filter::LevelFilter;
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::{layer, trail};

    fn marks_of(trail: &flui_foundation::trail::Trail) -> Vec<(Option<u32>, String)> {
        let reading = trail.read(&Query {
            since: 0,
            until: None,
            window: None,
            framework: true,
            max_entries: usize::MAX,
        });
        let entries = reading.entries.into_iter();
        entries
            .map(|entry| match entry.trail_step {
                TrailStep::Mark { text } => (entry.place.map(|place| place.line), text.to_string()),
                other => panic!("a mark, not {other:?}"),
            })
            .collect()
    }

    /// The layer in force is found, takes marks alone, and takes them where the sink beside it
    /// shows nothing below an error.
    #[test]
    fn it_takes_marks_whatever_the_sink_shows() {
        crate::testing::disarm_interest_cache();
        // Without the time of a record: Miri, which runs this test too, reads no clock.
        let sink = tracing_subscriber::fmt::layer()
            .without_time()
            .with_filter(LevelFilter::ERROR);
        let subscriber = tracing_subscriber::registry().with(sink).with(layer());
        tracing::subscriber::with_default(subscriber, || {
            let count = 4;
            flui_foundation::mark!(count);
            tracing::error!("not a mark");
            tracing::info!(target: "flui.mark", "by hand");
            let trail = trail().expect("the subscriber has the layer");
            assert!(trail.takes_marks());
            let line = line!();
            assert_eq!(
                marks_of(&trail),
                [
                    (Some(line - 5), "count = 4".to_owned()),
                    (Some(line - 3), "by hand".to_owned()),
                ]
            );
        });
    }

    #[test]
    fn a_subscriber_without_it_has_no_trail() {
        let subscriber = tracing_subscriber::registry().with(tracing_subscriber::fmt::layer());
        tracing::subscriber::with_default(subscriber, || assert!(trail().is_none()));
    }

    /// A value whose `Debug` marks something, or panics, stops neither: nothing is locked while a
    /// value is written out.
    #[test]
    fn a_value_that_marks_or_panics_as_it_is_written_out_leaves_the_trail_whole() {
        struct Marks;
        impl std::fmt::Debug for Marks {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                flui_foundation::mark!("inside");
                f.write_str("outside")
            }
        }
        struct Panics;
        impl std::fmt::Debug for Panics {
            fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                panic!("a value that cannot be shown");
            }
        }
        crate::testing::disarm_interest_cache();
        let subscriber = tracing_subscriber::registry().with(layer());
        tracing::subscriber::with_default(subscriber, || {
            let value = Marks;
            flui_foundation::mark!(value);
            drop(flui_foundation::panic::catch(|| {
                flui_foundation::mark!(Panics);
            }));
            flui_foundation::mark!();
            let texts: Vec<String> = marks_of(&trail().expect("the layer"))
                .into_iter()
                .map(|(_, text)| text)
                .collect();
            assert_eq!(texts, ["inside", "value = outside", "reached"]);
        });
    }
}
