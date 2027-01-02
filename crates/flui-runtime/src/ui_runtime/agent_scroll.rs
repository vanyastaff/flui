//! `element.scroll_until_visible` answered in the application (ADR-0400 §2; Flutter's
//! `scrollUntilVisible`): the agent scrolls the scrollable a viewport at a time, at frame
//! boundaries, until the locator resolves to an element under it that shows, or the content stops
//! moving.
//!
//! Each step turns the wheel at the scrollable's visible centre by as much as shows at a time of what
//! scrolls there, as synthetic input through the call's lease, and the next attempt waits for that
//! injection's answer, which comes once a frame has shown what it did. The content is the
//! scrollable's descendants and their bounds from its corner. A step that leaves it as it was, and what
//! took the wheel where it stood, ends the way it went, so a scrollable that does not move never spins.
//!
//! A call that names no direction tries the ways that bring out more of what is in the scrollable
//! ([`agent::ways_to_scroll`]): every way in which something the wheel meets hid something when the
//! search first met it ([`Ways`]), while it still meets it. So it goes down a list, up a reversed
//! one, sideways a list on its side, and both ways from the middle of one. What lies across the way, a
//! row in a page, is gone along only where the search ends over it: a call that seeks something in the
//! row aims at the row. Once no way is left the search ends. Where all of the scrollable shows it makes
//! no step, and what is around it is turned no further than it cuts the scrollable off.
//!
//! A direction the call names is taken at its word where nothing in the scrollable says that it
//! scrolls: a guess, since only a step tells whether the application moves the scrollable's content
//! itself. Where it does not, that one step goes to what is around the scrollable, and is the last.
//!
//! While none of the scrollable shows, the search turns nothing and waits. While something lies over its
//! centre it turns only what holds both, and then waits: what lies there may go.
//!
//! An element that shows under something that lies over the scrollable (a pinned header, a
//! floating bar) cannot be tapped. So one more step brings it to the scrollable's middle along an
//! axis where nothing lies over that place. The wheel is turned there, or beside it where another
//! scroll view in the scrollable would take it there, and the act answers with the
//! element wherever that step left it: at an end of the content it may not have moved. An element
//! nothing lies over takes no such step, nor does one whose place in the middle is covered too (by
//! a dialog over the window): it would come out under that.
//!
//! The act's deadline wakes the owner whether or not the window draws, and the pass at it is the
//! last: a step not played yet is withdrawn and one under way has turned the wheel already, the
//! window as it is then is looked at once more, and the act answers. No scroll goes out after
//! the answer.
//!
//! A step reads at most [`CONTENT_NODES`] of the scrollable's descendants and looks among at
//! most [`MAX_MATCHES`] of the locator's matches in the window; a read that leaves some out is
//! refused rather than taken for the whole.

use flui_foundation::RenderId;
use flui_foundation::ShortSort as _;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::input::gestures;
use flui_protocol::method::{self, Method};
use flui_protocol::snapshot::TreeSnapshot;
use flui_protocol::{
    act::ActOutcome, act::ActionabilityCheck, act::ActionabilityParams, act::Effect,
    act::EffectKind, act::JournalSpan, input::Direction, input::InputPath,
    input::ScrollUntilVisibleParams, locator::LocateParams, locator::Locator, locator::Match,
    locator::Pick, locator::Target, locator::resolve_strict, snapshot::Snapshot, tree::ElementId,
    tree::ElementRef, tree::ReadQuery, tree::Rect,
};
use rustc_hash::FxHashSet;

use super::agent::{
    self, AgentError, IssuedHandles, ReadingOwed, ReplySender, Room, Way, record_issued_outcome,
};
use super::agent_gesture::{
    Checks, Forms, GestureTarget, Readiness, answer, deadline_of, no_point, readiness,
    takes_semantic_path,
};
use super::agent_held::{Attempt, AttemptContext, HeldAct, Holding};
use super::agent_input::{self, widen};
use super::agent_lease::{InputThrough, hold};
use super::agent_serve::{Answer, Serve, ServeContext};
use super::agent_step::{Step, StepProgress};
use super::agent_trail::ActTrail;

/// The most of a scrollable's descendants one step reads, to find the element under it and to
/// tell whether its content moved.
const CONTENT_NODES: usize = 4096;

/// How many of the window's matches of the locator one step looks among for one under the
/// scrollable.
const MAX_MATCHES: u32 = 4096;

/// A scrollable's content at one attempt: each descendant and its bounds from the scrollable's corner, in
/// tree order, and the descendants as a set to look a match up in.
struct Content {
    /// The part of the scrollable that shows.
    stands: Option<Rect>,
    shown: Vec<(ElementId, Option<Rect>)>,
    elements: FxHashSet<ElementId>,
}

impl Content {
    fn new(stands: Option<Rect>, shown: Vec<(ElementId, Option<Rect>)>) -> Self {
        let elements = shown
            .iter()
            .map(|(element, _)| *element)
            .collect::<FxHashSet<ElementId>>();
        Self {
            stands,
            shown,
            elements,
        }
    }

    fn holds(&self, element: ElementId) -> bool {
        self.elements.contains(&element)
    }

    /// The same descendants at the same bounds: the content did not move.
    fn unmoved_since(&self, earlier: &Self) -> bool {
        self.shown == earlier.shown
    }
}

/// `element.scroll_until_visible`, held while it scrolls.
pub(super) struct ScrollSearch {
    scrollable: GestureTarget,
    /// Whose held input it turns the wheel through.
    through: InputThrough,
    until: Locator,
    /// The one way it goes, for a call that names it.
    named: Option<Direction>,
    /// The ways it goes otherwise.
    ways: Ways,
    /// A step was sent that brings the element out from under what lies over it.
    uncovered: bool,
    snapshot: Snapshot,
    /// The tree before the first step, for a delta reading.
    before: Option<TreeSnapshot>,
    /// The step under way.
    stepping: Option<Step>,
    /// Why no step is sent now.
    kept: Option<AgentError>,
    /// What took the last step, as it stood then.
    went: Option<Room>,
    /// The content then.
    sent_over: Option<Content>,
    /// Where the first step began in the application's trail.
    trail: Option<ActTrail>,
    /// The window's journal entries the steps made.
    observed: Option<JournalSpan>,
}

/// The ways of a search whose call names none. It goes each to the end: the ways that brought out more
/// when what scrolls was first met. What going one way hides again was looked at on the way.
#[derive(Default)]
struct Ways {
    /// What scrolls that it has met.
    met: FxHashSet<Option<RenderId>>,
    /// The ways it still has to go, the one it goes now among them.
    owed: Vec<Way>,
    going: Option<Way>,
}

impl Ways {
    /// The way to go next, of those with room now, the first to try first: the one it goes, unless the last
    /// step that way moved nothing (`is_stopped`). `None` once none it owes has room.
    fn next(&mut self, open: &[Room], is_stopped: bool) -> Option<Way> {
        let open = open.iter().map(|room| room.way);
        let first_met = open
            .clone()
            .filter(|way| !self.met.contains(&way.scrollable));
        self.owed.extend(first_met);
        self.met.extend(open.clone().map(|way| way.scrollable));
        if let Some(going) = self.going {
            if !is_stopped && open.clone().any(|way| way == going) {
                return Some(going);
            }
            self.owed.retain(|&way| way != going);
        }
        self.going = open.clone().find(|way| self.owed.contains(way));
        self.going
    }
}

/// A turn of the wheel: where, which way and how far.
#[derive(Clone, Copy)]
struct Turn {
    at: LogicalPoint,
    direction: Direction,
    extent: f64,
}

/// What the locator names under the scrollable, showing.
struct VisibleScrollTarget {
    element: ElementRef,
    /// The middle of its bounds.
    middle: LogicalPoint,
    /// Something lies over it where a pointer aimed at it lands.
    is_covered: bool,
}

/// What a search does next.
enum Next {
    Turn(Turn),
    /// Nothing: no way is left.
    Ended,
    /// It waits: no wheel reaches the scrollable, for this reason.
    Kept(AgentError),
}

/// The turn along the axis of `along` that brings `at` to the middle of `bounds`, over the place it is
/// brought to.
fn to_the_middle(along: Direction, at: LogicalPoint, bounds: LogicalRect) -> Turn {
    let (middle, past, on, back) = if agent::is_sideways(along) {
        let x = bounds.x + bounds.width / 2.0;
        let middle = LogicalPoint::new(x, at.y);
        (middle, at.x - x, Direction::Right, Direction::Left)
    } else {
        let y = bounds.y + bounds.height / 2.0;
        let middle = LogicalPoint::new(at.x, y);
        (middle, at.y - y, Direction::Down, Direction::Up)
    };
    Turn {
        at: middle,
        direction: if past < 0.0 { back } else { on },
        extent: past.abs(),
    }
}

/// What a pointer at `point` of `scrollable` meets.
fn read_at(
    ctx: &mut AttemptContext<'_>,
    scrollable: ElementRef,
    point: LogicalPoint,
) -> Result<agent::ActionabilityRead, AgentError> {
    let mut params = ActionabilityParams::new(scrollable);
    params.point = Some(point);
    agent::actionability(ctx.state, ctx.window, &params, ctx.caught)
}

/// Beside the middle, the places along a turn's axis where its wheel may be turned, as fractions of the
/// scrollable's length.
const BESIDE: [f64; 2] = [0.25, 0.75];

/// `turn` at the first place where a wheel reaches `scrollable` and moves what `way` names, or anything where
/// nothing says what scrolls: the middle, which the element comes to, or a place of [`BESIDE`]. `None` where
/// there is none, and where something lies over the middle: the element would come out under that.
fn turned_where_it_moves(
    ctx: &mut AttemptContext<'_>,
    scrollable: ElementRef,
    way: Way,
    turn: Turn,
    bounds: LogicalRect,
) -> Result<Option<Turn>, AgentError> {
    let beside = BESIDE.map(|part| {
        let mut at = turn.at;
        if agent::is_sideways(turn.direction) {
            at.x = bounds.x + bounds.width * part;
        } else {
            at.y = bounds.y + bounds.height * part;
        }
        at
    });
    for (place, at) in [turn.at].into_iter().chain(beside).enumerate() {
        let read = read_at(ctx, scrollable, at)?;
        if agent::is_covered(ctx.state, scrollable.element, &read) {
            if place == 0 {
                return Ok(None);
            }
            continue;
        }
        let moved = agent::turned_at(ctx.state, &read, at, turn.direction);
        if way.scrollable.is_none() || way.scrollable == moved {
            return Ok(Some(Turn { at, ..turn }));
        }
    }
    Ok(None)
}

impl ScrollSearch {
    /// One attempt: answer once the element shows under the scrollable or the content stops
    /// moving, and scroll a step otherwise.
    pub(super) fn attempt(
        &mut self,
        ctx: &mut AttemptContext<'_>,
        reply: &ReplySender<ActOutcome>,
    ) -> Attempt {
        if let Some(step) = &mut self.stepping {
            match step.poll(ctx) {
                // The step under way finishes before the next one is sent.
                StepProgress::Waiting => return Attempt::Hold,
                StepProgress::Failed(failed) => {
                    return answer(reply, Err(AgentError::InputFailed(failed)));
                }
                // The deadline passed first: the window is looked at once more below.
                StepProgress::Stopped { .. } => {}
                StepProgress::Played(stepped) => {
                    self.observed = widen(self.observed, stepped.observed);
                }
            }
            self.stepping = None;
        }
        let (scrollable, aim) = match readiness(ctx, &self.scrollable, Checks::Attached) {
            Readiness::Ready(Some(scrollable), aim) => (scrollable, aim),
            Readiness::Ready(None, _) => return answer(reply, Err(names_no_scrollable())),
            Readiness::NotYet(why) if ctx.last => return answer(reply, Err(why)),
            Readiness::NotYet(_) => return Attempt::Hold,
            Readiness::Failed(error) => return answer(reply, Err(error)),
        };
        let content = match content_of(ctx, scrollable) {
            Ok(content) => content,
            Err(error) => return answer(reply, Err(error)),
        };
        let shown = match self.shown_under(ctx, &content) {
            Ok(shown) => shown,
            Err(error) => return answer(reply, Err(error)),
        };
        if let Some(shown) = &shown
            && (!shown.is_covered || self.uncovered || ctx.last)
        {
            return self.found(ctx, reply, shown.element);
        }
        if ctx.last {
            let why = self.kept.take().unwrap_or(AgentError::NoMatch);
            return answer(reply, Err(why));
        }
        let Some((point, bounds)) = aim.and_then(|aim| Some((aim.point, aim.bounds?))) else {
            return Attempt::Hold;
        };
        self.kept = None;
        let turn = if let Some(shown) = &shown {
            match self.uncovering(ctx, scrollable, shown, bounds) {
                Ok(Some(turn)) => turn,
                Ok(None) => return self.found(ctx, reply, shown.element),
                Err(error) => return answer(reply, Err(error)),
            }
        } else {
            match self.next_turn(ctx, scrollable, point, &content) {
                Ok(Next::Turn(turn)) => turn,
                Ok(Next::Kept(why)) => {
                    self.kept = Some(why);
                    return Attempt::Hold;
                }
                Ok(Next::Ended) => return answer(reply, Err(AgentError::ScrollEnded)),
                Err(error) => return answer(reply, Err(error)),
            }
        };
        if !(turn.extent.is_finite() && turn.extent > 0.0) {
            return Attempt::Hold;
        }
        let actions = gestures::scroll(turn.at, turn.direction, turn.extent);
        let script = match agent_input::lower(&actions) {
            Ok(script) => script,
            Err(error) => return answer(reply, Err(error)),
        };
        if self.trail.is_none() {
            self.trail = ActTrail::begin(ctx.state);
        }
        self.stepping = Some(Step::queue(ctx, self.through, script, Some(scrollable)));
        self.sent_over = Some(content);
        self.uncovered |= shown.is_some();
        Attempt::Hold
    }

    /// The next step at `point`: as far as passes over nothing unseen and takes nothing around the
    /// scrollable on past its end.
    fn next_turn(
        &mut self,
        ctx: &mut AttemptContext<'_>,
        scrollable: ElementRef,
        point: LogicalPoint,
        content: &Content,
    ) -> Result<Next, AgentError> {
        let read = read_at(ctx, scrollable, point)?;
        let Some(part) = read.reading.shown else {
            return Ok(Next::Kept(no_point()));
        };
        let (element, named) = (scrollable.element, self.named);
        let mut rooms = agent::ways_to_scroll(ctx.state, element, &read, point, part, named);
        if self.went.is_some_and(|went| went.way.scrollable.is_some()) {
            // What is in the scrollable takes a wheel before what is around it, so nothing in it scrolls
            // that does not say so: it guesses no more.
            rooms.retain(|room| room.way.scrollable.is_some());
        }
        let towards = |direction| rooms.iter().find(|room| room.way.direction == direction);
        let sent_over = self.sent_over.as_ref();
        // A guessed step that moved the scrollable went to what is around it, so nothing in it took it.
        let is_stopped = self.went.zip(sent_over).is_some_and(|(went, earlier)| {
            let is_still = content.unmoved_since(earlier);
            if went.way.scrollable.is_none() {
                is_still || content.stands != earlier.stands
            } else {
                is_still && towards(went.way.direction) == Some(&went)
            }
        });
        let direction = if named.is_some() {
            named.filter(|_| !is_stopped)
        } else {
            let way = self.ways.next(&rooms, is_stopped);
            way.map(|way| way.direction)
        };
        let Some(&room) = direction.and_then(towards) else {
            return Ok(if agent::is_covered(ctx.state, element, &read) {
                Next::Kept(AgentError::NotActionable {
                    failed: ActionabilityCheck::Receives,
                    covered_by: read.reading.facts.covered_by,
                })
            } else {
                Next::Ended
            });
        };
        self.went = Some(room);
        Ok(Next::Turn(Turn {
            at: point,
            direction: room.way.direction,
            extent: room.step,
        }))
    }

    /// The step that brings the element `shown` out from under what lies over it: to the middle of `bounds`,
    /// along a way something around it has left to go (of the axis the call names, if any), at a place where
    /// that one takes the wheel. The way with room for the most of the step comes first, of two alike the
    /// nearest. `None` where there is none.
    fn uncovering(
        &self,
        ctx: &mut AttemptContext<'_>,
        scrollable: ElementRef,
        shown: &VisibleScrollTarget,
        bounds: LogicalRect,
    ) -> Result<Option<Turn>, AgentError> {
        let going = self.named.or(self.ways.going.map(|way| way.direction));
        let mut ways = agent::ways_around(ctx.state, shown.element.element, shown.middle);
        if ways.is_empty() {
            // Nothing says that it scrolls: the way that brought it out is one.
            ways.extend(going.map(|going| {
                let way = Way {
                    scrollable: None,
                    direction: to_the_middle(going, shown.middle, bounds).direction,
                };
                (way, f64::INFINITY)
            }));
        }
        let mut turns: Vec<(Way, Turn, f64)> = ways
            .into_iter()
            .filter(|(way, _)| {
                self.named.is_none_or(|named| {
                    agent::is_sideways(named) == agent::is_sideways(way.direction)
                })
            })
            .map(|(way, left)| {
                let turn = to_the_middle(way.direction, shown.middle, bounds);
                (way, turn, (left / turn.extent).min(1.0))
            })
            .filter(|(way, turn, _)| turn.direction == way.direction && turn.extent >= 1.0)
            .collect();
        turns.sort_short_by(|(.., one), (.., other)| other.total_cmp(one));
        for (way, turn, _) in turns {
            if let Some(turn) = turned_where_it_moves(ctx, scrollable, way, turn, bounds)? {
                return Ok(Some(turn));
            }
        }
        Ok(None)
    }

    /// What the locator names under the scrollable, if it shows; `None` while it does not.
    fn shown_under(
        &self,
        ctx: &mut AttemptContext<'_>,
        content: &Content,
    ) -> Result<Option<VisibleScrollTarget>, AgentError> {
        let mut every = self.until.clone();
        every.pick = Pick::Strict;
        let mut params = LocateParams::new(every);
        params.max_matches = Some(MAX_MATCHES);
        let matches = agent::locate(ctx.state, ctx.window, &params)?;
        if matches.omitted > 0 {
            // A match left out may be the one under the scrollable, or a second one there.
            return Err(AgentError::InvalidArgument {
                reason: "the locator matches more elements in the window than a scroll looks \
                         among (4096): narrow it",
            });
        }
        let under: Vec<&Match> = matches
            .matches
            .iter()
            .filter(|found| content.holds(found.element.element))
            .collect::<Vec<&Match>>();
        let picked = match self.until.pick {
            Pick::Strict => resolve_strict(under.iter().copied(), 0).map_err(AgentError::from)?,
            Pick::Last => under.last().copied(),
            Pick::Nth(index) => usize::try_from(index)
                .ok()
                .and_then(|index| under.get(index).copied()),
            _ => under.first().copied(),
        };
        let Some(found) = picked else {
            return Ok(None);
        };
        let element = found.element;
        let read = agent::actionability(
            ctx.state,
            ctx.window,
            &ActionabilityParams::new(element),
            ctx.caught,
        )?;
        let is_covered = agent::is_covered(ctx.state, element.element, &read);
        let facts = read.reading.facts;
        let Some(rect) = facts.rect.filter(|_| facts.visible) else {
            return Ok(None);
        };
        Ok(Some(VisibleScrollTarget {
            element,
            middle: LogicalPoint::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
            is_covered,
        }))
    }

    /// The search ended at `found`: answer with it, and the reading asked for once a frame has
    /// passed.
    fn found(
        &mut self,
        ctx: &mut AttemptContext<'_>,
        reply: &ReplySender<ActOutcome>,
        found: ElementRef,
    ) -> Attempt {
        let mut outcome = ActOutcome::new(InputPath::Synthetic, Effect::new(EffectKind::Ran));
        outcome.element = Some(found);
        outcome.observed = self.observed;
        // One that shows before any step answers what nothing ran for.
        let trail = self.trail.take().or_else(|| ActTrail::begin(ctx.state));
        if self.snapshot == Snapshot::None {
            outcome.trail = trail.map(|trail| trail.answer(ctx.state));
            return answer(reply, Ok(outcome));
        }
        let owed = ReadingOwed::new(outcome, self.snapshot, self.before.take(), trail);
        ctx.runtime.park_act_read(
            ctx.state,
            owed,
            ctx.lease,
            Some(ctx.deadline),
            reply.clone(),
            ctx.caught,
        );
        Attempt::Done
    }
}

/// The scrollable's descendants and their bounds in `ctx`'s committed tree.
fn content_of(ctx: &AttemptContext<'_>, scrollable: ElementRef) -> Result<Content, AgentError> {
    let query = ReadQuery::new()
        .root(scrollable.element)
        .max_nodes(CONTENT_NODES);
    let tree = agent::read_tree(ctx.state, ctx.window, &query, true)?;
    if tree.truncated {
        // Neither whether a match is under it nor whether it moved can be told from a part.
        return Err(AgentError::NotSupported {
            capability: method::ElementScrollUntilVisible::NAME,
            reason: "the scrollable holds more descendants than a scroll reads (4096)",
        });
    }
    // What moves the scrollable whole moves nothing in it.
    let mut nodes = tree.nodes.iter();
    let stands = nodes.next().and_then(|root| root.surface_rect);
    let (left, top) = stands.map_or((0, 0), |stands| (stands.x, stands.y));
    let in_it = |mut rect: Rect| {
        rect.x = rect.x.saturating_sub(left);
        rect.y = rect.y.saturating_sub(top);
        rect
    };
    let below = nodes.map(|node| (node.id, node.surface_rect.map(in_it)));
    Ok(Content::new(stands, below.collect()))
}

fn names_no_scrollable() -> AgentError {
    AgentError::InvalidArgument {
        reason: "a point names no scrollable",
    }
}

impl Serve for method::ElementScrollUntilVisible {
    type Hold = hold::Input;

    fn record(outcome: &ActOutcome, issued: &mut IssuedHandles) {
        record_issued_outcome(outcome, issued);
    }

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: ScrollUntilVisibleParams,
    ) -> Answer<ActOutcome> {
        if matches!(params.target, Target::Point { .. }) {
            return Answer::Now(Err(names_no_scrollable()));
        }
        if let Err(error) = takes_semantic_path(&params.options, Forms::Synthetic) {
            return Answer::Now(Err(error));
        }
        let lease = ctx.lease;
        let scrollable = match GestureTarget::try_new(&params.target, ctx.window) {
            Ok(scrollable) => scrollable,
            Err(error) => return Answer::Now(Err(error)),
        };
        let snapshot = params.options.snapshot;
        let before = match agent::tree_before(ctx.state, ctx.window, snapshot) {
            Ok(before) => before,
            Err(error) => return Answer::Now(Err(error)),
        };
        let search = ScrollSearch {
            scrollable,
            through: ctx.held.through(),
            until: params.until,
            named: params.direction,
            ways: Ways::default(),
            uncovered: false,
            snapshot,
            before,
            stepping: None,
            kept: None,
            went: None,
            sent_over: None,
            trail: None,
            observed: None,
        };
        let deadline = deadline_of(ctx.state.clock().now(), &params.options);
        let held = HeldAct::new(
            deadline,
            lease,
            Holding::Scroll(Box::new(search)),
            ctx.park(),
        );
        ctx.runtime
            .hold_act(ctx.state, held, &ctx.if_panics, &mut ctx.caught);
        Answer::Later
    }
}
