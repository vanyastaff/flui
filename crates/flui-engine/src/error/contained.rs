//! The log line of a contained panic that nobody is left to hand to.

use flui_foundation::panic::{CaughtPanic, FirstPanic};

/// Logs on `flui.gpu` that `what`, with the text of `caught` and where it was raised (ADR-0537),
/// and discards the panic.
///
/// The panic is discarded before the event, and the event is contained: a subscriber is user
/// code, and its panic here would become the caller's, whose work the first panic was kept away
/// from.
pub(crate) fn log_contained(caught: CaughtPanic, what: &'static str) {
    let text = caught.text().unwrap_or("<non-text payload>").to_owned();
    let panic_location = caught.location().cloned();
    drop(caught);
    let mut logged = FirstPanic::new();
    logged.contain(|| {
        tracing::error!(
            target: "flui.gpu",
            panic = text,
            ?panic_location,
            "{what}"
        );
    });
    drop(logged.into_caught());
}

#[cfg(test)]
mod tests {
    use std::{fmt::Debug, sync::Arc};

    use flui_foundation::{
        panic::{catch, location::install_hook},
        sync::CrossThreadMutex,
    };
    use tracing::field::{Field, Visit};

    use super::log_contained;
    use crate::tests::support::PanickingSubscriber;

    /// The fields of the events told, `name=value` each.
    #[derive(Clone, Default)]
    struct EventFields(Arc<CrossThreadMutex<Vec<String>>>);

    impl Visit for EventFields {
        fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
            self.0.lock().push(format!("{field}={value:?}"));
        }
    }

    impl tracing::Subscriber for EventFields {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            event.record(&mut self.clone());
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// The line says what panicked, with what text and, where the process records raises, where
    /// (ADR-0537): in a debug build.
    #[test]
    fn a_contained_panic_is_logged_with_where_it_was_raised() {
        install_hook();
        let event_fields = EventFields::default();
        let caught = catch(|| panic!("a wake fails on purpose")).unwrap_err();
        let location = caught.location().cloned();
        tracing::subscriber::with_default(event_fields.clone(), || {
            log_contained(caught, "a wake panicked");
        });
        let told = std::mem::take(&mut *event_fields.0.lock());
        assert!(
            told.contains(&"message=a wake panicked".to_owned()),
            "{told:?}"
        );
        assert!(
            told.contains(&"panic=\"a wake fails on purpose\"".to_owned()),
            "{told:?}"
        );
        let at = format!("panic_location={location:?}");
        assert_eq!(
            told.contains(&at) && location.is_some(),
            cfg!(debug_assertions),
            "{told:?}"
        );
    }

    /// Red-check: tell the event outside `FirstPanic::contain`, and the subscriber's panic is
    /// the caller's.
    /// ```diff
    /// src/error/contained.rs
    /// -    logged.contain(|| {
    /// -        tracing::error!(
    /// -            target: "flui.gpu",
    /// -            panic = text,
    /// -            ?panic_location,
    /// -            "{what}"
    /// -        );
    /// -    });
    /// +    tracing::error!(
    /// +        target: "flui.gpu",
    /// +        panic = text,
    /// +        ?panic_location,
    /// +        "{what}"
    /// +    );
    /// ```
    #[test]
    fn a_subscriber_that_panics_at_the_line_costs_the_line_alone() {
        let caught = catch(|| panic!("a wake fails on purpose")).unwrap_err();
        tracing::subscriber::with_default(PanickingSubscriber, || {
            log_contained(caught, "a wake panicked");
        });
    }
}
