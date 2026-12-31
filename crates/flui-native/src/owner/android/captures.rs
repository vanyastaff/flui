//! Whether captures see the Activity: what FLUI's windows asked of its
//! `FLAG_SECURE`, and the frames that wait for the answer. Apart from the JNI
//! call that writes the flag (`window::android`), so every host's tests run it.

use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::CapabilityAbsence;
use web_time::Instant;

/// How long a window goes without a frame for a flag the Java main thread does
/// not set: longer than Android lets that thread stall before it reports the
/// application not responding.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// What FLUI's windows asked of their Activity's `FLAG_SECURE`, which keeps it
/// out of captures, and what became of it. The loop's thread asks, and
/// Android's main thread, which owns the flag, answers.
///
/// A window that asked to be kept out is drawn once the flag is set. The window
/// manager hears of the flag in the main thread's next traversal, as for every
/// Android window that sets it while it is shown, so a capture of that very
/// moment may hold the first frame. Where the system refuses, or does not
/// answer, the window is drawn and says that it is not kept out.
#[derive(Debug, Default)]
pub(crate) struct CaptureExclusion(CrossThreadMutex<Exclusion>);

#[derive(Debug, Default)]
struct Exclusion {
    /// How many writes of the flag were asked for.
    asked: u64,
    /// Since when a write that keeps the window out is asked for and not answered.
    awaited: Option<Instant>,
    /// Whether a window of FLUI's asked for the flag. The Activity's theme or its
    /// own code may set it too, which FLUI leaves as it is for as long as no
    /// window of its own asks.
    ours: bool,
    /// Whether the window is in captures though it asked not to be.
    refused: bool,
    /// Whether `refused` changed since the loop last looked.
    changed: bool,
}

impl Exclusion {
    fn refuse(&mut self, refused: bool) {
        self.changed |= self.refused != refused;
        self.refused = refused;
    }
}

/// One write of the flag, which the main thread owes its answer.
#[derive(Debug, Clone, Copy)]
#[must_use = "the flag is written, and the write answered"]
pub(crate) struct FlagWrite {
    pub(crate) excluded: bool,
    /// Its place among those asked for: only the newest one's answer counts.
    nth: u64,
}

impl CaptureExclusion {
    /// A window asks at `now` to be kept out of captures, or no more: the write
    /// of the flag that takes, if any.
    pub(crate) fn ask(&self, excluded: bool, now: Instant) -> Option<FlagWrite> {
        let mut exclusion = self.0.lock();
        if excluded {
            // Asked again, it is owed from the first time on.
            exclusion.awaited.get_or_insert(now);
        } else {
            exclusion.awaited = None;
            exclusion.refuse(false);
        }
        exclusion.ours |= excluded;
        exclusion.ours.then(|| {
            exclusion.asked += 1;
            FlagWrite {
                excluded,
                nth: exclusion.asked,
            }
        })
    }

    /// The main thread did `write`, or could not.
    pub(crate) fn answered(&self, write: FlagWrite, written: bool) {
        let mut exclusion = self.0.lock();
        if write.nth != exclusion.asked {
            return;
        }
        if write.excluded {
            exclusion.awaited = None;
            exclusion.refuse(!written);
        } else if written {
            exclusion.ours = false;
        }
    }

    /// When a window that waits for the flag is drawn without it.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        Some(self.0.lock().awaited? + ANSWER_LIMIT)
    }

    /// Whether the main thread let that deadline pass by `now`, which counts as
    /// a refusal until it answers.
    pub(crate) fn overdue(&self, now: Instant) -> bool {
        let mut exclusion = self.0.lock();
        let overdue = |asked: &mut Instant| now.saturating_duration_since(*asked) >= ANSWER_LIMIT;
        let is_overdue = exclusion.awaited.take_if(overdue).is_some();
        if is_overdue {
            exclusion.refuse(true);
        }
        is_overdue
    }

    /// Whether the window may be drawn.
    pub(crate) fn lets_frames_through(&self) -> bool {
        self.0.lock().awaited.is_none()
    }

    /// Why the window is in captures however it asks; `None` where it is not.
    pub(crate) fn absence(&self) -> Option<CapabilityAbsence> {
        let refused = self.0.lock().refused;
        refused.then_some(CapabilityAbsence::NOT_ON_THIS_DEVICE)
    }

    /// Whether [`absence`](Self::absence) changed since this was last asked.
    pub(crate) fn take_change(&self) -> bool {
        std::mem::take(&mut self.0.lock().changed)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use flui_platform::CapabilityAbsence;
    use web_time::Instant;

    use super::{ANSWER_LIMIT, CaptureExclusion, FlagWrite};

    const REFUSED: Option<CapabilityAbsence> = Some(CapabilityAbsence::NOT_ON_THIS_DEVICE);

    fn asks(captures: &CaptureExclusion, excluded: bool) -> FlagWrite {
        captures
            .ask(excluded, Instant::now())
            .expect("the flag is written")
    }

    /// A window is drawn once its newest request to be kept out of captures was
    /// answered, by the flag or by a refusal, which is then what the window
    /// says of itself until it asks for nothing.
    ///
    /// Red-check: let a frame through while a request is on its way.
    /// ```diff
    /// src/owner/android/captures.rs
    /// -        self.0.lock().awaited.is_none()
    /// +        true
    /// ```
    /// Or hold it for ever after a refusal.
    /// ```diff
    /// src/owner/android/captures.rs
    /// -            exclusion.awaited = None;
    /// +            exclusion.awaited = exclusion.awaited.filter(|_| !written);
    ///              exclusion.refuse(!written);
    /// ```
    /// Or take the answer to an earlier request for the newest one's.
    /// ```diff
    /// src/owner/android/captures.rs
    /// -        if write.nth != exclusion.asked {
    /// -            return;
    /// -        }
    /// ```
    #[test]
    fn a_window_is_drawn_once_captures_leave_it_out() {
        let captures = CaptureExclusion::default();
        assert!(captures.lets_frames_through(), "nothing asked");

        let first = asks(&captures, true);
        let second = asks(&captures, true);
        captures.answered(first, true);
        assert!(!captures.lets_frames_through(), "one is on its way");
        captures.answered(second, true);
        assert!(captures.lets_frames_through());
        assert!(!captures.take_change(), "it was never refused");

        let refused = asks(&captures, true);
        captures.answered(refused, false);
        assert!(captures.lets_frames_through(), "a refusal answers too");
        assert_eq!(captures.absence(), REFUSED);
        assert!(captures.take_change());
        assert!(!captures.take_change(), "told once");
        let _ = asks(&captures, false);
        assert_eq!(captures.absence(), None, "it may ask again");
        assert!(captures.take_change());

        let withdrawn = asks(&captures, true);
        let _ = asks(&captures, false);
        assert!(captures.lets_frames_through(), "nothing to wait for");
        captures.answered(withdrawn, false);
        assert_eq!(captures.absence(), None, "refused what it no longer asks");
    }

    /// The flag is cleared where a window of FLUI's set it, a window before this
    /// one included, and left alone where none did. A write that failed is made
    /// again.
    ///
    /// Red-check: clear it for a window that never asked (the Activity's own
    /// theme set it).
    /// ```diff
    /// src/owner/android/captures.rs
    /// -        exclusion.ours.then(|| {
    /// +        true.then(|| {
    /// ```
    /// Or leave a flag that was set to the next window.
    /// ```diff
    /// src/owner/android/captures.rs
    /// -        exclusion.ours.then(|| {
    /// +        excluded.then(|| {
    /// ```
    /// Or take a failed write for one that cleared it.
    /// ```diff
    /// src/owner/android/captures.rs
    /// -        } else if written {
    /// +        } else {
    /// ```
    #[test]
    fn a_window_clears_only_what_a_window_asked_for() {
        let captures = CaptureExclusion::default();
        let now = Instant::now();
        assert!(captures.ask(false, now).is_none(), "not FLUI's to clear");
        let set = asks(&captures, true);
        captures.answered(set, true);
        let failed = asks(&captures, false);
        captures.answered(failed, false);
        assert_eq!(captures.absence(), None, "only setting it can be refused");
        let cleared = asks(&captures, false);
        captures.answered(cleared, true);
        assert!(captures.ask(false, now).is_none(), "once");
    }

    /// A window whose flag the main thread never sets is drawn after a while, and
    /// says that captures see it, until the flag is set after all.
    ///
    /// Red-check: wait for the answer alone, and it stays black.
    /// ```diff
    /// src/owner/android/captures.rs
    /// -        let is_overdue = exclusion.awaited.take_if(overdue).is_some();
    /// +        let is_overdue = false;
    /// ```
    /// Or wait anew each time the window asks.
    /// ```diff
    /// src/owner/android/captures.rs
    /// -            exclusion.awaited.get_or_insert(now);
    /// +            exclusion.awaited = Some(now);
    /// ```
    #[test]
    fn a_window_waits_for_its_flag_only_so_long() {
        let captures = CaptureExclusion::default();
        let asked = Instant::now();
        let _ = captures.ask(true, asked).expect("the flag is written");
        let again = asked + Duration::from_secs(5);
        let write = captures.ask(true, again).expect("the flag is written");
        assert_eq!(captures.deadline(), Some(asked + ANSWER_LIMIT));
        assert!(!captures.overdue(asked + Duration::from_secs(9)));
        assert!(!captures.lets_frames_through());
        assert!(captures.overdue(asked + ANSWER_LIMIT));
        assert!(captures.lets_frames_through());
        assert_eq!((captures.absence(), captures.deadline()), (REFUSED, None));
        assert!(!captures.overdue(asked + ANSWER_LIMIT * 2), "told once");
        captures.answered(write, true);
        assert_eq!(captures.absence(), None);
    }
}
