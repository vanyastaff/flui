//! [`WheelRun`]: what an offset of a wheel means, in items (ADR-0544 §3).

use std::num::NonZeroUsize;

use flui_objects::WheelItemExtent;

/// The slots of a looping wheel: a slot fits a 32-bit `usize`, and a fling takes weeks to an end.
const LOOP_SLOTS: usize = 1 << 31;

/// The slot a wheel stands beside when it begins to loop, as far from both ends.
const LOOP_ORIGIN: usize = 1 << 30;

/// The most items a wheel shows in a loop: past it a turn would not fit on both sides of the
/// origin.
const MOST_LOOPED: usize = LOOP_ORIGIN;

/// What gives an offset of the wheel its meaning. One value, replaced whole when the wheel opens
/// ([`standing_on`](Self::standing_on)) and when its view changes
/// ([`succeeded_by`](Self::succeeded_by)).
///
/// A *slot* is a place on the wheel, `item extent` logical pixels from the next. A looping wheel
/// has many more of them than items, and shows each item again in every turn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WheelRun {
    item_extent: WheelItemExtent,
    items: Items,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Items {
    /// Nothing to show: the item asked for, kept until there is one.
    None { wanted: usize },
    /// Slot `i` shows item `i`.
    Once { count: NonZeroUsize },
    /// Slot `s` shows item `(s - base) mod count`, in turn `(s - base) div count`.
    Loop { count: NonZeroUsize, base: i64 },
}

/// What a view says of its items.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WheelItems {
    pub(super) extent: WheelItemExtent,
    pub(super) count: usize,
    pub(super) is_looping: bool,
}

/// The run that takes over, and where it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Succession {
    pub(super) run: WheelRun,
    /// The offset that shows the same item, where the old one no longer does.
    pub(super) offset: Option<f64>,
}

/// A slot as a coordinate that may lie before the first one.
fn signed(slot: usize) -> i64 {
    i64::try_from(slot).expect("BUG: a slot of a loop is below 2^31")
}

/// `count` as a divisor of [`signed`] slots.
fn turn_of(count: NonZeroUsize) -> i64 {
    signed(count.get())
}

impl WheelRun {
    /// `items`, and the offset that shows `wanted`: on a loop the item that many past the first,
    /// round and round, else the last one where there are fewer.
    pub(super) fn standing_on(wanted: usize, items: WheelItems) -> (Self, f64) {
        let run = Self {
            item_extent: items.extent,
            items: match NonZeroUsize::new(items.count) {
                None => Items::None { wanted },
                Some(count) if items.is_looping && count.get() <= MOST_LOOPED => {
                    Items::Loop { count, base: 0 }
                }
                Some(count) => {
                    if items.is_looping {
                        tracing::warn!(count, "a wheel of more than 2^30 items does not loop");
                    }
                    Items::Once { count }
                }
            },
        };
        let offset = run
            .nearest(wanted, LOOP_ORIGIN)
            .map_or(0.0, |slot| run.offset_of(slot));
        (run, offset)
    }

    /// How many slots an offset ranges over.
    pub(super) fn slots(&self) -> usize {
        match self.items {
            Items::None { .. } => 0,
            Items::Once { count } => count.get(),
            Items::Loop { .. } => LOOP_SLOTS,
        }
    }

    pub(super) fn item_extent(&self) -> WheelItemExtent {
        self.item_extent
    }

    /// How many items it shows, when it shows them round and round.
    pub(super) fn looped(&self) -> Option<usize> {
        match self.items {
            Items::Loop { count, .. } => Some(count.get()),
            Items::None { .. } | Items::Once { .. } => None,
        }
    }

    /// The item kept for when there are some; `None` once there are.
    pub(super) fn wanted(&self) -> Option<usize> {
        match self.items {
            Items::None { wanted } => Some(wanted),
            Items::Once { .. } | Items::Loop { .. } => None,
        }
    }

    /// This run, asked for `item` while it shows none.
    pub(super) fn wanting(self, item: usize) -> Self {
        match self.items {
            Items::None { .. } => Self {
                items: Items::None { wanted: item },
                ..self
            },
            Items::Once { .. } | Items::Loop { .. } => self,
        }
    }

    /// The offset at which `slot` stands at the centre.
    pub(super) fn offset_of(&self, slot: usize) -> f64 {
        slot as f64 * self.item_extent.get()
    }

    /// The greatest offset: the last slot's.
    pub(super) fn end(&self) -> f64 {
        self.offset_of(self.slots().saturating_sub(1))
    }

    /// The slot nearest to `offset`; `None` without items.
    pub(super) fn slot_at(&self, offset: f64) -> Option<usize> {
        let last = self.slots().checked_sub(1)?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number of at least 0; `as` saturates, and `min` bounds it"
        )]
        let slot = (offset / self.item_extent.get()).round().max(0.0) as usize;
        Some(slot.min(last))
    }

    /// The turn `slot` is in and the item it shows; every slot of a wheel that does not loop is
    /// in turn 0.
    pub(super) fn place(&self, slot: usize) -> (i64, usize) {
        match self.items {
            Items::None { .. } | Items::Once { .. } => (0, slot),
            Items::Loop { count, base } => {
                let (from_base, turn) = (signed(slot) - base, turn_of(count));
                let item = usize::try_from(from_base.rem_euclid(turn))
                    .expect("BUG: a remainder is of its divisor's range");
                (from_base.div_euclid(turn), item)
            }
        }
    }

    /// The slot that shows `item` in `turn`; `None` where the wheel has no such slot.
    pub(super) fn slot_in(&self, turn: i64, item: usize) -> Option<usize> {
        let slot = match self.items {
            Items::None { .. } | Items::Once { .. } => (turn == 0).then_some(item)?,
            Items::Loop { count, base } => {
                let first = turn.checked_mul(turn_of(count))?.checked_add(base)?;
                usize::try_from(first.checked_add(i64::try_from(item).ok()?)?).ok()?
            }
        };
        (slot < self.slots()).then_some(slot)
    }

    /// The item at the centre at `offset`; `None` without items.
    pub(super) fn item_at(&self, offset: f64) -> Option<usize> {
        self.slot_at(offset).map(|slot| self.place(slot).1)
    }

    /// The slot closest to `to` that shows `item`; `None` without items. An item there is not is
    /// the last one, and on a loop the one that many past the first.
    pub(super) fn nearest(&self, item: usize, to: usize) -> Option<usize> {
        let last = self.slots().checked_sub(1)?;
        let Items::Loop { count, .. } = self.items else {
            return Some(item.min(last));
        };
        let turn = turn_of(count);
        let ahead = signed(item % count) - signed(self.place(to).1);
        // The shorter way round, and the other one past an end of the slots.
        let ahead = (ahead + turn / 2).rem_euclid(turn) - turn / 2;
        [ahead, ahead - turn, ahead + turn]
            .into_iter()
            .find_map(|ahead| {
                let slot = usize::try_from(signed(to) + ahead).ok()?;
                (slot <= last).then_some(slot)
            })
    }

    /// The offsets of the first and the last item: on a loop, of the turn `offset` is in.
    pub(super) fn ends(&self, offset: f64) -> Option<[f64; 2]> {
        let (turn, _) = self.place(self.slot_at(offset)?);
        let first = self.slot_in(turn, 0).unwrap_or(0);
        let last = self.slots() - 1;
        let last = match self.items {
            Items::Loop { count, .. } => self.slot_in(turn, count.get() - 1).unwrap_or(last),
            Items::None { .. } | Items::Once { .. } => last,
        };
        Some([self.offset_of(first), self.offset_of(last)])
    }

    /// This loop with `items` in place of its own, `slot` showing `item` of them in the turn it
    /// is in now.
    fn looping_on(&self, items: WheelItems, slot: usize, item: usize) -> Option<Self> {
        let (Items::Loop { .. }, count) = (self.items, NonZeroUsize::new(items.count)?) else {
            return None;
        };
        if !items.is_looping || count.get() > MOST_LOOPED {
            return None;
        }
        let (turn, _) = self.place(slot);
        let first = turn
            .checked_mul(turn_of(count))?
            .checked_add(signed(item % count))?;
        Some(Self {
            item_extent: items.extent,
            items: Items::Loop {
                count,
                base: signed(slot).checked_sub(first)?,
            },
        })
    }

    /// `items` in place of this run's, on the item the wheel is heading for: the one at
    /// `heading`, the target of a motion in flight, else the one nearest to `offset`, as far from
    /// it as it stands. A wheel that goes on looping keeps its slot too.
    ///
    /// `moved_to` finds the new index of an item that had one; `None` leaves it its index.
    pub(super) fn succeeded_by(
        self,
        items: WheelItems,
        offset: f64,
        heading: Option<f64>,
        moved_to: impl FnOnce(usize) -> Option<usize>,
    ) -> Succession {
        let Some(slot) = self.slot_at(heading.unwrap_or(offset)) else {
            let (run, start) = Self::standing_on(self.wanted().unwrap_or(0), items);
            return Succession {
                run,
                offset: (run.slots() > 0).then_some(start),
            };
        };
        let (_, old) = self.place(slot);
        let item = if items.count == 0 {
            old
        } else {
            moved_to(old).unwrap_or(old)
        };
        let (run, rest) = self.looping_on(items, slot, item).map_or_else(
            || Self::standing_on(item, items),
            |run| (run, run.offset_of(slot)),
        );
        let stays = heading.is_some() || run.slot_at(offset) == Some(slot);
        if stays && run.slot_at(rest) == Some(slot) && items.extent == self.item_extent {
            return Succession { run, offset: None };
        }
        // An item that is gone, and one the wheel was only on its way to, is stood on.
        let distance = if heading.is_some() || run.item_at(rest) != Some(item) {
            0.0
        } else {
            (offset - self.offset_of(slot)) / self.item_extent.get()
        };
        let there = rest + distance * items.extent.get();
        // One pulled past an end keeps its pull, unless other items follow it there now.
        let within = (0.0..=self.end()).contains(&offset);
        let there = if within {
            there.clamp(0.0, run.end())
        } else if run.slot_at(there) == run.slot_at(rest) {
            there
        } else {
            rest
        };
        Succession {
            run,
            offset: Some(there),
        }
    }
}
