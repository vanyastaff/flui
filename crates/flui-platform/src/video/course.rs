//! The course a video is on: what the application wishes, what its engine is told, what holds it
//! back and where it is. It calls nothing, so that every order of events is a test.

use std::time::Duration;

use flui_foundation::geometry::Size;
use web_time::Instant;

use super::engine::{EngineClock, OrderId, SeekId, Stop, VideoOrder};
use super::rules::{AudioMixing, SeekTo, Speed, VideoRules, Volume};
use super::state::{Hold, Length, Playing, Position, VideoFacts, VideoFailure};
use crate::EngineValue;

/// How far the engine's clock may be from the place that was told before another is told: less
/// than a picture of a film, which has 24 a second.
const DRIFT: Duration = Duration::from_millis(40);

/// What the application asked for.
#[derive(Clone, Copy, Debug)]
struct Wish {
    plays: bool,
    volume: Volume,
    is_muted: bool,
    speed: Speed,
}

/// The holds there are at once, one bit each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Holds(u8);

impl Holds {
    /// Every hold, the one first that is told first.
    const EACH: [Hold; 5] = [
        Hold::Unseen,
        Hold::Interrupted,
        Hold::NeedsPress,
        Hold::Opening,
        Hold::Buffering,
    ];

    const fn bit(hold: Hold) -> u8 {
        1 << hold as u8
    }

    const fn put(&mut self, hold: Hold, does_hold: bool) {
        if does_hold {
            self.0 |= Self::bit(hold);
        } else {
            self.0 &= !Self::bit(hold);
        }
    }

    const fn has(self, hold: Hold) -> bool {
        self.0 & Self::bit(hold) != 0
    }

    fn first(self) -> Option<Hold> {
        Self::EACH.into_iter().find(|hold| self.has(*hold))
    }

    /// The engine itself is told to stand still. For the others it is what holds the video, and
    /// goes on once it can.
    const fn stop_the_engine(self) -> bool {
        self.has(Hold::Unseen) || self.has(Hold::Interrupted) || self.has(Hold::NeedsPress)
    }
}

/// What the engine is to be told, a seek before an order.
#[derive(Debug, Default)]
pub(super) struct PendingOrders {
    pub(super) seek: Option<(SeekId, Duration, SeekTo)>,
    pub(super) order: Option<VideoOrder>,
}

/// A place the engine is on its way to, and the one asked for since.
#[derive(Debug)]
struct Seeking {
    id: SeekId,
    next: Option<(Duration, SeekTo)>,
}

#[derive(Debug)]
pub(super) struct Course {
    rules: VideoRules,
    wish: Wish,
    holds: Holds,
    is_seen: bool,
    has_ended: bool,
    failure: Option<VideoFailure>,
    /// The last order there was.
    order: VideoOrder,
    pending_orders: PendingOrders,
    seeking: Option<Seeking>,
    /// The place asked for that no engine has shown yet.
    begins_at: Option<Duration>,
    last_seek: SeekId,
    position: Position,
    facts: VideoFacts,
    has_engine: bool,
}

impl Course {
    /// The course of a new source, which nobody sees yet.
    pub(super) fn new(rules: VideoRules, now: Instant) -> Self {
        let wish = Wish {
            plays: rules.does_play_at_once(),
            volume: Volume::FULL,
            is_muted: rules.is_muted(),
            speed: Speed::OWN,
        };
        let mut holds = Holds::default();
        holds.put(Hold::Opening, true);
        holds.put(Hold::Unseen, !rules.does_play_unseen());
        Self {
            rules,
            wish,
            holds,
            is_seen: false,
            has_ended: false,
            failure: None,
            order: Self::order_of(rules, wish, false, OrderId::default()),
            pending_orders: PendingOrders::default(),
            seeking: None,
            begins_at: None,
            last_seek: SeekId::default(),
            position: Position::new(Duration::ZERO, now, 0.0, None),
            facts: VideoFacts::new(),
            has_engine: false,
        }
    }

    /// The same video with another film in it: what the application wishes stays, but for where
    /// it is.
    pub(super) fn replace_film(&mut self, now: Instant) {
        let (wish, is_seen) = (self.wish, self.is_seen);
        let (order, last_seek) = (self.order.id, self.last_seek);
        let was_over = self.has_ended || self.failure.is_some();
        *self = Self::new(self.rules, now);
        self.wish = wish;
        self.wish.plays |= was_over && self.rules.does_play_at_once();
        self.is_seen = is_seen;
        self.update_unseen_hold();
        (self.order.id, self.last_seek) = (order, last_seek);
        self.update_order(false);
    }

    const fn order_of(rules: VideoRules, wish: Wish, plays: bool, id: OrderId) -> VideoOrder {
        VideoOrder {
            id,
            plays,
            volume: wish.volume,
            is_muted: wish.is_muted,
            speed: wish.speed,
            goes_round: rules.does_go_round(),
            // Silence is no reason to stop what others play.
            mixing: if wish.is_muted {
                AudioMixing::Mixed
            } else {
                rules.sound()
            },
        }
    }

    /// Owes the engine another order where it is to do something else than the last one said, or
    /// `anew` where that is to be asked again.
    fn update_order(&mut self, anew: bool) {
        let plays = self.wish.plays
            && !self.holds.stop_the_engine()
            && !self.has_ended
            && self.failure.is_none();
        let order = Self::order_of(self.rules, self.wish, plays, self.order.id);
        if anew || order != self.order {
            self.order = order;
            self.order.id = order.id.next();
            self.pending_orders.order = Some(self.order);
        }
    }

    /// What the engine is to be told now.
    pub(super) fn take_owed(&mut self) -> PendingOrders {
        std::mem::take(&mut self.pending_orders)
    }

    pub(super) fn playing(&self) -> Playing {
        if self.has_ended {
            Playing::Ended
        } else if !self.wish.plays {
            Playing::Paused
        } else {
            self.holds.first().map_or(Playing::Running, Playing::Held)
        }
    }

    pub(super) const fn position(&self) -> Position {
        self.position
    }

    pub(super) const fn facts(&self) -> VideoFacts {
        self.facts
    }

    pub(super) const fn failure(&self) -> Option<&VideoFailure> {
        self.failure.as_ref()
    }

    pub(super) const fn volume(&self) -> Volume {
        self.wish.volume
    }

    pub(super) const fn is_muted(&self) -> bool {
        self.wish.is_muted
    }

    pub(super) const fn speed(&self) -> Speed {
        self.wish.speed
    }

    /// It is to play and plays also unseen, so that its engine is not for another.
    pub(super) const fn is_listened_to(&self) -> bool {
        self.rules.does_play_unseen() && self.wish.plays && self.failure.is_none()
    }
}

/// What the application asks.
impl Course {
    pub(super) fn play(&mut self, now: Instant) {
        if self.has_ended {
            self.seek(Duration::ZERO, SeekTo::Exact, now);
        }
        self.failure = None;
        self.wish.plays = true;
        self.holds.put(Hold::Interrupted, false);
        self.holds.put(Hold::NeedsPress, false);
        self.update_unseen_hold();
        self.update_order(true);
    }

    pub(super) fn pause(&mut self) {
        self.wish.plays = false;
        self.update_order(false);
    }

    pub(super) fn seek(&mut self, to: Duration, how: SeekTo, now: Instant) {
        let to = self.end().map_or(to, |end| to.min(end));
        self.has_ended = false;
        // It stands where it was asked to be until it is there: the handle of a bar does not go
        // back to where the picture still is.
        self.set_position(to, now);
        if self.holds.has(Hold::Opening) {
            self.begins_at = Some(to);
        }
        if !self.has_engine {
            return;
        }
        match &mut self.seeking {
            Some(seeking) => seeking.next = Some((to, how)),
            None => self.seek_to(to, how),
        }
    }

    fn seek_to(&mut self, to: Duration, how: SeekTo) {
        self.last_seek = self.last_seek.next();
        let id = self.last_seek;
        self.seeking = Some(Seeking { id, next: None });
        self.pending_orders.seek = Some((id, to, how));
    }

    pub(super) fn set_volume(&mut self, volume: Volume) {
        self.wish.volume = volume;
        self.update_order(false);
    }

    pub(super) fn set_muted(&mut self, is_muted: bool) {
        self.wish.is_muted = is_muted;
        self.update_order(false);
    }

    pub(super) fn set_speed(&mut self, speed: Speed) {
        self.wish.speed = speed;
        self.update_order(false);
    }

    /// Whether somebody sees it.
    pub(super) fn set_seen(&mut self, is_seen: bool) {
        let was_seen = std::mem::replace(&mut self.is_seen, is_seen);
        self.update_unseen_hold();
        if is_seen && !was_seen {
            // The system may not say that what took the sound is over.
            self.holds.put(Hold::Interrupted, false);
        }
        self.update_order(false);
    }

    fn update_unseen_hold(&mut self) {
        let waits = !self.is_seen && !self.rules.does_play_unseen();
        self.holds.put(Hold::Unseen, waits);
    }
}

/// What an engine does.
impl Course {
    /// An engine is made, which starts by the order and at the place this answers.
    pub(super) fn engine_comes(&mut self, now: Instant) -> (VideoOrder, Duration) {
        self.has_engine = true;
        self.update_order(false);
        self.pending_orders = PendingOrders::default();
        let is_live = self.facts.length == EngineValue::Is(Length::Live);
        let from = match self.begins_at {
            Some(asked) => asked,
            // Where a live one stood may be gone: it begins at its edge.
            None if is_live => Duration::ZERO,
            None => self.position.at(now),
        };
        (self.order, from)
    }

    /// There is no engine any more, and the video stands where it was.
    pub(super) fn engine_goes(&mut self, now: Instant) {
        // It stands at the last place asked for while a seek is on its way.
        let at = self.position.at(now);
        if self.seeking.take().is_some() {
            self.begins_at = Some(at);
        }
        self.set_position(at, now);
        self.has_engine = false;
        self.pending_orders = PendingOrders::default();
        self.holds.put(Hold::Opening, true);
        self.holds.put(Hold::Buffering, false);
    }

    /// The engine has its first picture.
    pub(super) const fn on_opened(&mut self) {
        self.holds.put(Hold::Opening, false);
        self.begins_at = None;
    }

    pub(super) fn on_running(&mut self, order: OrderId, clock: EngineClock, now: Instant) {
        self.holds.put(Hold::Buffering, false);
        self.sync_to_clock(clock, now);
        if order == self.order.id && !self.order.plays {
            // Nobody of ours started it: a key of the keyboard for all players, say.
            self.has_ended = false;
            self.wish.plays = true;
            self.holds.put(Hold::Interrupted, false);
            self.holds.put(Hold::NeedsPress, false);
            self.update_order(true);
        }
    }

    pub(super) fn on_stopped(
        &mut self,
        order: OrderId,
        why: Stop,
        clock: EngineClock,
        now: Instant,
    ) {
        self.sync_to_clock(clock.standing(), now);
        // What the application asked for since is newer than a stop from before it.
        let is_late = order != self.order.id;
        match why {
            Stop::Asked => {}
            Stop::Waiting => self.holds.put(Hold::Buffering, true),
            Stop::Interrupted => self.holds.put(Hold::Interrupted, true),
            Stop::Hidden | Stop::Ended | Stop::NotAllowed | Stop::BySystem if is_late => {}
            // One that plays unseen was not to stop for that, and nobody may see it again.
            Stop::Hidden if self.rules.does_play_unseen() => {
                self.holds.put(Hold::Interrupted, true);
            }
            Stop::Hidden => self.holds.put(Hold::Unseen, true),
            Stop::Ended if self.seeking.is_some() => {
                // A seek is on its way from the end the engine stopped at, and it is to go on.
                self.update_order(true);
                return;
            }
            Stop::Ended if self.rules.does_go_round() && self.wish.plays => {
                // An engine that does not do the round by itself.
                self.seek(Duration::ZERO, SeekTo::Exact, now);
                self.update_order(true);
                return;
            }
            Stop::Ended => {
                self.has_ended = true;
                self.wish.plays = false;
            }
            Stop::NotAllowed => self.holds.put(Hold::NeedsPress, true),
            Stop::BySystem => self.wish.plays = false,
        }
        self.update_order(false);
    }

    pub(super) fn interruption_is_over(&mut self, goes_on: bool) {
        if !self.holds.has(Hold::Interrupted) {
            return;
        }
        self.holds.put(Hold::Interrupted, false);
        self.wish.plays &= goes_on;
        self.update_order(false);
    }

    pub(super) fn on_seek_finished(&mut self, seek: SeekId, clock: EngineClock, now: Instant) {
        let is_this = |seeking: &mut Seeking| seeking.id == seek;
        let Some(sought) = self.seeking.take_if(is_this) else {
            return;
        };
        match sought.next {
            Some((to, how)) => self.seek_to(to, how),
            None => self.sync_to_clock(clock, now),
        }
    }

    pub(super) fn set_facts(&mut self, mut facts: VideoFacts) {
        // A sound without a picture has a size of nothing in some systems.
        let is_a_size = |size: Size<f64>| {
            size.width.is_finite()
                && size.height.is_finite()
                && size.width > 0.0
                && size.height > 0.0
        };
        if facts.size.ok().is_some_and(|size| !is_a_size(size)) {
            facts.size = EngineValue::Never;
        }
        self.facts = facts;
        self.position = self.position.ends_at(self.end());
    }

    pub(super) fn on_failed(&mut self, failure: VideoFailure) {
        self.failure = Some(failure);
        self.wish.plays = false;
        self.update_order(false);
    }

    /// The engine's clock says `clock`. Another place is told only where the video is on another
    /// course than the one that was.
    pub(super) fn sync_to_clock(&mut self, clock: EngineClock, now: Instant) {
        if self.seeking.is_some() {
            return;
        }
        if clock.speed > 0.0 {
            // Not every engine says so once more after a seek.
            self.holds.put(Hold::Buffering, false);
        }
        let since = now.checked_sub(clock.age).unwrap_or(now);
        let is_as_told = clock.speed.to_bits() == self.position.speed().to_bits()
            && self.position.at(since).abs_diff(clock.at) <= DRIFT;
        if !is_as_told {
            self.position = Position::new(clock.at, since, clock.speed, self.end());
        }
    }

    fn set_position(&mut self, at: Duration, now: Instant) {
        self.position = Position::new(at, now, 0.0, self.end());
    }

    /// The end of a film that has one.
    fn end(&self) -> Option<Duration> {
        match self.facts.length.ok()? {
            Length::Whole(length) => Some(length),
            Length::Live => None,
        }
    }
}
