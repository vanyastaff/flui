//! What of a view is taken by words.

use flui_sdk::geometry::{Offset, Point, Rect};
use smallvec::SmallVec;

/// The side of a square of the view that knows what lies in it, in points: about a word's height and a
/// half, so a word is in a few, and a few are in one.
const SQUARE: f64 = 32.0;

/// Boxes that do not overlap, in a part of the plane.
#[derive(Default)]
pub(crate) struct Room {
    area: Rect<f64>,
    across: usize,
    /// Which boxes each square has something of.
    squares: Vec<SmallVec<[u32; 4]>>,
    boxes: Vec<Rect<f64>>,
}

impl Room {
    /// Nothing is taken of `area`. What was allocated is used again.
    pub(crate) fn clear(&mut self, area: Rect<f64>) {
        let squares = |length: f64| ((length / SQUARE).ceil() as usize).max(1);
        self.area = area;
        self.across = squares(area.width());
        self.squares.iter_mut().for_each(SmallVec::clear);
        self.squares
            .resize_with(self.across * squares(area.height()), SmallVec::new);
        self.boxes.clear();
    }

    fn squares_of(&self, of: Rect<f64>) -> impl Iterator<Item = usize> + use<> {
        let down = self.squares.len() / self.across.max(1);
        // A cast holds what lies past the first square to it, and the least of two what lies past the last.
        let square = |at: f64, count: usize| ((at / SQUARE) as usize).min(count.saturating_sub(1));
        let columns = square(of.left() - self.area.left(), self.across)
            ..=square(of.right() - self.area.left(), self.across);
        let rows =
            square(of.top() - self.area.top(), down)..=square(of.bottom() - self.area.top(), down);
        let across = self.across;
        rows.flat_map(move |row| columns.clone().map(move |column| row * across + column))
    }

    /// Whether all of `boxes` are free.
    pub(crate) fn has(&self, boxes: &[Rect<f64>]) -> bool {
        boxes.iter().all(|wanted| {
            self.squares_of(*wanted).all(|square| {
                (self.squares.get(square).into_iter().flatten())
                    .all(|&taken| !self.boxes[taken as usize].overlaps(wanted))
            })
        })
    }

    pub(crate) fn is_taken(&self, at: Offset<f64>) -> bool {
        let at = Point::from(at);
        let square = Rect::from_ltwh(at.x, at.y, 0.0, 0.0);
        self.squares_of(square).any(|square| {
            (self.squares.get(square).into_iter().flatten())
                .any(|&taken| self.boxes[taken as usize].contains(at))
        })
    }

    /// Takes `boxes`, which may overlap each other.
    pub(crate) fn fill(&mut self, boxes: &[Rect<f64>]) {
        for taken in boxes {
            let index = u32::try_from(self.boxes.len()).unwrap_or(u32::MAX);
            for square in self.squares_of(*taken) {
                if let Some(square) = self.squares.get_mut(square) {
                    square.push(index);
                }
            }
            self.boxes.push(*taken);
        }
    }

    /// Takes `boxes` where all are free.
    pub(crate) fn take(&mut self, boxes: &[Rect<f64>]) -> bool {
        let has = self.has(boxes);
        if has {
            self.fill(boxes);
        }
        has
    }
}
