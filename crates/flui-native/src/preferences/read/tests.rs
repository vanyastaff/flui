//! The source the Windows, AppKit, Android and Web hosts are, driven through
//! its system seam by the owner signal and its turn, in virtual time.
//!
//! The turn reads the source as the application's turn does on every host
//! (`Platform::preferences` inside the turn callback), delivers a value that
//! differs from the last it delivered and confirms the delivery
//! (`Platform::preferences_delivered`), unless the rig tells it to drop the
//! delivery. Each post of the signal is one turn of the loop. A notice
//! arrives the way each host hears it: a WinRT event, AppKit's notification
//! and a browser event run [`Notices::notice_and_wake`]; the Android loop
//! hears `FluiView`'s report (after the turn its wake posts), a configuration
//! change and `Start` through [`LoopReads::hear`], as the loop does. AppKit
//! retries on a timer; the Windows loop reads on its own at the retry
//! deadline; the Android loop reads on its own only as [`LoopReads`] says, and
//! blocks as [`poll_timeout`] says; the browser host retries nothing. Nothing
//! in the rig contains a read's panic: the source does.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use flui_platform::GesturePreferences;

use super::*;
use crate::owner::android::poll::{LoopReads, LoopTurn, PreferenceNotice, poll_timeout};
use crate::owner::signal::OwnerTurnSlot;

/// Which host's loop the rig runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    /// A retry is the loop's own read at the source's retry deadline,
    /// whatever the windows do.
    Windows,
    /// A retry is a timer that wakes the owner.
    AppKit,
    /// A retry is the loop's own read at the source's retry deadline.
    Android,
    /// A failed read waits for the next notice.
    Web,
}

/// How the virtual system answers a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Values,
    /// The text scale's getter fails, and the others answer.
    ScaleUnread,
    /// Every getter fails.
    NothingRead,
    Error,
    Panic,
}

thread_local! {
    /// What runs inside the next read, as a getter that pumps messages lets it.
    static DURING_READ: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
}

/// The system behind the source: its values, its clock, whether the
/// application is active, and the retries armed on its timer.
struct VirtualSystem {
    state: CrossThreadMutex<SystemState>,
}

struct SystemState {
    host: Host,
    now: web_time::Instant,
    values: SystemPreferences,
    answer: Answer,
    active: bool,
    reads: usize,
    /// Each AppKit retry armed: when it fires, and the owner it wakes.
    armed: Vec<(web_time::Instant, Weak<OwnerSignal>)>,
    /// The pause before each retry, as the source scheduled it: armed on the
    /// AppKit timer, or left as the deadline the loop waits for.
    pauses: Vec<Duration>,
}

impl SystemReads for VirtualSystem {
    fn read(&self, previous: Option<&SystemPreferences>) -> Result<Sample, PlatformError> {
        let (answer, values) = {
            let mut state = self.state.lock();
            state.reads += 1;
            (state.answer, state.values.clone())
        };
        if let Some(pumped) = DURING_READ.take() {
            pumped();
        }
        match answer {
            Answer::Values => Ok(values.into()),
            Answer::ScaleUnread => {
                let mut sample = Sample::over(previous);
                sample.take(
                    "gestures",
                    Ok(values.gestures().clone()),
                    |held, gestures| Ok(held.with_gestures(gestures)),
                );
                sample.take(
                    "text scale",
                    Err::<f64, _>(PlatformError::Preferences {
                        message: "the text-scale getter failed".into(),
                    }),
                    |_, _| panic!("a value that was not read is applied"),
                );
                Ok(sample)
            }
            Answer::NothingRead => {
                let mut sample = Sample::over(previous);
                sample.take(
                    "text scale",
                    Err::<f64, _>(PlatformError::Preferences {
                        message: "the text-scale getter failed".into(),
                    }),
                    |_, _| panic!("a value that was not read is applied"),
                );
                Ok(sample)
            }
            Answer::Error => Err(PlatformError::Preferences {
                message: "the getter failed".into(),
            }),
            Answer::Panic => panic!("the getter panicked"),
        }
    }

    fn now(&self) -> web_time::Instant {
        self.state.lock().now
    }

    fn retrying(&self) -> Retrying<'_> {
        let host = self.state.lock().host;
        match host {
            Host::AppKit => Retrying::OnTimer(self),
            Host::Windows | Host::Android => Retrying::AtLoopDeadline,
            Host::Web => Retrying::AtNextNotice,
        }
    }
}

impl RetryTimer for VirtualSystem {
    fn application_active(&self) -> bool {
        self.state.lock().active
    }

    fn arm(&self, delay: Duration, signal: Weak<OwnerSignal>) {
        let mut state = self.state.lock();
        state.pauses.push(delay);
        let at = state.now + delay;
        state.armed.push((at, signal));
    }
}

/// The values whose double-click interval is `millis`.
fn values(millis: u64) -> SystemPreferences {
    SystemPreferences::default().with_gestures(
        GesturePreferences::default().with_double_click_interval(Duration::from_millis(millis)),
    )
}

/// The source behind a counting owner signal, its turn, what the turns
/// delivered, and the Android loop's own reads.
struct Rig {
    source: Arc<NoticedPreferences<VirtualSystem>>,
    signal: Arc<OwnerSignal>,
    slot: Rc<OwnerTurnSlot>,
    posts: Arc<AtomicUsize>,
    /// The posts a turn of the loop ran for.
    turns_run: RefCell<usize>,
    delivered: Rc<RefCell<Vec<SystemPreferences>>>,
    /// How many of the next turns drop what they read instead of
    /// delivering it.
    drops: Rc<Cell<usize>>,
    loop_reads: RefCell<LoopReads>,
}

impl Rig {
    /// A settled source on `host`: the host's first read woke the owner,
    /// whose turn delivered it; the counts start after that.
    fn settled(host: Host) -> Self {
        let posts = Arc::new(AtomicUsize::new(0));
        let signal = OwnerSignal::new({
            let posts = Arc::clone(&posts);
            Arc::new(move || {
                posts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        });
        signal.start().expect("the owner signal starts");
        let source = Arc::new(NoticedPreferences::new(
            VirtualSystem {
                state: CrossThreadMutex::new(SystemState {
                    host,
                    now: web_time::Instant::now(),
                    values: values(500),
                    answer: Answer::Values,
                    active: true,
                    reads: 0,
                    armed: Vec::new(),
                    pauses: Vec::new(),
                }),
            },
            &signal,
        ));
        let delivered = Rc::new(RefCell::new(Vec::new()));
        let drops = Rc::new(Cell::new(0));
        let slot = Rc::new(OwnerTurnSlot::default());
        signal.register_in(&slot, {
            let (source, delivered, drops) = (
                Arc::clone(&source),
                Rc::clone(&delivered),
                Rc::clone(&drops),
            );
            Box::new(move || {
                // The application's turn: read, deliver what differs from
                // what it holds, and confirm the delivery; or drop it.
                if let Ok(current) = source.sample() {
                    if drops.get() > 0 {
                        drops.set(drops.get() - 1);
                        return;
                    }
                    {
                        let mut delivered = delivered.borrow_mut();
                        if delivered.last() != Some(&current) {
                            delivered.push(current.clone());
                        }
                    }
                    source.delivered(&current);
                }
            })
        });
        let rig = Self {
            source,
            signal,
            slot,
            posts,
            turns_run: RefCell::new(0),
            delivered,
            drops,
            loop_reads: RefCell::new(LoopReads::first()),
        };
        // A new source owes its owner the first read, and the Android loop
        // reads once as it starts, before any turn.
        let now = rig.system().now;
        assert!(rig.loop_reads.borrow_mut().take_due(None, now));
        if host == Host::Android {
            rig.source.sample().expect("the first read");
        }
        rig.run_posted_turns();
        assert_eq!(rig.delivered.borrow().len(), 1, "the first reading");
        rig.posts.store(0, Ordering::SeqCst);
        *rig.turns_run.borrow_mut() = 0;
        rig.system().reads = 0;
        rig
    }

    fn system(&self) -> CrossThreadMutexGuard<'_, SystemState> {
        self.source.system().state.lock()
    }

    /// The turns posted since the source settled.
    fn posts(&self) -> usize {
        self.posts.load(Ordering::SeqCst)
    }

    /// Run one turn of the loop for each post not yet run.
    fn run_posted_turns(&self) {
        while *self.turns_run.borrow() < self.posts() {
            *self.turns_run.borrow_mut() += 1;
            assert!(!self.signal.drive_in(&self.slot), "the owner quit");
        }
    }

    /// The loop reads outside a turn, as the Windows and Android loops do:
    /// nothing around it contains a panic.
    fn loop_read(&self) {
        let before = self.source.retry_deadline();
        let _ = self.source.sample();
        self.note_loop_retry(before);
    }

    /// Record the pause of a retry the loop's own read scheduled.
    fn note_loop_retry(&self, before: Option<web_time::Instant>) {
        let after = self.source.retry_deadline();
        let mut system = self.system();
        if matches!(system.host, Host::Windows | Host::Android)
            && let Some(deadline) = after
            && after != before
        {
            let pause = deadline.saturating_duration_since(system.now);
            system.pauses.push(pause);
        }
    }

    /// The Android loop hears `heard`, as `AndroidLoop::hear_preference_notice`
    /// does.
    fn hear(&self, heard: PreferenceNotice) {
        let mut reads = *self.loop_reads.borrow();
        reads.hear(heard, || self.source.notice(), || self.loop_read());
        *self.loop_reads.borrow_mut() = reads;
    }

    /// Move the clock by `span`, a second at a time. Each AppKit retry due
    /// wakes the owner; the Windows and Android loops read when their own read
    /// is due.
    fn idle(&self, span: Duration) {
        let host = self.system().host;
        let mut elapsed = Duration::ZERO;
        while elapsed < span {
            let step = Duration::from_secs(1).min(span.saturating_sub(elapsed));
            elapsed += step;
            let (now, due) = {
                let mut system = self.system();
                system.now += step;
                let now = system.now;
                let (due, armed) = std::mem::take(&mut system.armed)
                    .into_iter()
                    .partition::<Vec<_>, _>(|(at, _)| *at <= now);
                system.armed = armed;
                (now, due)
            };
            for (_, signal) in due {
                if let Some(signal) = signal.upgrade() {
                    let _ = signal.wake();
                }
            }
            let loop_reads = match host {
                Host::Windows => self.source.retry_deadline().is_some_and(|due| due <= now),
                Host::Android => self
                    .loop_reads
                    .borrow_mut()
                    .take_due(self.source.retry_deadline(), now),
                Host::AppKit | Host::Web => false,
            };
            if loop_reads {
                self.loop_read();
            }
            self.run_posted_turns();
        }
    }

    /// Whether the Android loop would block until it is woken now.
    fn android_loop_blocks(&self) -> bool {
        let now = self.system().now;
        let next = self
            .loop_reads
            .borrow()
            .next(self.source.retry_deadline(), now);
        poll_timeout(
            LoopTurn {
                should_render: false,
                running: true,
                wake: crate::owner::wake_deadline::WakeTurn::Idle,
                turn_deadline: None,
                next_preference_sample: next,
                hand_off_deadline: None,
                open_deadline: None,
            },
            now,
        )
        .is_none()
    }

    /// The system's values become `next`.
    fn change(&self, next: SystemPreferences) {
        self.system().values = next;
    }

    /// The system reports a change to one of the source's observers: a WinRT
    /// event, a setting broadcast, an AppKit notification or a browser event.
    fn system_event(&self) {
        let before = self.source.retry_deadline();
        self.source.notices().notice_and_wake();
        self.run_posted_turns();
        self.note_loop_retry(before);
    }

    /// `FluiView` reports a changed setting: as `JavaView::settings_changed`
    /// does, it tells the source, then wakes the owner; the loop hears it
    /// after the turn.
    fn android_view_report(&self) {
        self.source.notice();
        let _ = self.signal.wake();
        self.run_posted_turns();
        self.hear(PreferenceNotice::SettingsReported);
        self.run_posted_turns();
    }

    /// `ConfigChanged`: the loop hears it with no turn before it.
    fn android_configuration_change(&self) {
        self.hear(PreferenceNotice::ConfigurationChanged);
        self.run_posted_turns();
    }
}

/// How a change reaches the source: its name, the host that hears it so, and
/// what the rig runs for it.
type Notice = (&'static str, Host, fn(&Rig));

/// Each way a change reaches the source, on the host that hears it so.
const NOTICES: [Notice; 5] = [
    ("a WinRT event", Host::Windows, Rig::system_event),
    ("an AppKit notification", Host::AppKit, Rig::system_event),
    ("a FluiView report", Host::Android, Rig::android_view_report),
    (
        "a configuration change",
        Host::Android,
        Rig::android_configuration_change,
    ),
    ("a browser event", Host::Web, Rig::system_event),
];

/// An hour with no change costs the owner nothing on any host: no post,
/// no read, no retry, and the Android loop blocks with no timer. A periodic
/// timer anywhere in the source, its retry or the loop's own reads posts,
/// reads or names an instant within the hour.
#[test]
fn an_idle_source_never_wakes_the_owner() {
    for host in [Host::Windows, Host::AppKit, Host::Android, Host::Web] {
        let rig = Rig::settled(host);
        rig.idle(Duration::from_secs(3600));
        assert_eq!(rig.posts(), 0, "{host:?}: idle posted a turn");
        assert_eq!(rig.system().reads, 0, "{host:?}: idle read the system");
        assert!(
            rig.system().pauses.is_empty(),
            "{host:?}: idle asked for a retry"
        );
        assert_eq!(rig.source.retry_deadline(), None, "{host:?}");
        assert!(
            rig.android_loop_blocks(),
            "{host:?}: the loop keeps a timer"
        );
    }
}

/// One change is one owner turn, however it is noticed, and the turn
/// delivers it; nothing follows it. A read inside the turn that found the
/// change and woke the owner again would post a second turn.
#[test]
fn one_change_notice_is_one_owner_turn() {
    for (notice, host, deliver) in NOTICES {
        let rig = Rig::settled(host);
        rig.change(values(700));
        deliver(&rig);
        assert_eq!(rig.posts(), 1, "{notice}: posts for one change");
        assert_eq!(
            *rig.delivered.borrow(),
            [values(500), values(700)],
            "{notice}"
        );
        rig.idle(Duration::from_secs(60));
        assert_eq!(rig.posts(), 1, "{notice}: a turn after the change");
    }
}

/// A read that fails or panics is retried 0.5 to 16 s apart, six times, and
/// then not again: the seventh failure is the last read, the owner hears
/// nothing for an hour after it, and each later change notice reads once.
/// AppKit's retries are owner turns; the Windows and Android loops retry
/// outside one and wake the owner only when a read recovers.
#[test]
fn failed_reads_back_off_and_stop_until_the_next_notice() {
    let pauses: Vec<Duration> = [500, 1_000, 2_000, 4_000, 8_000, 16_000]
        .into_iter()
        .map(Duration::from_millis)
        .collect();
    for (host, notice, retry_posts) in [
        (Host::Windows, Rig::system_event as fn(&Rig), 1),
        (Host::AppKit, Rig::system_event, 7),
        (Host::Android, Rig::android_configuration_change, 0),
    ] {
        for answer in [Answer::Error, Answer::NothingRead, Answer::Panic] {
            let case = format!("{host:?}, {answer:?}");
            let rig = Rig::settled(host);
            rig.system().answer = answer;
            notice(&rig);
            rig.idle(Duration::from_secs(60));
            assert_eq!(rig.system().pauses, pauses, "{case}: the retries");
            assert_eq!(rig.system().reads, 7, "{case}: reads of a failing system");
            assert_eq!(rig.posts(), retry_posts, "{case}: turns for the retries");
            assert_eq!(
                rig.source.retry_deadline(),
                None,
                "{case}: a retry after the last"
            );

            rig.idle(Duration::from_secs(3600));
            assert_eq!(
                rig.system().reads,
                7,
                "{case}: read after the retries ran out"
            );
            assert_eq!(
                rig.posts(),
                retry_posts,
                "{case}: woke after the retries ran out"
            );
            assert!(rig.android_loop_blocks(), "{case}: the loop keeps a timer");

            // A later notice reads once while the system still fails.
            notice(&rig);
            assert_eq!(rig.system().reads, 8, "{case}: the notice reads once");
            assert_eq!(
                rig.system().pauses.len(),
                6,
                "{case}: a retry after the notice"
            );

            // The system heals; the next notice reads and a turn delivers.
            {
                let mut system = rig.system();
                system.answer = Answer::Values;
                system.values = values(900);
            }
            notice(&rig);
            assert_eq!(rig.delivered.borrow().last(), Some(&values(900)), "{case}");
            assert_eq!(rig.source.retry_deadline(), None, "{case}");
        }
    }
}

/// A getter that fails leaves the others' values to deliver, its own as it
/// was, and owes a retry of the read; turns before the retry ask nothing, and
/// the retry that answers everything settles the source. A getter that never
/// answers costs as many reads as a failing system, and what was read stands.
#[test]
fn an_unread_value_keeps_the_others_and_is_retried() {
    let scaled = |millis: u64, scale: f64| {
        values(millis)
            .with_text_scale(scale)
            .expect("a valid text scale")
    };
    for (host, notice) in [
        (Host::Windows, Rig::system_event as fn(&Rig)),
        (Host::AppKit, Rig::system_event),
        (Host::Android, Rig::android_configuration_change),
    ] {
        let rig = Rig::settled(host);
        rig.change(scaled(600, 1.5));
        notice(&rig);
        assert_eq!(rig.delivered.borrow().last(), Some(&scaled(600, 1.5)));

        rig.system().reads = 0;
        rig.system().answer = Answer::ScaleUnread;
        rig.change(scaled(700, 2.0));
        notice(&rig);
        assert_eq!(
            rig.delivered.borrow().last(),
            Some(&scaled(700, 1.5)),
            "{host:?}: the value read stands beside the one that was not"
        );
        let _ = rig.signal.wake();
        rig.run_posted_turns();
        assert_eq!(rig.system().reads, 1, "{host:?}: a turn before the retry");
        rig.system().answer = Answer::Values;
        rig.idle(Duration::from_secs(60));
        assert_eq!(
            rig.delivered.borrow().last(),
            Some(&scaled(700, 2.0)),
            "{host:?}: the retry"
        );
        assert_eq!(rig.system().reads, 2, "{host:?}: a complete read settles");
        assert_eq!(rig.source.retry_deadline(), None, "{host:?}");

        rig.system().reads = 0;
        rig.system().answer = Answer::ScaleUnread;
        rig.change(scaled(800, 2.5));
        notice(&rig);
        rig.idle(Duration::from_secs(3600));
        assert_eq!(rig.system().reads, 7, "{host:?}: the retries run out");
        assert_eq!(
            rig.source.sample().expect("the values read stand"),
            scaled(800, 2.0),
            "{host:?}"
        );
        assert_eq!(rig.system().reads, 7, "{host:?}: a turn after the last");
    }
}

/// While the application is inactive a failed read arms no retry: the
/// activation notice, a notice like any other, reads again.
#[test]
fn an_inactive_application_retries_only_on_its_next_notice() {
    let rig = Rig::settled(Host::AppKit);
    {
        let mut system = rig.system();
        system.active = false;
        system.answer = Answer::Error;
    }
    rig.system_event();
    assert!(
        rig.system().pauses.is_empty(),
        "an inactive application armed a retry"
    );
    assert_eq!(rig.source.retry_deadline(), None);
    rig.idle(Duration::from_secs(3600));
    assert_eq!(rig.system().reads, 1, "read while inactive");
    assert_eq!(rig.posts(), 1, "woke while inactive");

    {
        let mut system = rig.system();
        system.active = true;
        system.answer = Answer::Values;
        system.values = values(800);
    }
    rig.system_event();
    assert_eq!(rig.posts(), 2, "the activation notice");
    assert_eq!(rig.delivered.borrow().last(), Some(&values(800)));
}

/// A failed read on a host that retries nothing asks for no instant and no
/// timer: the next notice reads again, once.
#[test]
fn a_host_without_retries_reads_again_at_the_next_notice() {
    let rig = Rig::settled(Host::Web);
    rig.system().answer = Answer::Error;
    rig.system_event();
    rig.idle(Duration::from_secs(3600));
    assert_eq!(rig.source.retry_deadline(), None);
    assert!(rig.system().pauses.is_empty(), "a retry was scheduled");
    assert_eq!(rig.system().reads, 1, "read with nothing noticed");
    assert_eq!(rig.posts(), 1, "woke with nothing noticed");

    {
        let mut system = rig.system();
        system.answer = Answer::Values;
        system.values = values(800);
    }
    rig.system_event();
    assert_eq!(rig.system().reads, 2);
    assert_eq!(rig.delivered.borrow().last(), Some(&values(800)));
}

/// A read outside a turn that recovers wakes the owner: the read that failed
/// before it delivered nothing.
#[test]
fn a_recovered_read_outside_a_turn_wakes_the_owner() {
    let rig = Rig::settled(Host::Android);
    rig.change(values(600));
    rig.system().answer = Answer::Error;
    rig.android_configuration_change();
    assert_eq!(rig.posts(), 0, "a failed read woke the owner");
    rig.system().answer = Answer::Values;
    rig.idle(Duration::from_secs(1));
    assert_eq!(rig.posts(), 1, "the recovery");
    assert_eq!(rig.delivered.borrow().last(), Some(&values(600)));
}

/// A notice that comes during the loop's own read, whose getter pumps
/// messages, runs its turn there, which the read refuses. The owner turns once
/// more, whether the read answered or was the last that failed.
///
/// Red-check: wake for no notice of a read that ended; wake for the ones of a
/// read that answered alone.
/// ```diff
/// src/preferences/read.rs
/// -        if self.admission.take_notice_unread() && !signal.in_application_turn() {
/// +        if false {
/// ```
/// ```diff
/// src/preferences/read.rs
/// -        if self.admission.take_notice_unread() && !signal.in_application_turn() {
/// +        if self.admission.take_notice_unread() && matches!(read, Some(Ok(_))) {
/// ```
#[test]
fn a_turn_refused_inside_a_read_runs_again() {
    for answer in [Answer::Values, Answer::Error] {
        let rig = Rig::settled(Host::Windows);
        rig.system().answer = Answer::Error;
        rig.system_event();
        // The retry before this one was the last: only a notice reads again.
        rig.source.admission.state.lock().failures = u32::MAX;
        rig.system().answer = answer;
        rig.system().now += FIRST_RETRY;
        let turns = rig.posts();

        DURING_READ.set(Some(Box::new({
            let (source, signal, slot) = (
                Arc::clone(&rig.source),
                Arc::clone(&rig.signal),
                Rc::clone(&rig.slot),
            );
            move || {
                {
                    let mut system = source.system().state.lock();
                    system.values = values(900);
                    system.answer = Answer::Values;
                }
                source.notices().notice_and_wake();
                assert!(!signal.drive_in(&slot), "the owner quit");
            }
        })));
        rig.loop_read();
        *rig.turns_run.borrow_mut() += 1;
        assert_ne!(rig.delivered.borrow().last(), Some(&values(900)));
        assert_eq!(
            rig.posts(),
            turns + 2,
            "{answer:?}: the refused turn and one more"
        );
        rig.run_posted_turns();
        assert_eq!(
            rig.delivered.borrow().last(),
            Some(&values(900)),
            "{answer:?}"
        );
    }
}

/// A change the application's turn reads and then drops (its host went, its
/// delivery failed) is read again in one more turn, which delivers it; one
/// that turn drops too waits for the next notice. Every way a change reaches
/// the source ends in the turn's read. A `FluiView` report is heard by the
/// loop after the turn its wake posts, so its own read wakes once more.
#[test]
fn a_change_a_turn_drops_is_read_again_once() {
    for ((notice, host, deliver), turns_for_a_dropped_change) in
        NOTICES.into_iter().zip([2, 2, 3, 2, 2])
    {
        let rig = Rig::settled(host);
        rig.change(values(700));
        rig.drops.set(1);
        deliver(&rig);
        assert_eq!(rig.posts(), 2, "{notice}: the change and its one retry");
        assert_eq!(
            rig.delivered.borrow().last(),
            Some(&values(700)),
            "{notice}"
        );

        rig.change(values(800));
        rig.drops.set(usize::MAX);
        deliver(&rig);
        assert_eq!(
            rig.posts(),
            2 + turns_for_a_dropped_change,
            "{notice}: one retry, then quiet"
        );
        rig.idle(Duration::from_secs(60));
        assert_eq!(
            rig.posts(),
            2 + turns_for_a_dropped_change,
            "{notice}: a dropped change woke again"
        );
        assert_eq!(
            rig.delivered.borrow().last(),
            Some(&values(700)),
            "{notice}"
        );

        // The next notice tries it again.
        rig.drops.set(0);
        deliver(&rig);
        assert_eq!(
            rig.delivered.borrow().last(),
            Some(&values(800)),
            "{notice}"
        );
    }
}

/// A read in the owner-work part of a turn (a window's work), which runs no
/// application callback, wakes the owner for the change it finds, and the
/// application's turn delivers it.
#[test]
fn a_change_read_in_owner_work_wakes_the_owner() {
    let rig = Rig::settled(Host::AppKit);
    rig.change(values(650));
    // A notice that wakes nobody, as the Android loop's are: the window's
    // work is the first to read after it.
    rig.source.notice();
    let source = Arc::clone(&rig.source);
    let wake = OwnerSignal::owner_wake(&rig.signal, &rig.slot, move || {
        let _ = source.sample();
    });
    wake();
    rig.run_posted_turns();
    assert_eq!(rig.delivered.borrow().last(), Some(&values(650)));
    assert_eq!(
        rig.posts(),
        2,
        "the window's work, then the application's turn"
    );
}

/// A read off the owner thread is refused and changes nothing: the next read
/// on the owner thread reads and delivers.
#[test]
fn a_read_off_the_owner_thread_is_refused_and_changes_nothing() {
    let rig = Rig::settled(Host::AppKit);
    rig.change(values(750));
    rig.system().answer = Answer::Error;
    let refused = std::thread::scope(|scope| {
        scope
            .spawn(|| rig.source.sample())
            .join()
            .expect("the off-thread read returns")
    });
    assert!(
        matches!(refused, Err(PlatformError::Preferences { .. })),
        "{refused:?}"
    );
    assert_eq!(rig.system().reads, 0, "the system was read off the thread");
    assert_eq!(rig.source.retry_deadline(), None);
    assert_eq!(rig.posts(), 0);

    rig.system().answer = Answer::Values;
    rig.system_event();
    assert_eq!(rig.delivered.borrow().last(), Some(&values(750)));
}

/// A panicking read is a failed read on every path, never a panic out of
/// the source: the Android loop's own read, which nothing contains, retries
/// like the AppKit turn does.
#[test]
fn a_panicking_read_is_a_failed_read() {
    let rig = Rig::settled(Host::Android);
    rig.system().answer = Answer::Panic;
    rig.source.notice();
    let read = rig.source.sample();
    assert!(
        matches!(&read, Err(PlatformError::Preferences { message }) if message.contains("the getter panicked")),
        "{read:?}"
    );
    assert_eq!(
        rig.source.retry_deadline(),
        Some(rig.system().now + FIRST_RETRY),
        "the panic owes a retry"
    );
}

/// A new source owes its owner the first read, on every host: its owner's
/// first turn has values to deliver with no change reported.
#[test]
fn a_new_source_wakes_its_owner_for_the_first_read() {
    for host in [Host::Windows, Host::AppKit, Host::Web] {
        let rig = Rig::settled(host);
        assert_eq!(*rig.delivered.borrow(), [values(500)], "{host:?}");
    }
}

/// An owner that stopped refuses every read, so its loop has no retry to wait
/// for.
#[test]
fn a_stopped_owner_has_no_retry_to_wait_for() {
    let rig = Rig::settled(Host::Windows);
    rig.system().answer = Answer::Error;
    rig.system_event();
    assert!(rig.source.retry_deadline().is_some(), "the read owes one");
    rig.signal.close();
    assert_eq!(rig.source.retry_deadline(), None);
}

/// A system that reports a change as it stops observing, and once more after:
/// what an observer the system kept would do.
struct LateObserver {
    notices: Notices,
}

impl SystemReads for LateObserver {
    fn read(&self, _: Option<&SystemPreferences>) -> Result<Sample, PlatformError> {
        Ok(values(500).into())
    }

    fn now(&self) -> web_time::Instant {
        web_time::Instant::now()
    }

    fn retrying(&self) -> Retrying<'_> {
        Retrying::AtNextNotice
    }
}

impl Drop for LateObserver {
    fn drop(&mut self) {
        self.notices.notice_and_wake();
    }
}

/// An event that comes while the source goes, or after it, wakes nobody.
#[test]
fn a_notice_of_a_source_that_is_gone_wakes_nobody() {
    let posts = Arc::new(AtomicUsize::new(0));
    let signal = OwnerSignal::new({
        let posts = Arc::clone(&posts);
        Arc::new(move || {
            posts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    });
    signal.start().expect("the owner signal starts");
    let slot = OwnerTurnSlot::default();
    signal.register_in(&slot, Box::new(|| {}));
    let source = NoticedPreferences::try_observing(&signal, |notices| {
        Ok::<_, PlatformError>(LateObserver {
            notices: notices.clone(),
        })
    })
    .expect("an observed system");
    let notices = source.notices();
    let run = || assert!(!signal.drive_in(&slot), "the owner quit");
    run();
    assert_eq!(posts.load(Ordering::SeqCst), 1, "the first read");
    notices.notice_and_wake();
    run();
    assert_eq!(posts.load(Ordering::SeqCst), 2, "a live source");
    drop(source);
    notices.notice_and_wake();
    assert_eq!(posts.load(Ordering::SeqCst), 2, "a source that is gone");
}

/// The application's turn reads the preferences on every wake, but only a
/// notice asks the system: turns for other work read nothing, and one notice
/// reads once.
#[test]
fn application_turns_ask_the_system_only_after_a_notice() {
    for (notice, host, deliver) in NOTICES {
        let rig = Rig::settled(host);
        for _ in 0..10 {
            let _ = rig.signal.wake();
            rig.run_posted_turns();
        }
        assert_eq!(rig.posts(), 10, "{notice}: the unrelated turns");
        assert_eq!(rig.system().reads, 0, "{notice}: turns read the system");

        rig.change(values(700));
        deliver(&rig);
        assert_eq!(
            rig.delivered.borrow().last(),
            Some(&values(700)),
            "{notice}"
        );
        assert_eq!(rig.system().reads, 1, "{notice}: reads for one notice");
    }
}

/// A delivery that re-enters the owner, which reads and delivers a newer
/// value, confirms the older read last: that confirmation is ignored, so the
/// newer value stays the delivered one and reading it again owes nothing.
#[test]
fn a_confirmation_of_an_older_read_is_ignored() {
    let rig = Rig::settled(Host::Android);
    rig.change(values(600));
    rig.source.notice();
    let older = rig.source.sample().expect("the outer read");
    rig.change(values(700));
    rig.source.notice();
    let newer = rig.source.sample().expect("the nested read");
    rig.source.delivered(&newer);
    rig.source.delivered(&older);
    assert_eq!(rig.posts(), 1, "the outer read's wake");

    // The turn that wake brings drops what it reads: a value it is owed
    // would wake the owner once more.
    rig.drops.set(usize::MAX);
    rig.run_posted_turns();
    assert_eq!(rig.posts(), 1, "the newer value was owed again");
}

/// A cold source has delivered nothing: its first read is a change, and an
/// error never manufactures a value. A value counts as delivered only once
/// its delivery is confirmed.
#[test]
fn a_value_is_accepted_only_once_delivered() {
    let now = web_time::Instant::now();
    let admission = ReadAdmission::default();
    let failed = admission.read_observation(now, |_| {
        Err(PlatformError::Preferences {
            message: "initial getter failure".into(),
        })
    });
    assert!(matches!(failed, Err(PlatformError::Preferences { .. })));
    assert!(matches!(
        admission.read_observation(now, |_| panic!("early native retry")),
        Err(PlatformError::PreferencesDeferred)
    ));
    let at = now + FIRST_RETRY;
    let read = |answer: &SystemPreferences| {
        admission
            .read_observation(at, |_| Ok(answer.clone().into()))
            .expect("the system answers")
            .change
    };
    let (first, second) = (values(700), values(900));
    assert_eq!(read(&first), Change::New, "a cold source");
    assert_eq!(
        read(&second),
        Change::New,
        "read, not delivered: the latest answer holds"
    );
    admission.owe(&first);
    assert_eq!(read(&second), Change::OwedBefore, "owed, not delivered");
    admission.notice();
    assert_eq!(read(&second), Change::New, "another value, after a notice");
    assert!(
        !admission.confirm(&first),
        "a delivery of an older read confirmed"
    );
    assert!(admission.confirm(&second), "the latest read's delivery");
    admission.notice();
    assert_eq!(read(&second), Change::Unchanged, "delivered");
}

/// One read at a time; a failed or unwound read owes a retry, and a read
/// before it is due is deferred.
#[test]
fn bounded_native_read_admission() {
    let admission = ReadAdmission::default();
    let now = web_time::Instant::now();
    let failed = admission.begin(now).expect("first admission");
    assert!(matches!(
        admission.begin(now),
        Err(PlatformError::PreferencesDeferred)
    ));
    assert_eq!(
        admission.retry_deadline(),
        None,
        "a read in flight owes nothing yet"
    );
    drop(failed);
    assert_eq!(
        admission.retry_deadline(),
        Some(now + FIRST_RETRY),
        "a failed read owes a retry"
    );
    for elapsed in [0, 10, 100, 499] {
        assert!(matches!(
            admission.begin(now + Duration::from_millis(elapsed)),
            Err(PlatformError::PreferencesDeferred)
        ));
    }
    let answered = admission
        .begin(now + FIRST_RETRY)
        .expect("bounded retry")
        .answered(&values(500), true);
    assert_eq!(answered, Change::New);
    assert_eq!(
        admission.retry_deadline(),
        None,
        "an answered read owes nothing"
    );
    let mut caught = FirstPanic::new();
    let failure = caught.contain(|| {
        let _attempt = admission
            .begin(now + FIRST_RETRY)
            .expect("unwind admission");
        panic!("native sampling panic");
    });
    assert!(failure.is_none());
    if let Some(payload) = caught.into_payload() {
        discard_payload(payload);
    }
    assert_eq!(
        admission.retry_deadline(),
        Some(now + FIRST_RETRY * 2),
        "an unwound read owes a retry too"
    );
    assert!(matches!(
        admission.begin(now + FIRST_RETRY),
        Err(PlatformError::PreferencesDeferred)
    ));
    let _ = admission
        .begin(now + FIRST_RETRY * 2)
        .expect("recovery after unwind")
        .answered(&values(500), true);
}

/// A notice that comes while the system is read may postdate what it answers:
/// the next read asks again, after an answer, after one that left a value
/// unread, and after the last failure the retries allow, whose notice is the
/// one the source would wait for.
#[test]
fn a_notice_during_a_read_asks_again() {
    let start = web_time::Instant::now();
    let failure = || PlatformError::Preferences {
        message: "the getter failed".into(),
    };
    let admission = ReadAdmission::default();
    let asked = Cell::new(0);
    let read = |at: web_time::Instant, noticed: bool, answer: Result<Sample, PlatformError>| {
        admission.read_observation(at, |_| {
            asked.set(asked.get() + 1);
            if noticed {
                admission.notice();
            }
            answer
        })
    };
    let _ = read(start, true, Ok(values(500).into()));
    let _ = read(start, false, Ok(values(600).into()));
    assert_eq!(asked.get(), 2, "after an answer");
    let _ = read(start, false, Ok(values(700).into()));
    assert_eq!(asked.get(), 2, "an answer nothing followed holds");

    // The reads fail until no retry is left; a notice comes during the last.
    admission.notice();
    let mut at = start;
    let _ = read(at, false, Err(failure()));
    for _ in 0..5 {
        at = admission.retry_deadline().expect("a retry is owed");
        let _ = read(at, false, Err(failure()));
    }
    at = admission.retry_deadline().expect("the last retry is owed");
    let _ = read(at, true, Err(failure()));
    assert_eq!(admission.retry_deadline(), None, "no retry is left");
    let answer = read(at, false, Ok(values(800).into())).expect("the notice lets a read run");
    assert_eq!(answer.values, values(800));
}

/// A read nested in the system's own (a getter pumped messages) is refused,
/// though an answer that left a value unread still holds: returned, it would
/// overtake the one being assembled.
#[test]
fn a_nested_read_is_refused_beside_an_answer_that_holds() {
    let admission = ReadAdmission::default();
    let start = web_time::Instant::now();
    let unread = Sample {
        values: values(500),
        answered: true,
        unread: Some("text scale: asked in vain".into()),
    };
    let first = admission
        .read_observation(start, |previous| {
            assert_eq!(previous, None, "a cold source");
            Ok(unread)
        })
        .expect("the values read");
    assert!(first.unread.is_some());
    let due = admission.retry_deadline().expect("a retry is owed");
    let second = admission
        .read_observation(due, |previous| {
            assert_eq!(previous, Some(&values(500)), "the answer before this one");
            assert!(matches!(
                admission.read_observation(due, |_| panic!("a nested getter ran")),
                Err(PlatformError::PreferencesDeferred)
            ));
            Ok(values(600).into())
        })
        .expect("the retry");
    assert_eq!(second.values, values(600));
    assert!(second.unread.is_none());
}

/// A value left unread is named in the log once for each read that asked for it, and a
/// subscriber that panics there costs the owner nothing: the values read are the answer.
#[test]
fn a_read_that_left_a_value_unread_says_so_in_the_log() {
    let rig = Rig::settled(Host::Windows);
    rig.system().answer = Answer::ScaleUnread;
    let lines = crate::testing::log::lines_in("flui_native::preferences::read", || {
        rig.change(values(700));
        rig.source.notices().notice_and_wake();
        rig.source.sample().expect("the values read");
        rig.source.sample().expect("the latest answer holds");
    });
    assert_eq!(lines, 1);

    struct Panics;
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Panics {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            assert_ne!(
                event.metadata().target(),
                "flui_native::preferences::read",
                "a subscriber that fails"
            );
        }
    }
    let subscriber =
        tracing_subscriber::layer::SubscriberExt::with(tracing_subscriber::registry(), Panics);
    let rig = Rig::settled(Host::Windows);
    rig.system().answer = Answer::ScaleUnread;
    rig.change(values(800));
    rig.source.notices().notice_and_wake();
    let read = tracing::subscriber::with_default(subscriber, || rig.source.sample());
    assert_eq!(read.expect("the values read"), values(800));
}
