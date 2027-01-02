//! Where an element of the last frame stands, and by whose doing: how far its content is off the
//! centre of the box drawn around it, what stands between it and its neighbours, and which render
//! object each part of either number comes from.
//!
//! A tree of boxes leaves the reader to find the right two and to subtract them; a picture leaves
//! them to measure it. [`PipelineOwner::standing`] answers the difference itself.
//! [`PipelineOwner::labels_off_centre`] judges by the same reading: the labels a frame shows a little off
//! the middle of their controls.
//!
//! # What is measured
//!
//! What is drawn, not what is laid out. A `Padding` or a `GestureDetector` draws nothing, so it is
//! never a box of its own here, only a cause. Each render object's drawing is read from the
//! frame's commands (`audit::backdrop::drawn_by_each`), a shadow left out, and a text counts as wide
//! as its letters and as tall as its lines. The boxes the causes are read off are the laid-out
//! ones as the window shows them ([`PipelineOwner::presented_nodes`]), every motion track at rest.
//! All of it is in the window's logical pixels.
//!
//! # Whose doing
//!
//! Going up from the content to the box around it, each parent put its child somewhere in itself,
//! so the distance between the two centres is a sum with one term for each step: the child's
//! centre from the parent's. A term belongs to the parent that placed the child. The terms add up
//! to the distance whatever stands between, a scale or a turn included, and those of no size are
//! left out. A gap between two neighbours comes apart the same way: the space each keeps at the
//! side it turns to the other, the boxes between them that draw nothing, and what is left, which
//! their common parent put there.

mod near_miss;

pub use near_miss::{NearMiss, SharedLine};

use flui_foundation::geometry::{EdgeInsets, Offset, Point, Rect};
use flui_foundation::{RenderId, SlotSet};
use flui_layer::{SceneVersion, TrackTime};
use rustc_hash::FxHashMap;

use crate::audit::backdrop::{PaintedBounds, drawn_by_each};
use crate::pipeline::PipelineOwner;
use crate::storage::RenderNode;

/// A distance under this, in logical pixels, is none: laid-out sums are off by the rounding of
/// `f32` text widths, and nobody sees a fifth of the smallest device pixel (at a ratio of 4).
const NONE: f64 = 0.05;

/// Distances closer than this, in logical pixels, are the same to the eye.
const TO_THE_EYE: f64 = 0.5;

/// The most neighbours a [`Spacing`] holds on either side of the element.
const MAX_BESIDE: usize = 8;

/// Where an element stands ([`PipelineOwner::standing`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Standing {
    /// The box of what the element draws, or its own where it draws nothing.
    pub rect: Rect,
    /// How it stands to the other element asked about, or, where none was, how its content stands
    /// to the box drawn around it. `None` for one that draws nothing.
    pub placement: Option<RelativePlacement>,
    /// Its neighbours from left to right, where it has some.
    pub row: Option<Spacing>,
    /// Its neighbours from top to bottom, where it has some.
    pub column: Option<Spacing>,
}

/// How one box stands to another.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RelativePlacement {
    /// Whose drawing it is: the render object, or the lowest one over all of it.
    pub content: RenderId,
    /// The box of that drawing.
    pub rect: Rect,
    /// The render object it stands against.
    pub against: RenderId,
    /// The box of that one.
    pub around: Rect,
    /// How far inside each edge of `around` the same edge of `rect` is; negative past it.
    pub insets: EdgeInsets,
    /// How far the centre of `rect` is from the centre of `around`: right and down.
    pub off_centre: Offset,
    /// What [`Self::off_centre`] is the sum of, each part once for the object that made it, from
    /// `content` up.
    pub shifts: Vec<Shift>,
    /// How far below the middle of its lines the middle of a text's letters is, from the capitals
    /// to the baseline. A text centred by its lines stands this much off to the eye. `None` for
    /// what is no single text.
    pub letters_below: Option<f64>,
}

/// A part of a distance, and who made it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a cause and its share are all there is"
)]
pub struct Shift {
    /// The render object that placed its child, or its own drawing, there.
    pub by: RenderId,
    /// How far, right and down.
    pub offset: Offset,
}

/// Neighbours in a line, each drawn, and what stands between them.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Spacing {
    /// The render object that holds them.
    pub parent: RenderId,
    /// The neighbours in order, the element among them: each as the render object that names it
    /// on the committed semantics tree, `None` where nothing in it does.
    pub items: Vec<Option<RenderId>>,
    /// Which of them holds the element.
    pub at: usize,
    /// The gaps between them, one fewer than there are items.
    pub gaps: Vec<Gap>,
    /// The size more than half of the gaps have; `None` where no size does.
    pub usual: Option<f64>,
}

/// What stands between two neighbours.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Gap {
    /// How far apart they are drawn; negative where one is drawn over the other.
    pub size: f64,
    /// What the size is the sum of, each part once for the object that made it.
    pub parts: Vec<GapPart>,
}

impl Gap {
    /// Whether it differs to the eye from a gap of `size`.
    #[must_use]
    fn differs_from(&self, size: f64) -> bool {
        (self.size - size).abs() > TO_THE_EYE
    }
}

/// A part of a gap, and who made it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a cause and its share are all there is"
)]
pub struct GapPart {
    /// The render object that keeps the space.
    pub by: RenderId,
    /// How much of it.
    pub size: f64,
}

impl PipelineOwner {
    /// Where the last frame shows `of`, and by whose doing (module docs): against `to`, or against
    /// the box drawn around it where `to` is `None`. `version` is the scene of that frame.
    ///
    /// Reads the committed layout and `version`; changes nothing.
    ///
    /// # Errors
    ///
    /// The one of the two the last frame does not show: it is gone, left out of the paint, drawn at
    /// no opacity, or waits for its layout. `of` where `version` holds no frame of this owner.
    ///
    /// # Panics
    ///
    /// When a render object does as it is asked how it paints
    /// ([`Self::presented_nodes`]).
    pub fn standing(
        &self,
        version: &SceneVersion,
        of: RenderId,
        to: Option<RenderId>,
    ) -> Result<Standing, RenderId> {
        let drawn = self
            .scene_frame_node()
            .and_then(|frame| drawn_by_each(version, frame))
            .ok_or(of)?;
        let frame_drawing = FrameDrawing::read(self, &drawn);
        for id in [Some(of), to].into_iter().flatten() {
            if !frame_drawing.shows(id) {
                return Err(id);
            }
        }
        let relative_placement = match to {
            Some(to) => Some(frame_drawing.against(of, to)),
            None => frame_drawing.content_of(of),
        };
        let neighbours = frame_drawing.neighbours(of);
        let named = neighbours.as_ref().map(|_| self.nodes_with_semantics());
        let spacing = |side: Side| {
            let (neighbours, named) = (neighbours.as_ref()?, named.as_ref()?);
            frame_drawing.spacing(self, neighbours, side, named)
        };
        Ok(Standing {
            rect: frame_drawing.outer(of),
            placement: relative_placement,
            row: spacing(Side::Across),
            column: spacing(Side::Down),
        })
    }
}

/// A label off by no more than this, in logical pixels, stands where an odd pixel or a border at one
/// edge put it.
const ODD_PIXEL: f64 = 1.0;

/// A label further off than this, in logical pixels, stands there on purpose: at the top of a tall tile,
/// over a second line.
const MEANT: f64 = 4.0;

impl PipelineOwner {
    /// The labels of `controls` that the last frame shows a little off the middle of the height of
    /// the box drawn around them, each with its control: what a fixed height does to a text it does
    /// not centre. `version` is the scene of that frame; `None` where it holds no frame of this owner.
    ///
    /// A label is judged where the control shows one text and nothing else, upright, and a box is
    /// drawn around it, by the control or by what the control fills: words with no box of
    /// their own have no middle a person sees. It is off where both its lines and its letters
    /// ([`RelativePlacement::letters_below`]) are, to the same side, by more than a pixel: one a
    /// person moved until its letters stood in the middle is not. Off by more than 4 pixels it is
    /// taken for meant. Both limits are in the label's own pixels, so a control shown scaled is
    /// judged as at rest. Left and right are not judged, since buttons keep more room beside an
    /// icon than beside the words on purpose.
    ///
    /// Reads the committed layout and `version`; changes nothing.
    ///
    /// # Panics
    ///
    /// When a render object does as it is asked how it paints
    /// ([`Self::presented_nodes`]).
    #[must_use]
    pub fn labels_off_centre(
        &self,
        version: &SceneVersion,
        controls: impl IntoIterator<Item = RenderId>,
    ) -> Option<Vec<(RenderId, RelativePlacement)>> {
        let frame = self.scene_frame_node()?;
        version.node(frame)?;
        let mut controls = controls.into_iter().peekable();
        if controls.peek().is_none() {
            return Some(Vec::new());
        }
        let drawn = drawn_by_each(version, frame)?;
        let frame_drawing = FrameDrawing::read(self, &drawn);
        let is_off = |placement: &RelativePlacement| {
            let text = drawn.get(&placement.content);
            let (Some(letters_below), Some(scale)) =
                (placement.letters_below, text.and_then(|text| text.upright))
            else {
                return false;
            };
            let lines = placement.off_centre.dy / scale;
            let letters = lines + letters_below / scale;
            lines.abs() <= MEANT
                && lines.abs().min(letters.abs()) > ODD_PIXEL + NONE
                && lines * letters > 0.0
        };
        Some(
            controls
                .filter(|&control| frame_drawing.shows(control))
                .filter_map(|control| Some((control, frame_drawing.content_in_its_box(control)?)))
                .filter(|(_, relative_placement)| is_off(relative_placement))
                .collect(),
        )
    }
}

/// The two directions neighbours stand in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// From left to right.
    Across,
    /// From top to bottom.
    Down,
}

impl Side {
    /// Where `rect` starts and ends in this direction.
    fn span(self, rect: Rect) -> (f64, f64) {
        match self {
            Self::Across => (rect.left(), rect.right()),
            Self::Down => (rect.top(), rect.bottom()),
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Across => Self::Down,
            Self::Down => Self::Across,
        }
    }
}

/// Which end of a box.
#[derive(Debug, Clone, Copy)]
enum End {
    First,
    Last,
}

/// One render object of the frame.
struct ShownNode {
    parent: Option<RenderId>,
    /// Its laid-out box as the window shows it.
    rect: Rect,
    /// The children the frame shows, in paint order.
    children: Vec<RenderId>,
    /// Whether it is at some opacity.
    is_shown: bool,
    /// Whether it is the page of a popup.
    is_popup: bool,
    /// The box its parent clips it to.
    clip: Option<Rect>,
    /// What it draws itself.
    own: Option<Rect>,
    /// Whether [`Self::own`] is a box around what is drawn below it: a button's fill is, the thumb
    /// a scroll bar draws over its list is not.
    is_frame: bool,
    /// What it and all below it draw; `None` where nothing is drawn.
    drawing: Option<Drawing>,
}

impl ShownNode {
    /// What its parent lets be seen of [`Self::drawing`]: of a list the rows in its viewport. The
    /// clips above that are left aside, so a button scrolled half out of view is still whole.
    fn drawing_in_clip(&self) -> Option<Drawing> {
        let drawing = self.drawing?;
        let Some(clip) = self.clip else {
            return Some(drawing);
        };
        let within = |rect: Rect| rect.intersect(&clip).filter(|rect| !rect.is_empty());
        Some(Drawing {
            outer: within(drawing.outer)?,
            content: within(drawing.content)?,
            ..drawing
        })
    }

    /// Whether its parent lets all of its drawing be seen.
    fn is_whole(&self) -> bool {
        let seen = self.drawing_in_clip().map(|drawing| drawing.outer);
        seen == self.drawing.map(|drawing| drawing.outer)
    }
}

/// What a render object and all below it draw.
#[derive(Clone, Copy)]
struct Drawing {
    /// Its own drawing where it has one, else the box of what is drawn below: what a neighbour
    /// is seen to stand next to.
    outer: Rect,
    /// The box of the drawings that hold no other: the letters on a button, not its fill.
    content: Rect,
    /// The object that draws all of `content`, or the lowest one over all that do.
    holds_content: RenderId,
}

/// The objects a neighbour is looked for among.
struct Neighbours {
    parent: RenderId,
    /// The child of `parent` that is the element or holds it.
    own: RenderId,
    /// The children of `parent` that are drawn.
    items: Vec<RenderId>,
}

/// A frame as it is shown, with what each render object draws.
struct FrameDrawing<'d> {
    /// Every object of the frame, each before those below it.
    order: Vec<RenderId>,
    nodes: FxHashMap<RenderId, ShownNode>,
    drawn: &'d FxHashMap<RenderId, PaintedBounds>,
}

impl<'d> FrameDrawing<'d> {
    fn read(owner: &PipelineOwner, drawn: &'d FxHashMap<RenderId, PaintedBounds>) -> Self {
        let presented = owner.presented_nodes(TrackTime::REST);
        let mut nodes: FxHashMap<RenderId, ShownNode> = FxHashMap::default();
        for node in &presented {
            // What stands under a group at no opacity is at none either, but for a popup. The
            // group is kept as what is above one.
            let is_shown = node.opacity > 0.0;
            let is_popup = owner
                .render_tree()
                .get(node.id)
                .is_some_and(RenderNode::is_popup_boundary);
            if is_shown && let Some(parent) = node.parent.and_then(|id| nodes.get_mut(&id)) {
                parent.children.push(node.id);
            }
            let own = drawn.get(&node.id).filter(|_| is_shown).and_then(|drawn| {
                let everywhere = drawn.floods.then_some(node.rect);
                everywhere
                    .into_iter()
                    .chain(drawn.rect())
                    .reduce(|all, next| all.union(&next))
            });
            let clip = node
                .parent
                .and_then(|parent| owner.clip_on_child(parent, node.slot));
            nodes.insert(
                node.id,
                ShownNode {
                    parent: node.parent,
                    rect: node.rect,
                    children: Vec::new(),
                    is_shown,
                    is_popup,
                    clip,
                    own,
                    is_frame: false,
                    drawing: None,
                },
            );
        }
        // A node comes before its descendants, so from the end each is met after all of them.
        for id in presented.iter().rev().map(|node| node.id) {
            let Some(node) = nodes.get(&id) else {
                continue;
            };
            let below = node
                .children
                .iter()
                .filter_map(|child| nodes.get(child))
                // A popup stands on a surface of its own: a menu is no part of its button.
                .filter(|child| !child.is_popup)
                .filter_map(ShownNode::drawing_in_clip)
                .reduce(|all, next| Drawing {
                    outer: all.outer.union(&next.outer),
                    content: all.content.union(&next.content),
                    holds_content: id,
                });
            let is_text = drawn.get(&id).is_some_and(PaintedBounds::is_text);
            let is_frame = !is_text
                && node
                    .own
                    .zip(below)
                    .is_some_and(|(own, below)| is_around(own, below.outer));
            let drawing = match (node.own, below) {
                (Some(outer), Some(below)) if is_frame => Some(Drawing { outer, ..below }),
                // The words beside an icon in one text, a scroll view and its thumb.
                (Some(own), Some(below)) => Some(Drawing {
                    outer: own.union(&below.outer),
                    content: own.union(&below.content),
                    holds_content: id,
                }),
                (Some(own), None) => Some(Drawing {
                    outer: own,
                    content: own,
                    holds_content: id,
                }),
                (None, below) => below,
            };
            if let Some(node) = nodes.get_mut(&id) {
                node.is_frame = is_frame;
                node.drawing = drawing;
            }
        }
        Self {
            order: presented.iter().map(|node| node.id).collect(),
            nodes,
            drawn,
        }
    }

    fn node(&self, id: RenderId) -> &ShownNode {
        self.nodes
            .get(&id)
            .expect("BUG: only an object the frame shows is asked about")
    }

    fn shows(&self, id: RenderId) -> bool {
        self.nodes.get(&id).is_some_and(|node| node.is_shown)
    }

    /// `id` and every object above it, going up.
    fn upward(&self, id: RenderId) -> impl Iterator<Item = RenderId> + '_ {
        std::iter::successors(Some(id), |&id| self.node(id).parent)
    }

    /// The box `id` draws around what is below it.
    fn frame(&self, id: RenderId) -> Option<Rect> {
        let node = self.node(id);
        node.own.filter(|_| node.is_frame)
    }

    /// The children of `id` that are drawn beside it, not on a popup.
    fn drawn_children(&self, id: RenderId) -> impl Iterator<Item = RenderId> + '_ {
        self.node(id).children.iter().copied().filter(|&child| {
            let child = self.node(child);
            child.drawing.is_some() && !child.is_popup
        })
    }

    /// The box `id` is seen as.
    fn outer(&self, id: RenderId) -> Rect {
        let node = self.node(id);
        node.drawing.map_or(node.rect, |drawing| drawing.outer)
    }

    /// The box `id` is seen as by `inside`, which may be a part of it: one that draws nothing
    /// itself is its laid-out box then, since what is drawn in it is no frame of its own part.
    fn box_around(&self, id: RenderId, inside: RenderId) -> Rect {
        let holds_it = id != inside && self.upward(inside).any(|above| above == id);
        if holds_it {
            self.frame(id).unwrap_or(self.node(id).rect)
        } else {
            self.outer(id)
        }
    }

    /// How the content of `of` stands to the box drawn around it: the nearest drawing above the
    /// content, or `of`'s own box where that comes first. The content of what is no larger than it
    /// stands to what is drawn around it outside.
    fn content_of(&self, of: RenderId) -> Option<RelativePlacement> {
        let drawing = self.node(of).drawing?;
        let content = drawing.holds_content;
        // One that draws a part of the content is not the box around it; one that only holds it
        // may be.
        let node = self.node(content);
        let draws_it = node.own.is_some() && !node.is_frame;
        let mut against = None;
        for id in self.upward(content).skip(usize::from(draws_it)) {
            against = Some(id);
            if self.frame(id).is_some() || self.node(id).is_popup {
                break;
            }
            if id == of && !is_same(self.node(of).rect, drawing.content) {
                break;
            }
        }
        let against = against?;
        let around = self.frame(against).unwrap_or(self.node(against).rect);
        Some(self.placed(content, drawing.content, against, around))
    }

    /// How what `control` shows stands to the box a person sees it in: the nearest one drawn around
    /// it and under it, by the control or below, or above by what the control fills. A focus ring is
    /// drawn over the control and is there only for a while, and a page around one button is no part
    /// of it. `None` where the control shows nothing or stands in no such box.
    fn content_in_its_box(&self, control: RenderId) -> Option<RelativePlacement> {
        let drawing = self.node(control).drawing?;
        let content = drawing.holds_content;
        let place = self.drawn.get(&content)?.place;
        let (against, around) = self
            .upward(content)
            .take_while(|&id| !self.node(id).is_popup)
            .filter(|id| self.drawn.get(id).is_some_and(|drawn| drawn.place < place))
            .find_map(|id| Some((id, self.frame(id)?)))?;
        let is_its_own = self.upward(against).any(|id| id == control)
            || is_same(around, self.node(control).rect);
        is_its_own.then(|| self.placed(content, drawing.content, against, around))
    }

    /// How the box of `of` stands to the box of `to`.
    fn against(&self, of: RenderId, to: RenderId) -> RelativePlacement {
        self.placed(of, self.box_around(of, to), to, self.box_around(to, of))
    }

    fn placed(
        &self,
        content: RenderId,
        rect: Rect,
        against: RenderId,
        around: Rect,
    ) -> RelativePlacement {
        let mut shifts = Vec::new();
        let above: SlotSet<RenderId> = self.upward(against).collect();
        let common = self
            .upward(content)
            .find(|&id| above.contains(id))
            .expect("BUG: the objects of one frame have its root above them");
        self.climb(content, rect.center(), common, 1.0, &mut shifts);
        self.climb(against, around.center(), common, -1.0, &mut shifts);
        shifts.retain(|shift| shift.offset.dx.abs() >= NONE || shift.offset.dy.abs() >= NONE);
        let letters = (self.node(content).own == Some(rect))
            .then(|| self.drawn.get(&content)?.letters)
            .flatten();
        RelativePlacement {
            content,
            rect,
            against,
            around,
            insets: EdgeInsets {
                top: rect.top() - around.top(),
                right: around.right() - rect.right(),
                bottom: around.bottom() - rect.bottom(),
                left: rect.left() - around.left(),
            },
            off_centre: from_to(around.center(), rect.center()),
            shifts,
            letters_below: letters.map(|letters| letters.center().y - rect.center().y),
        }
    }

    /// Adds to `shifts`, `times` over, what stands between `start`, a point `id` draws, and the
    /// centre of the box of `top`, which is `id` or above it.
    fn climb(
        &self,
        id: RenderId,
        start: Point,
        top: RenderId,
        times: f64,
        shifts: &mut Vec<Shift>,
    ) {
        let mut add = |by: RenderId, offset: Offset| {
            let offset = Offset::new(offset.dx * times, offset.dy * times);
            match shifts.iter_mut().find(|shift| shift.by == by) {
                Some(shift) => {
                    shift.offset =
                        Offset::new(shift.offset.dx + offset.dx, shift.offset.dy + offset.dy);
                }
                None => shifts.push(Shift { by, offset }),
            }
        };
        let mut at = self.node(id).rect.center();
        add(id, from_to(at, start));
        for above in self.upward(id).take_while(|&id| id != top) {
            let Some(parent) = self.node(above).parent else {
                break;
            };
            let centre = self.node(parent).rect.center();
            add(parent, from_to(centre, at));
            at = centre;
        }
    }

    /// The nearest objects above `of` whose drawn children stand beside one another, one of them
    /// `of` or around it; the search ends at the box drawn around it, whose content is one thing.
    fn neighbours(&self, of: RenderId) -> Option<Neighbours> {
        for own in self.upward(of) {
            let parent = self.node(own).parent?;
            let items: Vec<RenderId> = self.drawn_children(parent).collect();
            let neighbours = Neighbours { parent, own, items };
            if [Side::Across, Side::Down]
                .into_iter()
                .any(|side| self.line(&neighbours, side).len() > 1)
            {
                return Some(neighbours);
            }
            if self.frame(parent).is_some() || self.node(parent).is_popup {
                return None;
            }
        }
        None
    }

    /// The neighbours that stand in one line with the element in the direction `side`, in order,
    /// itself among them: those level with it that do not lie over it.
    fn line(&self, neighbours: &Neighbours, side: Side) -> Vec<RenderId> {
        let own = self.outer(neighbours.own);
        let is_apart = |rect: Rect| {
            let ((start, end), (first, last)) = (side.span(own), side.span(rect));
            first >= end - TO_THE_EYE || last <= start + TO_THE_EYE
        };
        let mut line: Vec<RenderId> = neighbours
            .items
            .iter()
            .copied()
            .filter(|&item| {
                let rect = self.outer(item);
                item == neighbours.own || (is_level(side, own, rect) && is_apart(rect))
            })
            .collect();
        line.sort_by(|&a, &b| {
            let start = |id| side.span(self.outer(id)).0;
            start(a).total_cmp(&start(b))
        });
        line
    }

    fn spacing(
        &self,
        owner: &PipelineOwner,
        neighbours: &Neighbours,
        side: Side,
        named: &SlotSet<RenderId>,
    ) -> Option<Spacing> {
        let line = self.line(neighbours, side);
        let at = line.iter().position(|&item| item == neighbours.own)?;
        let first = at.saturating_sub(MAX_BESIDE);
        let line = &line[first..line.len().min(at + MAX_BESIDE + 1)];
        if line.len() < 2 {
            return None;
        }
        let gaps: Vec<Gap> = line
            .windows(2)
            .map(|pair| self.gap(neighbours.parent, (pair[0], pair[1]), side))
            .collect();
        Some(Spacing {
            parent: neighbours.parent,
            items: line
                .iter()
                .map(|&item| owner.first_element_under(item, named))
                .collect(),
            at: at - first,
            usual: usual(&gaps),
            gaps,
        })
    }

    /// The gap in the direction `side` between `before` and `after`, children of `parent`.
    fn gap(&self, parent: RenderId, (before, after): (RenderId, RenderId), side: Side) -> Gap {
        let end = |rect| side.span(rect).1;
        let start = |rect| side.span(rect).0;
        let mut parts = Vec::new();
        self.space_within(before, side, End::Last, &mut parts);
        let pair = (self.node(before).rect, self.node(after).rect);
        let (from, until) = (end(pair.0), start(pair.1));
        // What stands between the two and draws nothing keeps its own length. One that runs under
        // either of them, a layer over all of a stack, keeps nothing apart.
        let mut kept: Vec<(RenderId, Rect)> = self
            .node(parent)
            .children
            .iter()
            .map(|&child| (child, self.node(child)))
            .filter(|(_, node)| node.drawing.is_none() && !node.is_popup)
            .map(|(child, node)| (child, node.rect))
            .filter(|&(_, rect)| start(rect) >= from - NONE && end(rect) <= until + NONE)
            .filter(|&(_, rect)| is_level(side, pair.0, rect) || is_level(side, pair.1, rect))
            .collect();
        kept.sort_by(|a, b| start(a.1).total_cmp(&start(b.1)));
        let (mut at, mut left) = (from, until - from);
        for (by, rect) in kept {
            let size = end(rect) - start(rect).max(at);
            if size > 0.0 {
                parts.push(GapPart { by, size });
                left -= size;
                at = end(rect);
            }
        }
        parts.push(GapPart {
            by: parent,
            size: left,
        });
        self.space_within(after, side, End::First, &mut parts);
        parts.retain(|part| part.size.abs() >= NONE);
        Gap {
            size: start(self.outer(after)) - end(self.outer(before)),
            parts,
        }
    }

    /// Adds the space `id` and the objects in it keep between its box and its drawing, at the end
    /// `at` of the direction `side`.
    fn space_within(&self, id: RenderId, side: Side, at: End, parts: &mut Vec<GapPart>) {
        let inside = |outer: Rect, inner: Rect| match at {
            End::First => side.span(inner).0 - side.span(outer).0,
            End::Last => side.span(outer).1 - side.span(inner).1,
        };
        let mut id = id;
        loop {
            let node = self.node(id);
            let mut drawn = self.drawn_children(id);
            let within = match (node.own, drawn.next(), drawn.next()) {
                // A viewport shows a part of what is in it, so what is in it does not say where that ends.
                (None, Some(only), None) if self.node(only).is_whole() => Some(only),
                _ => None,
            };
            let inner = within.map_or_else(|| self.outer(id), |only| self.node(only).rect);
            parts.push(GapPart {
                by: id,
                size: inside(node.rect, inner),
            });
            let Some(only) = within else { return };
            id = only;
        }
    }
}

/// Whether `a` and `b` are one box to the eye.
fn is_same(a: Rect, b: Rect) -> bool {
    [Side::Across, Side::Down].into_iter().all(|side| {
        let ((start, end), (first, last)) = (side.span(a), side.span(b));
        (start - first).abs() < NONE && (end - last).abs() < NONE
    })
}

/// Whether `own` is a box drawn around `content`: it holds its middle and is no strip of it. A
/// content may run past its box, as a label too long for its button does.
fn is_around(own: Rect, content: Rect) -> bool {
    let middle = content.center();
    let holds_the_middle = own.left() <= middle.x
        && middle.x <= own.right()
        && own.top() <= middle.y
        && middle.y <= own.bottom();
    holds_the_middle
        && own.width() * 2.0 >= content.width()
        && own.height() * 2.0 >= content.height()
}

/// Whether `a` and `b` stand level where things follow one another in the direction `side`: they
/// share half of the shorter one's extent across it. One with no extent, as a spacer has, is level
/// with what it stands beside.
fn is_level(side: Side, a: Rect, b: Rect) -> bool {
    let ((start, end), (first, last)) = (side.other().span(a), side.other().span(b));
    end.min(last) - start.max(first) >= (end - start).min(last - first) / 2.0
}

/// How far `to` is from `from`.
fn from_to(from: Point, to: Point) -> Offset {
    Offset::new(to.x - from.x, to.y - from.y)
}

/// The size more than half of `gaps` have.
fn usual(gaps: &[Gap]) -> Option<f64> {
    gaps.iter().map(|gap| gap.size).find(|&size| {
        let alike = gaps.iter().filter(|gap| !gap.differs_from(size)).count();
        alike * 2 > gaps.len()
    })
}
