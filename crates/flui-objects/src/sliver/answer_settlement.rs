//! What a varied-extent list's answers owe its viewport.
//!
//! [`AnswerSettlement`] is the one owner of the state a change of answers leaves between
//! layouts: whether answers are stale, whether a layout has shown the list at all, where the
//! viewport stood when a change of answers began, and a correction returned for one that the
//! viewport has not been seen to apply. Every transition is a method of it, so the order of a
//! refusal, a panic, a jump, a count change and a stopped viewport pass is decided here once.
//!
//! # The rules
//!
//! - **Nothing shown, nothing owed.** Until a layout has walked the band and returned, the
//!   offsets the index holds have put nothing on screen, so the answers a layout stores move
//!   nothing the viewport shows and owe no correction. A list mounted at an offset lands
//!   exactly there, after a first layout that failed part-way too.
//! - **A change is measured from where it began.** A change of answers (stale answers forgotten
//!   and asked again, or the items an eager count holds no answer for asked) records, before
//!   the first answer moves, the point of the list the viewport showed at that layout's scroll
//!   offset: the leading edge of the first visible item, the list's end when the viewport is
//!   scrolled past it, or nothing at the list's start. The change ends once every item the
//!   eager limit covers is answered; its correction is how far the answers moved that point. A
//!   change that fails part-way keeps what it recorded, and the next layout at the same scroll
//!   offset finishes it and returns the whole correction. A layout at another offset was moved
//!   there by a scroll, which shows what its new offset holds and owes nothing.
//! - **A correction is owed until it is applied.** The correction a finished change owes is
//!   returned alone, as the geometry of a pass that positions nothing, since the viewport lays
//!   the list out again at once at the corrected offset. A layout at that corrected offset, or at
//!   any offset but the one that returned it, settles it. A layout at the same offset is one the
//!   viewport ran without applying it (a pass it stopped over a failed descendant), so that
//!   layout walks the band and returns the correction again on its geometry, and so does every
//!   later one at that offset until the viewport moves. The correction a walk's own answers
//!   move the first visible item by is owed in the same way, at that walk's offset, whether
//!   the walk returned it on its geometry or did not return (a refused answer, a panic, a
//!   failure after it): a layout at another offset drops it.
//! - **The estimate of an answered list is the mean of its answers.** A pass that leaves every
//!   item answered sets the estimate, which then moves no offset, to the mean of every answer, for
//!   the items a larger count adds.

use super::item_extent::{
    EAGER_EXTENT_LIMIT, ItemExtentDelegate, ItemExtentDimensions, asked_extent,
};
use super::virtualized_band::{
    AuthoredExtents, estimate_at_the_mean_of_every_answer, stored_extent,
};

use flui_rendering::virtualization::{ScrollWindow, Virtualizer};

/// The point of the list the viewport showed when a change of answers began.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    /// The viewport's leading edge at or above the list's start: no answer moves it.
    Start,
    /// The leading edge of the first item visible, at `offset` in the list.
    Item { index: usize, offset: f64 },
    /// The viewport scrolled past the list's end, `total` long: every answer moves it.
    PastEnd { total: f64 },
}

impl Shown {
    /// The point `virtualizer` shows at scroll offset `offset`.
    fn at(virtualizer: &Virtualizer, offset: f64) -> Self {
        if offset <= 0.0 {
            return Self::Start;
        }
        let total = virtualizer.total_extent().value();
        if offset >= total {
            return Self::PastEnd { total };
        }
        let window = ScrollWindow {
            offset,
            main_extent: 0.0,
            cache_before: 0.0,
            cache_after: 0.0,
        };
        let index = virtualizer.query(&window).first;
        Self::Item {
            index,
            offset: virtualizer.offset_of(index),
        }
    }

    /// How far the answers `virtualizer` holds now moved this point.
    fn shift(self, virtualizer: &Virtualizer) -> f64 {
        match self {
            Self::Start => 0.0,
            Self::Item { index, offset } if index < virtualizer.len() => {
                virtualizer.offset_of(index) - offset
            }
            // A count that shrank below the item since: its leading edge is the list's end.
            Self::Item { offset, .. } => virtualizer.total_extent().value() - offset,
            Self::PastEnd { total } => virtualizer.total_extent().value() - total,
        }
    }
}

/// Where a list's answers stand against what its viewport shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// No layout has shown the list.
    Unshown,
    /// A layout showed the list, and every change of answers since is settled.
    Settled,
    /// A change of answers began in a layout at scroll offset `at`, where the viewport showed
    /// `shown`; `carried` is a correction owed for an earlier change that the viewport had not
    /// applied when this one began.
    Changing { at: f64, shown: Shown, carried: f64 },
    /// `owed` was returned by the layout at scroll offset `at` and is not yet seen applied.
    Owing { at: f64, owed: f64 },
}

/// What one layout does before it walks the band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Settled {
    /// Return this correction alone, positioning nothing.
    Alone(f64),
    /// Walk the band, and add this correction, owed by an earlier layout, to its geometry.
    Walk { owed: f64 },
}

/// What a varied-extent list's answers owe its viewport (see the module documentation).
#[derive(Debug)]
pub(super) struct AnswerSettlement {
    phase: Phase,
    /// The stored answers belong to a delegate or dimensions since replaced: the next layout
    /// forgets them, at its own scroll offset.
    stale: bool,
    /// The answers for pinned rows outside the band that the index holds none for, by index:
    /// kept beside the index, since a pin moves no offset (ADR-0265 §2), and forgotten with
    /// the index's answers and when the row is no longer pinned outside the band.
    pinned: Vec<(usize, f64)>,
}

impl AnswerSettlement {
    /// A list no layout has shown, holding no stale answer.
    pub(super) fn new() -> Self {
        Self {
            phase: Phase::Unshown,
            stale: false,
            pinned: Vec::new(),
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
        delegate: &dyn ItemExtentDelegate,
        dimensions: &ItemExtentDimensions,
        outside_band: impl Iterator<Item = usize>,
    ) -> flui_rendering::RenderResult<()> {
        let mut kept = 0;
        for index in outside_band {
            if index >= virtualizer.len() || virtualizer.is_measured(index) {
                continue;
            }
            let answer = match self.pinned.iter().position(|&(held, _)| held == index) {
                Some(at) => self.pinned.remove(at).1,
                None => asked_extent(delegate, index, dimensions)?,
            };
            self.pinned.insert(kept, (index, answer));
            kept += 1;
        }
        self.pinned.truncate(kept);
        Ok(())
    }

    /// The answers [`ask_pinned`](Self::ask_pinned) holds, by index, for a layout to store
    /// rather than ask again.
    pub(super) fn held(&self) -> &[(usize, f64)] {
        &self.pinned
    }

    /// The extent a pinned row outside the band is laid out at: its stored answer, the answer
    /// [`ask_pinned`](Self::ask_pinned) holds for it, or its estimate past the count.
    pub(super) fn pinned_extent(&self, virtualizer: &Virtualizer, index: usize) -> f64 {
        if !virtualizer.is_measured(index)
            && let Some(&(_, answer)) = self.pinned.iter().find(|&&(held, _)| held == index)
        {
            return answer;
        }
        stored_extent(virtualizer, index)
    }

    /// Marks the stored answers stale: the next layout forgets them and asks again.
    pub(super) fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Readies the answers for one layout of the band at `window`, whose count the
    /// `virtualizer` already holds: forgets stale answers, asks every item an eager count holds
    /// no answer for, and returns what the layout does with the correction that owes.
    ///
    /// # Errors
    ///
    /// An answer that is not finite or is negative, as `asked_extent` refuses it. The answers
    /// asked before it stay stored, and the change stays open for the next layout.
    pub(super) fn prepare(
        &mut self,
        virtualizer: &mut Virtualizer,
        delegate: &dyn ItemExtentDelegate,
        dimensions: ItemExtentDimensions,
        window: &ScrollWindow,
    ) -> flui_rendering::RenderResult<Settled> {
        let offset = window.offset;
        let carried = match self.phase {
            Phase::Owing { at, owed } if at == offset => owed,
            Phase::Owing { .. } => {
                self.phase = Phase::Settled;
                0.0
            }
            _ => 0.0,
        };
        if std::mem::take(&mut self.stale) {
            self.begin(virtualizer, offset);
            virtualizer.invalidate_from(0);
            self.pinned.clear();
        }
        let count = virtualizer.len();
        if count <= EAGER_EXTENT_LIMIT && virtualizer.measured_count() < count {
            self.begin(virtualizer, offset);
            let authored = AuthoredExtents::new(delegate, dimensions, &self.pinned);
            for index in 0..count {
                authored.answer(virtualizer, index)?;
            }
            estimate_at_the_mean_of_every_answer(virtualizer);
        }
        if let Phase::Changing { at, shown, carried } = self.phase {
            let owed = if at == offset {
                carried + shown.shift(virtualizer)
            } else {
                0.0
            };
            if moves(offset, owed) {
                self.phase = Phase::Owing { at: offset, owed };
                return Ok(Settled::Alone(owed));
            }
            self.phase = Phase::Settled;
            return Ok(Settled::Walk { owed: 0.0 });
        }
        Ok(Settled::Walk { owed: carried })
    }

    /// Owes `correction`, how far the answers a walk at scroll offset `at` stored moved the
    /// first visible item, beside what is owed at `at` already: called once the walk returned
    /// or failed, since no viewport is seen to apply it until a layout at another offset. A
    /// list no layout has shown owes nothing.
    pub(super) fn owe_walk(&mut self, at: f64, correction: f64) {
        let owed = match self.phase {
            // A list no layout has shown owes nothing (no test reaches a non-zero correction
            // here); a walk runs only once its layout settled any change, so none is open.
            Phase::Unshown | Phase::Changing { .. } => return,
            Phase::Owing { at: owing_at, owed } if owing_at == at => owed + correction,
            Phase::Settled | Phase::Owing { .. } => correction,
        };
        self.phase = if moves(at, owed) {
            Phase::Owing { at, owed }
        } else {
            Phase::Settled
        };
    }

    /// The correction returned at the last offset a layout ran at and not yet seen applied.
    pub(super) fn owed(&self) -> f64 {
        match self.phase {
            Phase::Owing { owed, .. } => owed,
            Phase::Changing { carried, .. } => carried,
            Phase::Unshown | Phase::Settled => 0.0,
        }
    }

    /// Records that a layout walked the band and returned: the list is shown from now on.
    pub(super) fn walked(&mut self) {
        if self.phase == Phase::Unshown {
            self.phase = Phase::Settled;
        }
    }

    /// Opens a change of answers in the layout at scroll offset `offset`, before the first
    /// answer moves; a change already open keeps the point it recorded.
    fn begin(&mut self, virtualizer: &Virtualizer, offset: f64) {
        self.phase = match self.phase {
            Phase::Unshown => Phase::Unshown,
            Phase::Settled => Phase::Changing {
                at: offset,
                shown: Shown::at(virtualizer, offset),
                carried: 0.0,
            },
            // The viewport has not applied `owed`, so it stands at `offset` in the coordinates
            // before that change, which are `offset + owed` in the index's.
            Phase::Owing { owed, .. } => Phase::Changing {
                at: offset,
                shown: Shown::at(virtualizer, offset + owed),
                carried: owed,
            },
            changing @ Phase::Changing { .. } => changing,
        };
    }
}

/// Whether a correction of `owed` moves a scroll offset of `offset`: one lost to rounding would
/// be returned again by every layout at the same offset.
fn moves(offset: f64, owed: f64) -> bool {
    owed != 0.0 && offset + owed != offset
}
