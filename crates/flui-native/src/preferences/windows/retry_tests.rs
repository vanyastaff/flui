//! The native loop reads again for a preference read that failed, and hears the
//! system's messages. The answers are injected; no OS setting is changed.

use super::tests::Injected;
use super::*;
use crate::hold::hold_for;
use crate::owner::sources::SystemPreferenceSource;
use crate::{PlatformProxy, WindowsPlatform, platform::Platform};
use flui_foundation::sync::CrossThreadMutex;
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use windows::Win32::UI::WindowsAndMessaging::WM_QUIT;

/// `source` holds `values` as the system's answer, delivered: it owes nothing.
fn settle_on(source: &PreferenceSource, values: SystemPreferences) {
    source.system().inject([Injected::Values(values)]);
    source.notice();
    let answer = source.sample().expect("the injected answer");
    source.delivered(&answer);
}

/// `values` with another text scale.
fn rescaled(values: &SystemPreferences) -> SystemPreferences {
    let scale = values.text_scale().expect("Windows reports a text scale");
    values
        .clone()
        .with_text_scale(scale + 1.0)
        .expect("a distinct scale")
}

/// End the run `quit` belongs to `idle` after `done` hears, or after `limit`
/// without it.
fn watchdog(
    quit: PlatformProxy,
    done: mpsc::Receiver<()>,
    limit: Duration,
    idle: Duration,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if done.recv_timeout(limit).is_ok() {
            hold_for(idle);
        }
        let _ = quit.request_quit();
    })
}

/// A setting broadcast to the platform's own receiver wakes the owner, whose
/// turn asks the system instead of returning the answer the source holds.
#[test]
fn native_setting_message_replaces_the_cached_observation() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let gate = platform.owner().owner_control.gate();
    let shares = gate.shares("notification fixture").expect("owner");
    let (source, receiver) = (kept(shares.preferences), shares.broadcast_receiver);
    let actual = source.sample().expect("OS observation");
    let expected = actual.text_scale();
    let stale = rescaled(&actual);
    let seeded = stale.text_scale();
    let observed = Arc::new(CrossThreadMutex::new(Vec::new()));
    let output = Arc::clone(&observed);
    let (watchdog_tx, watchdog_rx) = mpsc::channel();
    Box::new(platform)
        .run(crate::owner::app_delivery::testing::on_ready(
            move |owner| {
                let (done, finished) = mpsc::channel();
                watchdog_tx
                    .send(watchdog(
                        owner.proxy(),
                        finished,
                        Duration::from_secs(2),
                        Duration::ZERO,
                    ))
                    .expect("watchdog handle");
                // Held from the first turn on: Windows tells a new receiver its
                // power settings as the loop starts, and each asks for a read.
                let stale = Cell::new(Some(stale));
                owner.on_wake(Box::new(move || {
                    let held = stale.take();
                    let is_first = held.is_some();
                    if let Some(held) = held {
                        settle_on(&source, held);
                    }
                    let value = source.sample().expect("a read in the owner's turn");
                    output.lock().push(value.text_scale());
                    if is_first {
                        // Only the message asks for another answer.
                        crate::owner::windows::broadcast::send_for_test(
                            receiver,
                            WM_SETTINGCHANGE,
                            0,
                            0,
                        );
                    } else if value.text_scale() == expected {
                        let _ = done.send(());
                    }
                }));
                Ok(())
            },
        ))
        .expect("notification loop");
    watchdog_rx
        .recv()
        .expect("watchdog")
        .join()
        .expect("watchdog finished");
    let observed = observed.lock();
    assert_eq!(observed.first(), Some(&seeded), "the first turn holds it");
    assert_eq!(
        observed.last(),
        Some(&expected),
        "the native message did not replace the answer held"
    );
}

/// An owner whose posts to its own message queue fail still has every turn it
/// was woken for: the one a new source owes, the one a turn asks for itself, and
/// the one another thread asks for while the loop sleeps.
#[test]
fn failed_native_posts_still_deliver_owner_turns_and_quit() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    platform
        .preferences()
        .expect("clean source before registration");
    platform
        .owner()
        .owner_control
        .wake
        .fail_posts
        .store(true, Ordering::Release);
    let turns = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&turns);
    let (finish, finished) = std::sync::mpsc::channel();
    let (worker_tx, worker_rx) = std::sync::mpsc::channel();
    Box::new(platform)
        .run(crate::owner::app_delivery::testing::on_ready(
            move |owner| {
                let proxy = owner.proxy();
                let next = proxy.clone();
                let (settled, wait) = std::sync::mpsc::channel();
                owner.on_wake(Box::new(move || {
                    match observed.fetch_add(1, Ordering::AcqRel) {
                        // Reentrant admission must survive the active callback and
                        // another failed post when its continuation is scheduled.
                        0 => next.wake().expect("reentrant fallback admission"),
                        1 => settled.send(()).expect("the worker waits"),
                        _ => next.request_quit().expect("quit through fallback"),
                    }
                }));
                // SAFETY: value-only identity of this native message-loop thread.
                let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
                worker_tx
                    .send(std::thread::spawn(move || {
                        let limit = std::time::Duration::from_secs(2);
                        if wait.recv_timeout(limit).is_ok() {
                            // Past the turn, so the loop is asleep.
                            hold_for(std::time::Duration::from_millis(50));
                            proxy.wake().expect("worker fallback admission");
                        }
                        if finished.recv_timeout(limit).is_err() {
                            // SAFETY: this test-created loop has an initialized message
                            // queue. The pointer-free watchdog message only ends that loop.
                            unsafe {
                                windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                                    thread,
                                    WM_QUIT,
                                    WPARAM(0),
                                    LPARAM(0),
                                )
                                .expect("watchdog quit");
                            }
                        }
                    }))
                    .expect("worker handle");
                Ok(())
            },
        ))
        .expect("native fallback loop");
    let _ = finish.send(());
    worker_rx
        .recv()
        .expect("worker")
        .join()
        .expect("worker completed");
    assert_eq!(
        turns.load(Ordering::Acquire),
        3,
        "accepted owner work was stranded after native post failure"
    );
}

/// A read that fails is made again by the message loop at its retry, with no
/// user window, no input and no wake for it; the read that answers wakes the
/// owner, once, and nothing follows it.
#[test]
fn preference_failure_retries_without_a_user_window() {
    crate::table_test::run_table(
        "preference_failure_retries_without_a_user_window",
        &[
            ("repeated_errors_recover_and_stop_retrying", || {
                recovery(vec![Injected::Fails, Injected::Fails]);
            }),
            ("panic_recovers_and_stops_retrying", || {
                recovery(vec![Injected::Panics]);
            }),
        ],
    );
}

fn recovery(failures: Vec<Injected>) {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let gate = platform.owner().owner_control.gate();
    let source = kept(gate.shares("retry fixture").expect("owner").preferences);
    let actual = source.sample().expect("initial observation");
    let changed = rescaled(&actual);
    let expected = changed.text_scale();
    settle_on(&source, actual);
    let reads_until_recovered = failures.len() + 1;
    let turns = Arc::new(AtomicUsize::new(0));
    let ran = Arc::clone(&turns);
    let observed = Arc::new(CrossThreadMutex::new(None));
    let output = Arc::clone(&observed);
    let (watchdog_tx, watchdog_rx) = mpsc::channel();
    Box::new(platform)
        .run(crate::owner::app_delivery::testing::on_ready(
            move |owner| {
                let (healthy, health) = mpsc::channel();
                // Idle after the recovery for longer than the first retry's
                // pause: a source that still owed one would read again.
                watchdog_tx
                    .send(watchdog(
                        owner.proxy(),
                        health,
                        Duration::from_secs(5),
                        Duration::from_millis(700),
                    ))
                    .expect("watchdog handle");
                let mut answers = Some(failures.into_iter().chain([Injected::Values(changed)]));
                let asked_before = Cell::new(0_usize);
                owner.on_wake(Box::new(move || {
                    let source = kept(
                        gate.shares("retry callback")
                            .expect("live owner")
                            .preferences,
                    );
                    ran.fetch_add(1, Ordering::AcqRel);
                    if let Some(answers) = answers.take() {
                        // The turn a new source owes. From here only the retry
                        // of the read that fails now can wake the owner.
                        source.system().inject(answers);
                        source.notice();
                        asked_before.set(source.system().asked());
                        assert!(source.sample().is_err(), "the injected failure");
                        return;
                    }
                    let value = source.sample().expect("native read recovers");
                    source.delivered(&value);
                    let reads = source.system().asked() - asked_before.get();
                    *output.lock() = Some((value.text_scale(), reads));
                    let _ = healthy.send(());
                }));
                Ok(())
            },
        ))
        .expect("native loop");
    watchdog_rx
        .recv()
        .expect("watchdog")
        .join()
        .expect("watchdog completed");
    assert_eq!(
        *observed.lock(),
        Some((expected, reads_until_recovered)),
        "the failed native read remained stranded without a user window"
    );
    assert_eq!(
        turns.load(Ordering::Acquire),
        2,
        "the turn that failed and the one its recovery woke"
    );
}
