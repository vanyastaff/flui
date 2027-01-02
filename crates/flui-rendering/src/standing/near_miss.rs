//! Neighbours that nearly line up: a heading two pixels left of the text under it.
//!
//! Two neighbours line up where one of the lines they can share is one line for both: of two under each
//! other the left edge, the middle or the right edge; of two beside each other the top, the middle, the
//! bottom, or the baseline of their texts. Which of them was meant is not asked: sharing one is enough.
//! Of three and more in a line, one that shares none with any of them, while two others share a line it is
//! off by no more than [`MEANT`] pixels, is one somebody meant to line up.
//!
//! That is asked where the parent lined them up: its box shares an edge or the middle with those of the two,
//! and what stands in the boxes is off. A `Row` on the baseline and a `Stack` that puts each child at a place of
//! its own, as the points of a chart are, lined up nothing else. Distances are judged in the parent's own
//! pixels, so a screen shown small is judged as at rest.

use flui_foundation::geometry::Rect;
use flui_foundation::{RenderId, SlotSet};
use flui_layer::SceneVersion;

use super::{End, FrameDrawing, GapPart, MAX_BESIDE, MEANT, NONE, Side, TO_THE_EYE};
use crate::audit::backdrop::drawn_by_each;
use crate::pipeline::PipelineOwner;

/// The line two neighbours nearly share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SharedLine {
    /// Their left edges.
    Left,
    /// The middles of their widths.
    MiddleAcross,
    /// Their right edges.
    Right,
    /// Their tops.
    Top,
    /// The middles of their heights.
    MiddleDown,
    /// Their bottoms.
    Bottom,
    /// The baselines of their texts.
    Baseline,
}

/// A neighbour that nearly lines up with the one before it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct NearMiss {
    /// The one that is off, as a render object that names it on the semantics tree: itself or the first in
    /// it that does, else the nearest around it. `None` where nothing does.
    pub element: Option<RenderId>,
    /// The line that is nearest to being shared.
    pub line: SharedLine,
    /// How far off it is, in the logical pixels of the parent: right or down where positive.
    pub off: f64,
    /// Who put it there: what the objects in it keep before that line, less what those of the neighbour do,
    /// and what the parent of the two adds. For a [`SharedLine::Baseline`] without that last, which is the
    /// height of the letters as well.
    pub parts: Vec<GapPart>,
}

impl PipelineOwner {
    /// The neighbours of the last frame that nearly line up (module docs), in tree order. `version` is
    /// the scene of that frame; `None` where it holds no frame of this owner.
    ///
    /// Reads the committed layout and `version`; changes nothing.
    ///
    /// # Panics
    ///
    /// As [`Self::standing`].
    #[must_use]
    pub fn near_misses(&self, version: &SceneVersion) -> Option<Vec<NearMiss>> {
        let drawn = drawn_by_each(version, self.scene_frame_node()?)?;
        let frame_drawing = FrameDrawing::read(self, &drawn);
        let named = self.nodes_with_semantics();
        let cut =
            [Side::Down, Side::Across].map(|side| (side, frame_drawing.cut_across(side.other())));
        let mut found = Vec::new();
        for &id in &frame_drawing.order {
            if !frame_drawing.shows(id) {
                continue;
            }
            let items: Vec<RenderId> = frame_drawing.drawn_children(id).collect();
            if items.len() <= SHARED_BY {
                continue;
            }
            for (side, cut) in &cut {
                let runs = frame_drawing.runs(&items, *side);
                if runs.is_empty() {
                    continue;
                }
                let Some(scale) = self.shown_scale(id) else {
                    continue;
                };
                for run in runs {
                    for (off, beside, line, by) in
                        frame_drawing.off_the_line(&run, *side, (scale, cut))
                    {
                        found.push(NearMiss {
                            element: self
                                .first_element_under(off, &named)
                                .or_else(|| self.element_of(off, &named)),
                            line,
                            off: by / scale,
                            parts: (frame_drawing
                                .parts_of_the_miss(id, (off, beside), *side, line, by)
                                .into_iter())
                            .map(|part| GapPart {
                                size: part.size / scale,
                                ..part
                            })
                            .collect(),
                        });
                    }
                }
            }
        }
        Some(found)
    }
}

/// How many neighbours have to share a line before one that nearly does is told of: one comes near another
/// by chance, as the middles of two texts do.
const SHARED_BY: usize = 2;

/// The lines a box can share with its neighbours, each with its name.
type Lines = [Option<(SharedLine, f64)>; 4];

impl FrameDrawing<'_> {
    /// The objects that show an edge a clip made in the direction `side`, themselves or in them: of a list
    /// scrolled on, where its rows end says how far it is scrolled.
    fn cut_across(&self, side: Side) -> SlotSet<RenderId> {
        let mut cut: SlotSet<RenderId> = SlotSet::default();
        for &id in &self.order {
            let node = self.node(id);
            let (Some(whole), seen) = (node.drawing, node.drawing_in_clip()) else {
                continue;
            };
            if seen.is_some_and(|seen| side.span(seen.outer) == side.span(whole.outer)) {
                continue;
            }
            for above in self.upward(id) {
                if !cut.insert(above) {
                    break;
                }
            }
        }
        cut
    }

    /// The rows of `items` that follow one another in the direction `side`, those of three and more.
    fn runs(&self, items: &[RenderId], side: Side) -> Vec<Vec<RenderId>> {
        let mut order = items.to_vec();
        let span = |id| side.span(self.outer(id));
        order.sort_by(|&a, &b| span(a).0.total_cmp(&span(b).0));
        let mut runs = order
            .chunk_by(|&before, &after| {
                span(after).0 >= span(before).1 - TO_THE_EYE
                    && super::is_level(side, self.outer(before), self.outer(after))
            })
            .map(<[RenderId]>::to_vec)
            .collect::<Vec<_>>();
        runs.retain(|run| run.len() > SHARED_BY);
        runs
    }

    /// The items of `run` that share no line with the others and nearly share one that [`SHARED_BY`] of
    /// them do, of the [`MAX_BESIDE`] on either side: each with the nearest of those, the line, and how far off it is.
    /// `scale` is what a pixel of their parent is shown as; those of `cut` share no line.
    fn off_the_line(
        &self,
        run: &[RenderId],
        side: Side,
        (scale, cut): (f64, &SlotSet<RenderId>),
    ) -> Vec<(RenderId, RenderId, SharedLine, f64)> {
        let lines: Vec<Lines> = (run.iter())
            .map(|&id| {
                if cut.contains(id) {
                    [None; 4]
                } else {
                    self.lines(id, side)
                }
            })
            .collect();
        let boxes: Vec<(f64, f64)> = (run.iter())
            .map(|&id| side.other().span(self.box_of_drawing(id)))
            .collect();
        let placed: Vec<(f64, f64)> = (run.iter())
            .map(|&id| side.other().span(self.node(id).rect))
            .collect();
        let is_one = |a: f64, b: f64| (a - b).abs() <= TO_THE_EYE * scale;
        let share_a_line = |one: (f64, f64), other: (f64, f64)| {
            is_one(one.0, other.0)
                || is_one(one.1, other.1)
                || is_one(one.0 + one.1, other.0 + other.1)
        };
        let mut off = Vec::new();
        for (at, own) in lines.iter().enumerate() {
            let first = at.saturating_sub(MAX_BESIDE);
            let near = first..lines.len().min(at + MAX_BESIDE + 1);
            let others = || {
                (near.clone())
                    .filter(|&other| other != at)
                    .map(|other| (other, &lines[other]))
            };
            let distance = |other: &Lines, nth: usize| Some(own[nth]?.1 - other[nth]?.1);
            // Letters and strokes keep a little room in their boxes, or leave them: boxes that line up do.
            let shares = others().any(|(other, lines)| {
                (0..own.len()).any(|nth| distance(lines, nth).is_some_and(|off| is_one(off, 0.0)))
                    || share_a_line(boxes[other], boxes[at])
            });
            if shares {
                continue;
            }
            let nearest = (0..own.len())
                .filter_map(|nth| {
                    let (name, _) = own[nth]?;
                    let (beside, by) = others()
                        .filter_map(|(other, lines)| Some((other, distance(lines, nth)?)))
                        .filter(|(_, by)| by.abs() <= MEANT * scale)
                        .min_by_key(|&(other, _)| other.abs_diff(at))?;
                    let mut sharing = others()
                        .filter(|&(other, _)| share_a_line(placed[other], placed[at]))
                        .map(|(_, lines)| lines)
                        .filter(|lines| distance(lines, nth).is_some_and(|off| is_one(off, by)));
                    let first = sharing.next()?;
                    // The middle of boxes of one width is no line of its own: their edges are.
                    let is_line = match name {
                        SharedLine::MiddleAcross | SharedLine::MiddleDown => sharing.any(|lines| {
                            let (Some(one), Some(other)) = (lines[0], first[0]) else {
                                return false;
                            };
                            !is_one(one.1, other.1)
                        }),
                        _ => sharing.next().is_some(),
                    };
                    is_line.then_some((run[at], run[beside], name, by))
                })
                .min_by(|a, b| a.3.abs().total_cmp(&b.3.abs()));
            off.extend(nearest);
        }
        off
    }

    /// The parts of `by`, how far `off` is from the `line` that `beside`, its neighbour in `parent` in the
    /// direction `side`, stands on.
    fn parts_of_the_miss(
        &self,
        parent: RenderId,
        (off, beside): (RenderId, RenderId),
        side: Side,
        line: SharedLine,
        by: f64,
    ) -> Vec<GapPart> {
        // What is kept before an edge moves it on, what is kept after it moves it back.
        let ends: &[(End, f64)] = match line {
            SharedLine::Left | SharedLine::Top | SharedLine::Baseline => &[(End::First, 1.0)],
            SharedLine::Right | SharedLine::Bottom => &[(End::Last, -1.0)],
            SharedLine::MiddleAcross | SharedLine::MiddleDown => {
                &[(End::First, 0.5), (End::Last, -0.5)]
            }
        };
        let mut parts = Vec::new();
        for &(end, share) in ends {
            for (id, share) in [(off, share), (beside, -share)] {
                let mut kept = Vec::new();
                self.space_within(id, side.other(), end, &mut kept);
                parts.extend(kept.into_iter().map(|part| GapPart {
                    size: part.size * share,
                    ..part
                }));
            }
        }
        if line != SharedLine::Baseline {
            let within: f64 = parts.iter().map(|part| part.size).sum();
            parts.push(GapPart {
                by: parent,
                size: by - within,
            });
        }
        parts.retain(|part| part.size.abs() >= NONE);
        parts
    }

    /// The box of the lowest object that holds all `id` shows: what was put in its place, with the room its
    /// letters or strokes keep in it.
    fn box_of_drawing(&self, id: RenderId) -> Rect {
        let mut at = id;
        while self.node(at).own.is_none()
            && let mut drawn = self.drawn_children(at)
            && let (Some(only), None) = (drawn.next(), drawn.next())
        {
            at = only;
        }
        self.node(at).rect
    }

    /// Where the lines of `id` stand that neighbours in the direction `side` may share.
    fn lines(&self, id: RenderId, side: Side) -> Lines {
        let (start, end) = side.other().span(self.outer(id));
        let middle = f64::midpoint(start, end);
        match side {
            Side::Down => [
                Some((SharedLine::Left, start)),
                Some((SharedLine::MiddleAcross, middle)),
                Some((SharedLine::Right, end)),
                None,
            ],
            Side::Across => {
                let baseline = || {
                    let content = self.node(id).drawing?.holds_content;
                    let letters = self.drawn.get(&content)?.letters?;
                    Some((SharedLine::Baseline, letters.bottom()))
                };
                [
                    Some((SharedLine::Top, start)),
                    Some((SharedLine::MiddleDown, middle)),
                    Some((SharedLine::Bottom, end)),
                    baseline(),
                ]
            }
        }
    }
}
