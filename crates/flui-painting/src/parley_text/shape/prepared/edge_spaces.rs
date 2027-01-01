//! The white space that a line edge changes, found with the letters beside it shaped as a line of their own.

use std::ops::Range;

use harfrust::Buffer;
use smallvec::SmallVec;

use super::{EdgeSpace, EdgeSpaces, Letter, LetterShaper, scaled};

impl LetterShaper {
    /// The spaces of `text`, set as `letters`, that a line edge after them sets another width, and nothing
    /// beside them. The letters after those no longer say that an edge before them changes a letter.
    ///
    /// The letters Parley shapes again on either side of the edge are shaped so here
    /// (`Reshaper::measure_start` and `measure_end`). Right after [`shape`](Self::shape) of the text, whose
    /// glyphs `buffer` has still.
    pub(super) fn edge_spaces(
        &self,
        text: &str,
        letters: &mut [Letter],
        buffer: &mut Buffer,
    ) -> Option<Box<EdgeSpaces>> {
        let mut edges: SmallVec<[AfterASpace; 8]> = SmallVec::new();
        let (mut start, mut after_space) = (0, false);
        for (edge, letter) in letters.iter().enumerate() {
            let is_space = text.as_bytes()[start] == b' ';
            if after_space && !is_space && letter.is_joined() {
                edges.extend(AfterASpace::at(edge, start, text, letters));
            }
            after_space = is_space;
            start += letter.len();
        }
        for edge in &mut edges {
            edge.among = self.advance_of(buffer, edge.from..edge.edge);
        }
        let spaces = edges
            .iter()
            .filter_map(|edge| self.edge_space(edge, text, letters, buffer));
        let spaces: Vec<EdgeSpace> = spaces.collect();
        for space in &spaces {
            let letter = &mut letters[space.edge as usize];
            *letter = letter.joined(false);
        }
        EdgeSpaces::of(spaces)
    }

    /// The space before `edge` as a line that ends there has it; `None` where the edge changes more.
    fn edge_space(
        &self,
        edge: &AfterASpace,
        text: &str,
        letters: &[Letter],
        buffer: &mut Buffer,
    ) -> Option<EdgeSpace> {
        let before = self.shape(&text[edge.before.clone()], buffer)?;
        let alone = self.advance_of(buffer, 0..before.len());
        let after = self.shape(&text[edge.after.clone()], buffer)?;
        let are = |shaped: &[Letter], among: &[Letter]| {
            shaped.len() == among.len()
                && shaped.iter().zip(among).all(|(one, other)| one.is(*other))
        };
        let (space, unchanged) = before.split_last()?;
        let is_the_space_alone = space.draws_as(letters[edge.edge - 1])
            && are(unchanged, &letters[edge.from..edge.edge - 1])
            && are(&after, &letters[edge.edge..edge.until]);
        is_the_space_alone.then_some(())?;
        Some(EdgeSpace {
            edge: u32::try_from(edge.edge).ok()?,
            from: u32::try_from(edge.from).ok()?,
            until: u32::try_from(edge.until).ok()?,
            advance: space.advance(),
            further: alone - edge.among,
        })
    }

    /// How far the glyphs of `letters`, by the numbers of these in the text last shaped into `buffer`, move
    /// the pen, as Parley adds up those of a run: what follows each letter left out.
    fn advance_of(&self, buffer: &Buffer, letters: Range<usize>) -> f32 {
        let scale = self.scale();
        let glyphs = buffer.glyph_infos();
        let at = |letter: usize| glyphs.partition_point(|glyph| (glyph.cluster as usize) < letter);
        buffer.glyph_positions()[at(letters.start)..at(letters.end)]
            .iter()
            .map(|place| scaled(place.x_advance, scale))
            .sum()
    }
}

/// A line edge after a space that is kerned with the letter on the other side, and the letters that are
/// shaped again beside it, by their numbers and by their bytes.
struct AfterASpace {
    edge: usize,
    from: usize,
    until: usize,
    before: Range<usize>,
    after: Range<usize>,
    /// How far those before the edge move the pen among the others.
    among: f32,
}

impl AfterASpace {
    /// The one before the letter `edge` of `text`, which starts at the byte `start`; `None` where a line
    /// that ends there may start at a letter that is shaped again with this space.
    fn at(edge: usize, start: usize, text: &str, letters: &[Letter]) -> Option<Self> {
        let is_kept = |letter: &Letter| letter.has_glyph() && !letter.is_joined();
        let (mut from, mut first, mut in_word) = (edge, start, false);
        while from > 0 {
            from -= 1;
            first -= letters[from].len();
            let is_space = text.as_bytes()[first] == b' ';
            if is_space && in_word {
                // No farther, so that a text all of whose letters are marked is walked once.
                return None;
            }
            in_word |= !is_space;
            if is_kept(&letters[from]) {
                break;
            }
        }
        let past = letters[edge + 1..].iter().position(is_kept);
        let until = past.map_or(letters.len(), |past| edge + 1 + past);
        let after = letters[edge..until].iter().map(|letter| letter.len());
        Some(Self {
            edge,
            from,
            until,
            before: first..start,
            after: start..start + after.sum::<usize>(),
            among: 0.0,
        })
    }
}
