//! The order a parent painted its children in, which the input-region and
//! presented walks follow.
//!
//! Most parents paint every child first to last at full group opacity,
//! and keep no list for it: [`PaintedChildren`] counts such a run, and writes
//! the whole list out, that run included, at the first child that leaves it.

use std::ops::Range;

use smallvec::SmallVec;

use crate::context::FragmentScope;

/// The children a parent painted, in the order it painted them.
pub(in crate::pipeline::owner) type ChildPaintOrder = SmallVec<[PaintedChild; 4]>;

/// One child a parent painted: its slot, and the product of the group opacities of the
/// fragment scopes the parent had open around it (`1.0` outside any).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::pipeline::owner) struct PaintedChild {
    pub(in crate::pipeline::owner) slot: usize,
    pub(in crate::pipeline::owner) opacity: f64,
}

impl PaintedChild {
    /// The child in `slot` painted at full group opacity.
    const fn plain(slot: usize) -> Self {
        Self { slot, opacity: 1.0 }
    }

    /// Whether this child, painted `position`th, keeps a first-to-last order
    /// at full group opacity.
    fn keeps_plain_order(self, position: usize) -> bool {
        self.slot == position && self.opacity == 1.0
    }
}

/// The children one paint of a parent painted so far.
///
/// A parent of a long list painted in order holds a count, not a list that
/// spills past [`ChildPaintOrder`]'s four inline entries on every repaint.
#[derive(Debug, Default)]
pub(super) struct PaintedChildren {
    /// How many children were painted first to last at full group opacity before
    /// the first that was not.
    plain: usize,
    /// Every child painted, once one left that order.
    listed: Option<ChildPaintOrder>,
    /// An empty list for them.
    room: ChildPaintOrder,
    /// The group opacity the fragment's open scopes amount to, one entry for each: a child
    /// painted inside one (a flow delegate's `paint_child_with_opacity`) is drawn at it.
    scopes: SmallVec<[f64; 4]>,
}

impl PaintedChildren {
    /// No child painted yet, and `room`, an empty list, for those out of the plain order.
    pub(super) fn with_room(room: ChildPaintOrder) -> Self {
        debug_assert!(
            room.is_empty(),
            "BUG: the room for a new order holds children"
        );
        Self {
            room,
            ..Self::default()
        }
    }

    /// Follows the fragment into `scope`.
    pub(super) fn open_scope(&mut self, scope: &FragmentScope) {
        self.scopes.push(match scope {
            FragmentScope::Opacity(opacity) => self.opacity() * opacity.composite().shown_alpha(),
            _ => self.opacity(),
        });
    }

    /// Follows the fragment into a scope that only transforms.
    pub(super) fn open_transform(&mut self) {
        self.scopes.push(self.opacity());
    }

    /// Follows the fragment out of the scope opened last.
    pub(super) fn close_scope(&mut self) {
        self.scopes.pop();
    }

    /// The group opacity of the scopes open now.
    fn opacity(&self) -> f64 {
        self.scopes.last().copied().unwrap_or(1.0)
    }

    /// Records the child in `slot` as painted here, after the ones before it.
    pub(super) fn paint(&mut self, slot: usize) {
        self.push(PaintedChild {
            slot,
            opacity: self.opacity(),
        });
    }

    /// Records the children in `slots` as painted here, one after another, after the ones before
    /// them.
    pub(super) fn paint_run(&mut self, slots: Range<usize>) {
        if self.listed.is_none() && slots.start == self.plain && self.opacity() == 1.0 {
            self.plain = slots.end;
        } else {
            for slot in slots {
                self.paint(slot);
            }
        }
    }

    /// Records `child` as painted after the ones before it.
    fn push(&mut self, child: PaintedChild) {
        match &mut self.listed {
            Some(listed) => listed.push(child),
            None if child.keeps_plain_order(self.plain) => self.plain += 1,
            None => {
                let mut listed = std::mem::take(&mut self.room);
                listed.extend((0..self.plain).map(PaintedChild::plain));
                listed.push(child);
                self.listed = Some(listed);
            }
        }
    }

    /// The slots painted so far, in the order they were painted.
    pub(super) fn slots(&self) -> impl Iterator<Item = usize> + '_ {
        // Once listed, the list holds the plain run too.
        let counted = if self.listed.is_some() { 0 } else { self.plain };
        (0..counted).chain(self.listed.iter().flatten().map(|child| child.slot))
    }

    /// The order to keep for a parent of `children` children, each once ([`keep_last_paints`]),
    /// or `None` when that is each of them first to last at
    /// full group opacity.
    pub(super) fn take_order(&mut self, children: usize) -> Option<ChildPaintOrder> {
        match self.listed.take() {
            Some(mut listed) => {
                keep_last_paints(&mut listed, children);
                let plain = listed.len() == children
                    && (0..)
                        .zip(&listed)
                        .all(|(position, child)| child.keeps_plain_order(position));
                (!plain).then_some(listed)
            }
            None if self.plain == children => None,
            None => {
                let mut listed = std::mem::take(&mut self.room);
                listed.extend((0..self.plain).map(PaintedChild::plain));
                Some(listed)
            }
        }
    }
}

/// Leaves of each of a parent's `children` children one entry of `listed`, so that what follows
/// the order visits a child painted twice once: the last paint, or the last one that shows where a
/// later one is in a group at an opacity of 0.
fn keep_last_paints(listed: &mut ChildPaintOrder, children: usize) {
    // First to last with some left out, or last to first: nothing is there twice.
    if listed.is_sorted_by(|a, b| a.slot < b.slot) || listed.is_sorted_by(|a, b| a.slot > b.slot) {
        return;
    }
    let mut shows: SmallVec<[bool; 256]> = smallvec::smallvec![false; children];
    let mut met = shows.clone();
    // A slot past the children is one no walk finds a child in.
    listed.retain(|child| {
        shows.get_mut(child.slot).is_some_and(|shows| {
            *shows |= child.opacity > 0.0;
            true
        })
    });
    listed.reverse();
    listed.retain(|child| {
        let hidden = child.opacity == 0.0 && shows[child.slot];
        !hidden && !std::mem::replace(&mut met[child.slot], true)
    });
    listed.reverse();
}

#[cfg(test)]
mod tests {
    use super::{ChildPaintOrder, PaintedChild, PaintedChildren};

    /// The order kept is the one a full list gives: none for every child
    /// painted first to last at full group opacity, and the whole list for any
    /// other, the children painted before the first departure included.
    #[test]
    fn painted_children_keep_only_an_order_that_is_not_plain() {
        let plain = |slot| PaintedChild { slot, opacity: 1.0 };
        let faded = |slot| PaintedChild { slot, opacity: 0.5 };
        for (children, painted, kept) in [
            (0, vec![], None),
            (6, (0..6).map(plain).collect::<Vec<_>>(), None),
            (6, (0..5).map(plain).collect::<Vec<_>>(), Some(5)),
            (6, (0..7).map(plain).collect::<Vec<_>>(), Some(7)),
            (3, vec![plain(0), plain(2), plain(1)], Some(3)),
            (3, vec![plain(0), faded(1), plain(2)], Some(3)),
            (2, vec![faded(0), plain(1)], Some(2)),
        ] {
            let mut order = PaintedChildren::default();
            for (at, &child) in painted.iter().enumerate() {
                order.push(child);
                assert!(
                    order
                        .slots()
                        .eq(painted[..=at].iter().map(|child| child.slot)),
                    "slots after {at} of {painted:?}"
                );
            }
            let expected = kept
                .map(|len: usize| -> ChildPaintOrder { painted[..len].iter().copied().collect() });
            assert_eq!(
                order.take_order(children),
                expected,
                "{painted:?} of {children}"
            );
        }
    }

    /// A child painted more than once is kept at its last place, with the opacity it had there.
    #[test]
    fn a_child_painted_twice_is_kept_at_its_last_place() {
        let plain = PaintedChild::plain;
        let faded = |slot| PaintedChild { slot, opacity: 0.5 };
        let gone = |slot| PaintedChild { slot, opacity: 0.0 };
        for (painted, kept) in [
            (
                vec![plain(0), plain(1), plain(0)],
                Some(vec![plain(1), plain(0)]),
            ),
            (
                vec![plain(0), plain(0), plain(1)],
                Some(vec![plain(0), plain(1)]),
            ),
            (
                vec![plain(2), plain(1), faded(2), plain(0), plain(1)],
                Some(vec![faded(2), plain(0), plain(1)]),
            ),
            // Never going back, yet twice.
            (
                vec![plain(1), plain(1), plain(0)],
                Some(vec![plain(1), plain(0)]),
            ),
            // A later paint that shows nothing hides no earlier one that does.
            (
                vec![plain(1), plain(0), gone(1)],
                Some(vec![plain(1), plain(0)]),
            ),
            (
                vec![gone(1), plain(0), gone(1)],
                Some(vec![plain(0), gone(1)]),
            ),
            // Slot 3 is no child of three.
            (
                vec![plain(3), plain(1), plain(0)],
                Some(vec![plain(3), plain(1), plain(0)]),
            ),
            (
                vec![plain(3), plain(0), plain(1), plain(0)],
                Some(vec![plain(1), plain(0)]),
            ),
            // What is left is each child first to last, which needs no list.
            (vec![faded(0), plain(0), plain(1), plain(1), plain(2)], None),
        ] {
            let mut order = PaintedChildren::default();
            for &child in &painted {
                order.push(child);
            }
            assert_eq!(
                order.take_order(3),
                kept.map(ChildPaintOrder::from_vec),
                "{painted:?}"
            );
        }
    }

    /// A run keeps the plain order where it follows it, and is listed where it does not or stands
    /// in a faded group.
    #[test]
    fn a_run_is_recorded_as_its_children_painted_in_turn() {
        for (before, faded) in [(4, false), (4, true), (2, false)] {
            let (mut each, mut whole) = (PaintedChildren::default(), PaintedChildren::default());
            for order in [&mut each, &mut whole] {
                order.paint_run(0..before);
                if faded {
                    order.scopes.push(0.5);
                }
            }
            whole.paint_run(4..8);
            for slot in 4..8 {
                each.paint(slot);
            }
            let plain = before == 4 && !faded;
            assert_eq!(whole.listed.is_none(), plain, "{before} {faded}");
            assert_eq!(whole.take_order(8), each.take_order(8), "{before} {faded}");
        }
    }
}
