//! [`ReadingPlace`]: where a node stands in the order the screen is read.

/// Where a node stands in the order the screen is read: a value two nodes of one tree are ordered
/// by, the earlier one read first.
///
/// It is the way from the root down to the node. Among the children of one parent, a lower rank
/// is read first and equal ranks as they are declared. A node is read before what is inside it.
/// The place does not depend on where anything is drawn, on a scroll offset or on the direction
/// of the text (ADR-0575).
///
/// ```
/// use flui_foundation::ReadingPlace;
///
/// let mut body = ReadingPlace::default();
/// body.enter_child(0, 0);
/// let mut bar = ReadingPlace::default();
/// bar.enter_child(1, -1);
/// // The bar is declared after the body and has a lower rank.
/// assert!(bar < body);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReadingPlace {
    way: Vec<Step>,
}

/// One step down. The fields are declared in the order they decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Step {
    rank: i32,
    slot: usize,
    entry_step: EntryStep,
}

/// What a step enters at its slot. The parent's own content is read before the child it precedes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EntryStep {
    Content(usize),
    Child,
}

impl ReadingPlace {
    /// The root, with room for a way of `steps` down from it.
    #[must_use]
    pub fn with_room(steps: usize) -> Self {
        Self {
            way: Vec::with_capacity(steps),
        }
    }

    /// Goes down to the child in `slot`, whose rank among its siblings is `rank`.
    pub fn enter_child(&mut self, slot: usize, rank: i32) {
        self.way.push(Step {
            rank,
            slot,
            entry_step: EntryStep::Child,
        });
    }

    /// Goes to a part of the node's own content that is read before the child in `slot`: the
    /// `nth` of those parts.
    pub fn enter_content_before(&mut self, slot: usize, nth: usize) {
        self.way.push(Step {
            rank: 0,
            slot,
            entry_step: EntryStep::Content(nth),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::ReadingPlace;

    /// A step into the child of a slot with a rank, or to content before a slot.
    type Way = &'static [(usize, Result<i32, usize>)];

    fn place(way: Way) -> ReadingPlace {
        let mut place = ReadingPlace::default();
        for &(slot, step) in way {
            match step {
                Ok(rank) => place.enter_child(slot, rank),
                Err(nth) => place.enter_content_before(slot, nth),
            }
        }
        place
    }

    #[test]
    fn a_place_is_read_before_the_next_one() {
        let cases: [(&str, Way, Way); 7] = [
            ("declaration order", &[(0, Ok(0))], &[(1, Ok(0))]),
            ("a lower rank first", &[(1, Ok(-1))], &[(0, Ok(0))]),
            ("a higher rank last", &[(1, Ok(0))], &[(0, Ok(1))]),
            (
                "a node before what is in it",
                &[(0, Ok(0))],
                &[(0, Ok(0)), (0, Ok(-5))],
            ),
            (
                "a rank does not reach past its parent",
                &[(0, Ok(0)), (0, Ok(0))],
                &[(1, Ok(0)), (0, Ok(-5))],
            ),
            (
                "content before the child it precedes",
                &[(1, Err(3))],
                &[(1, Ok(0))],
            ),
            (
                "content after the child it follows",
                &[(0, Ok(0))],
                &[(1, Err(0))],
            ),
        ];
        for (name, first, second) in cases {
            assert!(place(first) < place(second), "{name}");
        }
    }
}
