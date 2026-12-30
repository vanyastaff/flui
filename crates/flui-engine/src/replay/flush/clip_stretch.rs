//! Which draws of one run the pipeline that reads slots draws, and which the
//! one without that code does.

use std::ops::Range;

use super::{DrawRun, DrawSegment};

/// The most pixels of draws under no slot that are drawn with the draws under
/// one beside them. The code that asks for a slot slows a fill down where it names
/// none too: over this many pixels by 16 us on an integrated card and by under 1 us on a
/// discrete one, where another draw call costs the processor 2 to 4 us.
const MAX_PLAIN_AREA: f32 = 262_144.0;

/// Consecutive draws one pipeline draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClipStretch {
    pub(super) draws: Range<usize>,
    /// Whether that pipeline reads their slots of the clip table.
    pub(super) slots: bool,
}

/// Splits draws, added in order, into the fewest stretches in which no more
/// than [`MAX_PLAIN_AREA`] of draws in a row read a slot they do not name.
#[derive(Debug)]
struct ClipSplit {
    start: usize,
    end: usize,
    /// Whether a draw since `start` names a slot.
    slots: bool,
    /// The last draws, none of which names one: the first of them, and their
    /// area.
    plain: Option<(usize, f32)>,
}

impl ClipSplit {
    fn from(start: usize) -> Self {
        Self {
            start,
            end: start,
            slots: false,
            plain: None,
        }
    }

    /// Adds a draw of `area` pixels and gives the stretch it ends, if any.
    fn add(&mut self, names_a_slot: bool, area: f32) -> Option<ClipStretch> {
        let at = self.end;
        self.end += 1;
        if names_a_slot {
            let plain = self.plain.take();
            let ends = !self.slots && plain.is_some_and(|(_, area)| area > MAX_PLAIN_AREA);
            let ended = ends.then(|| self.cut(at));
            self.slots = true;
            return ended;
        }
        let (first, before) = self.plain.unwrap_or((at, 0.0));
        self.plain = Some((first, before + area));
        let ends = self.slots && before + area > MAX_PLAIN_AREA;
        ends.then(|| self.cut(first))
    }

    /// The stretch of the draws left.
    fn finish(mut self) -> Option<ClipStretch> {
        (self.start < self.end).then(|| self.cut(self.end))
    }

    fn cut(&mut self, at: usize) -> ClipStretch {
        ClipStretch {
            draws: std::mem::replace(&mut self.start, at)..at,
            slots: std::mem::replace(&mut self.slots, false),
        }
    }
}

/// The stretches of `draws`, each whether it names a slot and its area, the
/// first of them in the place `start`.
pub(super) fn split(
    start: usize,
    mut draws: impl Iterator<Item = (bool, f32)>,
) -> impl Iterator<Item = ClipStretch> {
    let mut split = Some(ClipSplit::from(start));
    std::iter::from_fn(move || {
        for (names_a_slot, area) in draws.by_ref() {
            let ended = split.as_mut()?.add(names_a_slot, area);
            if ended.is_some() {
                return ended;
            }
        }
        split.take()?.finish()
    })
}

/// The stretches of `run`, some draws of which name a slot, where its kind has
/// a pipeline without the code of one; else the whole run, for the pipeline
/// that has it.
pub(super) fn clip_stretches<'a>(
    segment: &'a DrawSegment,
    run: &DrawRun,
) -> impl Iterator<Item = ClipStretch> + use<'a> {
    let range = run.range();
    let draw: fn(&DrawSegment, usize) -> (bool, f32) = match run {
        DrawRun::Rect(_) => |segment, at| {
            let rect = &segment.rect_batch.instances[at];
            let [_, _, width, height] = rect.bounds;
            (rect.clip_id != 0, scaled(width * height, rect.transform))
        },
        DrawRun::Shadow(_) => |segment, at| {
            let shadow = &segment.shadow_batch.instances[at];
            let [_, _, width, height] = shadow.bounds;
            (shadow.clip_id() != 0, width * height)
        },
        DrawRun::Glyph(_) => |segment, at| {
            let glyph = &segment.glyph_batch.instances[at];
            let [width, height] = glyph.size.map(f32::from);
            (glyph.clip_id() != 0, width * height)
        },
        DrawRun::PlacedGlyph(_) => |segment, at| {
            let glyph = &segment.placed_glyph_batch.instances[at];
            let [_, _, width, height] = glyph.dst_rect;
            (glyph.clip_id != 0, scaled(width * height, glyph.transform))
        },
        _ => |_, _| (true, 0.0),
    };
    split(range.start, range.map(move |at| draw(segment, at)))
}

/// `area` in the pixels it is drawn over by the linear part `transform`.
fn scaled(area: f32, [a, b, c, d]: [f32; 4]) -> f32 {
    area * (a * d - b * c).abs()
}

#[cfg(test)]
mod tests {
    use super::{MAX_PLAIN_AREA, split};

    /// Every sequence of up to seven draws, each with a slot or a small or a
    /// large one without, comes to stretches that hold each draw once and in
    /// order. A stretch that reads slots holds a draw that names one and no more
    /// than [`MAX_PLAIN_AREA`] in a row that names none; one that reads none holds
    /// no draw that names one, and is the whole run or larger than that. So no
    /// two of one kind follow each other, and none could join the next.
    ///
    /// Red-check: keep the area of the draws without a slot across one that names a
    /// slot, and draws apart add up and are cut off.
    /// ```diff
    /// src/replay/flush/clip_stretch.rs
    ///              let plain = self.plain.take();
    /// +            self.plain = plain.map(|(_, area)| (self.end, area));
    /// ```
    /// Red-check: cut with `>=` for `>`, and a draw of exactly the bound is cut off.
    /// ```diff
    /// src/replay/flush/clip_stretch.rs
    /// -        let ends = self.slots && before + area > MAX_PLAIN_AREA;
    /// +        let ends = self.slots && before + area >= MAX_PLAIN_AREA;
    /// ```
    #[test]
    fn draws_without_a_slot_are_split_off_where_they_are_large() {
        let kinds = [
            (true, 0.0),
            (false, MAX_PLAIN_AREA / 4.0),
            (false, MAX_PLAIN_AREA),
        ];
        for count in 0..=7_u32 {
            for mut code in 0..3_usize.pow(count) {
                let draws: Vec<_> = (0..count)
                    .map(|_| {
                        let kind = kinds[code % 3];
                        code /= 3;
                        kind
                    })
                    .collect();
                let stretches = split(0, draws.iter().copied()).collect::<Vec<_>>();
                let mut next = 0;
                for (place, stretch) in stretches.iter().enumerate() {
                    let what = format!("{draws:?}: {stretches:?}");
                    assert_eq!(stretch.draws.start, next, "{what}");
                    next = stretch.draws.end;
                    let held = &draws[stretch.draws.clone()];
                    let in_a_row = held
                        .split(|(named, _)| *named)
                        .map(|plain| plain.iter().map(|(_, area)| area).sum::<f32>())
                        .fold(0.0, f32::max);
                    let named = held.iter().any(|(named, _)| *named);
                    assert_eq!(stretch.slots, named, "{what}");
                    if named {
                        assert!(in_a_row <= MAX_PLAIN_AREA, "{what}");
                    } else {
                        assert!(stretches.len() == 1 || in_a_row > MAX_PLAIN_AREA, "{what}");
                    }
                    if let Some(after) = stretches.get(place + 1) {
                        assert_ne!(after.slots, stretch.slots, "{what}");
                    }
                }
                assert_eq!(next, draws.len());
            }
        }
    }
}
