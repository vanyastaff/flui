//! How long a runtime's work has waited for a frame (ADR-0507 §1).
//!
//! A window system tells that nobody sees a window, and gives such a window no frame. The two are
//! not one: AppKit stops its display pass up to a second before the notice, a browser gives no
//! animation frame to a document scrolled out of sight in another one's `iframe`, and a compositor
//! whose `xdg_toplevel` is older than version 6 never tells. A runtime that waited for its frame
//! would stand still meanwhile, so the owner's turn takes over work whose frame does not come
//! ([`UpdateScheduler::withhold_frames`](flui_scheduler::UpdateScheduler::withhold_frames)), until
//! a window of the runtime is given one.

use std::cell::Cell;
use std::time::Duration;

use web_time::Instant;

/// How long work waits for the frame that is to serve it. Longer than a frame takes to come to a
/// window that gets one, at two refreshes of a 30 Hz display and a chain that must first drain,
/// and short for a person who waits for a timer.
pub(super) const FRAME_WAIT: Duration = Duration::from_millis(100);

/// Since when a runtime's work can have had a frame and had none.
#[derive(Debug, Default)]
pub(super) struct FrameWait {
    /// When the owner was free for a frame, as the first question after the last one found: a
    /// frame that itself takes long keeps nobody from the next.
    free_since: Cell<Option<Instant>>,
    /// Since when work without an instant of its own, a woken task or the demand of a frame, has
    /// waited, as the first question after it found.
    ready_since: Cell<Option<Instant>>,
    /// The latest deadline a window was asked for a frame at while none came.
    asked_at: Cell<Option<Instant>>,
}

impl FrameWait {
    /// The wait begins anew: a window of the runtime was given a frame, or its frames went off or
    /// came back.
    pub(super) fn start_over(&self) {
        self.free_since.set(None);
        self.ready_since.set(None);
        self.asked_at.set(None);
    }

    /// The earliest of `deadlines` a window is still to be asked for a frame at, asked at `now`
    /// while none comes.
    ///
    /// One that has passed is named once, since the window keeps what it was asked until it is
    /// given a frame. Named at each question, it would have another window of the application
    /// draw at every refresh: that window's frames wake the loop, and serve nothing of it.
    pub(super) fn to_ask_at(
        &self,
        now: Instant,
        deadlines: impl FnOnce(&mut dyn FnMut(Instant)),
    ) -> Option<Instant> {
        let asked = self.asked_at.get();
        let mut earliest: Option<Instant> = None;
        deadlines(&mut |at| {
            if asked.is_none_or(|asked| at > asked) {
                earliest = Some(earliest.map_or(at, |earliest| earliest.min(at)));
            }
        });
        if earliest.is_some_and(|at| at <= now) {
            self.asked_at.set(earliest);
        }
        earliest
    }

    /// When the wait of what a frame is to serve is over, asked at `now` of work that is `ready`
    /// and of what is due at `due`. `None` while nothing waits.
    pub(super) fn over_at(
        &self,
        now: Instant,
        due: Option<Instant>,
        ready: bool,
    ) -> Option<Instant> {
        let first_asked = |since: &Cell<Option<Instant>>| {
            let at = since.get().unwrap_or(now);
            since.set(Some(at));
            at
        };
        let free = first_asked(&self.free_since);
        let ready = if ready {
            Some(first_asked(&self.ready_since))
        } else {
            self.ready_since.set(None);
            None
        };
        let waits_since = [due, ready].into_iter().flatten().min()?;
        waits_since.max(free).checked_add(FRAME_WAIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Red-check: count from the latest of the two.
    /// ```diff
    /// src/ui_runtime/frame_wait.rs
    /// -        let waits_since = [due, ready].into_iter().flatten().min()?;
    /// +        let waits_since = [due, ready].into_iter().flatten().max()?;
    /// ```
    /// Red-check: start the wait over at each question.
    /// ```diff
    /// src/ui_runtime/frame_wait.rs
    /// -            let at = since.get().unwrap_or(now);
    /// +            let at = now;
    /// ```
    #[test]
    fn work_waits_for_its_frame_from_the_first_of_it() {
        let (wait, start) = (FrameWait::default(), Instant::now());
        assert_eq!(wait.over_at(start, None, false), None);
        let due = start + 30 * MS;
        assert_eq!(
            wait.over_at(start, Some(due), false),
            Some(due + FRAME_WAIT)
        );
        let ready = start + 5 * MS;
        for asked in [ready, start + 60 * MS] {
            assert_eq!(
                wait.over_at(asked, Some(due), true),
                Some(ready + FRAME_WAIT),
                "a later question moves nothing"
            );
        }
    }

    /// Red-check: name a deadline that has passed at each question.
    /// ```diff
    /// src/ui_runtime/frame_wait.rs
    /// -            if asked.is_none_or(|asked| at > asked) {
    /// +            if true {
    /// ```
    /// Red-check: name no deadline that has passed.
    /// ```diff
    /// src/ui_runtime/frame_wait.rs
    /// -            if asked.is_none_or(|asked| at > asked) {
    /// +            if at > now {
    /// ```
    #[test]
    fn a_window_is_asked_once_for_each_frame_that_is_due() {
        let (wait, start) = (FrameWait::default(), Instant::now());
        let (first, second) = (start + 10 * MS, start + 20 * MS);
        let ask = |at| {
            wait.to_ask_at(at, |visit| {
                visit(second);
                visit(first);
            })
        };
        assert_eq!(ask(start), Some(first));
        assert_eq!(ask(start), Some(first), "to come");
        assert_eq!(ask(first), Some(first), "due");
        assert_eq!(ask(first), Some(second), "asked for");
        assert_eq!(ask(second), Some(second));
        assert_eq!(ask(second), None);
        wait.start_over();
        assert_eq!(ask(second), Some(first), "a frame came, and served neither");
    }

    /// Red-check: keep `ready_since` once the work is gone.
    /// ```diff
    /// src/ui_runtime/frame_wait.rs
    /// -            self.ready_since.set(None);
    /// -            None
    /// +            None
    /// ```
    #[test]
    fn work_that_was_served_leaves_no_wait_behind() {
        let (wait, start) = (FrameWait::default(), Instant::now());
        let _ = wait.over_at(start, None, true);
        assert_eq!(wait.over_at(start + 10 * MS, None, false), None);
        let ready = start + 80 * MS;
        assert_eq!(wait.over_at(ready, None, true), Some(ready + FRAME_WAIT));
    }

    /// What came due while a long frame ran has waited for no frame yet.
    ///
    /// Red-check: count from the deadline alone, and the owner's turn runs before a frame that is on
    /// its way.
    /// ```diff
    /// src/ui_runtime/frame_wait.rs
    /// -        waits_since.max(free).checked_add(FRAME_WAIT)
    /// +        waits_since.checked_add(FRAME_WAIT)
    /// ```
    #[test]
    fn the_wait_begins_once_the_frame_before_it_ended() {
        let (wait, start) = (FrameWait::default(), Instant::now());
        let _ = wait.over_at(start, None, false);
        wait.start_over();
        let (due, ended) = (start + 10 * MS, start + 250 * MS);
        assert_eq!(
            wait.over_at(ended, Some(due), true),
            Some(ended + FRAME_WAIT)
        );
        assert_eq!(
            wait.over_at(ended + 40 * MS, Some(due), true),
            Some(ended + FRAME_WAIT)
        );
    }
}
