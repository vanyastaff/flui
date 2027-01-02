//! What the changes of a lazy sliver's rows owe its viewport.
//!
//! [`AnswerSettlement`] is the one owner of the state a change leaves between layouts: whether
//! answers are stale, whether a layout has shown the rows at all, and the point of the rows the
//! viewport showed when a change began. Every transition is a method of it, so the order of a
//! refusal, a panic, a scroll, an edit and a viewport pass that reads a stand-in is decided here
//! once, for a varied-extent list and a tree sliver alike.
//!
//! A scroll offset is a place in the rows as the last layout laid them out. A layout therefore
//! finds the row at its offset before it changes anything ([`begin`](AnswerSettlement::begin)),
//! applies what changed since (answers asked again, rows inserted or removed, a block revealed
//! further), and returns how far that row moved as its scroll offset correction. The move does
//! not depend on where the viewport stands, so a layout whose offset also moved (a drag, a
//! fling, a sliver above that changed its extent) returns it like any other.
//!
//! # The rules
//!
//! - **Nothing shown, nothing owed.** Until a layout has walked the band and returned, the
//!   offsets the index holds have put nothing on screen, so the answers a layout stores move
//!   nothing the viewport shows and the settlement owes no correction. Rows asked before the
//!   walk and mounted at an offset land exactly there, after a first layout that failed
//!   part-way too. A list's first walk still returns what its own answers moved the first item
//!   it shows.
//! - **A change is measured from the row the layout's offset names.** The point is taken on the
//!   rows as they were last laid out: the leading edge of the first row visible at the offset,
//!   the rows' end when the viewport is scrolled past them, or nothing at their start. An edit
//!   moves the recorded row with its index. The correction is how far the rows as laid out now
//!   moved that point.
//! - **A removed row leaves its place to the viewport's leading edge.** When an edit removes
//!   the recorded row, or the rows shrink below it, nothing of it is left to stand a distance
//!   into: the viewport's leading edge lands on the leading edge of the row now at the edit, or
//!   on the rows' end when no row follows.
//! - **A returned correction is applied.** A correction is returned once, alone when it is owed
//!   before the walk (the viewport lays the rows out again at the corrected offset) and on the
//!   walk's geometry otherwise, and the point is dropped with it. The viewport applies every
//!   correction it is handed and keeps it whatever becomes of its pass
//!   (`ViewportCore::keep_corrections`, ADR-0054), so nothing is owed after a return.
//! - **A layout that does not return keeps its point.** A refused answer, a failure after the
//!   walk and a panic leave the point where [`begin`](AnswerSettlement::begin) put it, before
//!   the first change. The next layout whose offset names the same row (the same offset, or
//!   another at which that row was the first visible as it lay, which a reveal moves away from
//!   where the row starts) takes no new point: it measures everything that moved the kept one
//!   and returns the whole correction.
//! - **An offset that names another row after a failure starts over.** The failed layout
//!   changed the rows and laid nothing out, so where that other row lay is not known. The
//!   layout takes its point once it has applied what changed since, and measures its own walk.
//! - **The estimate of answered rows is the mean of their answers.** A pass that leaves every
//!   row answered sets the estimate, which then moves no offset, to the mean of every answer, for
//!   the rows a larger count adds.

use super::item_extent::{EAGER_EXTENT_LIMIT, ExtentAnswers, ItemExtentDimensions};
use super::pinned::PinnedAnswers;
use super::virtualized_band::{AuthoredExtents, estimate_at_the_mean_of_every_answer, point};

use flui_rendering::virtualization::Virtualizer;

/// Where a sliver's rows lie as it lays them out: at the offset index's offsets for a list,
/// moved by the blocks that reveal or hide them for a tree.
pub(super) trait LaidRows {
    /// How many rows there are.
    fn len(&self) -> usize;

    /// Where row `row` starts, in logical pixels from the sliver's start.
    fn start(&self, row: usize) -> f64;

    /// Where the rows end.
    fn total(&self) -> f64;

    /// The first row whose visible part ends past `position`, a place inside `0..total`.
    fn row_at(&self, position: f64) -> usize;

    /// The offsets at which `row` is the first row visible, `from..to`: from where the visible
    /// part of the row before it ends to where its own does.
    fn shown_first(&self, row: usize) -> (f64, f64);
}

/// A list's rows lie where its offset index puts them.
impl LaidRows for Virtualizer {
    fn len(&self) -> usize {
        Virtualizer::len(self)
    }

    fn start(&self, row: usize) -> f64 {
        self.offset_of(row)
    }

    fn total(&self) -> f64 {
        self.total_extent().value()
    }

    fn row_at(&self, position: f64) -> usize {
        self.query(&point(position)).first
    }

    fn shown_first(&self, row: usize) -> (f64, f64) {
        let to = if row + 1 < Virtualizer::len(self) {
            self.offset_of(row + 1)
        } else {
            self.total_extent().value()
        };
        (self.offset_of(row), to)
    }
}

/// The point of the rows the viewport showed when a change began.
#[derive(Clone, Copy, Debug, PartialEq)]
enum VisiblePoint {
    /// The viewport's leading edge at or above the rows' start: no change moves it.
    Start,
    /// The leading edge of `row`, the first row visible, which lay at `at`. The offsets in
    /// `from..to` showed it first ([`LaidRows::shown_first`]).
    Row {
        row: usize,
        at: f64,
        from: f64,
        to: f64,
    },
    /// The first row visible, which the offsets in `from..to` showed first, left with an edit,
    /// and `row` is the row now in its place: the viewport's leading edge lands on that row's
    /// leading edge, or on the rows' end when the edit took every row from there on.
    Replaced { row: usize, from: f64, to: f64 },
    /// The viewport scrolled past the rows' end, which lay at `total`: every change moves it.
    PastEnd { total: f64 },
}

impl VisiblePoint {
    /// The point `rows` show at scroll offset `offset`.
    fn at(rows: &impl LaidRows, offset: f64) -> Self {
        // An offset that is not a number names no row either.
        if offset.is_nan() || offset <= 0.0 {
            return Self::Start;
        }
        let total = rows.total();
        if offset >= total {
            return Self::PastEnd { total };
        }
        let row = rows.row_at(offset).min(rows.len().saturating_sub(1));
        let (from, to) = rows.shown_first(row);
        Self::Row {
            row,
            at: rows.start(row),
            from,
            to,
        }
    }

    /// How far `rows`, as laid out now, moved this point for a layout at scroll offset
    /// `offset`.
    fn shift(self, rows: &impl LaidRows, offset: f64) -> f64 {
        match self {
            Self::Start => 0.0,
            Self::Row { row, at, .. } if row < rows.len() => rows.start(row) - at,
            Self::Replaced { row, .. } if row < rows.len() => rows.start(row) - offset,
            // No row is left where the point was: the viewport's leading edge lands on the
            // rows' end, however far into the row it stood.
            Self::Row { .. } | Self::Replaced { .. } => rows.total() - offset,
            Self::PastEnd { total } => rows.total() - total,
        }
    }

    /// The same point after `removed` rows left at row `at` and `inserted` took their place. A
    /// `removed` past the rows removes every row from `at` on, and no sum of the edit's numbers
    /// is taken, so none overflows.
    fn edited(self, at: usize, removed: usize, inserted: usize) -> Self {
        let Some(row) = self.row().filter(|&row| row >= at) else {
            return self;
        };
        if row - at >= removed {
            return self.on((row - removed).saturating_add(inserted));
        }
        match self {
            Self::Row { from, to, .. } | Self::Replaced { from, to, .. } => {
                Self::Replaced { row: at, from, to }
            }
            unmoved @ (Self::Start | Self::PastEnd { .. }) => unmoved,
        }
    }

    /// The row this point is measured on, when it is one.
    fn row(self) -> Option<usize> {
        match self {
            Self::Row { row, .. } | Self::Replaced { row, .. } => Some(row),
            Self::Start | Self::PastEnd { .. } => None,
        }
    }

    /// The same point measured on `row`, the index its row has now.
    fn on(self, row: usize) -> Self {
        match self {
            Self::Row { at, from, to, .. } => Self::Row { row, at, from, to },
            Self::Replaced { from, to, .. } => Self::Replaced { row, from, to },
            unmoved @ (Self::Start | Self::PastEnd { .. }) => unmoved,
        }
    }

    /// Whether a layout at `offset` showed this point's row first as the rows lay: at or above
    /// the rows' start, at an offset that showed the row first, or past the rows' end.
    fn spans(self, offset: f64) -> bool {
        match self {
            Self::Start => offset.is_nan() || offset <= 0.0,
            Self::Row { from, to, .. } | Self::Replaced { from, to, .. } => {
                from <= offset && offset < to
            }
            Self::PastEnd { total } => offset >= total,
        }
    }
}

/// Where a sliver's rows stand against what its viewport shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// No layout has shown the rows.
    Unshown,
    /// A layout showed the rows, and every change since is settled.
    Settled,
    /// A layout took `visible_point` before it changed anything, and none has returned since; the
    /// latest of them ran at `offset`.
    Changing {
        visible_point: VisiblePoint,
        offset: f64,
    },
    /// A layout failed, and the next one ran at an offset that names another row than the one
    /// kept: the point is taken once that layout has applied what changed.
    Unmeasured,
}

/// What one layout does before it walks the band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BandSettlement {
    /// Return this correction alone, positioning nothing.
    Alone(f64),
    /// Walk the band.
    Walk,
}

/// What the changes of a lazy sliver's rows owe its viewport (see the module documentation).
#[derive(Debug)]
pub(super) struct AnswerSettlement {
    phase: Phase,
    /// The stored answers belong to a delegate or dimensions since replaced: the next layout
    /// forgets them.
    stale: bool,
    /// The answers for pinned rows outside the band that the index holds none for.
    pinned: PinnedAnswers,
}

impl AnswerSettlement {
    /// Rows no layout has shown, holding no stale answer.
    pub(super) fn new() -> Self {
        Self {
            phase: Phase::Unshown,
            stale: false,
            pinned: PinnedAnswers::default(),
        }
    }

    /// Asks `delegate` once for each pinned row in `outside_band` that neither the index nor
    /// this settlement holds an answer for, and forgets the answers of rows no longer listed.
    ///
    /// # Errors
    ///
    /// An answer that is not finite or is negative; the answers asked before it are kept.
    pub(super) fn ask_pinned(
        &mut self,
        virtualizer: &Virtualizer,
        delegate: &dyn ExtentAnswers,
        dimensions: &ItemExtentDimensions,
        outside_band: impl Iterator<Item = usize>,
    ) -> flui_rendering::RenderResult<()> {
        self.pinned
            .ask(virtualizer, delegate, dimensions, outside_band)
    }

    /// The answers [`ask_pinned`](Self::ask_pinned) holds, by index, for a layout to store
    /// rather than ask again.
    pub(super) fn held(&self) -> &[(usize, f64)] {
        self.pinned.held()
    }

    /// The extent a pinned row outside the band is laid out at: its stored answer, the answer
    /// [`ask_pinned`](Self::ask_pinned) holds for it, or its estimate past the count.
    pub(super) fn pinned_extent(&self, virtualizer: &Virtualizer, index: usize) -> f64 {
        self.pinned.extent(virtualizer, index)
    }

    /// Forgets the answers held for pinned rows: they are held by index, and the rows under
    /// those indices changed.
    pub(super) fn forget_pinned(&mut self) {
        self.pinned.clear();
    }

    /// Marks the stored answers stale: the next layout forgets them and asks again.
    pub(super) fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Takes the point `rows` show at scroll offset `offset`, before this layout changes
    /// anything: `rows` are the rows as the last layout laid them out. Rows no layout has shown
    /// have no point. A point an earlier layout took and did not return from is kept while
    /// `offset` shows its row first, and is given up otherwise, for [`settle`](Self::settle) to
    /// take another on the rows this layout readies.
    pub(super) fn begin(&mut self, rows: &impl LaidRows, offset: f64) {
        self.phase = match self.phase {
            Phase::Settled => Phase::Changing {
                visible_point: VisiblePoint::at(rows, offset),
                offset,
            },
            Phase::Changing {
                visible_point,
                offset: taken_at,
            } => {
                if offset == taken_at || visible_point.spans(offset) {
                    Phase::Changing {
                        visible_point,
                        offset,
                    }
                } else {
                    Phase::Unmeasured
                }
            }
            kept @ (Phase::Unshown | Phase::Unmeasured) => kept,
        };
    }

    /// Moves the recorded row with an edit of the rows: `removed` rows left at row `at`, and
    /// `inserted` took their place.
    pub(super) fn edit(&mut self, at: usize, removed: usize, inserted: usize) {
        if let Phase::Changing {
            visible_point,
            offset,
        } = self.phase
        {
            self.phase = Phase::Changing {
                visible_point: visible_point.edited(at, removed, inserted),
                offset,
            };
        }
    }

    /// The row the point is measured on, when it is one: an index into the rows as the edits
    /// so far left them, their length when the edits took every row from the point on.
    pub(super) fn shown_row(&self) -> Option<usize> {
        match self.phase {
            Phase::Changing { visible_point, .. } => visible_point.row(),
            _ => None,
        }
    }

    /// Moves the recorded row to `row` of rows that replaced the ones it was taken on, or
    /// forgets it when the new rows hold it nowhere (`None`): nothing of the old rows is then
    /// kept in place, and the layout shows what its offset holds.
    pub(super) fn follow(&mut self, row: Option<usize>) {
        if let Phase::Changing {
            visible_point,
            offset,
        } = self.phase
            && visible_point.row().is_some()
        {
            self.phase = match row {
                Some(row) => Phase::Changing {
                    visible_point: visible_point.on(row),
                    offset,
                },
                None => Phase::Settled,
            };
        }
    }

    /// Readies the answers `virtualizer` holds for its count: forgets stale ones, and asks every
    /// item an eager count holds no answer for.
    ///
    /// # Errors
    ///
    /// An answer that is not finite or is negative, as `asked_extent` refuses it. The answers
    /// asked before it stay stored, and the point stays for the next layout.
    pub(super) fn ask(
        &mut self,
        virtualizer: &mut Virtualizer,
        delegate: &dyn ExtentAnswers,
        dimensions: ItemExtentDimensions,
    ) -> flui_rendering::RenderResult<()> {
        if std::mem::take(&mut self.stale) {
            virtualizer.invalidate_from(0);
            self.pinned.clear();
        }
        let count = virtualizer.len();
        if count <= EAGER_EXTENT_LIMIT && virtualizer.measured_count() < count {
            let authored = AuthoredExtents::new(delegate, dimensions, self.pinned.held());
            for index in 0..count {
                authored.answer(virtualizer, index)?;
            }
            estimate_at_the_mean_of_every_answer(virtualizer);
        }
        Ok(())
    }

    /// What a layout at `offset` over `rows`, as it readied them, does before it walks: return
    /// alone what the changes since [`begin`](Self::begin) moved the point, or walk when they
    /// moved nothing. A layout that follows a failed one at an offset the kept point does not
    /// span takes its point here, on `rows`, and walks.
    pub(super) fn settle(&mut self, rows: &impl LaidRows, offset: f64) -> BandSettlement {
        if self.phase == Phase::Unmeasured {
            self.phase = Phase::Changing {
                visible_point: VisiblePoint::at(rows, offset),
                offset,
            };
            return BandSettlement::Walk;
        }
        let moved = self.moved(rows);
        if moved == 0.0 {
            return BandSettlement::Walk;
        }
        self.phase = Phase::Settled;
        BandSettlement::Alone(moved)
    }

    /// How far `rows`, as laid out now, moved the point since it was taken; zero without a
    /// point, and for a move that is not finite, which no offset can be corrected by.
    pub(super) fn moved(&self, rows: &impl LaidRows) -> f64 {
        let Phase::Changing {
            visible_point,
            offset,
        } = self.phase
        else {
            return 0.0;
        };
        let moved = visible_point.shift(rows, offset);
        if moved.is_finite() { moved } else { 0.0 }
    }

    /// Whether a layout has walked the band and returned, so the offsets the index holds have
    /// put rows on screen.
    pub(super) fn has_shown(&self) -> bool {
        self.phase != Phase::Unshown
    }

    /// Records that a layout walked the band and is returning what its walk moved: the rows are
    /// shown from now on, and the point is dropped.
    pub(super) fn close(&mut self) {
        self.phase = Phase::Settled;
    }
}
