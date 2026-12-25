//! How a caller on one thread stops waiting for the calls a [`Driver`](crate::Driver) makes on
//! another (ADR-0421 §4).

use std::sync::Arc;

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};

/// Withdraws the calls a [`Driver`](crate::Driver) makes inside
/// [`interruptible`](crate::Driver::interruptible): a Ctrl-C handler, a server whose client
/// cancelled, or a test's own timeout keeps a clone and [raises](Self::raise) it.
///
/// It is for one piece of work and stays raised.
///
/// ```no_run
/// # fn driver() -> flui_driver::Driver { unimplemented!() }
/// use std::time::Duration;
/// use flui_driver::protocol::wait::{Condition, WaitParams};
/// use flui_driver::{Interrupt, Locator};
///
/// let mut driver = driver();
/// let window = driver.main_window()?.id();
/// let interrupt = Interrupt::new();
/// std::thread::spawn({
///     let interrupt = interrupt.clone();
///     move || {
///         std::thread::sleep(Duration::from_secs(30));
///         interrupt.raise();
///     }
/// });
/// let ready = Condition::Appears(Locator::named("Ready"));
/// let outcome = driver.interruptible(&interrupt, |driver| {
///     driver.call::<flui_driver::protocol::method::WaitUntil>(WaitParams::new(window, ready))
/// });
/// # Ok::<(), flui_driver::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct Interrupt {
    word: Arc<Word>,
}

#[derive(Debug, Default)]
struct Word {
    is_raised: CrossThreadMutex<bool>,
    came: CrossThreadCondvar,
}

impl Interrupt {
    /// One that is not raised.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stops waiting. The call under way is withdrawn from the app, which answers within a moment
    /// whether it had begun, and every later one is refused unsent. Raising it again does nothing.
    pub fn raise(&self) {
        *self.word.is_raised.lock() = true;
        self.word.came.notify_all();
    }

    /// Whether it was raised.
    #[must_use]
    pub fn is_raised(&self) -> bool {
        *self.word.is_raised.lock()
    }

    /// Waits until it is raised, for as long as that takes: for a thread that hands the word on to one
    /// that waits for something else.
    pub fn wait(&self) {
        let mut is_raised = self.word.is_raised.lock();
        while !*is_raised {
            self.word.came.wait(&mut is_raised);
        }
    }
}
