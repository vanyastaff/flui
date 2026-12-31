//! How alike two adapters drew one scene.
//!
//! Two cards that both draw a scene right differ at its edges alone: one covers a pixel the other
//! leaves, or gives it another weight. A tolerance per pixel has to be as wide as the contrast of
//! those edges, so it passes any defect. [`Likeness`] asks two narrower things instead, each of
//! which an edge answers and a defect does not (ADR-0598).

use super::diff::SizeMismatch;

/// The side of the square [`Likeness::drift`] averages over.
const WINDOW: usize = 16;

/// How far two frames of one size stand apart, by two measures that a different rounding of an
/// edge leaves small.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Likeness {
    beyond: Farthest<u8>,
    drift: Farthest<f32>,
}

/// The largest value of a measure, and the pixel it was read at: the left top one of a window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Farthest<T> {
    by: T,
    at: (u32, u32),
}

impl<T: PartialOrd> Farthest<T> {
    fn meet(&mut self, by: T, at: (usize, usize)) {
        if by > self.by {
            // A frame's sides are u32.
            let at = (at.0 as u32, at.1 as u32);
            *self = Self { by, at };
        }
    }
}

impl Likeness {
    /// Compares two tightly packed RGBA8 frames of `width` by `height` pixels.
    ///
    /// # Errors
    /// [`SizeMismatch`] when either buffer is not `width * height * 4` bytes long.
    pub fn try_of(one: &[u8], other: &[u8], width: u32, height: u32) -> Result<Self, SizeMismatch> {
        SizeMismatch::check(one, other, width, height)?;
        let (width, height) = (width as usize, height as usize);
        let (one, other) = (one.as_chunks::<4>().0, other.as_chunks::<4>().0);
        let mut beyond = Farthest::default();
        // Both ways: a line one frame lost lies within the range of the other's neighbours, where
        // the line that is left does not lie within the range of an empty ground.
        beyond_neighbours(one, other, width, height, &mut beyond);
        beyond_neighbours(other, one, width, height, &mut beyond);
        Ok(Self {
            beyond,
            drift: drift(one, other, width, height),
        })
    }

    /// The most a channel of a pixel in one frame lies outside the range the other frame has there
    /// and in the eight pixels around: a colour the other has nowhere near. An edge that falls to
    /// the other side of a pixel stays inside that range, whatever its contrast.
    #[must_use]
    pub const fn beyond(&self) -> u8 {
        self.beyond.by
    }

    /// The most a channel differs on average over any square of sixteen pixels: what moved, faded,
    /// grew, or lost its smooth edge, which a neighbour's range does not show. An edge rounded the
    /// other way here and there is a few pixels of 256.
    #[must_use]
    pub const fn drift(&self) -> f32 {
        self.drift.by
    }

    /// Whether neither measure is above what `room` leaves it.
    #[must_use]
    pub(super) fn is_within(&self, room: Room) -> bool {
        self.beyond.by <= room.beyond && self.drift.by <= room.drift
    }
}

impl Room {
    /// Why it is no limit, if it is none: nothing is within a drift that is not a number, and
    /// everything within one without an end.
    pub(super) fn refusal(self) -> Option<String> {
        (!(0.0..=255.0).contains(&self.drift))
            .then(|| format!("[likeness] drift is {}, not 0 to 255", self.drift))
    }
}

impl std::fmt::Display for Likeness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { beyond, drift } = self;
        write!(
            f,
            "{} beyond its neighbours at {:?}, {:.2} of drift in the {WINDOW} pixels from {:?}",
            beyond.by, beyond.at, drift.by, drift.at
        )
    }
}

/// How far apart two frames may stand and still be alike: the `[likeness]` table of a
/// `goldens.toml`.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Room {
    /// The most [`Likeness::beyond`] may be.
    pub(super) beyond: u8,
    /// The most [`Likeness::drift`] may be.
    pub(super) drift: f32,
}

/// How far each pixel of `frame` lies outside the range of `around` in the nine pixels about it.
fn beyond_neighbours(
    frame: &[[u8; 4]],
    around: &[[u8; 4]],
    width: usize,
    height: usize,
    farthest: &mut Farthest<u8>,
) {
    for y in 0..height {
        let rows = y.saturating_sub(1)..(y + 2).min(height);
        for x in 0..width {
            let pixel = frame[y * width + x];
            // Most of a frame is equal, and a pixel is in the range of its own place.
            if pixel == around[y * width + x] {
                continue;
            }
            let columns = x.saturating_sub(1)..(x + 2).min(width);
            let (mut low, mut high) = ([u8::MAX; 4], [u8::MIN; 4]);
            for near in rows.clone() {
                for beside in &around[near * width + columns.start..near * width + columns.end] {
                    for channel in 0..4 {
                        low[channel] = low[channel].min(beside[channel]);
                        high[channel] = high[channel].max(beside[channel]);
                    }
                }
            }
            for channel in 0..4 {
                let value = pixel[channel];
                let outside = low[channel].saturating_sub(value);
                farthest.meet(outside.max(value.saturating_sub(high[channel])), (x, y));
            }
        }
    }
}

/// The largest mean of a channel's absolute difference over a window, among all the places a window
/// has.
fn drift(one: &[[u8; 4]], other: &[[u8; 4]], width: usize, height: usize) -> Farthest<f32> {
    let mut farthest = Farthest::default();
    let (wide, tall) = (width.min(WINDOW), height.min(WINDOW));
    if wide == 0 || tall == 0 {
        return farthest;
    }
    let apart = |x: usize, y: usize, channel: usize| {
        let at = y * width + x;
        u32::from(one[at][channel].abs_diff(other[at][channel]))
    };
    // The differences of each column over the rows of the window, moved down a row at a time.
    let mut columns = vec![[0_u32; 4]; width];
    for y in 0..height {
        for (x, column) in columns.iter_mut().enumerate() {
            for (channel, sum) in column.iter_mut().enumerate() {
                *sum += apart(x, y, channel);
                if y >= tall {
                    *sum -= apart(x, y - tall, channel);
                }
            }
        }
        if y + 1 < tall {
            continue;
        }
        let mut sums = [0_u32; 4];
        for x in 0..width {
            for channel in 0..4 {
                sums[channel] += columns[x][channel];
                if x >= wide {
                    sums[channel] -= columns[x - wide][channel];
                }
            }
            if x + 1 >= wide {
                let most = sums.into_iter().max().unwrap_or(0);
                // At most 255 * 16 * 16, which an f32 holds exactly.
                let mean = most as f32 / (wide * tall) as f32;
                farthest.meet(mean, (x + 1 - wide, y + 1 - tall));
            }
        }
    }
    farthest
}

#[cfg(test)]
mod tests {
    use super::{Likeness, Room};

    const SIDE: u32 = 40;
    const ROOM: Room = Room {
        beyond: 4,
        drift: 4.0,
    };

    /// A frame whose pixels `grey` gives.
    fn frame(grey: impl Fn(u32, u32) -> u8) -> Vec<u8> {
        (0..SIDE * SIDE)
            .flat_map(|at| {
                let value = grey(at % SIDE, at / SIDE);
                [value, value, value, 255]
            })
            .collect()
    }

    fn between(one: &[u8], other: &[u8]) -> Likeness {
        let there = Likeness::try_of(one, other, SIDE, SIDE).expect("two frames of one size");
        let back = Likeness::try_of(other, one, SIDE, SIDE).expect("two frames of one size");
        assert_eq!(
            (there.beyond(), there.drift()),
            (back.beyond(), back.drift()),
            "neither frame is the measure of the other"
        );
        there
    }

    fn square(x: u32, y: u32) -> u8 {
        if (10..30).contains(&x) && (10..30).contains(&y) {
            255
        } else {
            0
        }
    }

    #[test]
    fn a_frame_is_as_itself() {
        let one = frame(square);
        let same = between(&one, &one);
        assert_eq!((same.beyond(), same.drift()), (0, 0.0));
    }

    /// Red-check: compare each pixel with its own row alone.
    /// ```diff
    /// src/pixels/likeness.rs
    /// -            let columns = x.saturating_sub(1)..(x + 2).min(width);
    /// +            let columns = x..x + 1;
    /// ```
    #[test]
    fn an_edge_rounded_the_other_way_is_alike() {
        let one = frame(square);
        // Three pixels of the edge fall to the other side of it.
        let other = frame(|x, y| {
            if x == 30 && [12, 19, 26].contains(&y) {
                255
            } else {
                square(x, y)
            }
        });
        let alike = between(&one, &other);
        assert_eq!(alike.beyond(), 0);
        assert!(alike.is_within(ROOM), "{alike}");
    }

    /// Red-check: ask in one direction alone.
    /// ```diff
    /// src/pixels/likeness.rs
    /// -        beyond_neighbours(other, one, width, height, &mut beyond);
    /// ```
    #[test]
    fn a_line_that_is_gone_is_not() {
        let one = frame(|x, _| if x == 20 { 200 } else { 0 });
        let gone = between(&one, &frame(|_, _| 0));
        assert_eq!(gone.beyond(), 200);
        assert!(!gone.is_within(ROOM));
    }

    #[test]
    fn what_moved_by_a_pixel_drifts() {
        let moved = between(&frame(square), &frame(|x, y| square(x + 1, y)));
        assert_eq!(moved.beyond(), 0, "each pixel is a neighbour's");
        // A column of sixteen on each side; the square is wider than the window.
        assert!((moved.drift() - 255.0 / 16.0).abs() < 1e-3, "{moved}");
        assert!(!moved.is_within(ROOM));
    }

    /// Red-check: let what one pixel gains pay for what another loses.
    /// ```diff
    /// src/pixels/likeness.rs
    /// -        u32::from(one[at][channel].abs_diff(other[at][channel]))
    /// +        u32::from(one[at][channel].saturating_sub(other[at][channel]))
    /// ```
    #[test]
    fn a_dot_that_moved_and_a_disc_without_its_smooth_edge_drift() {
        let dot = |left: u32| {
            frame(move |x, y| {
                if (left..left + 4).contains(&x) && (18..22).contains(&y) {
                    255
                } else {
                    0
                }
            })
        };
        let moved = between(&dot(18), &dot(19));
        assert_eq!(moved.beyond(), 0);
        assert!(!moved.is_within(ROOM), "{moved}");

        let disc = |smooth: bool| {
            frame(move |x, y| {
                let from = f32::hypot(x as f32 - 19.5, y as f32 - 19.5);
                let covered = (15.5 - from).clamp(0.0, 1.0);
                let covered = if smooth { covered } else { covered.round() };
                (covered * 255.0).round() as u8
            })
        };
        let jagged = between(&disc(true), &disc(false));
        assert!(!jagged.is_within(ROOM), "{jagged}");
    }

    #[test]
    fn the_places_are_told() {
        let mut other = frame(square);
        let at = ((5 * SIDE + 3) * 4) as usize;
        other[at] = 90;
        let told = between(&frame(square), &other).to_string();
        assert!(
            told.starts_with("90 beyond its neighbours at (3, 5)"),
            "{told}"
        );
    }

    #[test]
    fn a_frame_smaller_than_a_window_is_one() {
        let likeness = Likeness::try_of(&[10, 0, 0, 255], &[13, 0, 0, 255], 1, 1).expect("a pixel");
        assert_eq!((likeness.beyond(), likeness.drift()), (3, 3.0));
        Likeness::try_of(&[], &[], 0, 0).expect("an empty frame is as itself");
        Likeness::try_of(&[0; 4], &[0; 8], 1, 1).expect_err("a buffer of another size");
    }
}
