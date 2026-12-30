//! The widths a paragraph can be broken at with every line ending where it
//! ends now.
//!
//! A resize gives a paragraph a new width each frame, and most of those widths
//! end every line where the last one did. Finding that out from Parley costs
//! more than walking the lines: each `Layout::break_lines` starts a `Reshaper`
//! of its own, which reads the face and builds its shape plan again at the
//! first line edge the font kerns across (nearly every wrapped line in a face
//! that kerns spaces, as Roboto does), and no public call takes one to reuse.
//! So the breaking that moves the lines also finds how far the width can go on
//! before they move again, and a width in that range breaks nothing.
//!
//! One range describes it because the breaker is greedy. A line ends at the
//! last opportunity before the first cluster past the width, so its end only
//! moves forward as the width grows, and two widths that end it at one place
//! end it there at every width between them. Both bounds [`break_lines`] finds are
//! widths the breaker was run at, so they hold whatever reshaping does to a line's
//! edges; only lines that all fit have none above.
//!
//! Parley says how long a line is and not where in the text it ends, and the
//! one tells the other only while every cluster moves the pen on and the line
//! fits. A letter spaced back over the ones before it can bring two ends to one
//! length, and a letter wider than the box leaves no room for what has no width.
//! Nothing is looked for in text that holds either: while a line of it wraps it
//! is broken at every width, and once all its lines fit a wider box keeps them.
//!
//! The search pays for itself only in a drag, so it looks the way the width
//! moved and stops at the first line that moves before the width a drag at that
//! speed comes to next.
//!
//! The search is for text whose lines sums do not tell: the lines of any other are
//! added up from its shaping ([`line_ends`](super::line_ends)), which gives the whole
//! range without a trial. The range is of where the lines end: text its alignment
//! places by the box has its lines placed again in each box. A paragraph an ellipsis may
//! cut has its range from the cut ([`cut`](super::cut)), which a width moves as well.

use parley::layout::{BreakLines, BreakReason, BreakerState, LineBreakData, YieldData};
use parley::{Layout, Line};

use super::indent::box_for;
use super::shape::Unpainted;

/// How far past the width it broke at [`break_lines`] looks, in ems: a word or
/// so, which a drag crosses in several frames.
const REACH_EMS: f32 = 4.0;

/// The same where a word is cut to fit: about a character, where the next one
/// fits.
const CHARACTER_EMS: f32 = 0.5;

/// How near a bound comes to the width where a line moves, in ems: a quarter
/// of a pixel at 16 px.
const TOLERANCE_EMS: f32 = 1.0 / 64.0;

/// The widths tried at most for the bound of one line.
const MAX_PROBES: u8 = 8;

/// The width a paragraph is laid out at, and the closed range of widths around
/// it that break the same lines, all in logical pixels.
#[derive(Clone, Copy, Debug)]
pub(super) struct StableWidths {
    current: f32,
    min: f32,
    max: f32,
}

impl StableWidths {
    /// What `layout` shows of a breaking at `width` with nothing tried. Lines
    /// that end the text or at a hard break, leave no spaces hanging and are no
    /// wider than the box all fit, and no wider box moves them; one wider than it,
    /// a letter in a narrow box, may still move. How narrow a box they fit takes a
    /// breaking to find: letters set closer than they are wide reach past the
    /// end of the line they add up to.
    pub(super) fn of(layout: &Layout<Unpainted>, width: f32) -> Self {
        let max = if all_fit(layout, width) {
            f32::INFINITY
        } else {
            width
        };
        Self::around(width, width, max)
    }

    /// The widths that keep the lines of `layout` where each ends the text or at a hard break
    /// and fits a box `width` wide, no cluster of it moving the pen back: Parley's breaker
    /// compares the same sum with the width that a line's advance is.
    pub(super) fn of_lines_that_fit(layout: &Layout<Unpainted>, width: f32) -> Option<Self> {
        let widest = |layout: &Layout<Unpainted>| {
            let boxes = layout.lines().map(|line| {
                let metrics = line.metrics();
                box_for(metrics.advance, metrics.indent)
            });
            boxes.fold(0.0, f32::max)
        };
        all_fit(layout, width).then(|| Self::around(width, widest(layout), f32::INFINITY))
    }

    /// `width` alone.
    pub(super) fn only(width: f32) -> Self {
        Self::around(width, width, width)
    }

    /// The widths from `min` to `max`, and `width`, which lies between them but for
    /// a rounding of either.
    pub(super) fn around(width: f32, min: f32, max: f32) -> Self {
        Self {
            current: width,
            min: min.min(width),
            max: max.max(width),
        }
    }

    /// The same widths, and the ones down to `min`.
    pub(super) fn down_to(self, min: f32) -> Self {
        Self {
            min: min.min(self.min),
            ..self
        }
    }

    /// Whether breaking at `width` is known to end every line where it ends now.
    pub(super) fn holds(&self, width: f32) -> bool {
        self.min <= width && width <= self.max
    }

    /// Moves to `width` when breaking there ends every line where it ends now;
    /// `false`, with nothing changed, when it may not.
    pub(super) fn move_to(&mut self, width: f32) -> bool {
        let holds = self.holds(width);
        if holds {
            self.current = width;
        }
        holds
    }
}

/// Whether every line of `layout` ends the text or at a hard break, and is no wider than a box
/// `width` wide with the spaces that end it.
pub(super) fn all_fit(layout: &Layout<Unpainted>, width: f32) -> bool {
    layout.lines().all(|line| {
        let metrics = line.metrics();
        !is_wrapped(line.break_reason())
            && metrics.hanging_advance <= 0.0
            && metrics.advance <= width - metrics.indent
    })
}

/// Breaks `layout`, laid out at `before`, into lines at `width`, as
/// `Layout::break_all_lines` does, and finds how far the width can go on the
/// same way with the lines as they are. `em` is the paragraph's font size, the
/// scale it looks at, and `steps_back` whether a cluster of it moves the pen back
/// ([`steps_back`]).
///
/// The width Parley keeps of the layout and of each line is then the last one
/// tried. Its alignment alone reads them, and `break_above`, which places lines by
/// their box, breaks them again at the width it aligns them in.
pub(super) fn break_lines(
    layout: &mut Layout<Unpainted>,
    before: StableWidths,
    width: f32,
    em: f32,
    steps_back: bool,
) -> StableWidths {
    let step = width - before.current;
    let search = Search {
        width,
        next: width + step,
        tolerance: em * TOLERANCE_EMS,
    };
    let grows = step > 0.0;
    let cuts_a_word = layout
        .lines()
        .any(|line| line.break_reason() == BreakReason::Emergency);
    let reach = em
        * if cuts_a_word {
            CHARACTER_EMS
        } else {
            REACH_EMS
        };
    // The farthest width known to break every line so far as `width` does, or
    // `None` once one is known to move before the drag's next width.
    let mut bound =
        (step.abs() <= reach && !steps_back).then_some(if grows { width + reach } else { 0.0 });
    let mut breaker = LineBreaker {
        lines: layout.break_lines(),
        line_start: BreakerState::default(),
    };
    loop {
        if bound.is_some() {
            breaker.save_line_start();
        }
        let Some(line) = breaker.break_at(width) else {
            break;
        };
        if let Some(far) = bound {
            bound = match grows {
                _ if line.visible() > width => None,
                // Spaces that end a text hang by what the width leaves of them.
                true if !is_wrapped(line.reason) => (line.hanging <= 0.0).then_some(far),
                true => breaker.widest_same(line, &search, far),
                false => breaker.narrowest_same(line, &search, far),
            };
        }
    }
    // Parley places the lines when the breaker goes.
    drop(breaker);
    let mut stable = StableWidths::of(layout, width);
    match bound {
        Some(far) if grows => stable.max = stable.max.max(far),
        Some(far) => stable.min = stable.min.min(far),
        None => {}
    }
    stable
}

/// Whether a cluster of `layout` moves the pen back: one spaced closer than it
/// is wide.
pub(super) fn steps_back(layout: &Layout<Unpainted>) -> bool {
    layout
        .lines()
        .flat_map(|line| line.runs())
        .flat_map(|run| run.clusters())
        .any(|cluster| cluster.advance() < 0.0)
}

/// By how much the clusters of one of `lines` move the pen back at most, all of them together.
pub(super) fn steps_back_by<'l>(lines: impl Iterator<Item = Line<'l, Unpainted>>) -> f32 {
    let of_line = |line: Line<'l, Unpainted>| {
        let clusters = line.runs().flat_map(|run| run.clusters());
        clusters
            .map(|cluster| (-cluster.advance()).max(0.0))
            .sum::<f32>()
    };
    lines.map(of_line).fold(0.0, f32::max)
}

pub(super) fn is_wrapped(reason: BreakReason) -> bool {
    matches!(reason, BreakReason::Regular | BreakReason::Emergency)
}

/// What a line's bound is looked for with.
struct Search {
    /// The width the lines are broken at.
    width: f32,
    /// The width that comes next if it goes on as it moved last: a bound short
    /// of it saves nothing.
    next: f32,
    tolerance: f32,
}

/// Where a line ends. A line's start and the advance to its end name the end
/// where it fits and no cluster [steps back](steps_back): two opportunities at one
/// advance then fit at the same widths, and the breaker takes the later one at each.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LineEnd {
    reason: BreakReason,
    advance: f32,
    hanging: f32,
    indent: f32,
}

impl LineEnd {
    fn of(line: &LineBreakData) -> Self {
        Self {
            reason: line.reason,
            advance: line.metrics.advance,
            hanging: line.metrics.hanging_advance,
            indent: line.metrics.indent,
        }
    }

    /// The width of box the line needs, but for a rounding: its trailing whitespace hangs past it.
    fn visible(self) -> f32 {
        self.advance - self.hanging + self.indent
    }
}

/// Parley's breaker with the start of a line saved, to break that line again at
/// another width.
struct LineBreaker<'a> {
    lines: BreakLines<'a, Unpainted>,
    line_start: BreakerState,
}

impl LineBreaker<'_> {
    /// Saves where the next line starts, for [`break_again`](Self::break_again).
    fn save_line_start(&mut self) {
        self.line_start.clone_from(self.lines.state());
    }

    /// Breaks the last line again from its saved start, at `other`, which leaves the
    /// line `other` breaks in its place.
    fn break_again(&mut self, other: f32) -> Option<LineEnd> {
        // The state the breaker gives up holds the saved one, so breaking a
        // line again allocates nothing.
        let mut state = std::mem::take(self.lines.state_mut());
        state.clone_from(&self.line_start);
        self.lines.revert_to(state);
        self.break_at(other)
    }

    /// The widest width up to `limit` found to end the last line at `line`;
    /// `None` when the line moves before the next width.
    fn widest_same(&mut self, line: LineEnd, search: &Search, limit: f32) -> Option<f32> {
        let mut wide = limit;
        for _ in 0..MAX_PROBES {
            let wider = self.break_again(wide)?;
            if wider == line {
                return Some(wide);
            }
            // Just too narrow for the line that width broke.
            wide = wide.min(wider.visible()) - search.tolerance;
            if wide < search.next {
                break;
            }
        }
        self.break_again(search.width);
        None
    }

    /// The narrowest width down to `limit` found to end the last line at
    /// `line`; `None` when the line moves before the next width.
    fn narrowest_same(&mut self, line: LineEnd, search: &Search, limit: f32) -> Option<f32> {
        let narrow = limit.max(line.visible() + search.tolerance);
        if narrow > search.next {
            return None;
        }
        if self.break_again(narrow) == Some(line) {
            return Some(narrow);
        }
        self.break_again(search.width);
        None
    }

    /// Breaks the next line in a box `width` wide; `None` after the last one.
    fn break_at(&mut self, width: f32) -> Option<LineEnd> {
        let state = self.lines.state_mut();
        state.set_layout_max_advance(width);
        state.set_line_max_advance(width);
        loop {
            match self.lines.break_next()? {
                YieldData::LineBreak(line) => return Some(LineEnd::of(&line)),
                // No line is given a height, and no paragraph holds a floated
                // box; Parley's own `break_remaining` passes both by.
                YieldData::MaxHeightExceeded(_) | YieldData::FloatedBox(_) => {}
            }
        }
    }
}
