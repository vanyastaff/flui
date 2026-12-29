//! What a turn answers.

use web_time::Instant;

use crate::EmbeddedFrame;

/// What [`EmbeddedUi::turn`](crate::EmbeddedUi::turn) answers: what to draw, and when to call it
/// again.
#[derive(Debug)]
#[must_use = "a frame in it is offered again if it is dropped, and `next` says when to call again"]
#[non_exhaustive]
pub struct Turn {
    /// The picture changed: draw this. `None` leaves what was drawn last as it is.
    pub frame: Option<EmbeddedFrame>,
    /// When to call `turn` again if nothing else happens: no input, no change of size and no
    /// [wake](crate::EmbedOptions::on_wake).
    pub next: NextTurn,
}

/// When the next turn is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a loop goes on, sleeps until an instant or sleeps until it is woken"
)]
pub enum NextTurn {
    /// At once: an animation runs, or the interface changed again.
    Now,
    /// At this instant of the application's time: a timer or a gesture waits for it.
    At(Instant),
    /// When something happens. The interface is at rest, or it waits for the frames that are alive.
    WhenWoken,
}
