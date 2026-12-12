//! [`HitQuery`]: what a hit test asks beside its position.

use flui_interaction::events::PointerKind;
use flui_layer::TrackTime;

/// What a hit test asks beside its position: the kind of pointer, and the time it asks about.
///
/// A node whose transform follows a track is hit where the track puts it at that time
/// (ADR-0439 §4). A pointer event's query names the tick of the frame on screen at the event's
/// time, so the hit lands on what the user saw. A query made from a [`PointerKind`] alone
/// names no time and reads every track at rest.
///
/// ```rust
/// use flui_interaction::events::PointerKind;
/// use flui_layer::TrackTime;
/// use flui_rendering::pipeline::HitQuery;
///
/// let resting = HitQuery::from(PointerKind::Touch);
/// assert_eq!(resting.time(), TrackTime::REST);
///
/// let tap = HitQuery::at(PointerKind::Touch, TrackTime::from_nanos(40_000_000));
/// assert_eq!(tap.kind(), PointerKind::Touch);
/// assert_eq!(tap.time().as_nanos(), 40_000_000);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitQuery {
    kind: PointerKind,
    at: TrackTime,
}

impl HitQuery {
    /// A query for a pointer of `kind` about the time `at`.
    #[must_use]
    pub const fn at(kind: PointerKind, at: TrackTime) -> Self {
        Self { kind, at }
    }

    /// The kind of pointer asking, whose minimum target expanded hit areas follow.
    #[must_use]
    pub const fn kind(&self) -> PointerKind {
        self.kind
    }

    /// The time every track on the path is read at.
    #[must_use]
    pub const fn time(&self) -> TrackTime {
        self.at
    }
}

/// A query that names no time: every track is read at rest.
impl From<PointerKind> for HitQuery {
    fn from(kind: PointerKind) -> Self {
        Self::at(kind, TrackTime::REST)
    }
}
