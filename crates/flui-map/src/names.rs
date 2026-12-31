//! The names a tile has: over places, and along streets whose pieces are one line again.

use std::sync::Arc;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

/// The most names one pick takes out of a tile. A district of Paris has 1300 streets.
const NAMES: usize = 8192;
/// A name longer than this, in bytes, is no name.
const LETTERS: usize = 160;
/// The most points of streets one pick takes out of a tile.
const POINTS: usize = 1 << 16;
/// How many pieces that meet in one place may go on in each other.
const MEET: usize = 8;

/// One name.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Name {
    pub(crate) says: Arc<str>,
    /// Those with a greater one go first.
    pub(crate) rank: f64,
    /// One point, or the line the name goes along, in points of the tile.
    pub(crate) points: Box<[[f32; 2]]>,
    /// The least and the greatest of them.
    within: [[f32; 2]; 2],
    /// How long its line is.
    pub(crate) length: f32,
}

impl Name {
    /// The corners of the box its line lies in, going round.
    pub(crate) fn corners(&self) -> [[f32; 2]; 4] {
        let [[left, top], [right, bottom]] = self.within;
        [[left, top], [right, top], [right, bottom], [left, bottom]]
    }

    pub(crate) fn held_bytes(&self) -> usize {
        // Two counts stand before the text.
        size_of::<Self>() + size_of_val(&*self.points) + self.says.len() + 16
    }
}

/// The pieces of the lines of one name.
#[derive(Default)]
struct Street {
    rank: f64,
    pieces: Vec<Vec<[f32; 2]>>,
}

/// Collects the names of a tile.
#[derive(Default)]
pub(crate) struct Names<'t> {
    places: Vec<Name>,
    streets: FxHashMap<&'t str, Street>,
    pieces: usize,
    points: usize,
}

impl<'t> Names<'t> {
    fn has_room_for(&self, says: &str) -> bool {
        says.len() <= LETTERS && self.places.len() + self.pieces < NAMES
    }

    /// A name over `point`, which another tile has where it is not in this one.
    pub(crate) fn at(&mut self, says: &'t str, rank: f64, point: [f32; 2]) {
        let is_in = point.iter().all(|at| (0.0..crate::cut::SIDE).contains(at));
        if is_in && self.has_room_for(says) {
            self.places.push(Name {
                says: says.into(),
                rank,
                points: [point].into(),
                within: [point, point],
                length: 0.0,
            });
        }
    }

    /// A name along `piece`, which may be a part of a longer line.
    pub(crate) fn along(&mut self, says: &'t str, rank: f64, piece: &[[f32; 2]]) {
        if piece.len() < 2 || !self.has_room_for(says) || self.points + piece.len() > POINTS {
            return;
        }
        let mut piece = piece.to_vec();
        piece.dedup();
        if piece.len() > 1 {
            self.pieces += 1;
            self.points += piece.len();
            let street = self.streets.entry(says).or_default();
            street.rank = street.rank.max(rank);
            street.pieces.push(piece);
        }
    }

    /// All of them. It waits for `after` with how much was done since the last time.
    pub(crate) async fn finish(self, mut after: impl AsyncFnMut(usize)) -> Box<[Name]> {
        let mut names = self.places;
        for (says, street) in self.streets {
            after(street.pieces.iter().map(Vec::len).sum()).await;
            let says: Arc<str> = says.into();
            names.extend(joined(street.pieces).into_iter().map(|line| {
                Name {
                    says: Arc::clone(&says),
                    rank: street.rank,
                    within: line.iter().fold([line[0], line[0]], |[least, most], at| {
                        [
                            [least[0].min(at[0]), least[1].min(at[1])],
                            [most[0].max(at[0]), most[1].max(at[1])],
                        ]
                    }),
                    length: (line.windows(2))
                        .map(|pair| (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]))
                        .sum(),
                    points: line.into(),
                }
            }));
        }
        names.into()
    }
}

/// Where a piece ends, by the bits of the place.
fn key(point: [f32; 2]) -> [u32; 2] {
    // Zero is one place with either sign.
    point.map(|at| (at + 0.0).to_bits())
}

/// `pieces` joined where one ends at another, the straightest way on where more than two do.
fn joined(mut pieces: Vec<Vec<[f32; 2]>>) -> Vec<Vec<[f32; 2]>> {
    if pieces.len() < 2 {
        return pieces;
    }
    let mut ends: FxHashMap<[u32; 2], SmallVec<[usize; 4]>> = FxHashMap::default();
    for (at, piece) in pieces.iter().enumerate() {
        for end in [piece[0], piece[piece.len() - 1]] {
            let here = ends.entry(key(end)).or_default();
            if here.len() < MEET {
                here.push(at);
            }
        }
    }
    let mut lines = Vec::new();
    for first in 0..pieces.len() {
        let mut line = std::mem::take(&mut pieces[first]);
        if line.is_empty() {
            continue;
        }
        // On from its end, and then from its beginning.
        for _ in 0..2 {
            while let Some(next) = next_of(&line, &mut ends, &pieces) {
                let mut piece = std::mem::take(&mut pieces[next]);
                if Some(&piece[0]) != line.last() {
                    piece.reverse();
                }
                line.extend_from_slice(&piece[1..]);
            }
            line.reverse();
        }
        lines.push(line);
    }
    lines
}

/// The piece that goes on where `line` ends, with the least of a turn, and with less than a right angle.
fn next_of(
    line: &[[f32; 2]],
    ends: &mut FxHashMap<[u32; 2], SmallVec<[usize; 4]>>,
    pieces: &[Vec<[f32; 2]>],
) -> Option<usize> {
    let &[.., before, end] = line else {
        return None;
    };
    let here = ends.get_mut(&key(end))?;
    here.retain(|at| !pieces[*at].is_empty());
    let way = |from: [f32; 2], to: [f32; 2]| {
        let (x, y) = (to[0] - from[0], to[1] - from[1]);
        let length = x.hypot(y).max(f32::MIN_POSITIVE);
        [x / length, y / length]
    };
    let own = way(before, end);
    let straight = |&at: &usize| {
        let piece = &pieces[at];
        let next = if piece[0] == end {
            piece[1]
        } else {
            piece[piece.len() - 2]
        };
        let on = way(end, next);
        own[0].mul_add(on[0], own[1] * on[1])
    };
    here.iter()
        .map(|at| (*at, straight(at)))
        .filter(|(_, straight)| *straight > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::at_once;

    fn finished(names: Names<'_>) -> Vec<Name> {
        let mut names = at_once(names.finish(async |_| {})).into_vec();
        names.sort_by(|a, b| (&a.says, b.points.len()).cmp(&(&b.says, a.points.len())));
        names
    }

    /// A street comes in pieces, each its own way round, and a crossing of two of one name does not
    /// send it round the corner.
    ///
    /// Red-check: any piece that begins there goes on.
    /// ```diff
    /// src/names.rs
    /// -        .max_by(|a, b| a.1.total_cmp(&b.1))
    /// +        .min_by(|a, b| a.1.total_cmp(&b.1))
    /// ```
    #[test]
    fn the_pieces_of_a_street_are_one_line() {
        let mut names = Names::default();
        let long = "Rua Augusta";
        for piece in [
            [[100.0, 0.0], [200.0, 10.0]],
            [[100.0, 0.0], [0.0, 0.0]],
            [[250.0, 90.0], [200.0, 10.0]],
            [[200.0, 10.0], [300.0, 20.0]],
        ] {
            names.along(long, 0.0, &piece);
        }
        names.along("Rossio", 0.0, &[[300.0, 20.0], [400.0, 30.0]]);
        let names = finished(names);
        let says: Vec<_> = names
            .iter()
            .map(|name| (&*name.says, &*name.points))
            .collect();
        let whole = [[300.0, 20.0], [200.0, 10.0], [100.0, 0.0], [0.0, 0.0]];
        let back: Vec<_> = whole.iter().rev().copied().collect();
        assert_eq!(says.len(), 3, "{says:?}");
        assert_eq!(says[0].0, "Rossio");
        assert!(says[1].1 == whole || says[1].1 == back, "{says:?}");
        assert_eq!(says[2].1.len(), 2);
    }

    /// A ring of pieces ends where it began, and what a server sends too much of is bounded.
    #[test]
    fn names_are_bounded() {
        let mut names = Names::default();
        let corners = [[0.0, 0.0], [9.0, 0.0], [9.0, 9.0], [4.5, 15.0], [0.0, 9.0]];
        for (from, to) in corners.iter().zip(corners.iter().cycle().skip(1)) {
            names.along("Rotunda", 0.0, &[*from, *to]);
        }
        let ring = finished(names);
        assert!(ring.len() < corners.len(), "{ring:?}");
        let mut names = Names::default();
        let line: Vec<_> = (0..1000).map(|at| [at as f32, 0.0]).collect();
        for _ in 0..100 {
            names.along("Estrada", 0.0, &line);
        }
        let points: usize = finished(names).iter().map(|name| name.points.len()).sum();
        assert!((POINTS - 1000..=POINTS).contains(&points), "{points}");
        let mut names = Names::default();
        let long = "a".repeat(LETTERS + 1);
        names.at(&long, 0.0, [1.0, 1.0]);
        names.at("past the edge", 0.0, [512.0, 1.0]);
        for at in 0..NAMES + 5 {
            // All of them meet in one place.
            names.along("Praça", 0.0, &[[0.0, 0.0], [1.0, at as f32]]);
        }
        let names = finished(names);
        assert!(
            (NAMES / 2..=NAMES).contains(&names.len()),
            "{}",
            names.len()
        );
    }
}
