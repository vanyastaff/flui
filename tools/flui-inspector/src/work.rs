//! The time line of a window's work, as the app records it while the inspector asks (ADR-0603).

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flui_driver::protocol::timeline::{WorkKind, WorkSubject};
use flui_driver::time_line::{Bar, Lane, Segment, TimeLine, subject_of};

use crate::facts::frame::bytes;
use crate::tracks::{Answer, Answered, Memory, Track, Tracks};
use crate::tree::Stage;

/// One recording of a window: what the app wrote from one asking to the end of that span. The
/// app numbers the segments of each from 1 and its times from 0, so a bar or a place in time
/// that was kept of one says nothing of the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Take {
    pub(crate) stage: Stage,
    /// Which of this process's recordings it is: a conversation that ends and one that follows
    /// it with the same run of the app count on.
    nth: u64,
}

impl Take {
    /// A recording of `stage` that is none of those before it.
    pub(crate) fn next(stage: Stage) -> Self {
        static TAKES: AtomicU64 = AtomicU64::new(0);
        Self {
            stage,
            nth: TAKES.fetch_add(1, Ordering::Relaxed),
        }
    }
}

/// The time line of a window at one moment, as the pane draws it.
#[derive(Debug, Clone)]
pub(crate) struct Sheet {
    pub(crate) take: Take,
    /// Oldest first.
    pub(crate) segments: Arc<[Arc<Segment>]>,
    /// For each segment, when its work began (or the one's before it, while it has none) and the
    /// latest end of it and of all before it. Both rise along the segments, which a segment's own
    /// end does not: the engine's steps of a frame whose tracks redraw at every tick go on for as
    /// long as they do, past the segments that follow.
    reach: Arc<[(f64, f64)]>,
    subjects: Arc<Vec<Arc<WorkSubject>>>,
    /// What the rows over the owners' work are drawn from.
    pub(crate) tracks: Tracks,
    /// Entries the app dropped before they were read.
    pub(crate) dropped: u64,
    /// Events the app told that did not come; any may have been an input or a frame.
    pub(crate) untold: u64,
}

/// Two sheets are equal when they hold the same segments with nothing more learned of any.
impl PartialEq for Sheet {
    fn eq(&self, other: &Self) -> bool {
        self.take == other.take
            && self.dropped == other.dropped
            && self.untold == other.untold
            && Arc::ptr_eq(&self.subjects, &other.subjects)
            && self.tracks == other.tracks
            && self.segments.len() == other.segments.len()
            && self
                .segments
                .iter()
                .zip(other.segments.iter())
                .all(|(one, other)| Arc::ptr_eq(one, other))
    }
}

/// [`Sheet::reach`] of `segments`.
fn reach_of(segments: &[Arc<Segment>]) -> Arc<[(f64, f64)]> {
    let mut reached = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let reach = segments.iter().map(|segment| {
        if let Some((began, ended)) = segment.span_us() {
            reached = (reached.0.max(began), reached.1.max(ended));
        }
        reached
    });
    reach.collect()
}

impl Sheet {
    /// What `read` holds of the recording `take`.
    pub(crate) fn of(take: Take, read: &TimeLine) -> Self {
        let segments: Arc<[Arc<Segment>]> = read.segments().cloned().collect();
        let reach = reach_of(&segments);
        let tracks = Tracks::of(read.inputs(), &segments);
        Self {
            take,
            reach,
            segments,
            subjects: Arc::clone(read.subjects()),
            tracks,
            dropped: read.dropped(),
            untold: read.untold(),
        }
    }

    /// `segments` of the recording `take`, of which no subject was learned.
    #[cfg(test)]
    pub(crate) fn of_segments(take: Take, segments: Vec<Arc<Segment>>) -> Self {
        Self {
            take,
            reach: reach_of(&segments),
            segments: segments.into(),
            subjects: Arc::default(),
            tracks: Tracks::default(),
            dropped: 0,
            untold: 0,
        }
    }

    /// From the first work or input it holds to the last, in microseconds from the making of the
    /// app's time line.
    pub(crate) fn span_us(&self) -> Option<(f64, f64)> {
        let worked = self.segments.iter().find_map(|segment| segment.span_us());
        let ended = self.reach.last().map(|&(_, ended)| ended);
        let worked = worked.zip(ended).map(|((began, _), ended)| (began, ended));
        let all = [worked, self.tracks.inputs_from_to()];
        let all = all.into_iter().flatten();
        all.reduce(|(began, ended), (from, to)| (began.min(from), ended.max(to)))
    }

    /// Whether what `other` names its subjects is what this one does.
    pub(crate) fn has_same_subjects(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.subjects, &other.subjects)
    }

    /// The name of subject `number`.
    pub(crate) fn name_of(&self, number: u64) -> &str {
        subject_of(&self.subjects, number).map_or("unknown", |subject| subject.name.as_str())
    }

    /// Where the view that subject `number` names was created, where its build keeps that.
    pub(crate) fn created_at(&self, number: u64) -> Option<&str> {
        subject_of(&self.subjects, number)?.created_at.as_deref()
    }
}

/// How tall a row of the chart is.
pub(crate) const ROW: f64 = 22.0;

/// How tall the axis over the rows is.
pub(crate) const AXIS: f64 = 24.0;

/// The shortest and the longest time one pixel stands for, in microseconds: a tenth of what the
/// app's clock tells apart, and a minute across a narrow pane.
const FINEST: f64 = 0.01;
const COARSEST: f64 = 100_000.0;

/// The part of a time line a chart shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shown {
    /// The time at the chart's left edge, in microseconds from the making of the time line.
    pub(crate) from_us: f64,
    /// How long one pixel stands for.
    pub(crate) us_per_px: f64,
    /// How far the rows of the owners' work are moved up.
    pub(crate) top: f64,
}

impl Shown {
    /// All of `span` on a chart `width` wide.
    pub(crate) fn whole_of(span: (f64, f64), width: f64) -> Self {
        let (began, ended) = span;
        Self {
            from_us: began,
            us_per_px: ((ended - began).max(1.0) / width.max(1.0)).clamp(FINEST, COARSEST),
            top: 0.0,
        }
    }

    /// Where the time `us` is drawn.
    pub(crate) fn x_of(&self, us: f64) -> f64 {
        (us - self.from_us) / self.us_per_px
    }

    /// The time that is drawn at `x`.
    pub(crate) fn us_at(&self, x: f64) -> f64 {
        self.from_us + x * self.us_per_px
    }

    /// The same with a pixel standing for `times` as long, and the time at `x` where it was.
    #[must_use]
    pub(crate) fn zoomed(self, x: f64, times: f64) -> Self {
        let us_per_px = (self.us_per_px * times).clamp(FINEST, COARSEST);
        Self {
            from_us: self.us_at(x) - x * us_per_px,
            us_per_px,
            ..self
        }
    }

    /// The same, held to a recording of `span` on a chart `width` wide: no more than all of it is
    /// shown, and none of what is before or after it but a little.
    #[must_use]
    pub(crate) fn held_to(self, span: (f64, f64), width: f64) -> Self {
        const ROOM: f64 = 0.05;
        let (began, ended) = span;
        let width = width.max(1.0);
        let most = ((ended - began) * (1.0 + 2.0 * ROOM) / width).clamp(FINEST, COARSEST);
        let us_per_px = self.us_per_px.min(most);
        let shown = us_per_px * width;
        // What is over is taken from both sides alike.
        let from = self.from_us + (self.us_per_px - us_per_px) * width / 2.0;
        let first = began - shown * ROOM;
        let last = (ended + shown * ROOM - shown).max(first);
        Self {
            from_us: from.clamp(first, last),
            us_per_px,
            ..self
        }
    }

    /// The same with what is drawn moved by `dx` and `dy`; the rows stay between their first and
    /// the one `depth` rows down.
    #[must_use]
    pub(crate) fn moved(self, dx: f64, dy: f64, depth: usize) -> Self {
        let lowest = (depth.saturating_sub(1)) as f64 * ROW;
        Self {
            from_us: self.from_us - dx * self.us_per_px,
            top: (self.top - dy).clamp(0.0, lowest),
            ..self
        }
    }
}

/// Something on a chart that can be pointed at and chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    /// The recording it is of.
    pub(crate) take: Take,
    pub(crate) what: Marked,
}

/// What a [`Mark`] names. A segment is named by its number, which it keeps as the oldest go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Marked {
    /// A piece of an owner's work, by its place among the bars of its segment.
    Bar { segment: u64, bar: usize },
    /// A step of the raster or a pass of the GPU, by its place among the steps of its segment.
    Step {
        segment: u64,
        lane: Lane,
        step: usize,
    },
    /// What was held of a memory after a segment.
    Level { segment: u64, memory: Memory },
    /// An input, by its number.
    Input { seq: u64 },
}

impl Marked {
    /// The row over the owners' work that it is in; `None` for a piece of that work.
    pub(crate) const fn track(self) -> Option<Track> {
        match self {
            Self::Bar { .. } => None,
            Self::Step { lane, .. } => Some(Track::Engine(lane)),
            Self::Level { memory, .. } => Some(Track::Memory(memory)),
            Self::Input { .. } => Some(Track::Input),
        }
    }
}

/// What a chart says of one bar.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Told {
    /// What was timed, and what it was about.
    pub(crate) what: String,
    /// How long it took, or how much was held.
    pub(crate) value: String,
    /// The segment, and its frame where that is known.
    pub(crate) of: String,
    /// Where the view was created.
    pub(crate) created_at: Option<String>,
}

/// Whether `segment` did more than turn: a piece of work was done in it.
pub(crate) fn did_work(segment: &Segment) -> bool {
    segment.bars.iter().any(|bar| bar.kind != WorkKind::Phase)
}

/// All that `segment` did and the engine did first of its frame, on a chart `width` wide with a
/// little room at each side.
fn fit(segment: &Segment, width: f64) -> Option<Shown> {
    let (began, _) = segment.span_us()?;
    let bars = segment.bars.iter().map(Bar::ended_us);
    let steps = segment
        .first_steps()
        .map(|step| (step.began_us + step.spent_us) as f64);
    let ended = bars.chain(steps).fold(began, f64::max);
    let room = ((ended - began) * 0.05).max(1.0);
    Some(Shown::whole_of((began - room, ended + room), width))
}

/// The row of `bar` among those of the owners' work: the frame's own first.
pub(crate) fn row_of(bar: &Bar) -> usize {
    match bar.kind {
        WorkKind::Phase => 0,
        _ => usize::from(bar.depth) + 1,
    }
}

/// `name` without the modules of its types: `Row<Vec<BoxedView>>` of
/// `flui_widgets::flex::Row<alloc::vec::Vec<flui_view::BoxedView>>`, which is what a bar has room
/// for.
pub(crate) fn short(name: &str) -> String {
    let mut short = String::with_capacity(name.len());
    // The start of the path that is being read, in `short`.
    let mut path = 0;
    let mut letters = name.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter == ':' && letters.peek() == Some(&':') {
            letters.next();
            short.truncate(path);
        } else {
            short.push(letter);
            if !(letter.is_alphanumeric() || letter == '_') {
                path = short.len();
            }
        }
    }
    short
}

/// How far apart the ticks of the ruler are where a pixel stands for `us_per_px`: one, two or five
/// of a power of ten, at least 90 pixels.
pub(crate) fn tick_us(us_per_px: f64) -> f64 {
    let least = us_per_px * 90.0;
    let power = 10_f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0]
        .into_iter()
        .map(|times| times * power)
        .find(|&tick| tick >= least)
        .unwrap_or(10.0 * power)
}

/// `us`, a tick of a ruler whose ticks are `tick` apart, with as many digits as tell two apart.
pub(crate) fn told_tick(us: f64, tick: f64) -> String {
    let digits = (3.0 - tick.log10().floor()).clamp(0.0, 5.0) as usize;
    format!("{:.digits$} ms", us / 1000.0)
}

/// `us` as a person reads a time.
pub(crate) fn told_time(us: f64) -> String {
    if us < 1000.0 {
        format!("{us:.1} µs")
    } else if us < 1_000_000.0 {
        format!("{:.2} ms", us / 1000.0)
    } else {
        format!("{:.2} s", us / 1_000_000.0)
    }
}

impl Sheet {
    /// The row over the owners' work that `y` is in.
    fn track_at(&self, y: f64) -> Option<Track> {
        self.tracks.rows().nth(((y - AXIS) / ROW) as usize)
    }

    /// The top of `track`; `None` where no such row is drawn.
    pub(crate) fn top_of_track(&self, track: Track) -> Option<f64> {
        let place = self.tracks.rows().position(|one| one == track)?;
        Some(AXIS + place as f64 * ROW)
    }

    /// The top of the rows of the owners' work, which those above cover.
    pub(crate) fn owners_top(&self) -> f64 {
        AXIS + self.tracks.rows().count() as f64 * ROW
    }

    /// Where the top of `row` of the owners' work is drawn.
    pub(crate) fn top_of(&self, row: usize, shown: &Shown) -> f64 {
        self.owners_top() + row as f64 * ROW - shown.top
    }

    /// How many rows the owners' work takes.
    pub(crate) fn depth(&self) -> usize {
        let deepest = self
            .segments
            .iter()
            .flat_map(|segment| segment.bars.iter())
            .map(row_of)
            .max();
        deepest.map_or(1, |deepest| deepest + 1)
    }

    /// The segments that may have something between `from_us` and `to_us`: from the first that
    /// ends in the range or after it, which may be one whose steps go on past those that follow
    /// it, to the last that begins before the range ends.
    pub(crate) fn between(&self, from_us: f64, to_us: f64) -> &[Arc<Segment>] {
        let first = self.reach.partition_point(|&(_, ended)| ended < from_us);
        let last = self.reach.partition_point(|&(began, _)| began <= to_us);
        &self.segments[first.min(last)..last]
    }

    /// What is drawn at `x`, `y` of a chart that shows `shown`. Of bars that lie over each other
    /// the shortest, since a short one is drawn over a long one.
    pub(crate) fn mark_at(&self, shown: &Shown, x: f64, y: f64) -> Option<Mark> {
        if y < AXIS {
            return None;
        }
        let us = shown.us_at(x);
        // A bar is drawn a pixel wide at the least.
        let reach = shown.us_per_px;
        let is_here = |began: f64, spent: f64| began <= us && us <= began + spent.max(reach);
        let mut found: Option<(f64, Marked)> = None;
        let mut offer = |spent: f64, what: Marked| {
            if found.is_none_or(|(least, _)| spent < least) {
                found = Some((spent, what));
            }
        };
        match self.track_at(y) {
            Some(Track::Input) => {
                let drawn = self.tracks.inputs_drawn(shown, x);
                let over = drawn
                    .iter()
                    .rfind(|(_, left, right)| *left <= x && x <= *right);
                let (answered, ..) = over?;
                let seq = answered.input.seq;
                offer(0.0, Marked::Input { seq });
            }
            Some(Track::Memory(memory)) => {
                let until_us = self.span_us()?.1;
                let drawn = self
                    .tracks
                    .levels_drawn(memory, shown, f64::INFINITY, until_us);
                let here = drawn
                    .iter()
                    .rfind(|(left, right, _)| *left <= x && x <= *right);
                let segment = here?.2.segment;
                offer(0.0, Marked::Level { segment, memory });
            }
            Some(Track::Engine(lane)) => {
                for segment in self.between(us - reach, us + reach) {
                    for (step, one) in segment.steps.iter().enumerate() {
                        let spent = one.spent_us as f64;
                        if one.lane == lane && is_here(one.began_us as f64, spent) {
                            let segment = segment.number;
                            offer(
                                spent,
                                Marked::Step {
                                    segment,
                                    lane,
                                    step,
                                },
                            );
                        }
                    }
                }
            }
            None => {
                let row = ((y - self.owners_top() + shown.top) / ROW) as usize;
                for segment in self.between(us - reach, us + reach) {
                    for (bar, one) in segment.bars.iter().enumerate() {
                        if row_of(one) == row && is_here(one.began_us as f64, one.spent_us) {
                            let segment = segment.number;
                            offer(one.spent_us, Marked::Bar { segment, bar });
                        }
                    }
                }
            }
        }
        found.map(|(_, what)| Mark {
            take: self.take,
            what,
        })
    }

    /// What `mark` names here; `None` for one of another recording.
    fn named_by(&self, mark: Mark) -> Option<Marked> {
        (mark.take == self.take).then_some(mark.what)
    }

    /// The segment `mark` is of; `None` once it is kept no longer, or for a mark of another
    /// recording. An input is of the one whose frame answered it.
    pub(crate) fn segment_of(&self, mark: Mark) -> Option<&Arc<Segment>> {
        match self.named_by(mark)? {
            Marked::Bar { segment, .. }
            | Marked::Step { segment, .. }
            | Marked::Level { segment, .. } => self.segment(segment),
            Marked::Input { seq } => match self.tracks.input(seq)?.answer {
                Answer::Drawn { segment, .. } => self.segment(segment),
                Answer::Nothing | Answer::Frame(_) => None,
            },
        }
    }

    /// The segment numbered `number`.
    fn segment(&self, number: u64) -> Option<&Arc<Segment>> {
        let at = self
            .segments
            .binary_search_by_key(&number, |segment| segment.number)
            .ok()?;
        self.segments.get(at)
    }

    /// Where `mark` is drawn: the time it began, for how long, and the top of its row; `None` once
    /// it is kept no longer, or where its row is moved under those over the owners' work.
    pub(crate) fn place_of(&self, mark: Mark, shown: &Shown) -> Option<(f64, f64, f64)> {
        let what = self.named_by(mark)?;
        let (began, spent) = match what {
            Marked::Bar { segment, bar } => {
                let bar = self.segment(segment)?.bars.get(bar)?;
                let top = self.top_of(row_of(bar), shown);
                return (top >= self.owners_top()).then_some((
                    bar.began_us as f64,
                    bar.spent_us,
                    top,
                ));
            }
            Marked::Step { segment, step, .. } => {
                let step = self.segment(segment)?.steps.get(step)?;
                (step.began_us as f64, step.spent_us as f64)
            }
            Marked::Level { segment, memory } => {
                let place = self.tracks.level_after(memory, segment)?;
                let levels = self.tracks.levels(memory);
                let from_us = levels.get(place)?.from_us;
                let next = levels.get(place + 1).map(|next| next.from_us);
                let until = next.or(self.span_us().map(|(_, ended)| ended));
                (from_us, (until.unwrap_or(from_us) - from_us).max(0.0))
            }
            Marked::Input { seq } => {
                let answered = self.tracks.input(seq)?;
                (answered.began_us(), answered.drawn_us())
            }
        };
        Some((began, spent, self.top_of_track(what.track()?)?))
    }

    /// What `mark` is; `None` once it is kept no longer.
    pub(crate) fn told_of(&self, mark: Mark) -> Option<Told> {
        let what = self.named_by(mark)?;
        if let Marked::Input { seq } = what {
            return Some(self.told_of_input(self.tracks.input(seq)?));
        }
        let segment = self.segment_of(mark)?;
        let mut of = name_of_segment(segment);
        if segment.lost > 0 {
            // The app's ring was full: the segment is drawn without them.
            let _ = write!(of, ", {} of its events lost", segment.lost);
        }
        match what {
            Marked::Bar { bar, .. } => {
                let bar = segment.bars.get(bar)?;
                Some(Told {
                    what: match (bar.kind, segment.frame) {
                        (WorkKind::Phase, Some(frame)) => format!("frame {frame}"),
                        (WorkKind::Phase, None) => "frame".to_owned(),
                        (kind, _) => {
                            format!("{} {}", kind.name(), short(self.name_of(bar.subject)))
                        }
                    },
                    value: told_time(bar.spent_us),
                    of,
                    created_at: self.created_at(bar.subject).map(str::to_owned),
                })
            }
            Marked::Step { step, lane, .. } => {
                let step = segment.steps.get(step)?;
                let row = match lane {
                    Lane::Raster => "raster",
                    _ => Track::Engine(lane).name(),
                };
                Some(Told {
                    what: format!("{row} {}", step.name),
                    value: told_time(step.spent_us as f64),
                    of,
                    created_at: None,
                })
            }
            Marked::Level { segment, memory } => {
                let place = self.tracks.level_after(memory, segment)?;
                let levels = self.tracks.levels(memory);
                let held = levels.get(place)?.bytes;
                let before = place.checked_sub(1).and_then(|place| levels.get(place));
                let change = match before {
                    Some(before) if held > before.bytes => {
                        format!(", {} more than before", bytes(held - before.bytes))
                    }
                    Some(before) if held < before.bytes => {
                        format!(", {} less than before", bytes(before.bytes - held))
                    }
                    _ => String::new(),
                };
                Some(Told {
                    what: Track::Memory(memory).name().to_owned(),
                    value: bytes(held),
                    of: format!("after {of}{change}"),
                    created_at: None,
                })
            }
            Marked::Input { .. } => None,
        }
    }

    /// What `answered` was, and how long it waited for its picture.
    fn told_of_input(&self, answered: &Answered) -> Told {
        let Answered { input, answer } = answered;
        let (value, of) = match *answer {
            Answer::Nothing => ("no picture since".to_owned(), String::new()),
            Answer::Frame(frame) => (
                format!("frame {frame} came after it"),
                "whose work is not on the time line".to_owned(),
            ),
            Answer::Drawn {
                segment, idle_us, ..
            } => {
                let of = self.segment(segment);
                let mut of = of.map_or_default(|segment| name_of_segment(segment));
                if idle_us >= 1.0 {
                    let _ = write!(of, ", no work in {} of it", told_time(idle_us));
                }
                (
                    format!("{} to the next picture", told_time(answered.waited_us())),
                    of,
                )
            }
        };
        Told {
            what: format!(
                "{} of the {}",
                input.kind.name().replace('_', " "),
                input.device.name()
            ),
            value,
            of,
            created_at: None,
        }
    }

    /// The numbers between which a person stands at `mark`: the segments after the first and those
    /// before the second are the ones to step to. An input that no known work answered stands
    /// between the segments that began before it and after it.
    fn numbers_beside(&self, mark: Mark) -> Option<(u64, u64)> {
        let of = match self.named_by(mark)? {
            Marked::Bar { segment, .. }
            | Marked::Step { segment, .. }
            | Marked::Level { segment, .. } => segment,
            Marked::Input { seq } => {
                // One that was let go was before all that is kept.
                let Some(answered) = self.tracks.input(seq) else {
                    return Some((0, 0));
                };
                if let Answer::Drawn { segment, .. } = answered.answer {
                    segment
                } else {
                    let began = answered.began_us();
                    let after = self.reach.partition_point(|&(from, _)| from <= began);
                    let last = after
                        .checked_sub(1)
                        .and_then(|last| self.segments.get(last));
                    let last = last.map_or(0, |segment| segment.number);
                    return Some((last, last + 1));
                }
            }
        };
        Some((of, of))
    }
}

/// `segment` by its number and its frame's.
fn name_of_segment(segment: &Segment) -> String {
    match segment.frame {
        Some(frame) => format!("segment {}, frame {frame}", segment.number),
        None => format!("segment {}", segment.number),
    }
}

impl Sheet {
    /// The bar of the whole of the next segment that did more than turn after
    /// the one `mark` is of, or before it when not `on`; of the last such segment where nothing
    /// is marked. A window turns many times with nothing to do between two that have, and those
    /// are passed over.
    pub(crate) fn frame_beside(&self, mark: Option<Mark>, on: bool) -> Option<Mark> {
        let with_work = |segment: &&Arc<Segment>| did_work(segment);

        let beside_of = mark.and_then(|mark| self.numbers_beside(mark));
        let beside = match beside_of {
            None => self.segments.iter().rev().find(with_work),
            Some((after, _)) if on => self
                .segments
                .iter()
                .filter(with_work)
                .find(|segment| segment.number > after),
            Some((_, before)) => self
                .segments
                .iter()
                .rev()
                .filter(with_work)
                .find(|segment| segment.number < before),
        }?;
        self.whole_of(beside)
    }

    /// The whole of frame `number`; `None` where the recording does not hold it.
    pub(crate) fn whole_of_frame(&self, number: u64) -> Option<Mark> {
        // The frame that is looked for is most often one of the last.
        let mut segments = self.segments.iter().rev();
        let segment = segments.find(|segment| segment.frame == Some(number))?;
        self.whole_of(segment)
    }

    /// The bar of the whole of `segment`; `None` where it has no bar yet.
    fn whole_of(&self, segment: &Segment) -> Option<Mark> {
        let whole = |bar: &Bar| bar.kind == WorkKind::Phase;
        let last = segment.bars.len().checked_sub(1)?;
        Some(Mark {
            take: self.take,
            what: Marked::Bar {
                segment: segment.number,
                bar: segment.bars.iter().rposition(whole).unwrap_or(last),
            },
        })
    }

    /// The segment `mark` is of on a chart `width` wide.
    pub(crate) fn segment_shown(&self, mark: Mark, width: f64) -> Option<Shown> {
        fit(self.segment_of(mark)?, width)
    }

    /// What a chart `width` wide shows while it follows the app: the last segment that did more
    /// than turn, or else the last one.
    ///
    /// The work of a frame takes a thousandth of the time between two of an app that waits for
    /// its person, so the end of the time line by its length would show a line a pixel wide; and
    /// a window turns many times with nothing to do, as a pointer moves over it.
    pub(crate) fn followed(&self, width: f64) -> Option<Shown> {
        fit(self.last_with_work()?, width)
    }

    /// The last segment with work of its own on a chart `width` wide that shows `shown`.
    pub(crate) fn last_shown(&self, shown: &Shown, width: f64) -> Option<&Arc<Segment>> {
        let (from, to) = (shown.from_us, shown.us_at(width));
        // One of these may be on the chart by its late steps alone, or not at all.
        let is_shown = |bar: &Bar| bar.began_us as f64 <= to && bar.ended_us() >= from;
        let segments = self.between(from, to).iter();
        segments
            .rev()
            .find(|segment| did_work(segment) && segment.bars.iter().any(is_shown))
    }

    /// The last segment that did more than turn, or else the last one.
    pub(crate) fn last_with_work(&self) -> Option<&Arc<Segment>> {
        let mut last = self.segments.iter().rev();
        let with_work = last.clone().find(|segment| did_work(segment));
        with_work.or_else(|| last.find(|segment| !segment.bars.is_empty()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use flui_driver::protocol::timeline::{
        FrameFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, WorkEntry,
    };
    use flui_driver::protocol::tree::WindowId;
    use flui_driver::time_line::Step;

    use super::*;

    /// A time line of three segments. The first: a frame from 1000 for 400 that holds a layout from
    /// 1100 for 200, which holds a build from 1150 for 50; its raster drew from 1500 for 100. The
    /// second: a frame from 9000 for 100 that did nothing. The third: a frame from 20 000 for 300
    /// that holds a paint from 20 100 for 50.
    fn sheet() -> Sheet {
        let window = WindowId::nth(1).expect("a window");
        let mut read = TimeLine::of(window);
        let mut first = WorkEntry::new(1, 1, true);
        first.push(1150, 50.0, WorkKind::Build, 1, 1);
        first.push(1100, 200.0, WorkKind::Layout, 0, 2);
        first.push(1000, 400.0, WorkKind::Phase, 0, 3);
        let mut second = WorkEntry::new(2, 2, true);
        second.push(9000, 100.0, WorkKind::Phase, 0, 3);
        let mut third = WorkEntry::new(3, 3, true);
        third.push(20_100, 50.0, WorkKind::Paint, 0, 2);
        third.push(20_000, 300.0, WorkKind::Phase, 0, 3);
        let mut work = Timeline::new(0);
        work.work = vec![first, second, third];
        assert!(read.take(TimelineJournal::Work, work));
        let mut submitted = FrameFact::new(1, FrameFactKind::Submitted, 7);
        submitted.segment = Some(1);
        let mut settled = FrameFact::new(2, FrameFactKind::Settled, 7);
        settled.frame = Some(30);
        let mut steps = FrameFact::new(3, FrameFactKind::Steps, 7);
        steps.spans = vec![TimedSpan::new("draw", 1500, 100)];
        let mut frames = Timeline::new(0);
        frames.frames = vec![submitted, settled, steps];
        assert!(read.take(TimelineJournal::Frames, frames));
        Sheet::of(take(), &read)
    }

    pub(crate) fn take() -> Take {
        Take {
            stage: Stage {
                run: None,
                window: WindowId::nth(1).expect("a window"),
            },
            nth: 1,
        }
    }

    /// A segment whose frame is redrawn at every tick from 2000 to 100 000, as its tracks move,
    /// while ten segments that only turn follow it from 10 000 on, a thousand apart.
    fn redrawn() -> Sheet {
        let mut read = TimeLine::of(take().stage.window);
        let mut first = WorkEntry::new(1, 1, true);
        first.push(1100, 200.0, WorkKind::Layout, 0, 2);
        first.push(1000, 400.0, WorkKind::Phase, 0, 3);
        let mut work = Timeline::new(0);
        work.work = vec![first];
        for number in 2..=11 {
            let mut turned = WorkEntry::new(number, number, true);
            turned.push(number * 1000 + 8000, 50.0, WorkKind::Phase, 0, 3);
            work.work.push(turned);
        }
        assert!(read.take(TimelineJournal::Work, work));
        let mut submitted = FrameFact::new(1, FrameFactKind::Submitted, 7);
        submitted.segment = Some(1);
        let mut frames = Timeline::new(0);
        frames.frames = vec![submitted];
        for tick in 0..50 {
            let mut steps = FrameFact::new(tick + 2, FrameFactKind::Steps, 7);
            let began = 2000 + tick * 2000;
            steps.spans = vec![
                TimedSpan::new("submit", began, 100),
                TimedSpan::new("present", began + 100, 100),
            ];
            frames.frames.push(steps);
        }
        assert!(read.take(TimelineJournal::Frames, frames));
        Sheet::of(take(), &read)
    }

    /// The steps of a frame that is redrawn at every tick are found long after the segments that
    /// followed its own ended, and the frame is shown by its work and its first set of steps.
    #[test]
    fn a_frame_redrawn_at_every_tick_keeps_its_late_steps_in_reach() {
        let sheet = redrawn();
        let numbers = |from, to| -> Vec<u64> {
            let between = sheet.between(from, to);
            between.iter().map(|segment| segment.number).collect()
        };
        assert_eq!(numbers(50_000.0, 50_500.0)[0], 1);
        assert_eq!(sheet.span_us(), Some((1000.0, 100_200.0)));

        let shown = Shown {
            from_us: 50_000.0,
            us_per_px: 1.0,
            top: 0.0,
        };
        let step = sheet
            .mark_at(&shown, 50.0, AXIS + ROW + 2.0)
            .expect("a step");
        // The twenty-fifth of fifty sets of two.
        assert_eq!(
            step.what,
            Marked::Step {
                segment: 1,
                lane: Lane::Raster,
                step: 48
            }
        );

        let whole = Mark {
            take: take(),
            what: Marked::Bar { segment: 1, bar: 1 },
        };
        let fitted = sheet.segment_shown(whole, 1000.0).expect("the segment");
        // From 1000 to the end of the first present at 2200, with a twentieth of room each side.
        assert!((fitted.us_per_px - 1.32).abs() < 1e-9, "{fitted:?}");
    }

    /// One pixel for ten microseconds from 1000 on.
    const SHOWN: Shown = Shown {
        from_us: 1000.0,
        us_per_px: 10.0,
        top: 0.0,
    };

    #[expect(
        clippy::unnecessary_wraps,
        reason = "compared with what a search answers"
    )]
    fn owner(segment: u64, index: usize) -> Option<Mark> {
        Some(Mark {
            take: take(),
            what: Marked::Bar {
                segment,
                bar: index,
            },
        })
    }

    /// A point is of the bar of its row and time: the frame's own row first, then a row for each
    /// depth.
    #[test]
    fn a_point_finds_the_bar_of_its_row_and_time() {
        let sheet = sheet();
        let y = |row: f64| sheet.owners_top() + row * ROW + 2.0;
        // 1160 µs is inside all three.
        assert_eq!(sheet.mark_at(&SHOWN, 16.0, y(0.0)), owner(1, 2));
        assert_eq!(sheet.mark_at(&SHOWN, 16.0, y(1.0)), owner(1, 1));
        assert_eq!(sheet.mark_at(&SHOWN, 16.0, y(2.0)), owner(1, 0));
        // 1350 µs is after the layout.
        assert_eq!(sheet.mark_at(&SHOWN, 35.0, y(1.0)), None);
        assert_eq!(sheet.mark_at(&SHOWN, 16.0, y(3.0)), None);
        assert_eq!(sheet.mark_at(&SHOWN, 16.0, 2.0), None, "the axis");
    }

    /// The raster's steps are in the row over the owners', whatever of those is scrolled away.
    #[test]
    fn a_point_in_a_lane_finds_the_engines_step() {
        let sheet = sheet();
        let moved = Shown { top: 40.0, ..SHOWN };
        let found = sheet.mark_at(&moved, 55.0, AXIS + ROW + 2.0);
        assert_eq!(
            found,
            Some(Mark {
                take: take(),
                what: Marked::Step {
                    segment: 1,
                    lane: Lane::Raster,
                    step: 0
                }
            })
        );
        let told = found.and_then(|mark| sheet.told_of(mark)).expect("a step");
        assert_eq!(told.what, "raster draw");
        assert_eq!(told.of, "segment 1, frame 30");
        assert_eq!(
            sheet.mark_at(&moved, 55.0, AXIS + 2.0 * ROW + 2.0),
            None,
            "the GPU's"
        );
    }

    /// A frame whose tracks redraw has steps long after its work: a chart of those alone shows no
    /// work, neither that frame's nor what the frames since did.
    #[test]
    fn the_last_segment_on_a_chart_is_one_whose_work_is_there() {
        let mut sheet = sheet();
        let mut redrawn = Segment::clone(&sheet.segments[0]);
        redrawn.steps.push(Step {
            lane: Lane::Raster,
            set: 1,
            name: "draw".into(),
            began_us: 40_000,
            spent_us: 100,
        });
        let mut segments = sheet.segments.to_vec();
        segments[0] = Arc::new(redrawn);
        sheet.reach = reach_of(&segments);
        sheet.segments = segments.into();
        let number = |from_us| {
            let shown = Shown { from_us, ..SHOWN };
            let last = sheet.last_shown(&shown, 100.0);
            last.map(|segment| segment.number)
        };
        assert_eq!(number(1000.0), Some(1));
        assert_eq!(number(20_000.0), Some(3));
        assert_eq!(number(39_900.0), None, "the redraw");
        assert_eq!(number(9000.0), None, "a turn that did nothing");
    }

    /// A bar narrower than a pixel is still found at the pixel it is drawn in.
    #[test]
    fn a_bar_narrower_than_a_pixel_is_found_at_its_pixel() {
        let sheet = sheet();
        let wide = Shown {
            from_us: 0.0,
            us_per_px: 1000.0,
            top: 0.0,
        };
        // The second segment's 100 µs at 9000 µs: a tenth of the ninth pixel.
        assert_eq!(
            sheet.mark_at(&wide, 9.5, sheet.owners_top() + 2.0),
            owner(2, 0)
        );
        assert_eq!(sheet.mark_at(&wide, 12.0, sheet.owners_top() + 2.0), None);
    }

    /// A zoom keeps the time under the pointer where it is.
    #[test]
    fn a_zoom_keeps_the_time_under_the_pointer() {
        let zoomed = SHOWN.zoomed(100.0, 0.5);
        assert_eq!(zoomed.us_per_px, 5.0);
        assert_eq!(zoomed.us_at(100.0), SHOWN.us_at(100.0));
        let finest = SHOWN.zoomed(100.0, 0.0);
        assert!(
            finest.us_per_px > 0.0,
            "a pixel always stands for some time"
        );
    }

    /// A chart shows no more than the whole recording and a little beside it, wherever the pointer
    /// was, and is not moved off it.
    ///
    /// Red-check:
    /// ```diff
    /// src/work.rs
    /// -        let us_per_px = self.us_per_px.min(most);
    /// +        let us_per_px = self.us_per_px;
    /// ```
    #[test]
    fn a_chart_is_held_to_the_recording() {
        let span = (1000.0, 11_000.0);
        let shown = |shown: Shown| (shown.us_at(0.0).round(), shown.us_at(100.0).round());
        let far = SHOWN.zoomed(100.0, 1e6).held_to(span, 100.0);
        assert_eq!(shown(far), (450.0, 11_450.0), "ten and a tenth more");
        // A thousand microseconds at a time, with fifty of room.
        let before = SHOWN.moved(1e9, 0.0, 1).held_to(span, 100.0);
        assert_eq!(shown(before), (950.0, 1950.0));
        let after = SHOWN.moved(-1e9, 0.0, 1).held_to(span, 100.0);
        assert_eq!(shown(after), (10_050.0, 11_050.0));
        let within = SHOWN.moved(-300.0, 0.0, 1);
        assert_eq!(within.held_to(span, 100.0), within);
    }

    /// A drag moves the time with the pointer, and the rows no further than their last.
    #[test]
    fn a_drag_moves_the_time_and_keeps_a_row_in_sight() {
        let depth = sheet().depth();
        assert_eq!(depth, 3);
        let moved = SHOWN.moved(20.0, -500.0, depth);
        assert_eq!(moved.from_us, 800.0);
        assert_eq!(moved.top, 2.0 * ROW);
        assert_eq!(moved.moved(0.0, 900.0, depth).top, 0.0);
    }

    /// Going from segment to segment chooses each one's own bar, and stops at the ends.
    #[test]
    fn stepping_goes_from_one_segments_own_bar_to_the_next() {
        let sheet = sheet();
        let last = sheet.frame_beside(None, true);
        assert_eq!(
            last,
            owner(3, 1),
            "the second did nothing and is passed over"
        );
        let first = sheet.frame_beside(last, false);
        assert_eq!(first, owner(1, 2));
        assert_eq!(sheet.frame_beside(first, false), None);
        assert_eq!(sheet.frame_beside(first, true), last);
        let shown = sheet
            .segment_shown(first.expect("one"), 660.0)
            .expect("its work");
        // 600 µs with the raster's step, and a twentieth more at each side, on 660 pixels.
        assert_eq!((shown.from_us, shown.us_per_px), (970.0, 1.0));
        // Following shows the last one that did more than turn.
        let followed = sheet.followed(330.0).expect("a segment");
        assert_eq!((followed.from_us, followed.us_per_px), (19_985.0, 1.0));
    }

    /// Only the segments with something in the range are drawn.
    #[test]
    fn only_the_segments_of_a_range_are_between_its_ends() {
        let sheet = sheet();
        let numbers = |from, to| -> Vec<u64> {
            let between = sheet.between(from, to);
            between.iter().map(|segment| segment.number).collect()
        };
        assert_eq!(numbers(0.0, 500.0), [] as [u64; 0]);
        assert_eq!(numbers(1200.0, 1300.0), [1]);
        assert_eq!(numbers(1550.0, 1560.0), [1], "the raster's step");
        assert_eq!(numbers(8000.0, 9050.0), [2]);
        assert_eq!(numbers(0.0, 15_000.0), [1, 2]);
        assert_eq!(numbers(0.0, 30_000.0), [1, 2, 3]);
    }

    /// The ticks are round, never closer than 90 pixels, and two of them never read alike.
    #[test]
    fn the_ruler_has_round_ticks_with_room_between() {
        assert_eq!(tick_us(1.0), 100.0);
        assert_eq!(tick_us(10.0), 1000.0);
        assert_eq!(tick_us(15.0), 2000.0);
        assert_eq!(tick_us(50.0), 5000.0);
        assert_eq!(told_tick(12_300.0, 100.0), "12.3 ms");
        assert_eq!(told_tick(12_000.0, 1000.0), "12 ms");
        assert_eq!(told_tick(0.2, 0.1), "0.0002 ms");
    }

    /// A bar is named by its types without their modules.
    #[test]
    fn a_name_is_shortened_to_its_types() {
        let long = "flui_widgets::flex::Row<alloc::vec::Vec<flui_view::BoxedView>>";
        assert_eq!(short(long), "Row<Vec<BoxedView>>");
        assert_eq!(short("RenderFlex"), "RenderFlex");
        assert_eq!(short("(a::B, &c::D)"), "(B, &D)");
        assert_eq!(short("frame"), "frame");
    }

    /// A time reads in the unit that keeps three digits of it.
    #[test]
    fn a_time_is_told_in_the_unit_of_its_size() {
        assert_eq!(told_time(12.34), "12.3 µs");
        assert_eq!(told_time(1490.0), "1.49 ms");
        assert_eq!(told_time(2_500_000.0), "2.50 s");
    }
}
