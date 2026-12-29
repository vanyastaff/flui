//! The room a box is laid out in, or asked about its size in.

use std::fmt;
use std::ops::RangeInclusive;

use flui_foundation::geometry::{Axis, EdgeInsets, Size};

use crate::constraints::BoxConstraints;

/// Which size of a content a question asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a content has a least and a most size along an axis"
)]
pub enum End {
    /// The least it can take without losing any of it: a text broken at every word.
    Least,
    /// The most it has a use for: a text in one line.
    Most,
}

/// The upper end of a [`Room`] along an axis.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a body answers each of the three: a new one would be a new question"
)]
pub enum Limit {
    /// The most the box may take, a finite number.
    At(f64),
    /// No limit: the box takes what it needs, in a scrolling direction for one.
    Open,
    /// No number at all: the question is what the content of the box takes, at that end.
    Content(End),
}

/// The bounds a box is laid out in, or asked about its size in, along both axes (ADR-0521 §2).
///
/// One body answers both, so a room says what is asked: the upper end of an axis is a number, open,
/// or a question about the content ([`limit`](Self::limit)). A box that pads its child or takes a
/// limit off passes the question on without knowing of it.
///
/// ```
/// # use flui_foundation::geometry::{Axis, EdgeInsets, Size};
/// # use flui_rendering::constraints::BoxConstraints;
/// # use flui_rendering::layout::{End, Limit, Room};
/// let room = Room::from(BoxConstraints::loose(Size::new(100.0, 50.0)));
/// let inside = room.deflate(EdgeInsets::all(10.0));
/// assert_eq!(inside.limit(Axis::Horizontal), Limit::At(80.0));
///
/// let asked = room.asking(Axis::Horizontal, End::Most).deflate(EdgeInsets::all(10.0));
/// assert_eq!(asked.limit(Axis::Horizontal), Limit::Content(End::Most));
/// assert_eq!(asked.limit(Axis::Vertical), Limit::At(30.0));
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Room {
    width: Span,
    height: Span,
}

const _: () = assert!(size_of::<Room>() == 32);

impl Room {
    /// The room without a bound along either axis.
    pub const OPEN: Self = Self {
        width: Span::OPEN,
        height: Span::OPEN,
    };

    /// The room that holds `size` and no other.
    #[must_use]
    pub fn tight(size: Size) -> Self {
        BoxConstraints::tight(size).into()
    }

    /// The least the box may take along `axis`: 0 where the room asks about the content.
    #[must_use]
    pub fn least(&self, axis: Axis) -> f64 {
        let span = self.along(axis);
        if span.asks().is_some() {
            0.0
        } else {
            span.least
        }
    }

    /// The upper end along `axis`.
    #[must_use]
    pub fn limit(&self, axis: Axis) -> Limit {
        let span = self.along(axis);
        match span.asks() {
            Some(end) => Limit::Content(end),
            None if span.most.is_finite() => Limit::At(span.most),
            None => Limit::Open,
        }
    }

    /// The end of the content the room asks for along `axis`, or `None` where it gives bounds.
    #[must_use]
    pub fn asks(&self, axis: Axis) -> Option<End> {
        self.along(axis).asks()
    }

    /// Whether the room asks about the content along an axis. A box is never laid out in one.
    #[must_use]
    pub fn is_content(&self) -> bool {
        self.width.asks().is_some() || self.height.asks().is_some()
    }

    /// Whether the room leaves the box one size.
    #[must_use]
    pub fn is_tight(&self) -> bool {
        self.width.is_tight() && self.height.is_tight()
    }

    /// Whether the room leaves the box no choice along `axis`.
    #[must_use]
    pub fn is_tight_along(&self, axis: Axis) -> bool {
        self.along(axis).is_tight()
    }

    /// `size` brought into the bounds, and into the box's own limits set by
    /// [`within`](Self::within) where the room asks about the content.
    #[must_use]
    pub fn clamp(&self, size: Size) -> Size {
        Size::new(self.width.clamp(size.width), self.height.clamp(size.height))
    }

    /// `size` brought into the bounds as [`clamp`](Self::clamp) does, scaled as a whole while they
    /// allow it, so that it keeps its ratio. A size without an area is clamped.
    #[must_use]
    pub fn clamp_keeping_ratio(&self, size: Size) -> Size {
        BoxConstraints::new(
            self.width.lower(),
            self.width.upper(),
            self.height.lower(),
            self.height.upper(),
        )
        .constrain_size_and_attempt_to_preserve_aspect_ratio(size)
    }

    /// The largest size of the room, and `or` along an axis that has none, brought into the
    /// bounds as [`clamp`](Self::clamp) does.
    #[must_use]
    pub fn fill(&self, or: Size) -> Size {
        Size::new(self.width.fill(or.width), self.height.fill(or.height))
    }

    /// The bounds as constraints, or `None` where the room asks about the content.
    #[must_use]
    pub fn constraints(&self) -> Option<BoxConstraints> {
        (!self.is_content()).then(|| {
            BoxConstraints::new(
                self.width.least,
                self.width.most,
                self.height.least,
                self.height.most,
            )
        })
    }

    /// The room left inside `by`: larger where a distance is negative. No bound falls below 0, and one
    /// that is finite stays so.
    #[must_use]
    pub fn deflate(self, by: EdgeInsets) -> Self {
        Self {
            width: self.width.less(by.horizontal_total()),
            height: self.height.less(by.vertical_total()),
        }
    }

    /// The room without its lower bounds.
    #[must_use]
    pub fn loosen(self) -> Self {
        Self {
            width: self.width.with_bounds(0.0, self.width.upper()),
            height: self.height.with_bounds(0.0, self.height.upper()),
        }
    }

    /// The room without bounds along `axis`: what a box that lets its child leave it gives. A
    /// question about the content stays one.
    #[must_use]
    pub fn open(self, axis: Axis) -> Self {
        self.map_along(axis, |span| span.with_bounds(0.0, f64::INFINITY))
    }

    /// The room with its two axes exchanged, for a child that is turned by a quarter.
    #[must_use]
    pub const fn flipped(self) -> Self {
        Self {
            width: self.height,
            height: self.width,
        }
    }

    /// The room with the box's `own` limits along `axis`, which hold as far as its bounds allow.
    ///
    /// Where the room asks about the content, [`clamp`](Self::clamp) and [`fill`](Self::fill) keep
    /// the limits, while [`limit`](Self::limit) still says [`Limit::Content`]: they are the box's
    /// own and are not handed to its child. Limits that leave one size turn the axis into that
    /// size, and a lower limit without end asks for no more than the content.
    #[must_use]
    pub fn within(self, axis: Axis, own: RangeInclusive<f64>) -> Self {
        self.map_along(axis, |span| span.within(*own.start(), *own.end()))
    }

    /// The room with `share` as its bounds along `axis`, whatever stood there: what a box that
    /// decides for its child gives it.
    #[must_use]
    pub fn give(self, axis: Axis, share: RangeInclusive<f64>) -> Self {
        self.map_along(axis, |_| Span::between(*share.start(), *share.end()))
    }

    /// The room that asks what the content takes along `axis` at `end`, and has the bounds of this
    /// one along the other.
    #[must_use]
    pub fn asking(self, axis: Axis, end: End) -> Self {
        self.map_along(axis, |_| Span::content(end, 0.0, f64::INFINITY))
    }

    /// The room as a child is given it: the limits of the box that gives it stay behind.
    pub(super) fn handed_on(self) -> Self {
        let hand_on = |span: Span| {
            span.asks()
                .map_or(span, |end| Span::content(end, 0.0, f64::INFINITY))
        };
        Self {
            width: hand_on(self.width),
            height: hand_on(self.height),
        }
    }

    /// The bounds a child that answered `size` here is asked for its line in: that size along an
    /// axis whose content the room asks for.
    pub(super) fn answered_by(self, size: Size) -> BoxConstraints {
        let settle = |span: Span, extent: f64| match span.asks() {
            Some(_) => Span::between(extent, extent),
            None => span,
        };
        let width = settle(self.width, size.width);
        let height = settle(self.height, size.height);
        BoxConstraints::new(width.least, width.most, height.least, height.most)
    }

    const fn along(&self, axis: Axis) -> Span {
        match axis {
            Axis::Horizontal => self.width,
            Axis::Vertical => self.height,
        }
    }

    fn map_along(mut self, axis: Axis, change: impl FnOnce(Span) -> Span) -> Self {
        let span = match axis {
            Axis::Horizontal => &mut self.width,
            Axis::Vertical => &mut self.height,
        };
        *span = change(*span);
        self
    }
}

impl From<BoxConstraints> for Room {
    /// A bound that is negative or not a number becomes 0, and an upper bound below its lower one
    /// becomes that one.
    fn from(constraints: BoxConstraints) -> Self {
        Self {
            width: Span::between(constraints.min_width, constraints.max_width),
            height: Span::between(constraints.min_height, constraints.max_height),
        }
    }
}

impl fmt::Debug for Room {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Room")
            .field("width", &(self.width.lower()..=self.width.upper()))
            .field("asks_width", &self.width.asks())
            .field("height", &(self.height.lower()..=self.height.upper()))
            .field("asks_height", &self.height.asks())
            .finish()
    }
}

/// One axis of a [`Room`]: two bounds that are 0 or more. The sign of `least` tells a question about
/// the content, whose bounds are the limits of the box asked, and then the sign of `most` its end.
#[derive(Clone, Copy)]
struct Span {
    least: f64,
    most: f64,
}

/// By the bits, since the signs hold what is asked and 0 has one too.
impl PartialEq for Span {
    fn eq(&self, other: &Self) -> bool {
        self.least.to_bits() == other.least.to_bits() && self.most.to_bits() == other.most.to_bits()
    }
}

impl Eq for Span {}

impl Span {
    const OPEN: Self = Self {
        least: 0.0,
        most: f64::INFINITY,
    };

    /// The bounds, ordered and 0 or more, of a room that asks nothing.
    fn between(least: f64, most: f64) -> Self {
        // `max` answers the number beside a NaN, and either of two zeros: the sum with 0 is the
        // positive one.
        let least = least.max(0.0) + 0.0;
        Self {
            least,
            most: most.max(least) + 0.0,
        }
    }

    /// The question about the content at `end`, of a box with limits of its own.
    fn content(end: End, least: f64, most: f64) -> Self {
        let own = Self::between(least, most);
        Self {
            least: -own.least,
            most: match end {
                End::Least => own.most,
                End::Most => -own.most,
            },
        }
    }

    const fn asks(self) -> Option<End> {
        if self.least.is_sign_positive() {
            None
        } else if self.most.is_sign_positive() {
            Some(End::Least)
        } else {
            Some(End::Most)
        }
    }

    const fn lower(self) -> f64 {
        self.least.abs()
    }

    const fn upper(self) -> f64 {
        self.most.abs()
    }

    fn is_tight(self) -> bool {
        self.asks().is_none() && self.least == self.most
    }

    fn with_bounds(self, least: f64, most: f64) -> Self {
        match self.asks() {
            None => Self::between(least, most),
            Some(end) => Self::content(end, least, most),
        }
    }

    fn less(self, by: f64) -> Self {
        // An open side stays open, and one with an end keeps one.
        let less = |bound: f64| {
            if bound.is_finite() {
                (bound - by).clamp(0.0, f64::MAX)
            } else {
                bound
            }
        };
        self.with_bounds(less(self.lower()), less(self.upper()))
    }

    fn within(self, least: f64, most: f64) -> Self {
        let end = self.asks();
        let least = if end.is_some() && !least.is_finite() {
            0.0
        } else {
            least
        };
        let own = Self::between(least, most);
        let least = self.clamp(own.least);
        let most = self.clamp(own.most);
        match end {
            Some(end) if least != most => Self::content(end, least, most),
            _ => Self::between(least, most),
        }
    }

    fn clamp(self, extent: f64) -> f64 {
        extent.clamp(self.lower(), self.upper())
    }

    fn fill(self, or: f64) -> f64 {
        if self.asks().is_none() && self.most.is_finite() {
            self.most
        } else {
            self.clamp(or)
        }
    }
}
