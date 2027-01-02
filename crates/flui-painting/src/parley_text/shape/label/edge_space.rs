//! White space that a line edge after it sets another width than its place among the letters.

use super::Letter;

/// The space before a letter that the face moves it together with, as a line that ends between the two has
/// it. Parley shapes the letters beside such an edge again, from the last one before it that an edge leaves
/// as it is to the first one after it; of those letters the space alone comes out another (ADR-0638 §3).
#[derive(Clone, Copy, Debug)]
pub(in crate::parley_text::shape) struct EdgeSpace {
    /// The number of the letter after the edge.
    pub(in crate::parley_text::shape) edge: u32,
    /// The number of the first letter that is shaped again,
    pub(in crate::parley_text::shape) from: u32,
    /// and of the one after the last.
    pub(in crate::parley_text::shape) until: u32,
    /// How wide the space is at the edge,
    pub(in crate::parley_text::shape) advance: f32,
    /// and how much wider the line is for it.
    pub(in crate::parley_text::shape) further: f32,
}

/// The spaces of a text that line edges change, in the order of the text. Most texts have none.
#[derive(Clone, Debug)]
pub(in crate::parley_text::shape) struct EdgeSpaces(Box<[EdgeSpace]>);

impl EdgeSpaces {
    /// `None` where there are none, which takes a label the room of a pointer.
    pub(in crate::parley_text::shape) fn of(spaces: Vec<EdgeSpace>) -> Option<Box<Self>> {
        (!spaces.is_empty()).then(|| Box::new(Self(spaces.into_boxed_slice())))
    }

    /// The one before the letter `edge`.
    pub(super) fn at(&self, edge: usize) -> Option<&EdgeSpace> {
        let spaces = &self.0;
        let found = spaces.binary_search_by_key(&edge, |space| space.edge as usize);
        found.ok().map(|index| &spaces[index])
    }

    /// How much wider than among the letters any of them is at its edge, at most.
    pub(super) fn furthest(&self) -> f32 {
        let further = self.0.iter().map(|space| space.further);
        further.fold(0.0, f32::max)
    }

    /// What they hold, in bytes.
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>() + size_of_val(&*self.0)
    }
}

/// The letters of a line as Parley sets them: those shaped again at its start, the ones it took from the
/// paragraph, and those shaped again at its end, each a run that adds its own pens up.
#[derive(Clone, Copy, Debug)]
pub(super) struct RowRuns {
    /// How many letters the first has, if it is there,
    first: usize,
    /// and how many stand before the last.
    before_last: usize,
    /// How wide the space is that ends the line, where the edge changes it.
    last_space: Option<f32>,
}

impl RowRuns {
    /// Those of a line that no edge changes.
    pub(super) const ONE: Self = Self {
        first: 0,
        before_last: usize::MAX,
        last_space: None,
    };

    /// Those of a line of the letters from `start` to `end`.
    pub(super) fn between(
        start: usize,
        end: usize,
        at_start: Option<&EdgeSpace>,
        at_end: Option<&EdgeSpace>,
    ) -> Self {
        Self {
            first: at_start.map_or(0, |space| (space.until as usize).min(end) - start),
            before_last: at_end.map_or(usize::MAX, |space| {
                (space.from as usize).saturating_sub(start)
            }),
            last_space: at_end.map(|space| space.advance),
        }
    }

    /// Whether the letter `index` of the line starts one of them.
    pub(super) fn starts_at(self, index: usize) -> bool {
        index == self.first || index == self.before_last
    }

    /// The first letter of the one that holds the letter `index` of the line.
    pub(super) fn start_of_run(self, index: usize) -> usize {
        let starts = [self.before_last, self.first];
        let found = starts.into_iter().find(|&start| start <= index);
        found.unwrap_or(0)
    }

    /// The first letter of the one after the letter `index`.
    pub(super) fn next_start(self, index: usize) -> usize {
        if index < self.first {
            self.first
        } else {
            self.before_last
        }
    }

    /// The letters of the line, `letters` being what they are among the others.
    pub(super) fn letters(
        self,
        letters: &[Letter],
    ) -> impl DoubleEndedIterator<Item = Letter> + Clone + use<'_> {
        let last = letters.len().wrapping_sub(1);
        letters.iter().enumerate().map(move |(index, &letter)| {
            let of_edge = self.last_space.filter(|_| index == last);
            of_edge.map_or(letter, |advance| letter.as_wide_as(advance))
        })
    }
}
