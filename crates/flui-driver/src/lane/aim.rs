//! Where a press and a turn of the wheel act on a desktop with one pointer.
//!
//! X11 and Windows press a button and turn the wheel where the system's pointer is: neither event
//! names a point. Between a lane's move and its press the pointer goes elsewhere when the same
//! sequence scrolls at another point, when the app warps or clips it, or when a person moves the
//! mouse. So a lane aims each press ([`aim_press`]): it asks its guard for the person's input and
//! the desktop for the app's window, brings the pointer to the point, and begins again whenever it
//! had to move it, so the last thing it read before the press is the pointer at the point.
//!
//! A release is brought to its point the same way but never held back ([`aim_release`]): the app
//! took the press and waits for its end, and one that holds the pointer elsewhere (a lock, a clip)
//! chose where it hears it.

use std::fmt::Display;
use std::time::{Duration, Instant};

use crate::coordinates::DevicePoint;
use crate::error::{Error, Result};

/// How long the system may take to show a move the lane sent: Windows moves its cursor after the
/// hook that confirms the move has returned.
const POINTER_ARRIVES_WITHIN: Duration = Duration::from_millis(100);

/// How long between two reads of a pointer that has yet to arrive.
const POINTER_READ_EVERY: Duration = Duration::from_millis(1);

/// How many times a pointer that has yet to arrive is read, however long that takes: the thread
/// that waits may be held for all of [`POINTER_ARRIVES_WITHIN`] between two reads, and the desktop
/// had no time in it.
const POINTER_READS_AT_LEAST: u32 = 10;

/// How many times a press is aimed before the pointer counts as held elsewhere: an app that warps
/// it once as it is hovered lets the second aim stand.
const AIMS: u32 = 3;

/// A desktop with one pointer, as the lane that presses on it sees it.
pub trait Desktop {
    /// Refuse to go on once a person has used the desktop.
    ///
    /// # Errors
    ///
    /// [`Error::InterruptedByUser`] naming their input.
    fn uninterrupted(&mut self) -> Result<()>;

    /// The checks of an event that lands at `at`: the app's window is in front and under the
    /// point, and where the lane located it ([`unmoved`]).
    ///
    /// # Errors
    ///
    /// The refusal of the first check that does not hold.
    fn admits(&mut self, at: DevicePoint) -> Result<()>;

    /// Where the system's pointer is, when it can be read.
    fn pointer(&mut self) -> Option<DevicePoint>;

    /// Send the pointer to `at`.
    ///
    /// # Errors
    ///
    /// When the system took no such move.
    fn move_pointer(&mut self, at: DevicePoint) -> Result<()>;
}

/// Send the pointer of `desktop` to `at` and see it there.
///
/// # Errors
///
/// What the move failed with; [`Error::OutsideTarget`] when the pointer does not come to `at`.
pub fn aim_move(desktop: &mut impl Desktop, at: DevicePoint) -> Result<()> {
    desktop.move_pointer(at)?;
    arrives(at, || desktop.pointer())
}

/// The checks of an event that lands at `at`, between two questions to the guard: they may take the
/// focus back, which a person who just left the app is not to see, and they take time, in which one
/// can have used the desktop.
///
/// # Errors
///
/// The refusal of the first check that does not hold; [`Error::InterruptedByUser`].
pub fn admitted(desktop: &mut impl Desktop, at: DevicePoint) -> Result<()> {
    desktop.uninterrupted()?;
    desktop.admits(at)?;
    desktop.uninterrupted()
}

/// Have `desktop` ready for a press or a turn of the wheel at `at`: every check holds with the
/// pointer already at the point, which is read last.
///
/// # Errors
///
/// What a check, the guard or the move failed with; [`Error::OutsideTarget`] when the pointer does
/// not stay at `at` or cannot be read. The press is not to be sent then.
pub fn aim_press(desktop: &mut impl Desktop, at: DevicePoint) -> Result<()> {
    for _ in 0..AIMS {
        admitted(desktop, at)?;
        if desktop.pointer() == Some(at) {
            return Ok(());
        }
        // A person who moved it since is not fought for it.
        desktop.uninterrupted()?;
        aim_move(desktop, at)?;
    }
    admitted(desktop, at)?;
    if desktop.pointer() == Some(at) {
        return Ok(());
    }
    Err(Error::outside_target(format!(
        "the system's pointer left {at}, where the event acts, each of the {AIMS} times the lane \
         moved it there: something warps it, and the event is not sent"
    )))
}

/// Bring the pointer of `desktop` to `at` for a release, then send it through `release` whatever
/// that came to: held back, it would leave the app with the button down. No check of the desktop
/// precedes it for the same reason.
///
/// # Errors
///
/// After the release was tried: [`Error::InterruptedByUser`] when a person moved the pointer, which
/// the guard may say only once; else what `release` failed with; else what the move did. A pointer
/// that something holds elsewhere is no error: the app chose where it hears the release.
pub fn aim_release<D: Desktop>(
    desktop: &mut D,
    at: DevicePoint,
    release: impl FnOnce(&mut D) -> Result<()>,
) -> Result<()> {
    let brought = if desktop.pointer() == Some(at) {
        Ok(())
    } else {
        desktop.uninterrupted().and_then(|()| aim_move(desktop, at))
    };
    let released = release(desktop);
    match brought {
        Err(interrupted @ Error::InterruptedByUser { .. }) => Err(interrupted),
        Err(Error::OutsideTarget { message, .. }) => {
            tracing::debug!("a release went out where the pointer was: {message}");
            released
        }
        brought => released.and(brought),
    }
}

/// Wait for a pointer sent to `at` to be read there through `read`.
///
/// # Errors
///
/// [`Error::OutsideTarget`] when it is elsewhere, or cannot be read, once a move had the time to
/// show.
pub fn arrives(at: DevicePoint, mut read: impl FnMut() -> Option<DevicePoint>) -> Result<()> {
    let deadline = Instant::now() + POINTER_ARRIVES_WITHIN;
    let mut reads = 0;
    loop {
        let now = read();
        reads += 1;
        if now == Some(at) {
            return Ok(());
        }
        if reads >= POINTER_READS_AT_LEAST && Instant::now() >= deadline {
            let elsewhere =
                now.map_or_else(|| "cannot be read".to_owned(), |now| format!("is at {now}"));
            return Err(Error::outside_target(format!(
                "the system's pointer {elsewhere} after the lane moved it to {at}, where the \
                 event acts: something holds it elsewhere (a pointer lock, a warp, a clip)"
            )));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the system moves its pointer some time after the call and tells nobody"
        )]
        std::thread::sleep(POINTER_READ_EVERY);
    }
}

/// Where a window stands on the screen, in device pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WindowFrame {
    /// Its top-left corner.
    pub corner: DevicePoint,
    /// Its width.
    pub width: i32,
    /// Its height.
    pub height: i32,
}

impl WindowFrame {
    /// The frame `width` by `height` at `corner`.
    #[must_use]
    pub const fn new(corner: DevicePoint, width: i32, height: i32) -> Self {
        Self {
            corner,
            width,
            height,
        }
    }
}

impl Display for WindowFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} x {} at {}", self.width, self.height, self.corner)
    }
}

/// Whether the app's window still stands as at `located`, where it was when the sequence's points
/// were computed.
///
/// # Errors
///
/// [`Error::Busy`] when it stands as at `now`: moved, or laid out at another size, it has other
/// things at the sequence's points.
pub fn unmoved<P: PartialEq + Display>(located: P, now: P) -> Result<()> {
    if located == now {
        return Ok(());
    }
    Err(Error::busy(format!(
        "the app's window is {now} and was {located} when the lane located it: nothing is pressed \
         at a point computed for the old place; locate it again"
    )))
}
