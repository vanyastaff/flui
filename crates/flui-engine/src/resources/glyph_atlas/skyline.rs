//! How one tile of a glyph page fills: by a skyline, the outline of the tops
//! of what was placed.

/// A stretch of the skyline: `width` texels from `x` on, free above `top`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ledge {
    x: u32,
    top: u32,
    width: u32,
}

/// The free room of a square that only ever fills: each box goes where its
/// top ends lowest, and nothing placed gives its room back.
///
/// A box covers the ledges it lies on, so a placement leaves at most one
/// ledge more than it found and a square of `side` texels never has more
/// than `side` of them.
#[derive(Debug)]
pub(super) struct Skyline {
    side: u32,
    ledges: Vec<Ledge>,
}

impl Skyline {
    pub(super) fn new(side: u32) -> Self {
        Self {
            side,
            ledges: vec![Ledge {
                x: 0,
                top: 0,
                width: side,
            }],
        }
    }

    /// Places a box of `width` by `height` texels and answers its corner, or
    /// `None` when no ledge has room for it.
    pub(super) fn place(&mut self, [width, height]: [u32; 2]) -> Option<[u32; 2]> {
        let (at, top) = (0..self.ledges.len())
            .filter_map(|at| Some((at, self.rest(at, width)?)))
            .filter(|&(_, top)| height <= self.side - top)
            .min_by_key(|&(at, top)| (top, self.ledges[at].width))?;
        let x = self.ledges[at].x;
        self.cover(
            at,
            Ledge {
                x,
                top: top + height,
                width,
            },
        );
        Some([x, top])
    }

    /// How high a box of `width` texels lies from the left end of ledge `at`
    /// on: on the highest ledge under it. `None` past the right edge.
    fn rest(&self, at: usize, width: u32) -> Option<u32> {
        if width > self.side - self.ledges[at].x {
            return None;
        }
        let end = self.ledges[at].x + width;
        self.ledges[at..]
            .iter()
            .take_while(|ledge| ledge.x < end)
            .map(|ledge| ledge.top)
            .max()
    }

    /// Lays `new` over the ledges from `at` on, which it starts at.
    fn cover(&mut self, at: usize, new: Ledge) {
        let end = new.x + new.width;
        let covered = self.ledges[at..]
            .iter()
            .take_while(|ledge| ledge.x + ledge.width <= end)
            .count();
        if let Some(cut) = self.ledges.get_mut(at + covered)
            && cut.x < end
        {
            cut.width -= end - cut.x;
            cut.x = end;
        }
        self.ledges.splice(at..at + covered, [new]);
        // Neighbours of one height are one ledge.
        if self
            .ledges
            .get(at + 1)
            .is_some_and(|next| next.top == new.top)
        {
            self.ledges[at].width += self.ledges.remove(at + 1).width;
        }
        if at > 0 && self.ledges[at - 1].top == new.top {
            self.ledges[at - 1].width += self.ledges.remove(at).width;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Skyline;
    use crate::tests::support::Numbers;

    /// A box goes to the lowest place, on the narrowest ledge of that height,
    /// and one no ledge can hold is refused and changes nothing.
    #[test]
    fn a_box_goes_where_its_top_ends_lowest() {
        let mut skyline = Skyline::new(8);
        assert_eq!(skyline.place([5, 3]), Some([0, 0]));
        assert_eq!(skyline.place([3, 2]), Some([5, 0]), "beside the first");
        assert_eq!(skyline.place([3, 1]), Some([5, 2]), "on the lower one");
        assert_eq!(skyline.place([8, 5]), Some([0, 3]), "over both");
        assert_eq!(skyline.place([1, 1]), None, "the square is full");
        assert_eq!(Skyline::new(8).place([9, 1]), None, "wider than the square");
        assert_eq!(
            Skyline::new(8).place([1, 9]),
            None,
            "taller than the square"
        );
    }

    /// No two boxes share a texel, none leaves the square, and the ledges
    /// follow each other from edge to edge, no two neighbours of one height.
    #[test]
    fn boxes_never_overlap() {
        const SIDE: u32 = 64;
        let mut numbers = Numbers::new(0x2545_f491_4f6c_dd1d);
        for round in 0..200 {
            let mut skyline = Skyline::new(SIDE);
            let mut taken = vec![false; (SIDE * SIDE) as usize];
            for _ in 0..80 {
                let [width, height] = [1 + numbers.below(20), 1 + numbers.below(20)];
                let Some([x, y]) = skyline.place([width, height]) else {
                    continue;
                };
                assert!(x + width <= SIDE && y + height <= SIDE, "round {round}");
                for row in y..y + height {
                    for column in x..x + width {
                        let texel = &mut taken[(row * SIDE + column) as usize];
                        assert!(!*texel, "round {round}: a texel of two boxes");
                        *texel = true;
                    }
                }
                let mut end = 0;
                let mut before = None;
                for ledge in &skyline.ledges {
                    assert_eq!(ledge.x, end, "round {round}");
                    assert!(ledge.width > 0, "round {round}");
                    assert_ne!(before, Some(ledge.top), "round {round}");
                    before = Some(ledge.top);
                    end += ledge.width;
                }
                assert_eq!(end, SIDE, "round {round}");
            }
        }
    }
}
