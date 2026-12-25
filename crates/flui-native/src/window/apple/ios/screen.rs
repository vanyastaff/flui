//! Keeping the screen lit for a scene's window: the application's idle timer,
//! which every scene of it shares.

use std::cell::Cell;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2_ui_kit::UIApplication;

/// The application's idle timer, which its windows share: off while one of them
/// keeps the screen lit, and then as the first of them found it.
#[derive(Debug, Default)]
pub(super) struct IdleTimer {
    /// How many windows keep the screen lit.
    holds: Cell<usize>,
    /// Whether the application's own code had it off before the first of them.
    was_disabled: Cell<bool>,
}

impl IdleTimer {
    /// Keep the screen lit until the last of what this returns is dropped.
    pub(super) fn hold(self: &Rc<Self>, main: MainThreadMarker) -> LitScreen {
        if self.holds.replace(self.holds.get() + 1) == 0 {
            let application = UIApplication::sharedApplication(main);
            self.was_disabled.set(application.isIdleTimerDisabled());
            application.setIdleTimerDisabled(true);
        }
        LitScreen {
            timer: Rc::clone(self),
            main,
        }
    }
}

/// A device that neither dims nor locks by itself. UIKit reads the timer of the
/// application in front only.
#[derive(Debug)]
pub(super) struct LitScreen {
    timer: Rc<IdleTimer>,
    main: MainThreadMarker,
}

impl Drop for LitScreen {
    fn drop(&mut self) {
        let left = self.timer.holds.get() - 1;
        self.timer.holds.set(left);
        if left == 0 {
            UIApplication::sharedApplication(self.main)
                .setIdleTimerDisabled(self.timer.was_disabled.get());
        }
    }
}
