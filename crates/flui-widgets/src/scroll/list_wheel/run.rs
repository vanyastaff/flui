//! [`WheelRun`]: what an offset of a wheel means, in items (ADR-0544 §3).

use std::num::NonZeroUsize;

use flui_objects::WheelItemExtent;

/// What gives an offset of the wheel its meaning. One value, replaced whole when the wheel opens
/// ([`standing_on`](Self::standing_on)) and when its view changes
/// ([`succeeded_by`](Self::succeeded_by)).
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
}

/// The run that takes over, and where it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Succession {
    pub(super) run: WheelRun,
    /// The offset that shows the same item, where the old one no longer does.
    pub(super) offset: Option<f64>,
}

impl WheelRun {
    /// `count` items of `item_extent`, and the offset that shows `wanted`, or the last one.
    pub(super) fn standing_on(
        wanted: usize,
        item_extent: WheelItemExtent,
        count: usize,
    ) -> (Self, f64) {
        let run = Self {
            item_extent,
            items: match NonZeroUsize::new(count) {
                None => Items::None { wanted },
                Some(count) => Items::Once { count },
            },
        };
        let offset = run.nearest(wanted).map_or(0.0, |slot| run.offset_of(slot));
        (run, offset)
    }

    /// How many slots an offset ranges over.
    pub(super) fn slots(&self) -> usize {
        match self.items {
            Items::None { .. } => 0,
            Items::Once { count } => count.get(),
        }
    }

    pub(super) fn item_extent(&self) -> WheelItemExtent {
        self.item_extent
    }

    /// The item kept for when there are some; `None` once there are.
    pub(super) fn wanted(&self) -> Option<usize> {
        match self.items {
            Items::None { wanted } => Some(wanted),
            Items::Once { .. } => None,
        }
    }

    /// This run, asked for `item` while it shows none.
    pub(super) fn wanting(self, item: usize) -> Self {
        match self.items {
            Items::None { .. } => Self {
                items: Items::None { wanted: item },
                ..self
            },
            Items::Once { .. } => self,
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

    /// The item at the centre at `offset`; `None` without items.
    pub(super) fn item_at(&self, offset: f64) -> Option<usize> {
        self.slot_at(offset)
    }

    /// The slot that shows `item`, or the last one where there is no such item; `None` without
    /// items.
    pub(super) fn nearest(&self, item: usize) -> Option<usize> {
        Some(item.min(self.slots().checked_sub(1)?))
    }

    /// `count` items of `item_extent` in place of this run's, on the item the wheel is heading
    /// for: the one at `heading`, the target of a motion in flight, else the one nearest to
    /// `offset`, as far from it as it stands.
    ///
    /// `moved_to` finds the new index of an item that had one; `None` leaves it its index.
    pub(super) fn succeeded_by(
        self,
        item_extent: WheelItemExtent,
        count: usize,
        offset: f64,
        heading: Option<f64>,
        moved_to: impl FnOnce(usize) -> Option<usize>,
    ) -> Succession {
        let Some(slot) = self.slot_at(heading.unwrap_or(offset)) else {
            let wanted = self.wanted().unwrap_or(0);
            let (run, start) = Self::standing_on(wanted, item_extent, count);
            return Succession {
                run,
                offset: (run.slots() > 0).then_some(start),
            };
        };
        let item = if count == 0 {
            slot
        } else {
            moved_to(slot).unwrap_or(slot)
        };
        let (run, rest) = Self::standing_on(item, item_extent, count);
        let stays = heading.is_some() || run.slot_at(offset) == Some(slot);
        if stays && run.slot_at(rest) == Some(slot) && item_extent == self.item_extent {
            return Succession { run, offset: None };
        }
        // An item that is gone, and one the wheel was only on its way to, is stood on.
        let distance = if heading.is_some() || run.nearest(item) != Some(item) {
            0.0
        } else {
            (offset - self.offset_of(slot)) / self.item_extent.get()
        };
        let there = rest + distance * item_extent.get();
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
