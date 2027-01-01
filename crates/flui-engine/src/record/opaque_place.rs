//! Where a target is opaque while its draws are walked in painting order: what decides whether a
//! glyph may take the stripes of the display (ADR-0528 §2).

use smallvec::SmallVec;

use crate::record::ink::PixelBox;

/// The part of a target known to be opaque, after the draws told so far.
///
/// It says less than is true where it holds too few boxes, and never more.
#[derive(Clone, Debug, Default)]
pub(crate) struct OpaquePlace {
    /// What was painted opaque.
    boxes: SmallVec<[OpaqueBox; Self::MOST_BOXES]>,
    /// What may have been made translucent.
    holes: SmallVec<[OpaqueBox; 2]>,
    /// The boxes and holes told so far.
    told: u32,
}

/// A box, and when it was told: a later one lies above an earlier one.
#[derive(Clone, Copy, Debug)]
struct OpaqueBox {
    held: PixelBox,
    at: u32,
}

impl OpaquePlace {
    /// The boxes a place keeps. A window has a sheet, bars and a few cards under its text; a
    /// list of cards on a translucent ground may have more than are kept, and the largest are
    /// the ones that hold text.
    const MOST_BOXES: usize = 16;
    /// The holes a place keeps apart.
    const MOST_HOLES: usize = 16;

    /// A target that is opaque in `held`.
    pub(crate) fn of(held: PixelBox) -> Self {
        let mut place = Self::default();
        place.paint(held);
        place
    }

    /// Whether every pixel of `asked` is opaque by one box alone.
    pub(crate) fn holds(&self, asked: PixelBox) -> bool {
        self.boxes.iter().any(|painted| {
            painted.held.contains(asked)
                && self
                    .holes
                    .iter()
                    .all(|hole| hole.at < painted.at || !hole.held.meets(asked))
        })
    }

    /// `held` is opaque from now on. Where there is no room for another box the smallest goes,
    /// so the sheet under a page stays.
    pub(crate) fn paint(&mut self, held: PixelBox) {
        if held.is_empty() || self.holds(held) {
            return;
        }
        self.holes.retain(|hole| !held.contains(hole.held));
        self.boxes.retain(|painted| !held.contains(painted.held));
        let at = self.next();
        self.boxes.push(OpaqueBox { held, at });
        if self.boxes.len() > Self::MOST_BOXES {
            let smallest = (0..self.boxes.len()).min_by(|&first, &second| {
                let area = |index: usize| self.boxes[index].held.area();
                area(first).total_cmp(&area(second))
            });
            if let Some(smallest) = smallest {
                self.boxes.remove(smallest);
            }
        }
    }

    /// `reached` may be translucent from now on.
    pub(crate) fn cut(&mut self, reached: PixelBox) {
        if reached.is_empty() {
            return;
        }
        self.boxes.retain(|painted| !reached.contains(painted.held));
        if self.boxes.is_empty() {
            self.holes.clear();
            return;
        }
        let at = self.next();
        let held = if self.holes.len() == Self::MOST_HOLES {
            self.holes
                .pop()
                .map_or(reached, |last| last.held.union(reached))
        } else {
            reached
        };
        self.holes.push(OpaqueBox { held, at });
    }

    fn next(&mut self) -> u32 {
        self.told += 1;
        self.told
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(left: f32, top: f32, side: f32) -> PixelBox {
        PixelBox::from([left, top, left + side, top + side])
    }

    #[test]
    fn a_place_is_opaque_where_one_box_is() {
        let mut place = OpaquePlace::default();
        assert!(!place.holds(square(0.0, 0.0, 1.0)), "nothing is painted");
        place.paint(square(0.0, 0.0, 10.0));
        place.paint(square(10.0, 0.0, 10.0));
        assert!(place.holds(square(2.0, 2.0, 8.0)));
        assert!(!place.holds(square(5.0, 2.0, 8.0)), "across two boxes");
        assert!(!place.holds(square(12.0, 2.0, 9.0)), "past an edge");
    }

    #[test]
    fn a_hole_is_closed_by_what_is_painted_over_it() {
        let mut place = OpaquePlace::of(square(0.0, 0.0, 100.0));
        place.cut(square(20.0, 20.0, 20.0));
        assert!(!place.holds(square(35.0, 35.0, 10.0)), "half in the hole");
        assert!(place.holds(square(40.0, 40.0, 10.0)), "beside it");
        // A box over a part of the hole is opaque, and the rest of the hole stays.
        place.paint(square(10.0, 10.0, 20.0));
        assert!(place.holds(square(20.0, 20.0, 10.0)));
        assert!(!place.holds(square(25.0, 25.0, 10.0)));
        // One over all of it closes it for the box below too.
        place.paint(square(19.0, 19.0, 22.0));
        assert!(place.holds(square(5.0, 5.0, 60.0)));
    }

    #[test]
    fn a_hole_over_everything_leaves_nothing() {
        let mut place = OpaquePlace::of(square(0.0, 0.0, 10.0));
        place.cut(PixelBox::EVERYWHERE);
        assert!(!place.holds(square(2.0, 2.0, 1.0)));
        place.paint(square(1.0, 1.0, 5.0));
        assert!(place.holds(square(2.0, 2.0, 1.0)));
    }

    #[test]
    fn the_sheet_outlives_more_boxes_than_are_kept() {
        let mut place = OpaquePlace::of(square(0.0, 0.0, 500.0));
        for index in 0..40 {
            place.paint(square(
                600.0 + 11.0 * index as f32,
                0.0,
                10.0 + index as f32 / 8.0,
            ));
        }
        assert!(place.boxes.len() <= OpaquePlace::MOST_BOXES);
        assert!(place.holds(square(1.0, 1.0, 400.0)), "the sheet is kept");
        let last = 600.0 + 11.0 * 39.0;
        assert!(place.holds(square(last, 0.0, 10.0)), "the largest is kept");
        assert!(!place.holds(square(600.0, 0.0, 10.0)), "the smallest went");
    }

    #[test]
    fn holes_past_the_most_become_one() {
        let mut place = OpaquePlace::of(square(0.0, 0.0, 10_000.0));
        for index in 0..=OpaquePlace::MOST_HOLES {
            place.cut(square(100.0 * index as f32, 0.0, 10.0));
        }
        let last = 100.0 * OpaquePlace::MOST_HOLES as f32;
        assert!(!place.holds(square(last, 0.0, 5.0)));
        assert!(
            !place.holds(square(last - 50.0, 0.0, 5.0)),
            "between the last two"
        );
        assert!(place.holds(square(50.0, 0.0, 5.0)), "between the first two");
    }
}
