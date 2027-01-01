//! Whether a program ever comes to a place in its code (ADR-0594).
//!
//! A mark is for code that a match makes reachable from every program although
//! few programs make the value it is for. The place that makes the value marks
//! a [`ReachedFlag`], and the code behind the match asks for the mark. Where the
//! whole program is optimised at once (`lto = "fat"`) and nothing in it makes
//! the value, the optimiser sees a mark nobody sets, and the code behind the
//! question is left out of the binary. Any other build keeps the code and runs
//! the same.
//!
//! A type that holds the value and asks in its one accessor leaves no reader
//! that forgets to, as `flui-painting` does for a display list's payloads.
//!
//! ```
//! use flui_foundation::reached::ReachedFlag;
//!
//! /// A drawing few programs record.
//! struct Rare(u32);
//!
//! static RARE_MADE: ReachedFlag = ReachedFlag::new();
//!
//! fn make(size: u32) -> Rare {
//!     RARE_MADE.mark();
//!     Rare(size)
//! }
//!
//! fn draw(rare: &Rare) -> u32 {
//!     RARE_MADE.expect_marked();
//!     rare.0 * 2
//! }
//!
//! assert_eq!(draw(&make(21)), 42);
//! ```

use std::sync::atomic::{AtomicBool, Ordering};

/// A mark set where a program comes to some place, and never taken away.
///
/// Declare it as a private `static` that nothing but [`mark`](Self::mark) and
/// [`expect_marked`](Self::expect_marked) touches: a reference to it that escapes
/// hides from the optimiser that nobody sets it.
///
/// The accesses are relaxed. A thread that marks sees its own mark, and a value
/// handed to another thread carries it there: whatever hands the value over
/// orders all that came before it, the mark included, ahead of the read.
#[derive(Debug, Default)]
pub struct ReachedFlag(AtomicBool);

impl ReachedFlag {
    /// A place not come to yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// Marks the place as come to, for the rest of the program.
    pub fn mark(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Asks for the mark before code that is of use only behind it.
    ///
    /// # Panics
    ///
    /// Panics when the place was never come to: a value was made past it, and
    /// a program that left the code out has nothing to run.
    pub fn expect_marked(&self) {
        if !self.0.load(Ordering::Relaxed) {
            never_marked();
        }
    }
}

#[cold]
#[inline(never)]
fn never_marked() -> ! {
    panic!("BUG: a value is read whose making was never marked");
}
