//! Whose the front of the screen is, and how the app gets there.
//!
//! Input goes to the app only while its window is the frontmost one and it is the application keys go to
//! ([`check_event`](super::safety::check_event)). The window server and the accessibility API each know a part of
//! that: [`ahead`] joins what they answer. The system brings an app to the front in its own time, and macOS 26 now
//! and then leaves the request of an app started from a command line at that, so [`come`] makes it again until the
//! app is there, its window is gone or the wait is over.

use std::fmt;
use std::time::Duration;

use crate::error::{Error, Result};
use crate::lane::macos::screen::WindowInfo;

/// How long the app is waited for.
pub const WITHIN: Duration = Duration::from_secs(3);

/// How long after the answer to a request the next one is made.
pub const AGAIN_AFTER: Duration = Duration::from_millis(500);

/// Whose the front is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the app has it, something else does, or its window is gone"
)]
pub enum Front {
    /// The app's window is the frontmost one and the app takes the keys.
    Ours,
    /// Something is ahead of the app.
    Behind(Ahead),
    /// The app's window no longer exists.
    WindowGone,
}

/// What has the front in the app's place, or the keys.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ahead {
    /// Another window, for people; none where the window server shows no ordinary one.
    Window(Option<String>),
    /// The app's window is the frontmost one, and the keys go to this process.
    Process(i32),
    /// The app's window is the frontmost one, the system names no process that takes the keys, and the app does
    /// not say that it is the active one: why the system named none, where it said.
    Nobody(Option<String>),
}

impl fmt::Display for Ahead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Window(None) => f.write_str("the app's window is not in front"),
            Self::Window(Some(window)) => {
                write!(f, "the app's window is not in front ({window} is)")
            }
            Self::Process(pid) => write!(
                f,
                "the app's window is in front and the keys go to process {pid}"
            ),
            Self::Nobody(why) => {
                f.write_str(
                    "the app's window is in front, but the app is not the active one and the system names none",
                )?;
                why.as_ref().map_or(Ok(()), |why| write!(f, " ({why})"))
            }
        }
    }
}

/// What is ahead of the app `pid` with the window `number`. `front` is the frontmost ordinary window, and
/// `focused` the process the system says takes the keys. Where it names none, or could not be asked, the app itself
/// is, by `is_active`.
#[must_use]
pub fn ahead(
    (pid, number): (i32, u32),
    front: Option<&WindowInfo>,
    focused: Result<Option<i32>, String>,
    is_active: impl FnOnce() -> bool,
) -> Option<Ahead> {
    if front.is_none_or(|front| front.number != number) {
        return Some(Ahead::Window(front.map(WindowInfo::describe)));
    }
    match focused {
        Ok(Some(focused)) => (focused != pid).then_some(Ahead::Process(focused)),
        unnamed => (!is_active()).then_some(Ahead::Nobody(unnamed.err())),
    }
}

/// The desktop as [`come`] waits on it.
pub trait Desktop {
    /// Whose the front is now.
    ///
    /// # Errors
    ///
    /// The window server's.
    fn look(&mut self) -> Result<Front>;

    /// Refuse to wait on, or to ask for the front, where it is no longer the lane's to ask for. Asked at every turn
    /// of the wait: what the lane pressed before it stays down for as long as it lasts.
    ///
    /// # Errors
    ///
    /// [`Error::InterruptedByUser`](crate::Error::InterruptedByUser) where a person has used the desktop, whose the
    /// front is then; [`Error::AskedToEnd`](crate::Error::AskedToEnd) where the driver's process was asked to end.
    fn undisturbed(&mut self) -> Result<()>;

    /// Ask the system to bring the app to the front.
    fn ask(&mut self);

    /// Let a moment pass.
    fn rest(&mut self);

    /// How long the wait has lasted.
    fn waited(&self) -> Duration;
}

/// Whose the front of the screen is once the app was asked for and waited for: [`WITHIN`], and what the request, the
/// moment after it or the look under way by then still take.
///
/// # Errors
///
/// The first of the desktop's.
pub fn come(desktop: &mut impl Desktop) -> Result<Front> {
    let mut asks_at = Duration::ZERO;
    loop {
        let front = desktop.look()?;
        if !matches!(front, Front::Behind(_)) {
            return Ok(front);
        }
        desktop.undisturbed()?;
        if desktop.waited() >= WITHIN {
            return Ok(front);
        }
        if desktop.waited() >= asks_at {
            desktop.ask();
            asks_at = desktop.waited() + AGAIN_AFTER;
        }
        desktop.rest();
    }
}

/// How long a window is at one place before it counts as standing there: several refreshes of any screen.
pub const STILL_FOR: Duration = Duration::from_millis(100);

/// Where a window stands, by `place`, once it is at one place for [`STILL_FOR`]. An app that comes to the front from
/// another space brings its space along, and its window is listed all the way as the space slides in: a point computed
/// from such a frame is beside the window a moment later. `rest` lets a moment pass and answers how long the wait has
/// lasted.
///
/// # Errors
///
/// The first of `place` and `rest`; [`Error::Busy`](crate::Error::Busy) for a window still moving after [`WITHIN`].
pub fn standing<P: PartialEq>(
    mut place: impl FnMut() -> Result<P>,
    mut rest: impl FnMut() -> Result<Duration>,
) -> Result<P> {
    let mut last = place()?;
    let mut since = Duration::ZERO;
    loop {
        let waited = rest()?;
        let now = place()?;
        if now != last {
            last = now;
            since = waited;
        } else if waited.saturating_sub(since) >= STILL_FOR {
            return Ok(last);
        }
        if waited >= WITHIN {
            return Err(Error::busy(
                "the app's window does not stand still: no point in it can be aimed at",
            ));
        }
    }
}
