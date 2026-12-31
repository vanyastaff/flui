//! The watch over the Settings portal: which failures it reads again, how
//! often, and how long it asks for a bus. What it reads over a real session
//! bus is `tests/linux_preferences.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// A read is retried 1 to 16 s apart, a connection 1 to 32 s apart, and
/// both run out.
#[test]
fn the_watchs_retries_are_bounded() {
    let pauses = |retries: Retries| {
        (0..10)
            .map_while(|spent| retries.pause(spent))
            .map(|pause| pause.as_secs())
            .collect::<Vec<u64>>()
    };
    assert_eq!(pauses(READ_RETRIES), [1, 2, 4, 8, 16]);
    assert_eq!(pauses(CONNECT_RETRIES), [1, 2, 4, 8, 16, 32]);
}

/// A session bus that never answers is asked once and then once per
/// retry of its schedule, and the watch ends; the host's start hears of
/// the first failure at once. Red-check: sleep a fixed pause and loop.
/// ```diff linux
/// src/preferences/linux.rs
/// -        let Some(pause) = retries.pause_after(answered.into_inner()) else {
/// -            return;
/// -        };
/// +        let pause = Duration::from_millis(1);
/// ```
#[test]
fn a_bus_that_never_answers_is_asked_a_bounded_number_of_times() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a test runtime");
    let observation = CrossThreadMutex::new(Observation {
        active: true,
        accepted: SystemPreferences::default(),
        appearance: Brightness::Light,
    });
    let attempts = AtomicUsize::new(0);
    let (ready, started) = mpsc::sync_channel(1);
    let signal = Weak::new();
    let watch = observe_through(
        &observation,
        &signal,
        Some(ready),
        || {
            attempts.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Err(zbus::Error::Failure("no session bus".into())))
        },
        Retries::new(Duration::from_millis(1), 6),
    );
    let ended =
        runtime.block_on(async { tokio::time::timeout(Duration::from_secs(5), watch).await });
    assert!(ended.is_ok(), "the watch ends once its retries are spent");
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        7,
        "one attempt and six retries"
    );
    assert_eq!(started.try_recv(), Ok(()), "the start heard of the failure");
}

/// Only a failure that can pass by itself is retried: a missing service
/// waits for its owner, a missing method stays missing.
#[test]
fn only_a_failure_that_passes_by_itself_is_retried() {
    use zbus::fdo::Error as Fdo;
    let fdo = |error: Fdo| zbus::Error::FDO(Box::new(error));
    let cases = [
        (
            zbus::Error::InputOutput(Arc::new(std::io::ErrorKind::TimedOut.into())),
            true,
        ),
        (fdo(Fdo::NoReply(String::new())), true),
        (fdo(Fdo::Timeout(String::new())), true),
        (fdo(Fdo::TimedOut(String::new())), true),
        (fdo(Fdo::ServiceUnknown(String::new())), false),
        (fdo(Fdo::NameHasNoOwner(String::new())), false),
        (fdo(Fdo::UnknownMethod(String::new())), false),
        (fdo(Fdo::UnknownInterface(String::new())), false),
        (
            zbus::Error::InputOutput(Arc::new(std::io::ErrorKind::BrokenPipe.into())),
            false,
        ),
        (zbus::Error::IncorrectType, false),
    ];
    for (error, retried) in cases {
        assert_eq!(heals_by_itself(&error), retried, "{error}");
    }
}

/// A read to be retried is, five times on the schedule; one that was
/// answered, or that only a signal or an owner can help, is not.
#[test]
fn a_read_is_retried_a_bounded_number_of_times() {
    let mut retry = ReadRetry::new();
    let reads = std::iter::from_fn(|| {
        retry.settle(ReadOutcome::Retry);
        retry.due
    })
    .take(10)
    .count();
    assert_eq!(reads, 5, "each read again is one of the schedule's retries");
    for outcome in [ReadOutcome::Answered, ReadOutcome::Waits] {
        let mut retry = ReadRetry::new();
        retry.settle(ReadOutcome::Retry);
        assert!(retry.due.is_some());
        retry.settle(outcome);
        assert!(retry.due.is_none(), "{outcome:?}");
    }
}

/// A connection that ends before the portal answered on it costs one of
/// the schedule's retries, so a bus that accepts a client and drops it is
/// not reconnected a second for good; one on which the portal answered
/// starts the schedule over. Red-check: start over after every ended
/// connection.
/// ```diff linux
/// src/preferences/linux.rs
/// -        if answered {
/// +        if true {
///              self.spent = 0;
/// ```
#[test]
fn only_a_connection_the_portal_answered_on_starts_the_schedule_over() {
    let mut retries = ConnectRetry::new(Retries::new(Duration::from_secs(1), 3));
    let pauses = |retries: &mut ConnectRetry, answered: &[bool]| {
        answered
            .iter()
            .map(|&answered| retries.pause_after(answered).map(|pause| pause.as_secs()))
            .collect::<Vec<Option<u64>>>()
    };
    assert_eq!(
        pauses(&mut retries, &[false, false, false, false]),
        [Some(1), Some(2), Some(4), None]
    );
    assert_eq!(
        pauses(&mut retries, &[true, false]),
        [Some(1), Some(2)],
        "a connection the portal answered on starts the schedule over"
    );
}

/// On X11 the X resources say how text is smoothed, whatever the portal answers: a desktop that
/// is not GNOME sets those and may still have a portal with GNOME's default. Every other
/// preference is the portal's on both hosts. Red-check: answer what was read for both.
/// ```diff linux
/// src/preferences/linux.rs
/// -            Self::Resources => {
/// -                let mut parts = read.into_parts();
/// -                parts.text_smoothing = None;
/// -                parts
/// -                    .try_into_preferences()
/// -                    .expect("BUG: every other preference is as it was read")
/// -            }
/// +            Self::Resources => read,
/// ```
#[test]
fn the_x_resources_and_not_the_portal_say_how_text_is_smoothed_on_x11() {
    let rest = SystemPreferences::default().with_energy_saver(Some(true));
    let read = rest
        .clone()
        .with_text_smoothing(flui_platform::TextSmoothing::Grayscale);
    assert_eq!(SmoothingWish::Portal.of(read.clone()), read);
    assert_eq!(SmoothingWish::Resources.of(read), rest);
}
