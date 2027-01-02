//! Where a finger is at the moment of a frame.
//!
//! A touch screen reads the finger on its own clock, and frames follow
//! another: the newest reading is 1 ms old at one frame and 8 ms old at the
//! next, so a list that follows readings shakes although the finger moves
//! evenly. A [`ContactPath`] keeps the latest readings of one contact and
//! answers where the finger is as a function of time, so every frame asks
//! about the same age ([`ContactPath::AGE`]).
//!
//! On the measured path the answer lies between the two readings around the
//! time asked about. Past the newest reading it continues at the contact's
//! recent speed, for a little more than the time to the next reading, and
//! comes back to the newest reading once the next one is overdue: a finger
//! that rests reports nothing.
//!
//! No reading waits here. Recognition and velocity read each of them as it
//! was measured; only what an accepted gesture publishes follows the frame
//! (ADR-0648).

use core::time::Duration;

use flui_foundation::geometry::{Offset, Point};
use flui_platform::EventTime;

use crate::events::{PointerMove, PointerPosition};

/// One measured position of the contact.
#[derive(Debug, Clone, Copy)]
struct Reading {
    time: EventTime,
    position: Offset<f64>,
}

/// The recent path of one contact, and what its route last heard of it.
#[derive(Debug, Clone)]
pub struct ContactPath {
    /// The latest readings in a ring; times strictly increase from the oldest.
    readings: [Reading; Self::CAPACITY],
    /// Where the next reading goes.
    next: usize,
    len: usize,
    /// The latest movement, which a frame with no new
    /// reading repeats; `None` until the contact moves.
    latest: Option<LatestMove>,
    /// The position the contact's route was last told.
    published: Offset<f64>,
}

impl ContactPath {
    /// How old the position of a frame is. Readings reach the application a
    /// few milliseconds after the sensor took them, so a position this old is
    /// mostly measured, and a younger one is mostly guessed.
    pub const AGE: Duration = Duration::from_millis(5);

    /// Readings kept: 16 ms of the fastest digitizers, 130 ms of a 120 Hz one.
    const CAPACITY: usize = 16;

    /// The speed past the newest reading is measured over this much path.
    const SPEED_WINDOW: f64 = 20.0;

    /// A speed is told from no shorter path: two readings a moment apart are
    /// far apart in speed for the noise between them.
    const SHORTEST_SPAN: f64 = 2.0;

    /// The furthest the path is continued past the newest reading.
    const LONGEST_REACH: f64 = 12.0;

    /// Delivery of a reading varies by about this much, so the next one is
    /// overdue only after it.
    const DELIVERY_SPREAD: f64 = 5.0;

    /// A frame that lies further behind the newest reading is told by another
    /// clock than the readings, and nothing can be read from its time.
    const OLDEST_ASKED: f64 = 50.0;

    /// A path that starts where the contact went down.
    #[must_use]
    pub fn new(time: EventTime, position: PointerPosition) -> Self {
        let position = offset(position);
        Self {
            readings: [Reading { time, position }; Self::CAPACITY],
            next: 1,
            len: 1,
            latest: None,
            published: position,
        }
    }

    /// Add what `movement` measured. A reading of its history no later than
    /// the newest one takes its place when the times are equal and is left out
    /// otherwise. A current reading that is older starts the path anew: the
    /// clock that told the others was ahead, and the path ends where the
    /// finger was measured last.
    pub fn record(&mut self, movement: &PointerMove) {
        let history = movement.coalesced();
        for sample in &history[history.len().saturating_sub(Self::CAPACITY)..] {
            self.push(sample.time, offset(sample.position));
        }
        let current = movement.current();
        if current.time < self.newest().time {
            self.len = 0;
        }
        self.push(current.time, offset(current.position));
        self.latest = Some(LatestMove {
            movement: PointerMove::new(movement.pointer, movement.buttons, *current)
                .with_modifiers(movement.modifiers),
            told: false,
        });
    }

    fn push(&mut self, time: EventTime, position: Offset<f64>) {
        let reading = Reading { time, position };
        if self.len == 0 || time > self.newest().time {
            self.readings[self.next] = reading;
            self.next = (self.next + 1) % Self::CAPACITY;
            self.len = (self.len + 1).min(Self::CAPACITY);
        } else if time == self.newest().time {
            self.readings[(self.next + Self::CAPACITY - 1) % Self::CAPACITY] = reading;
        }
    }

    /// The reading `back` places before the newest one.
    fn reading(&self, back: usize) -> Reading {
        debug_assert!(back < self.len);
        self.readings[(self.next + Self::CAPACITY - 1 - back) % Self::CAPACITY]
    }

    fn newest(&self) -> Reading {
        self.reading(0)
    }

    /// Where the finger is for a frame at `frame`.
    #[must_use]
    pub fn at(&self, frame: EventTime) -> Offset<f64> {
        let newest = self.newest();
        let asked = millis_between(newest.time, frame) - millis(Self::AGE);
        if asked < -Self::OLDEST_ASKED {
            return newest.position;
        }
        let position = if asked <= 0.0 {
            self.between_readings(asked)
        } else {
            self.past_newest(asked)
        };
        if position.is_finite() {
            position
        } else {
            newest.position
        }
    }

    /// The measured path `asked` milliseconds from the newest reading, which
    /// is zero or negative; the oldest kept reading before the path begins.
    fn between_readings(&self, asked: f64) -> Offset<f64> {
        let newest = self.newest();
        let mut later = (0.0, newest.position);
        for back in 1..self.len {
            let reading = self.reading(back);
            let earlier = (-millis_between(reading.time, newest.time), reading.position);
            if earlier.0 <= asked {
                let share = (asked - earlier.0) / (later.0 - earlier.0);
                return earlier.1 + (later.1 - earlier.1) * share;
            }
            later = earlier;
        }
        later.1
    }

    /// The path continued `asked` milliseconds past the newest reading.
    fn past_newest(&self, asked: f64) -> Offset<f64> {
        let newest = self.newest().position;
        let Some(pace) = self.pace() else {
            return newest;
        };
        if asked > 1.5 * pace.step + Self::DELIVERY_SPREAD {
            return newest;
        }
        let reach = (pace.step + 1.0).min(Self::LONGEST_REACH);
        newest + pace.speed * asked.min(reach)
    }

    /// The contact's recent speed: the least-squares line through the readings
    /// of [`Self::SPEED_WINDOW`], and of more where those span less than
    /// [`Self::SHORTEST_SPAN`]. `None` where the whole path does.
    fn pace(&self) -> Option<Pace> {
        if self.len < 2 {
            return None;
        }
        let newest = self.newest();
        let mut count = 1.0;
        let (mut times, mut squares) = (0.0, 0.0);
        let (mut positions, mut products) = (Offset::ZERO, Offset::ZERO);
        let mut span = 0.0;
        for back in 1..self.len {
            let reading = self.reading(back);
            let ago = millis_between(reading.time, newest.time);
            if span >= Self::SHORTEST_SPAN && ago > Self::SPEED_WINDOW {
                break;
            }
            // Measured from the newest reading, so large coordinates and
            // times lose no precision.
            let time = -ago;
            let position = reading.position - newest.position;
            count += 1.0;
            times += time;
            squares += time * time;
            positions += position;
            products += position * time;
            span = ago;
        }
        let spread = squares - times * times / count;
        (span >= Self::SHORTEST_SPAN).then(|| Pace {
            speed: (products - positions * (times / count)) / spread,
            step: (span / (count - 1.0)).min(Self::SPEED_WINDOW),
        })
    }

    /// Put `movement`, which the route is about to hear, where the finger is
    /// for a frame at `frame`.
    pub fn aim(&self, movement: &mut PointerMove, frame: EventTime) {
        movement.set_frame_position(checked(self.at(frame), movement.current().position));
    }

    /// The contact's route hears `movement` now. Said as it is delivered and
    /// not as it is made, so that what a callback does to another contact in
    /// between finds that contact as its route knows it.
    pub fn told(&mut self, movement: &PointerMove) {
        self.published = offset(movement.frame_position());
        if let Some(latest) = self.latest.as_mut()
            && latest.movement.current() == movement.current()
        {
            latest.told = true;
        }
    }

    /// The move a frame at `frame` owes a contact that measured nothing since
    /// the last one: its latest reading again, at the position of the frame.
    /// `None` when the route has been told that position.
    #[must_use]
    pub fn repeat_at(&self, frame: EventTime) -> Option<PointerMove> {
        if !self.is_unsettled() {
            return None;
        }
        self.owed(self.at(frame))
    }

    /// The move a contact that ends is owed first: its latest reading again,
    /// at the measured position. `None` when the route has been told it.
    #[must_use]
    pub fn settle(&self) -> Option<PointerMove> {
        self.owed(self.newest().position)
    }

    /// The latest reading at `position`. One the route never heard is a
    /// measurement to it and not a repeat.
    fn owed(&self, position: Offset<f64>) -> Option<PointerMove> {
        let latest = self.latest.as_ref()?;
        if !latest.told {
            return Some(latest.movement.clone());
        }
        (position != self.published).then(|| {
            let current = latest.movement.current().position;
            latest.movement.repeated_at(checked(position, current))
        })
    }

    /// Whether the route was last told another position than the newest
    /// measured one: a later frame still owes it the difference.
    #[must_use]
    pub fn is_unsettled(&self) -> bool {
        self.published != self.newest().position
    }
}

/// A contact's latest movement without its history.
#[derive(Debug, Clone)]
struct LatestMove {
    movement: PointerMove,
    /// Whether the contact's route has heard it.
    told: bool,
}

/// How a contact moved over its latest readings.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// Pixels a millisecond.
    speed: Offset<f64>,
    /// Milliseconds between two readings.
    step: f64,
}

fn offset(position: PointerPosition) -> Offset<f64> {
    let Point { x, y } = position.get();
    Offset::new(x, y)
}

/// `position`, or `otherwise` where it cannot be one.
fn checked(position: Offset<f64>, otherwise: PointerPosition) -> PointerPosition {
    PointerPosition::try_new(Point::new(position.dx, position.dy)).unwrap_or(otherwise)
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

/// Milliseconds from `earlier` to `later`, negative when they are the other
/// way round.
fn millis_between(earlier: EventTime, later: EventTime) -> f64 {
    millis(later.saturating_duration_since(earlier))
        - millis(earlier.saturating_duration_since(later))
}
