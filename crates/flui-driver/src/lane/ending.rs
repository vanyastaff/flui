//! A process asked to end while OS input is out lets go of the input first.
//!
//! A key, a button or a contact a lane pressed stays down in the system when the process goes: the
//! X server, Windows and a device know nothing of who pressed it. Input is down only while a
//! sequence is sent ([`send_guarded`](super::send_guarded) releases it on every exit), and a
//! Ctrl-C, the runner of a test past its time or a closed terminal ends the process in the middle
//! of one, at a point no destructor sees.
//!
//! So while a sequence is out, what asks the process to end is noted and held back ([`HeldBack`]):
//! the sequence stops, in the middle of a pause too, and releases what it pressed. Then the process
//! is sent the same signal again, for what it had set to happen: its default end, or a handler of its
//! own.
//!
//! - **A bound:** the process is held back for about [`RELEASED_WITHIN`] at most. A lane whose call
//!   hangs (an X server another client grabbed) does not keep it from ending.
//! - **Asked again meanwhile** the same way, it is asked once. The system does so by itself: a shell
//!   that hangs up its jobs and the terminal that closes send one `SIGHUP` each, `timeout` signals the
//!   process and then its group. Two signals go on both.
//! - **Unix:** `SIGINT`, `SIGTERM` and `SIGHUP`, those the process does not ignore. `SIGQUIT` asks for
//!   a dump of the process as it is, and is left alone. Between two sequences no handler of the
//!   driver's is set. A handler the process sets while a sequence is out stays, and what it hears is
//!   not held back any more: it hears of the signal at once, and a sequence that is out stops where it
//!   passes the signal on to the one it replaced.
//! - **Windows:** a console's events.
//!
//! A process that is killed (`SIGKILL`, `TerminateProcess`) is told nothing, and what it held stays
//! down.
//!
//! The statics here are of ADR-0097's class `process`: what a signal or a console's event does is
//! set once for the whole process, and its handler is handed nothing to find an owner by.

use std::time::Duration;

#[cfg(unix)]
use self::unix as system;
#[cfg(windows)]
use self::windows as system;

/// How long the process is held back for the release: less than Windows waits for the handlers of a
/// console that is closed, 5 s.
#[cfg_attr(
    not(any(unix, windows)),
    expect(dead_code, reason = "nothing is held back")
)]
const RELEASED_WITHIN: Duration = Duration::from_secs(3);

/// What asks the process to end is held back while one of these lives: see the
/// [module docs](self).
#[must_use = "dropped at once, it holds nothing back"]
#[derive(Debug)]
pub(super) struct HeldBack(());

/// Hold back what asks the process to end, until the answer drops.
pub(super) fn hold_back() -> HeldBack {
    system::begin();
    HeldBack(())
}

impl HeldBack {
    /// Whether the process was asked to end.
    #[expect(
        clippy::unused_self,
        reason = "asked of whoever holds it back: with nothing held back nothing is noted"
    )]
    pub(super) fn is_asked(&self) -> bool {
        system::is_asked()
    }
}

impl Drop for HeldBack {
    fn drop(&mut self) {
        system::end();
    }
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "signal dispositions; the handler makes async-signal-safe calls alone"
)]
mod unix {
    use std::mem::MaybeUninit;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard};
    use libc::{SIGHUP, SIGINT, SIGTERM, c_int, sigaction, sigset_t};

    use super::RELEASED_WITHIN;

    /// What asks a process to end and can be answered.
    const SIGNALS: [c_int; 3] = [SIGINT, SIGTERM, SIGHUP];

    /// How often the watcher looks for a signal: a handler may wake no one.
    const LOOK: Duration = Duration::from_millis(50);

    /// What the handler and the sequences tell each other, in one word so that no signal falls
    /// between two: whether a sequence is out ([`HOLDING`], [`CHANGING`], neither), what was heard
    /// meanwhile ([`HEARD`], and in the lowest bits those of [`SIGNALS`] to hand on), and above the
    /// flags a count of the times it became `HOLDING` ([`RUN`]), so that a handler that is stopped
    /// for the length of a sequence does not take the next for it.
    static NOTED: AtomicU32 = AtomicU32::new(0);

    /// The bits of [`SIGNALS`].
    const ALL_SIGNALS: u32 = (1 << SIGNALS.len()) - 1;

    /// A sequence is out, and signals are noted.
    const HOLDING: u32 = 1 << 8;

    /// What the signals do is being changed, as the first sequence begins or as the signals go on.
    const CHANGING: u32 = 1 << 9;

    /// The process was asked to end and has heard of it: a handler it set over [`note`] while a
    /// sequence was out passed the signal on.
    const HEARD: u32 = 1 << 10;

    /// One of the count.
    const RUN: u32 = 1 << 11;

    /// Whether the process set a handler of its own over [`note`] while a sequence was out, for each
    /// of [`SIGNALS`]. It stays, and may call `note`, which it took for the one before it. `note`
    /// never goes over it again: it could not tell the signal it is given from the one passed on.
    static IS_TAKEN: [AtomicBool; SIGNALS.len()] =
        [const { AtomicBool::new(false) }; SIGNALS.len()];

    /// The handler, default or ignoring that the end of the last sequence put back, for each of
    /// [`SIGNALS`]: where another one stands and `note` runs, that one called it.
    static PUT_BACK: [AtomicUsize; SIGNALS.len()] = [const { AtomicUsize::new(0) }; SIGNALS.len()];

    static OUT: CrossThreadMutex<Out> = CrossThreadMutex::new(Out {
        sequences: 0,
        before: [None; SIGNALS.len()],
        is_given_up: false,
        is_watched: false,
    });

    /// The last sequence that was out ended.
    static ALL_ENDED: CrossThreadCondvar = CrossThreadCondvar::new();

    struct Out {
        /// How many sequences are out, of every lane of the process.
        sequences: usize,
        /// What each signal did before the first of them; `None` for one that was left alone.
        before: [Option<sigaction>; SIGNALS.len()],
        /// Whether the process was asked to end and its signal went on before the sequences ended.
        is_given_up: bool,
        /// Whether a thread runs [`watch`].
        is_watched: bool,
    }

    extern "C" fn note(signal: c_int) {
        let Some(place) = SIGNALS.iter().position(|of_ours| *of_ours == signal) else {
            return;
        };
        let now = loop {
            let noted = NOTED.load(Ordering::SeqCst);
            if noted & CHANGING != 0 {
                // A few system calls of another thread: the one that makes them holds off its own.
                std::hint::spin_loop();
                continue;
            }
            // While a sequence is out nothing but a handler of the process's own takes the place of
            // this one, and calls it.
            let now = action_of(signal).map(|now| now.sa_sigaction);
            let next = match (noted & HOLDING != 0, now == Some(note_address())) {
                (false, _) => noted,
                (true, true) => noted | 1 << place,
                (true, false) => noted | HEARD,
            };
            let is_told = NOTED.compare_exchange(noted, next, Ordering::SeqCst, Ordering::SeqCst);
            if is_told.is_err() {
                continue;
            }
            if noted & HOLDING != 0 {
                return;
            }
            break now;
        };
        // Nothing is held back: the last sequence ended as this handler began, or a handler of the
        // process's own called it, or whoever had saved it set it again.
        if now == Some(note_address()) {
            // SAFETY: async-signal-safe, on the signal this handler was set for.
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        } else if IS_TAKEN[place].load(Ordering::SeqCst)
            || now != Some(PUT_BACK[place].load(Ordering::SeqCst))
        {
            // The handler that called this one has heard of the signal. Asked again it would call this
            // one again, for ever.
            return;
        }
        // The signal is blocked while its handler runs, and is delivered as this one returns.
        // SAFETY: async-signal-safe.
        unsafe { libc::raise(signal) };
    }

    fn note_address() -> libc::sighandler_t {
        note as extern "C" fn(c_int) as libc::sighandler_t
    }

    /// What `signal` does now. Async-signal-safe.
    fn action_of(signal: c_int) -> Option<sigaction> {
        let mut action = MaybeUninit::<sigaction>::uninit();
        // SAFETY: a null new action only reads; the call fills `action` when it answers 0.
        unsafe {
            (sigaction(signal, std::ptr::null(), action.as_mut_ptr()) == 0)
                .then(|| action.assume_init())
        }
    }

    /// Makes `action` what `signal` does and answers with what it did, in one call, so that an
    /// action the process sets at that moment is not lost. `None` when the system refuses.
    fn swap(signal: c_int, action: &sigaction) -> Option<sigaction> {
        let mut before = MaybeUninit::<sigaction>::uninit();
        // SAFETY: `action` is whole, given by the system or made by `replace`; the call fills
        // `before` when it answers 0.
        unsafe {
            (sigaction(signal, action, before.as_mut_ptr()) == 0).then(|| before.assume_init())
        }
    }

    /// Puts [`note`] in the place of what the signal at `place` of [`SIGNALS`] does, which is
    /// answered; `None` where the process ignores the signal or set a handler over `note` before, or
    /// the system refuses.
    fn replace(place: usize) -> Option<sigaction> {
        let signal = SIGNALS[place];
        let is_ignored = |action: &sigaction| action.sa_sigaction == libc::SIG_IGN;
        if IS_TAKEN[place].load(Ordering::SeqCst) || is_ignored(&action_of(signal)?) {
            return None;
        }
        // SAFETY: an all-zero `sigaction` is one; its fields are set below.
        let mut noted = unsafe { MaybeUninit::<sigaction>::zeroed().assume_init() };
        noted.sa_sigaction = note_address();
        noted.sa_flags = libc::SA_RESTART;
        // SAFETY: `noted` is a whole action.
        unsafe { libc::sigemptyset(&raw mut noted.sa_mask) };
        // `note` takes the one argument a handler without `SA_SIGINFO` is given.
        let before = swap(signal, &noted)?;
        if is_ignored(&before) {
            put_back(place, before);
            return None;
        }
        Some(before)
    }

    /// Puts `before` in the place of [`note`] for the signal at `place` of [`SIGNALS`]. An action the
    /// process set meanwhile stays.
    fn put_back(place: usize, before: sigaction) {
        let signal = SIGNALS[place];
        let Some(mut now) = action_of(signal) else {
            return;
        };
        let mut is_taken = now.sa_sigaction != note_address();
        if !is_taken {
            PUT_BACK[place].store(before.sa_sigaction, Ordering::SeqCst);
            // What is taken off is `note`, or an action the process set since it was read, which goes
            // back in the same way.
            let mut expected = note_address();
            now = before;
            while let Some(taken_off) = swap(signal, &now)
                && taken_off.sa_sigaction != expected
            {
                is_taken = true;
                expected = now.sa_sigaction;
                now = taken_off;
            }
        }
        if is_taken && !matches!(now.sa_sigaction, libc::SIG_DFL | libc::SIG_IGN) {
            IS_TAKEN[place].store(true, Ordering::SeqCst);
        }
    }

    fn is_noted() -> bool {
        NOTED.load(Ordering::SeqCst) & (ALL_SIGNALS | HEARD) != 0
    }

    pub(super) fn begin() {
        let mut out = OUT.lock();
        if out.sequences == 0 {
            out.is_given_up = false;
            change(|run| {
                out.before = std::array::from_fn(replace);
                run.wrapping_add(RUN) | HOLDING
            });
        }
        out.sequences += 1;
        if !out.is_watched {
            // Without a watcher a lane whose call hangs holds the process back for as long.
            out.is_watched = std::thread::Builder::new()
                .name("flui-driver-ending".into())
                .spawn(watch)
                .is_ok();
        }
    }

    pub(super) fn is_asked() -> bool {
        is_noted() || OUT.lock().is_given_up
    }

    pub(super) fn end() {
        let mut out = OUT.lock();
        out.sequences -= 1;
        if out.sequences == 0 {
            ALL_ENDED.notify_all();
            hand_on(out);
        }
    }

    /// Runs on a thread of its own while a sequence is out: a signal noted for [`RELEASED_WITHIN`]
    /// goes on with the sequence still out.
    fn watch() {
        let mut noted_at = None;
        let mut out = OUT.lock();
        while out.sequences > 0 {
            if !is_noted() {
                noted_at = None;
            } else if noted_at.get_or_insert_with(Instant::now).elapsed() >= RELEASED_WITHIN {
                out.is_given_up = true;
                out.is_watched = false;
                hand_on(out);
                return;
            }
            let _ = ALL_ENDED.wait_while_until(
                &mut out,
                |out| out.sequences > 0,
                Instant::now() + LOOK,
            );
        }
        out.is_watched = false;
    }

    /// Runs `actions`, which changes what [`SIGNALS`] do, with every [`note`] waiting for it: it is
    /// given the count of [`NOTED`] and answers what `NOTED` holds from then on. Answers what was
    /// noted before.
    fn change(actions: impl FnOnce(u32) -> u32) -> u32 {
        // On this thread `note` would wait for what it interrupted.
        let mask = change_mask(libc::SIG_BLOCK, set_of(&SIGNALS));
        let noted = NOTED.fetch_or(CHANGING, Ordering::SeqCst);
        NOTED.store(actions(noted & !(RUN - 1)), Ordering::SeqCst);
        change_mask(libc::SIG_SETMASK, mask);
        noted
    }

    /// Put back what each signal did, and give the process those that were noted, which does with
    /// them what it had set.
    fn hand_on(mut out: CrossThreadMutexGuard<'_, Out>) {
        let before = std::mem::take(&mut out.before);
        let noted = change(|run| {
            for (place, before) in before.into_iter().enumerate() {
                if let Some(before) = before {
                    put_back(place, before);
                }
            }
            run
        });
        // The process's own handlers may run here, on this thread.
        drop(out);
        for (place, signal) in SIGNALS.into_iter().enumerate() {
            if noted & 1 << place != 0 {
                // SAFETY: a signal of `SIGNALS`, to this process.
                unsafe { libc::kill(libc::getpid(), signal) };
            }
        }
    }

    fn set_of(signals: &[c_int]) -> sigset_t {
        let mut set = MaybeUninit::<sigset_t>::uninit();
        // SAFETY: the first call makes the set, and the others add signals there are to it.
        unsafe {
            libc::sigemptyset(set.as_mut_ptr());
            for signal in signals {
                libc::sigaddset(set.as_mut_ptr(), *signal);
            }
            set.assume_init()
        }
    }

    /// Changes which signals this thread holds off, and answers with those it held off before.
    fn change_mask(how: c_int, set: sigset_t) -> sigset_t {
        let mut before = set_of(&[]);
        // SAFETY: two whole sets of this frame's. It fails for an unknown `how` alone.
        unsafe { libc::pthread_sigmask(how, &raw const set, &raw mut before) };
        before
    }
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "the console's control handler, a function that lives as long as the process"
)]
mod windows {
    use std::sync::Once;
    use std::time::{Duration, Instant};

    use ::windows::Win32::System::Console::SetConsoleCtrlHandler;
    use ::windows::core::BOOL;
    use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};

    use super::RELEASED_WITHIN;

    /// How long after an event went on no sequence starts: the system ends the process on a thread
    /// of its own, and what was pressed meanwhile would stay down. A process that is still there
    /// after it has a handler that keeps it.
    const ENDS_WITHIN: Duration = Duration::from_secs(1);

    /// Set by the first sequence, and never taken back: the system may hold the lock it changes its
    /// handlers under while one runs, and one of ours that waits for a release would then stop the
    /// lane that is to release. With nothing out it hands every event on at once.
    static HANDLER: Once = Once::new();

    static OUT: CrossThreadMutex<Out> = CrossThreadMutex::new(Out {
        sequences: 0,
        waiting: 0,
        asked: None,
    });

    /// The last sequence that was out ended.
    static ALL_ENDED: CrossThreadCondvar = CrossThreadCondvar::new();

    struct Out {
        /// How many sequences are out, of every lane of the process.
        sequences: usize,
        /// How many events wait for the sequences.
        waiting: usize,
        /// When the last event came or went on.
        asked: Option<Instant>,
    }

    /// Runs on a thread the system starts for the event, and hands it on to the handler set before
    /// this one, at last the system's, which ends the process.
    unsafe extern "system" fn note(_event: u32) -> BOOL {
        let mut out = OUT.lock();
        out.asked = Some(Instant::now());
        out.waiting += 1;
        // Past it the process ends with what the sequence holds.
        let _ = ALL_ENDED.wait_while_until(
            &mut out,
            |out| out.sequences > 0,
            Instant::now() + RELEASED_WITHIN,
        );
        out.waiting -= 1;
        out.asked = Some(Instant::now());
        false.into()
    }

    pub(super) fn begin() {
        HANDLER.call_once(|| {
            // Refused, an event ends the process at once.
            // SAFETY: `note` has the handler's signature and lives as long as the process.
            let _ = unsafe { SetConsoleCtrlHandler(Some(note), true) };
        });
        let mut out = OUT.lock();
        let is_over = |asked: Instant| asked.elapsed() >= ENDS_WITHIN;
        if out.sequences == 0 && out.waiting == 0 && out.asked.is_some_and(is_over) {
            out.asked = None;
        }
        out.sequences += 1;
    }

    pub(super) fn is_asked() -> bool {
        OUT.lock().asked.is_some()
    }

    pub(super) fn end() {
        let mut out = OUT.lock();
        out.sequences -= 1;
        if out.sequences == 0 {
            ALL_ENDED.notify_all();
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod system {
    pub(super) fn begin() {}

    pub(super) fn is_asked() -> bool {
        false
    }

    pub(super) fn end() {}
}
