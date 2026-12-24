//! A window's screen that stays on ([`WindowCommand::KeepScreenOn`]): the
//! system's hold of it, kept while the window asks and no longer than the window.
//!
//! What the hold is belongs to each host (a power request, an activity, an
//! inhibitor); letting go of it is its `Drop`. When it is asked for belongs to
//! `WindowHandle::keep_screen_on` of `flui-view`, which takes it back from a
//! window nobody sees.
//!
//! [`WindowCommand::KeepScreenOn`]: flui_platform::WindowCommand::KeepScreenOn

use std::cell::RefCell;

/// The system's hold `H` of a window's screen, while the window asks for it.
#[derive(Debug)]
pub(crate) struct ScreenOn<H>(RefCell<Option<H>>);

impl<H> Default for ScreenOn<H> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<H> ScreenOn<H> {
    /// Keep the screen on with what `take` gets from the system, or let it go.
    /// Asked for what already is, it does nothing.
    ///
    /// # Errors
    /// What `take` fails with: the screen is not kept on, and the next request
    /// asks the system again.
    pub(crate) fn keep<E>(&self, on: bool, take: impl FnOnce() -> Result<H, E>) -> Result<(), E> {
        if on == self.0.borrow().is_some() {
            return Ok(());
        }
        let hold = if on { Some(take()?) } else { None };
        // Let go with no borrow held: a hold's `Drop` calls the system.
        drop(self.0.replace(hold));
        Ok(())
    }

    /// Let the screen go, as the window closes while something still names it.
    pub(crate) fn let_go(&self) {
        drop(self.0.take());
    }
}

#[cfg(any(windows, test))]
impl<H> ScreenOn<H> {
    /// Ask again for what the system may have ended without a word, where the
    /// window still asks for it.
    ///
    /// # Errors
    /// What `take` fails with: the window keeps the hold it had.
    pub(crate) fn renew<E>(&self, take: impl FnOnce() -> Result<H, E>) -> Result<(), E> {
        if self.0.borrow().is_some() {
            let hold = take()?;
            drop(self.0.replace(Some(hold)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::ScreenOn;

    /// The system is asked once however often the window asks, again after it
    /// refused, and is let go once: by the window's word or with the window.
    #[test]
    fn a_hold_is_taken_once_and_let_go_once() {
        let system = Rc::new(());
        let asked = Cell::new(0);
        let screen = ScreenOn::default();
        let keep = |on, granted: bool| {
            screen.keep(on, || {
                asked.set(asked.get() + 1);
                granted.then(|| Rc::clone(&system)).ok_or("refused")
            })
        };
        let held = || Rc::strong_count(&system) - 1;

        assert_eq!(keep(false, true), Ok(()));
        assert_eq!((asked.get(), held()), (0, 0), "nothing was held");
        assert_eq!(keep(true, false), Err("refused"));
        assert_eq!((asked.get(), held()), (1, 0));
        assert_eq!((keep(true, true), keep(true, true)), (Ok(()), Ok(())));
        assert_eq!((asked.get(), held()), (2, 1));
        assert_eq!(keep(false, true), Ok(()));
        assert_eq!(held(), 0);
        assert_eq!(keep(true, true), Ok(()));
        assert_eq!(held(), 1);
        screen.let_go();
        assert_eq!(held(), 0, "the window closed");
        assert_eq!(keep(true, true), Ok(()));
        drop(screen);
        assert_eq!(held(), 0, "the window took its hold along");
    }

    /// A hold the system may have ended is asked for anew, once, and only while
    /// the window asks for its screen.
    #[test]
    fn a_hold_is_renewed_while_it_is_asked_for() {
        let screen = ScreenOn::default();
        let holds = || *screen.0.borrow();
        assert_eq!(screen.renew(|| Ok::<_, &str>("unasked")), Ok(()));
        assert_eq!(holds(), None);
        assert_eq!(screen.keep(true, || Ok::<_, &str>("first")), Ok(()));
        assert_eq!(screen.renew(|| Err("refused")), Err("refused"));
        assert_eq!(holds(), Some("first"));
        assert_eq!(screen.renew(|| Ok::<_, &str>("after a sleep")), Ok(()));
        assert_eq!(holds(), Some("after a sleep"));
        assert_eq!(screen.keep(false, || Err("not asked for")), Ok(()));
        assert_eq!(holds(), None);
    }
}
