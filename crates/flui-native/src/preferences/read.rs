//! How the Windows, AppKit, Android and Web preference sources read the system
//! and wake their owner: told, never polled (ADR-0378).
//!
//! [`NoticedPreferences`] is the one model the four sources are. What differs
//! per system sits behind [`SystemReads`]: what it observes, the read itself,
//! the clock, and how a failed read is retried ([`Retrying`]). A change reaches
//! the source as a notice (a WinRT event, a Win32 broadcast, an AppKit
//! notification or a browser event through [`Notices::notice_and_wake`];
//! `FluiView`'s report, a configuration change or `Start` through the Android
//! loop, which calls [`NoticedPreferences::notice`] and reads), and the owner's
//! application turn reads it and delivers it. The first read is owed as a
//! change is: a new source wakes its owner once.
//!
//! The owner wakes once per change and never while idle:
//!
//! - a healthy source names no instant it needs the owner at, so nothing in it
//!   runs between notices;
//! - the system is asked only after a notice or at a retry; every other read
//!   (the application's turn reads on every wake) returns the latest answer
//!   as it is;
//! - the source counts a value as accepted only once its caller confirms the
//!   delivery of the latest read ([`NoticedPreferences::delivered`]; one of an
//!   older read, which a re-entrant delivery overtook, is ignored). A change
//!   read inside the application's turn is owed to that turn: delivered
//!   there, it costs no further wake; dropped there, the turn's end wakes the
//!   owner once more for it. A change read anywhere else (the Android loop on a notice, the
//!   first read, an owner-work turn) wakes the owner;
//! - a read that fails, panics or left a value unread is retried on
//!   [`READ_RETRIES`]; once the retries are spent, or the application is where
//!   a retry may not wake it, nothing reads until the next change notice.
//!
//! A read is refused, changing nothing, off the owner thread.

use std::sync::{Arc, Weak};
use std::time::Duration;

use flui_foundation::panic::{FirstPanic, discard_payload, payload_text};
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::SystemPreferences;

use crate::PlatformError;
use crate::owner::panic_boundary::contain_owner_callback;
use crate::owner::signal::OwnerSignal;
use crate::owner::sources::SystemPreferenceSource;
use crate::preferences::retries::Retries;

/// The pause before the first retry of a failed read.
const FIRST_RETRY: Duration = Duration::from_millis(500);

/// The retries of a read that failed, panicked or left a value unread: 0.5 to
/// 16 s apart, then none until the next change notice.
const READ_RETRIES: Retries = Retries::new(FIRST_RETRY, 6);

/// One read of a system: what it reports, and what it could not tell.
#[derive(Clone, Debug)]
pub(crate) struct Sample {
    values: SystemPreferences,
    /// Whether any value was read. A read that told none is a failed one.
    answered: bool,
    /// The values the system could not tell, each with its error. The others
    /// stand, and the read is retried as a failed one is.
    unread: Option<String>,
}

impl From<SystemPreferences> for Sample {
    fn from(values: SystemPreferences) -> Self {
        Self {
            values,
            answered: true,
            unread: None,
        }
    }
}

#[cfg(any(windows, target_os = "android", test))]
impl Sample {
    /// A read about to ask the system value by value, holding what the answer
    /// before it had.
    pub(crate) fn over(previous: Option<&SystemPreferences>) -> Self {
        Self {
            values: previous.cloned().unwrap_or_default(),
            answered: false,
            unread: None,
        }
    }

    /// The same read with whether the machine saves energy, which Windows tells and no getter
    /// answers.
    #[cfg(windows)]
    pub(crate) fn with_energy_saver(mut self, saves: Option<bool>) -> Self {
        self.values = self.values.with_energy_saver(saves);
        self.answered |= saves.is_some();
        self
    }

    /// Record the getter's answer for `value`, a name for the log, through
    /// `apply`; a getter that failed, or an answer the snapshot refuses, keeps
    /// the value already held and is told by [`Self::told`].
    pub(crate) fn take<T>(
        &mut self,
        value: &'static str,
        read: Result<T, PlatformError>,
        apply: impl FnOnce(SystemPreferences, T) -> Result<SystemPreferences, PlatformError>,
    ) {
        match read.and_then(|answer| apply(self.values.clone(), answer)) {
            Ok(values) => {
                self.values = values;
                self.answered = true;
            }
            Err(error) => {
                let unread = self.unread.get_or_insert_default();
                if !unread.is_empty() {
                    unread.push_str("; ");
                }
                unread.push_str(value);
                unread.push_str(": ");
                unread.push_str(&error.to_string());
            }
        }
    }
}

impl Sample {
    /// The values, with what could not be read beside them.
    ///
    /// # Errors
    /// [`PlatformError::Preferences`] when nothing could be read: the values
    /// held from before are then no answer of this read.
    pub(crate) fn told(self) -> Result<(SystemPreferences, Option<String>), PlatformError> {
        match self.unread {
            Some(message) if !self.answered => Err(PlatformError::Preferences { message }),
            unread => Ok((self.values, unread)),
        }
    }
}

/// What a system gives [`NoticedPreferences`]. Every method runs on the
/// owner thread. The system owns what observes its changes, which stops as it
/// drops.
pub(crate) trait SystemReads {
    /// Every preference the system reports now. A system read value by value
    /// keeps the one it could not read as `previous`, the answer before this
    /// one, has it ([`Sample::take`]).
    ///
    /// # Errors
    /// [`PlatformError::Preferences`] when the system cannot be read.
    fn read(&self, previous: Option<&SystemPreferences>) -> Result<Sample, PlatformError>;

    /// The instant the source is at.
    fn now(&self) -> web_time::Instant;

    /// How the system's failed reads are retried.
    fn retrying(&self) -> Retrying<'_>;
}

/// How a failed read is retried.
pub(crate) enum Retrying<'a> {
    /// The owner's loop blocks no longer than
    /// [`NoticedPreferences::retry_deadline`] and reads then (the Windows
    /// loop, and the Android loop, which gates its own reads on the
    /// application running).
    #[cfg_attr(
        not(any(windows, target_os = "android", test)),
        expect(
            dead_code,
            reason = "only the Windows and Android loops retry at their deadline"
        )
    )]
    AtLoopDeadline,
    /// A timer wakes the owner, armed only while the application is active
    /// (AppKit).
    #[cfg_attr(
        not(any(target_os = "macos", test)),
        expect(dead_code, reason = "only AppKit retries on a timer")
    )]
    OnTimer(&'a dyn RetryTimer),
    /// Nothing retries: the next notice lets a read run. For a system whose
    /// read has no way to fail (the browser).
    #[cfg_attr(
        not(any(target_arch = "wasm32", test)),
        expect(dead_code, reason = "only the browser's read cannot fail")
    )]
    AtNextNotice,
}

/// The timer a [`Retrying::OnTimer`] system retries on.
pub(crate) trait RetryTimer {
    /// Whether a timer may wake the application now. Where it may not, the
    /// retry waits for the next change notice (on AppKit, the activation
    /// notification).
    fn application_active(&self) -> bool;

    /// Wake the owner behind `signal` once, `delay` from now.
    fn arm(&self, delay: Duration, signal: Weak<OwnerSignal>);
}

/// Where a source hears of the system's changes, on any thread. It holds the
/// source weakly, so an event the system sends after the source is gone (its
/// observer could not be removed) does nothing.
#[cfg(any(observed_preferences, test))]
#[derive(Clone)]
pub(crate) struct Notices {
    admission: Weak<ReadAdmission>,
    signal: Weak<OwnerSignal>,
}

#[cfg(any(observed_preferences, test))]
impl Notices {
    /// The system says that something changed: the next read asks it again,
    /// in the owner turn this wakes ([`NoticedPreferences::notice`]).
    pub(crate) fn notice_and_wake(&self) {
        let Some(admission) = self.admission.upgrade() else {
            return;
        };
        admission.notice();
        if let Some(signal) = self.signal.upgrade() {
            // A failed post leaves the wake owed in the signal.
            let _ = signal.wake();
        }
    }
}

/// A preference source that is told of changes and reads when told: the
/// system's reads under one admission, and the owner they wake.
pub(crate) struct NoticedPreferences<S> {
    /// Declared before the system: once the source goes its [`Notices`] do
    /// nothing, and only then does the system stop observing.
    admission: Arc<ReadAdmission>,
    signal: Weak<OwnerSignal>,
    system: S,
}

impl<S> std::fmt::Debug for NoticedPreferences<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoticedPreferences").finish_non_exhaustive()
    }
}

impl<S: SystemReads> NoticedPreferences<S> {
    /// A source reading `system`, whose changes its loop tells it of
    /// ([`notice`](Self::notice)); it wakes the owner behind `signal`.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn new(system: S, signal: &Arc<OwnerSignal>) -> Self {
        Self::reading(Arc::default(), signal, system)
    }

    /// A source reading the system `observe` builds, whose changes reach it
    /// through the notices `observe` is given; it wakes the owner behind
    /// `signal`.
    ///
    /// # Errors
    /// What `observe` fails with.
    #[cfg(any(observed_preferences, test))]
    pub(crate) fn try_observing<E>(
        signal: &Arc<OwnerSignal>,
        observe: impl FnOnce(&Notices) -> Result<S, E>,
    ) -> Result<Self, E> {
        let admission = Arc::new(ReadAdmission::default());
        let system = observe(&Notices {
            admission: Arc::downgrade(&admission),
            signal: Arc::downgrade(signal),
        })?;
        Ok(Self::reading(admission, signal, system))
    }

    fn reading(admission: Arc<ReadAdmission>, signal: &Arc<OwnerSignal>, system: S) -> Self {
        // The first read is owed; a wake that cannot be posted yet stays owed
        // in the signal.
        let _ = signal.wake();
        Self {
            admission,
            signal: Arc::downgrade(signal),
            system,
        }
    }

    /// Where the source hears of changes.
    #[cfg(any(windows, test))]
    pub(crate) fn notices(&self) -> Notices {
        Notices {
            admission: Arc::downgrade(&self.admission),
            signal: self.signal.clone(),
        }
    }

    /// The system the source reads.
    #[cfg(any(windows, target_os = "android", test))]
    pub(crate) fn system(&self) -> &S {
        &self.system
    }

    /// When the loop reads again for the retry a read owes; `None` for a
    /// healthy source, for one waiting for a notice, and once the owner
    /// stopped, whose reads are refused. The Windows and Android loops block
    /// no longer than this.
    #[cfg(any(windows, target_os = "android", test))]
    pub(crate) fn retry_deadline(&self) -> Option<web_time::Instant> {
        let deadline = self.admission.retry_deadline()?;
        self.signal
            .upgrade()
            .is_some_and(|signal| signal.accepting())
            .then_some(deadline)
    }

    /// A change notice arrived: a source whose retries ran out, or whose
    /// retry the application's state held, may read again. The turn the
    /// notice brings reads whatever is not delivered yet, a change an earlier
    /// turn dropped included. A retry still pending keeps its
    /// pause, so a burst of notices never reads a failing system faster than
    /// [`READ_RETRIES`].
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn notice(&self) {
        self.admission.notice();
    }

    /// Arm the retry the read just made left owed, or let it wait for a notice
    /// where the application's state holds it.
    fn arm_retry(&self) {
        let Some(deadline) = self.admission.retry_deadline() else {
            return;
        };
        match self.system.retrying() {
            Retrying::AtLoopDeadline => {}
            Retrying::OnTimer(timer) if timer.application_active() => {
                let delay = deadline.saturating_duration_since(self.system.now());
                timer.arm(delay, self.signal.clone());
            }
            Retrying::OnTimer(_) | Retrying::AtNextNotice => self.admission.await_notice(),
        }
    }
}

impl<S: SystemReads> SystemPreferenceSource for NoticedPreferences<S> {
    /// Read the system under the source's admission and return what it
    /// reports. A change is owed to the application's turn the read runs in,
    /// or wakes the owner outside one. A failed or panicking read arms its
    /// retry and is an error; one that left a value unread arms it too and
    /// answers with the values it has. A read off the owner thread is refused
    /// before the admission and changes nothing.
    fn sample(&self) -> Result<SystemPreferences, PlatformError> {
        let Some(signal) = self.signal.upgrade().filter(|signal| signal.accepting()) else {
            return Err(PlatformError::Preferences {
                message: "the preference owner has stopped".into(),
            });
        };
        if signal.owner() != std::thread::current().id() {
            return Err(PlatformError::Preferences {
                message: "system preferences are read on the owner thread".into(),
            });
        }
        let mut caught = FirstPanic::new();
        let read = caught.contain(|| {
            self.admission
                .read_observation(self.system.now(), |previous| self.system.read(previous))
        });
        // A getter can pump messages, and the turn a notice brings then runs
        // inside the read, which refuses it: another one reads what it could
        // not. During an application turn no other turn runs, and the wake is
        // still owed.
        if self.admission.take_notice_unread() && !signal.in_application_turn() {
            let _ = signal.wake();
        }
        match read {
            Some(Ok(Observation {
                values,
                change,
                unread,
            })) => {
                if unread.is_some() {
                    self.arm_retry();
                }
                match change {
                    Change::New | Change::OwedBefore if !signal.in_application_turn() => {
                        // OwnerSignal keeps the wake owed while no turn
                        // callback is registered yet.
                        let _ = signal.wake();
                    }
                    Change::New => {
                        // Delivered in this turn it costs nothing more;
                        // dropped, the turn's end wakes the owner once for it.
                        self.admission.owe(&values);
                        signal.owe_delivery();
                    }
                    // A value owed before is one a turn dropped, and its one
                    // wake is spent: this turn tries it again, and nothing
                    // more wakes for it until a notice.
                    Change::Unchanged | Change::OwedBefore => {}
                }
                // Last, the read being settled, and contained: a subscriber is not ours.
                if let Some(unread) = unread {
                    contain_owner_callback(|| {
                        tracing::warn!(%unread, "system preferences left unread; they keep their values");
                    });
                }
                Ok(values)
            }
            Some(Err(PlatformError::PreferencesDeferred)) => {
                Err(PlatformError::PreferencesDeferred)
            }
            Some(Err(error)) => {
                self.arm_retry();
                Err(error)
            }
            None => {
                // The read's panic is counted as a failed read and retried
                // like one; nobody resumes it.
                let message = caught
                    .held()
                    .and_then(payload_text)
                    .unwrap_or("non-string panic payload")
                    .to_owned();
                if let Some(payload) = caught.into_payload() {
                    discard_payload(payload);
                }
                self.arm_retry();
                Err(PlatformError::Preferences {
                    message: format!("the system preference read panicked: {message}"),
                })
            }
        }
    }

    /// The caller delivered `values`: when they are the latest read's answer
    /// they are the source's accepted value and the delivery the turn owed is
    /// settled; a confirmation of an older read changes nothing.
    fn delivered(&self, values: &SystemPreferences) {
        if self.admission.confirm(values)
            && let Some(signal) = self.signal.upgrade()
        {
            signal.confirm_delivery();
        }
    }
}

/// What a read of the source answers.
struct Observation {
    values: SystemPreferences,
    change: Change,
    /// What the system could not tell in the read just made.
    unread: Option<String>,
}

/// What a read found against the value last delivered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// The value delivered last.
    Unchanged,
    /// A value not delivered yet.
    New,
    /// A value an application turn was owed and has not confirmed: its one
    /// wake is spent.
    OwedBefore,
}

/// The admission of the source's reads: one at a time, a failed one retried
/// on [`READ_RETRIES`], and the value last delivered.
#[derive(Default)]
struct ReadAdmission {
    state: CrossThreadMutex<Admission>,
}

#[derive(Default)]
struct Admission {
    stage: Stage,
    /// Reads in a row that failed or left a value unread.
    failures: u32,
    /// The value the owner's caller last confirmed it delivered; `None` on
    /// a cold source.
    delivered: Option<SystemPreferences>,
    /// What the latest read that answered returned. Only a delivery of it
    /// is confirmed: a confirmation of an older read (a delivery that
    /// re-entered the owner, which read and delivered a newer value) is
    /// ignored.
    latest: Option<SystemPreferences>,
    /// The latest answer still holds: no notice came since it, and no read
    /// failed since. While it holds, a read returns it without asking the
    /// system, except for the retry of a value it left unread.
    current: bool,
    /// A notice came while a read ran.
    noticed_while_reading: bool,
    /// The read it came during ended, and nobody took note of it since.
    notice_unread: bool,
    /// A changed value an application turn was owed, which no delivery
    /// confirmed since; reading it again in a turn owes nothing more until a
    /// notice.
    owed: Option<SystemPreferences>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// A read may run.
    #[default]
    Ready,
    /// A read runs.
    Reading,
    /// A read failed or left a value unread; the next may run at this instant.
    RetryAt(web_time::Instant),
    /// The retries are spent, or a retry was held: the next change notice
    /// lets a read run.
    AwaitingNotice,
}

impl ReadAdmission {
    /// Read the system and compare it with what was delivered. A cold source
    /// has nothing delivered; an error never manufactures a value or returns
    /// an older one as a successful refresh. Nothing is accepted here: only
    /// a confirmed delivery is ([`Self::confirm`]).
    fn read_observation(
        &self,
        now: web_time::Instant,
        sample: impl FnOnce(Option<&SystemPreferences>) -> Result<Sample, PlatformError>,
    ) -> Result<Observation, PlatformError> {
        // Every application turn reads; while the latest answer still holds
        // and no retry of it is due, it is the answer, and the system is not
        // asked. A read nested in the system's own is refused all the same: a
        // getter can pump messages, and what the nested one returned would
        // overtake the answer being assembled.
        let previous = {
            let state = self.state.lock();
            if let Some(latest) = &state.latest
                && state.holds_at(now)
            {
                return Ok(Observation {
                    values: latest.clone(),
                    change: state.change_of(latest),
                    unread: None,
                });
            }
            state.latest.clone()
        };
        let attempt = self.begin(now)?;
        let (values, unread) = sample(previous.as_ref())?.told()?;
        let change = attempt.answered(&values, unread.is_none());
        Ok(Observation {
            values,
            change,
            unread,
        })
    }

    /// An application turn is owed `values`.
    fn owe(&self, values: &SystemPreferences) {
        self.state.lock().owed = Some(values.clone());
    }

    /// The caller delivered `values`. Accepted when they are the latest
    /// answer; a confirmation of an older read is ignored. Returns whether it
    /// was accepted.
    fn confirm(&self, values: &SystemPreferences) -> bool {
        let mut state = self.state.lock();
        if state.latest.as_ref() != Some(values) {
            return false;
        }
        state.delivered = Some(values.clone());
        state.owed = None;
        true
    }

    fn retry_deadline(&self) -> Option<web_time::Instant> {
        let stage = self.state.lock().stage;
        match stage {
            Stage::RetryAt(deadline) => Some(deadline),
            Stage::Ready | Stage::Reading | Stage::AwaitingNotice => None,
        }
    }

    fn notice(&self) {
        let mut state = self.state.lock();
        match state.stage {
            Stage::AwaitingNotice => state.stage = Stage::Ready,
            Stage::Reading => state.noticed_while_reading = true,
            Stage::Ready | Stage::RetryAt(_) => {}
        }
        state.current = false;
    }

    /// Whether a notice came during a read that ended since this was asked
    /// last.
    fn take_notice_unread(&self) -> bool {
        std::mem::take(&mut self.state.lock().notice_unread)
    }

    fn await_notice(&self) {
        let mut state = self.state.lock();
        if matches!(state.stage, Stage::RetryAt(_)) {
            state.stage = Stage::AwaitingNotice;
        }
    }

    fn begin(&self, now: web_time::Instant) -> Result<ReadAttempt<'_>, PlatformError> {
        let mut state = self.state.lock();
        match state.stage {
            Stage::Reading | Stage::AwaitingNotice => {
                return Err(PlatformError::PreferencesDeferred);
            }
            Stage::RetryAt(deadline) if now < deadline => {
                return Err(PlatformError::PreferencesDeferred);
            }
            Stage::Ready | Stage::RetryAt(_) => {}
        }
        state.stage = Stage::Reading;
        Ok(ReadAttempt {
            admission: self,
            now,
            answered: false,
        })
    }
}

/// One admitted read. Dropped unanswered (an error, a panic) it records the
/// failure and the retry it owes; one that left a value unread owes the same
/// retry.
struct ReadAttempt<'a> {
    admission: &'a ReadAdmission,
    now: web_time::Instant,
    answered: bool,
}

impl ReadAttempt<'_> {
    /// The system answered `current`, `complete` when it left no value unread,
    /// and the answer is compared with what was delivered.
    fn answered(mut self, current: &SystemPreferences, complete: bool) -> Change {
        self.answered = true;
        let mut state = self.admission.state.lock();
        // After a notice the next read asks again.
        let noticed = state.read_ends();
        if complete {
            state.stage = Stage::Ready;
            state.failures = 0;
        } else {
            state.owe_retry(self.now, noticed);
        }
        state.current = !noticed;
        state.latest = Some(current.clone());
        state.change_of(current)
    }
}

impl Admission {
    /// Whether the latest answer is what a read at `now` returns.
    fn holds_at(&self, now: web_time::Instant) -> bool {
        self.current
            && match self.stage {
                Stage::Ready | Stage::AwaitingNotice => true,
                Stage::RetryAt(deadline) => now < deadline,
                Stage::Reading => false,
            }
    }

    /// The read made at `now` failed or left a value unread: another retry is
    /// owed, or a notice once they are spent, which one that came during the
    /// read (`noticed`) already is.
    fn owe_retry(&mut self, now: web_time::Instant, noticed: bool) {
        let spent = self.failures;
        self.failures = spent.saturating_add(1);
        let retry = READ_RETRIES
            .pause(spent)
            .and_then(|pause| now.checked_add(pause));
        self.stage = match retry {
            Some(deadline) => Stage::RetryAt(deadline),
            None if noticed => Stage::Ready,
            None => Stage::AwaitingNotice,
        };
    }

    /// Whether a notice came during the read that ends here, which may
    /// postdate what it read.
    fn read_ends(&mut self) -> bool {
        let noticed = std::mem::take(&mut self.noticed_while_reading);
        self.notice_unread |= noticed;
        noticed
    }

    /// What `answer` is against the value delivered and the one owed.
    fn change_of(&self, answer: &SystemPreferences) -> Change {
        if self.delivered.as_ref() == Some(answer) {
            Change::Unchanged
        } else if self.owed.as_ref() == Some(answer) {
            Change::OwedBefore
        } else {
            Change::New
        }
    }
}

impl Drop for ReadAttempt<'_> {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        let mut state = self.admission.state.lock();
        state.current = false;
        let noticed = state.read_ends();
        state.owe_retry(self.now, noticed);
    }
}

#[cfg(test)]
mod tests;
