//! How far a painted subtree's ink reaches, and the subtrees the walk leaves out because a
//! clip hides all of it.
//!
//! A parent with several children paints a child only when the child may show inside the clips
//! the content has open around it. What the child's subtree draws is known from its last walk, a
//! paint or a measure: each returns the [`Reach`] of the subtree, and [`ReachCache`] keeps it by
//! child. The kept reach holds while the subtree owes no paint work, which the child's own
//! flags say: a mark for paint walks up from the marked node to its repaint boundary, and a
//! layout reaches a node only through its parent's. What a subtree can change without such a
//! mark is not a reach the cache keeps: [`Reach::Pinned`].
//!
//! The clips are the ones the content's own fragments open (`FragmentScope::Clip`), which
//! change only when their render object is painted again. A clip a render object declares as
//! an effect can be replaced by a composited-layer update without a paint, so it hides nothing
//! from the walk.

use flui_foundation::RenderId;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Offset, Point, Rect};
use flui_painting::DamageExtent;
use flui_painting::paint::Clip;
use smallvec::SmallVec;

use super::own_reach::{OwnEffects, OwnReach};
use crate::context::FragmentScope;
use crate::traits::PaintClip;

/// What a clip must leave of the content's space for a subtree to show: its ink and the
/// pixel around it that the renderer's antialiased edge covers. That pixel is a device
/// pixel, and never less than a logical one of the content.
///
/// How wide a device pixel is depends on what scales the content. The walk knows the pixel
/// ratio and the transforms its own fragments record ([`Self::under`]). It does not know a
/// transform a render object declares as an effect, which a composited-layer update replaces
/// without a paint: below one the edge is [`Self::UNMEASURED`]. Nor does it know a scale the
/// scene applies above the content: under one below 1 a device pixel is wider than this
/// edge (`docs/gaps.md`, "A clip in a node's own content under an ancestor's scale below
/// 1").
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Edge(f64);

impl Edge {
    /// The edge where no measure holds: every clip is as wide as the plane, so it hides
    /// only a subtree that draws nothing.
    pub(super) const UNMEASURED: Self = Self(f64::INFINITY);

    /// The edge of content painted at `ratio` device pixels to a logical pixel.
    pub(super) fn at(ratio: DevicePixelRatio) -> Self {
        Self((1.0 / ratio.get()).max(1.0))
    }

    /// The side of a device pixel in the units of the content.
    pub(super) const fn get(self) -> f64 {
        self.0
    }

    /// The edge as [`ReachCache`] keeps it. Two edges less than an `f32` step apart are kept
    /// as one: no pixel tells them apart.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "rounded to the nearest `f32`, or to infinity as `UNMEASURED` is"
    )]
    fn kept(self) -> f32 {
        self.0 as f32
    }

    /// The edge below `matrix`, a transform the paint records around what follows: as far as a
    /// pixel of this edge reaches along either axis below it, which under a turn is up to √2 times
    /// what the least scale says. A transform that enlarges leaves the edge as it is, and one
    /// that is not affine in the plane, or that flattens it, leaves no measure.
    pub(super) fn under(self, matrix: &Matrix4) -> Self {
        matrix
            .pixel_reach()
            .map_or(Self::UNMEASURED, |(along_x, along_y)| {
                Self(self.0 * along_x.max(along_y).max(1.0))
            })
    }
}

/// The largest coordinate a kept reach holds. Past it the `f32`s that hold it step by more than
/// a quarter of a pixel, and the subtree is painted each time instead.
const KEPT_LIMIT: f64 = 4_000_000.0;

/// How far the ink of a painted subtree reaches, in the space of the content it was painted
/// into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reach {
    /// The subtree drew nothing.
    Nothing,
    /// Every pixel the subtree drew lies in the rect.
    Within(Rect<f64>),
    /// The subtree may draw anywhere its clips allow: a fill of the whole canvas, content
    /// under a transform.
    Unbounded,
    /// The subtree holds something the scene reads besides its pixels, or that changes
    /// without a mark for paint above it: a leader or a follower, an annotation, a paint
    /// that read its anchor. It is painted whatever the clips are.
    Pinned,
}

impl Reach {
    /// The reach of a run whose ink has the extent `extent`.
    pub(super) fn of_run(extent: Option<DamageExtent>) -> Self {
        match extent {
            None => Self::Nothing,
            Some(DamageExtent::Bounded { rect, spread }) => Self::Within(rect).grown(spread),
            Some(DamageExtent::Unbounded) => Self::Unbounded,
        }
    }

    /// Adds `other`'s reach to this one.
    pub(super) fn add(&mut self, other: Self) {
        *self = match (*self, other) {
            (Self::Pinned, _) | (_, Self::Pinned) => Self::Pinned,
            (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
            (Self::Nothing, reach) | (reach, Self::Nothing) => reach,
            (Self::Within(a), Self::Within(b)) => Self::Within(a.union(&b)),
        };
    }

    /// What of the reach shows inside a clip that shows `seen`: no other ink leaves it.
    pub(super) fn clipped_to(self, seen: Rect<f64>) -> Self {
        match self {
            Self::Nothing | Self::Pinned => self,
            Self::Unbounded => Self::Within(seen),
            // A reach that only touches the clip shows nothing in it.
            Self::Within(rect) => rect
                .intersect(&seen)
                .filter(|_| rect.overlaps(&seen))
                .map_or(Self::Nothing, Self::Within),
        }
    }

    /// The reach of ink painted at the origin of a space, in a space that space's origin
    /// sits at `offset` in: a repaint boundary's content reach at its placement.
    pub(super) fn moved_by(self, offset: Offset) -> Self {
        match self {
            Self::Within(rect) => Self::Within(rect.translate_offset(offset)),
            Self::Nothing | Self::Unbounded | Self::Pinned => self,
        }
    }

    /// The reach grown by `margin` on every side: of what a filter spreads, or of something that
    /// has to be in the scene before it shows, as a repaint boundary's layer does. A margin with
    /// no measure leaves no bound.
    pub(super) fn grown(self, margin: f64) -> Self {
        match self {
            Self::Within(rect) => {
                let grown = rect.expand(margin);
                if grown.is_finite() {
                    Self::Within(grown)
                } else {
                    Self::Unbounded
                }
            }
            Self::Nothing | Self::Unbounded | Self::Pinned => self,
        }
    }

    /// The reach under an effect that changes all its clips show, whatever is inked inside it.
    pub(super) fn filled(self) -> Self {
        match self {
            Self::Nothing | Self::Within(_) | Self::Unbounded => Self::Unbounded,
            Self::Pinned => Self::Pinned,
        }
    }

    /// The reach under a transform, which this module does not map: anything drawn may land
    /// anywhere.
    pub(super) fn transformed(self) -> Self {
        match self {
            Self::Within(_) => Self::Unbounded,
            Self::Nothing | Self::Unbounded | Self::Pinned => self,
        }
    }

    /// Whether `cull` hides all of the reach. Where no clip is open nothing is hidden, not even
    /// a subtree that drew nothing.
    pub(super) fn hidden_by(self, cull: Cull) -> bool {
        match (self, cull) {
            (Self::Pinned, _) | (_, Cull::Open) => false,
            (Self::Nothing, _) | (_, Cull::Shut) => true,
            (Self::Unbounded, _) => false,
            (Self::Within(rect), Cull::To(seen)) => !rect.overlaps(&seen),
        }
    }

    /// Whether something of the reach shows through `cull`.
    pub(super) fn shows_through(self, cull: Cull) -> bool {
        self != Self::Nothing && !self.hidden_by(cull)
    }
}

/// The part of the content's space ink shows from through the clips open around the node being
/// painted: what every one of them shows, its edge included ([`Edge`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Cull {
    /// No clip: everything painted may show.
    Open,
    /// Only what reaches into the rect shows.
    To(Rect<f64>),
    /// No point is shown by all the clips: nothing shows.
    Shut,
}

impl Cull {
    /// The cull inside a clip that shows `seen`.
    pub(super) fn clipped_to(self, seen: Rect<f64>) -> Self {
        match self {
            Self::Open => Self::To(seen),
            Self::To(open) => open
                .intersect(&seen)
                .filter(|_| open.overlaps(&seen))
                .map_or(Self::Shut, Self::To),
            Self::Shut => Self::Shut,
        }
    }

    /// The cull inside a transform: its space is not the one the clips were given in, so none
    /// of them bounds what is drawn there, but nothing drawn there shows where nothing does.
    pub(super) fn under_transform(self) -> Self {
        match self {
            Self::Open | Self::To(_) => Self::Open,
            Self::Shut => Self::Shut,
        }
    }
}

/// What a scope a fragment opens does to the reach of the ink inside it and to what stays
/// visible there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ScopeReach {
    /// The ink passes through as it is: an opacity, a clip this module does not bound.
    Through,
    /// A group whose composite changes all its clips show, with or without ink in it: it erases
    /// where it drew nothing.
    Everywhere,
    /// A clip that shows ink from this rect alone: its own, grown by the edge there.
    Clipped(Rect<f64>),
    /// The ink lands where a transform puts it.
    Transformed,
    /// The scope is read by the scene besides its pixels, or its ink is not drawn in the
    /// content's space at all (a mesh surface).
    Pinned,
}

impl ScopeReach {
    /// What the scope `scope`, opened by a node painted at `origin` where a clip's edge is
    /// `edge` wide, does.
    pub(super) fn of(scope: &FragmentScope, origin: Offset, edge: Edge) -> Self {
        match scope {
            FragmentScope::Opacity(group) if group.composite().reaches_past_its_content() => {
                Self::Everywhere
            }
            FragmentScope::Opacity(_) => Self::Through,
            FragmentScope::Clip(clip) => match clip {
                PaintClip::Rect { rect, behavior } if *behavior != Clip::None => {
                    Self::bounded(rect.translate_offset(origin), edge)
                }
                PaintClip::RRect { rrect, behavior } if *behavior != Clip::None => {
                    Self::bounded(rrect.bounds().translate_offset(origin), edge)
                }
                PaintClip::Rect { .. }
                | PaintClip::RRect { .. }
                | PaintClip::RSuperellipse { .. }
                | PaintClip::Path { .. }
                | PaintClip::PathTarget { .. } => Self::Through,
            },
            FragmentScope::ShaderMask { .. }
            | FragmentScope::BackdropFilter { .. }
            | FragmentScope::AnnotatedRegion { .. }
            | FragmentScope::Leader { .. }
            | FragmentScope::Follower(_)
            | FragmentScope::MeshSurface { .. } => Self::Pinned,
        }
    }

    /// A clip to `rect`, which bounds only where it and the edge there are finite.
    fn bounded(rect: Rect<f64>, edge: Edge) -> Self {
        let seen = rect.expand(edge.0);
        if seen.is_finite() {
            Self::Clipped(seen)
        } else {
            Self::Through
        }
    }

    /// What stays visible inside the scope, of what `outside` left.
    pub(super) fn cull(self, outside: Cull) -> Cull {
        match self {
            Self::Through | Self::Everywhere => outside,
            Self::Clipped(seen) => outside.clipped_to(seen),
            Self::Transformed => outside.under_transform(),
            // What the scene reads of the scope it reads wherever the clips are.
            Self::Pinned => Cull::Open,
        }
    }

    /// The reach, outside the scope, of ink that reached `inside` it.
    pub(super) fn close(self, inside: Reach) -> Reach {
        match self {
            Self::Through => inside,
            Self::Everywhere => inside.filled(),
            Self::Clipped(seen) => inside.clipped_to(seen),
            Self::Transformed => inside.transformed(),
            Self::Pinned => Reach::Pinned,
        }
    }
}

/// How far a fragment being replayed has reached, what of it shows, and what the clips it has
/// open leave visible: the one state both walks of a fragment carry from operation to
/// operation.
#[derive(Debug)]
pub(super) struct FragmentReach {
    drawn: Drawn,
    measurable: bool,
    cull: Cull,
    edge: Edge,
    /// What was outside each open scope: what was drawn so far and the clips around it.
    open: SmallVec<[(Drawn, Cull, Edge, ScopeReach); 4]>,
    own: OwnEffects,
    /// The clips around the node, and the edge there: what its own effects show is judged there.
    outside: (Cull, Edge),
}

/// How far the parts of a fragment drawn so far reach, in the scope they were drawn in.
#[derive(Clone, Copy, Debug)]
struct Drawn {
    /// All of them.
    all: Reach,
    /// Those that show where they were drawn: `None` while no part does.
    shown: Option<Reach>,
}

impl Drawn {
    const NOTHING: Self = Self {
        all: Reach::Nothing,
        shown: None,
    };

    fn add(&mut self, part: Self) {
        self.all.add(part.all);
        if let Some(shown) = part.shown {
            self.shown.get_or_insert(Reach::Nothing).add(shown);
        }
    }
}

impl FragmentReach {
    /// The state of a fragment replayed under the clips `cull` describes, where an edge is
    /// `edge` wide, of a node whose own effects are `own`.
    pub(super) fn new(cull: Cull, edge: Edge, own: OwnEffects) -> Self {
        let outside = (cull, edge);
        let (cull, edge) = own.inside(cull, edge);
        Self {
            drawn: Drawn::NOTHING,
            measurable: true,
            cull,
            edge,
            open: SmallVec::new(),
            own,
            outside,
        }
    }

    /// What stays visible at the operation being replayed, and how wide a clip's edge is there.
    pub(super) fn clips(&self) -> (Cull, Edge) {
        (self.cull, self.edge)
    }

    /// Adds ink that reaches `reach`, drawn where the replay stands.
    pub(super) fn add(&mut self, reach: Reach) {
        self.add_child(Walked::of(reach, self.cull));
    }

    /// Adds a child, of which a walk of it there learned `walked`.
    pub(super) fn add_child(&mut self, walked: Walked) {
        self.measurable &= walked.measurable;
        self.drawn.add(Drawn {
            all: walked.reach,
            shown: walked.shown,
        });
    }

    /// Notes that what was drawn where the replay stands is not what a measure of it draws.
    pub(super) fn only_a_paint_answers(&mut self) {
        self.measurable = false;
    }

    /// Opens `scope`, recorded by a node painted at `origin`, and answers what it does.
    pub(super) fn open_scope(&mut self, scope: &FragmentScope, origin: Offset) -> ScopeReach {
        let scope = ScopeReach::of(scope, origin, self.edge);
        self.open(scope);
        scope
    }

    /// Opens a scope that draws under `matrix`.
    pub(super) fn open_transform(&mut self, matrix: &Matrix4) {
        self.open(ScopeReach::Transformed);
        self.edge = self.edge.under(matrix);
    }

    fn open(&mut self, scope: ScopeReach) {
        let outside = std::mem::replace(&mut self.drawn, Drawn::NOTHING);
        self.open.push((outside, self.cull, self.edge, scope));
        self.cull = scope.cull(self.cull);
    }

    /// Closes the scope opened last.
    pub(super) fn close(&mut self) {
        if let Some((outside, cull, edge, scope)) = self.open.pop() {
            let inside = std::mem::replace(&mut self.drawn, outside);
            self.drawn.add(Drawn {
                all: scope.close(inside.all),
                // A scope the scene reads shows though nothing is drawn in it.
                shown: match scope {
                    ScopeReach::Pinned => Some(Reach::Pinned),
                    // It shows wherever its clips do, whatever shows of what is in it.
                    ScopeReach::Everywhere => {
                        let whole = Reach::Unbounded.shows_through(cull);
                        inside
                            .shown
                            .map(|shown| scope.close(shown))
                            .or(whole.then_some(Reach::Unbounded))
                    }
                    _ => inside.shown.map(|shown| scope.close(shown)),
                },
            });
            self.cull = cull;
            self.edge = edge;
        }
    }

    /// What the walk learned of the whole fragment. Where a paint that read its anchor draws
    /// follows the anchor and not the node.
    pub(super) fn finish(self, read_anchor: bool) -> Walked {
        debug_assert!(
            self.open.is_empty(),
            "BUG: a fragment's scopes are balanced"
        );
        let (cull, edge) = self.outside;
        let Drawn { all, shown } = self.drawn;
        let (reach, shown) = match self.own.reach {
            _ if read_anchor => (Reach::Pinned, Some(Reach::Pinned)),
            OwnReach::Ink => (all, shown),
            // The filter draws one group over one box, so what is inside it is one part. A
            // measure answers for no other box: what only a paint answers for, a boundary slotted
            // inside among it, is in the content already, and stays there.
            OwnReach::Near(step) if self.measurable => {
                let grown = all.grown(step.margin(edge.get()));
                (grown, grown.shows_through(cull).then_some(grown))
            }
            OwnReach::Near(_) | OwnReach::Moved => {
                (all.transformed(), shown.map(Reach::transformed))
            }
            OwnReach::Everywhere => {
                let filled = all.filled();
                let shows = filled.shows_through(cull).then_some(filled);
                (filled, shows.or(shown.map(Reach::filled)))
            }
        };
        Walked {
            reach,
            shown,
            measurable: self.measurable,
        }
    }
}

/// What a walk of a subtree learned of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Walked {
    /// How far its ink reaches: what every part of it drew, the parts the clips hide included.
    pub(super) reach: Reach,
    /// How far the parts of it reach that show through the clips it was walked under: some ink
    /// of its own, a repaint boundary it slotted, something the scene reads besides its
    /// pixels. `None` when no part shows, and `Some(Reach::Nothing)` when one that draws
    /// nothing stays in the scene.
    ///
    /// Decided part by part, not of `reach`: the box around two parts on either side of a clip
    /// lies in the clip, and so may the box a measure answers for a hidden part, which is wider
    /// than its ink. A `reach` the clips hide has no part that shows, so a subtree left out by
    /// the reach kept of it is one its paint would have left out (ADR-0490 §3).
    pub(super) shown: Option<Reach>,
    /// Whether a measure answers for the subtree: not when it holds a repaint boundary,
    /// whose content has to be served to be bounded, the filled box of a node whose
    /// paint panicked, or a run whose painter read back what it drew.
    pub(super) measurable: bool,
}

impl Walked {
    /// What a walk of something that reaches `reach` as a whole learned under `cull`.
    pub(super) fn of(reach: Reach, cull: Cull) -> Self {
        Self {
            reach,
            shown: reach.shows_through(cull).then_some(reach),
            measurable: true,
        }
    }

    /// The same of something no measure answers for.
    pub(super) fn painted_only(self) -> Self {
        Self {
            measurable: false,
            ..self
        }
    }
}

/// What the last walk of a child learned of it.
#[derive(Clone, Copy, Debug)]
struct Learned {
    child: RenderId,
    /// The pass that walked it.
    pass: u32,
    /// How wide the edge of a clip was where it was walked, which the child's own clips grew by.
    edge: f32,
    /// How far the child reaches, relative to where it was painted: `min.x`, `min.y`,
    /// `max.x`, `max.y`, rounded outward, with `min > max` for a child that drew nothing.
    /// `None` when no bound was learned or it was forgotten since.
    rect: Option<[f32; 4]>,
    /// Whether only a paint tells how far the child reaches: a measure answered no reach this
    /// cache holds, or would not have.
    paint_only: bool,
}

// One slot for each render object up to the last walked child.
const _: () = assert!(size_of::<Option<Learned>>() == 40);

/// What the last walk of each child learned, of the children of a parent with several.
///
/// Every walk of such a child, a measure or a paint, replaces what the one before it
/// learned ([`Self::keep`]), so nothing older than the last walk is read. Indexed by the
/// child's slot in the render tree, and checked against its id, so what was learned of a removed
/// node is not read for the node that took its slot.
#[derive(Debug, Default)]
pub(super) struct ReachCache {
    learned: Vec<Option<Learned>>,
    /// The pass being made: see [`Self::kept`].
    pass: u32,
}

impl ReachCache {
    /// Starts the next pass over what the last ones learned.
    pub(super) fn begin_pass(&mut self) {
        self.pass = self.pass.checked_add(1).unwrap_or_else(|| {
            // The numbers start over, so nothing keeps one from before.
            self.learned.clear();
            0
        });
    }

    /// Forgets every reach: the recordings they were read from are no longer the scene's.
    pub(in crate::pipeline::owner) fn clear(&mut self) {
        self.learned.clear();
    }

    /// Forgets how far `child` reaches: something below it changed without a mark that
    /// reaches it, or it is painted where no reach of it is asked for.
    pub(super) fn forget(&mut self, child: RenderId) {
        if let Some(Some(learned)) = self.learned.get_mut(child.index() as usize)
            && learned.child == child
        {
            learned.rect = None;
        }
    }

    /// Keeps what a walk of `child` at `origin` learned, where a clip's edge was `edge` wide, in
    /// place of what the last one did, and answers it with its reach as kept: widened to the
    /// `f32`s that hold it. A reach the cache does not hold is answered as it is.
    pub(super) fn keep(
        &mut self,
        child: RenderId,
        origin: Offset,
        edge: Edge,
        walked: Walked,
    ) -> Walked {
        let rect = match walked.reach {
            Reach::Nothing => Some([1.0, 1.0, 0.0, 0.0]),
            Reach::Within(rect) => {
                let local = rect.translate_offset(-origin);
                let bounded = [local.min.x, local.min.y, local.max.x, local.max.y]
                    .iter()
                    .all(|edge| edge.abs() <= KEPT_LIMIT);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "within KEPT_LIMIT, and stepped to the next `f32` toward the outside"
                )]
                bounded.then(|| {
                    [
                        (local.min.x as f32).next_down(),
                        (local.min.y as f32).next_down(),
                        (local.max.x as f32).next_up(),
                        (local.max.y as f32).next_up(),
                    ]
                })
            }
            Reach::Unbounded | Reach::Pinned => None,
        };
        let index = child.index() as usize;
        if self.learned.len() <= index {
            self.learned.resize(index + 1, None);
        }
        self.learned[index] = Some(Learned {
            child,
            pass: self.pass,
            edge: edge.kept(),
            rect,
            paint_only: !walked.measurable || rect.is_none(),
        });
        Walked {
            reach: rect.map_or(walked.reach, |rect| reach_at(rect, origin)),
            ..walked
        }
    }

    fn learned(&self, child: RenderId) -> Option<&Learned> {
        self.learned
            .get(child.index() as usize)?
            .as_ref()
            .filter(|learned| learned.child == child)
    }

    /// What a walk of `child` at `origin` under `cull`, where a clip's edge is `edge` wide, would
    /// learn, while what the last walk learned holds: `child` owes no paint work (`owes` is
    /// false), or this pass walked it already. The flag of a composited-layer update stays set
    /// until the pass commits, whatever walk served it. Where the edge is wider than it was in
    /// that walk, a transform above having shrunk or the pixel ratio fallen, the child's own
    /// clips let more through than its reach says.
    pub(super) fn kept(
        &self,
        child: RenderId,
        owes: bool,
        origin: Offset,
        cull: Cull,
        edge: Edge,
    ) -> Option<Walked> {
        let learned = self.learned(child).filter(|learned| {
            (!owes || learned.pass == self.pass) && learned.edge >= edge.kept()
        })?;
        Some(Walked {
            measurable: !learned.paint_only,
            ..Walked::of(reach_at(learned.rect?, origin), cull)
        })
    }

    /// Whether a measure of `child` is not worth its walk: the last walk found that only a
    /// paint tells how far it reaches.
    pub(super) fn is_paint_only(&self, child: RenderId) -> bool {
        self.learned(child)
            .is_some_and(|learned| learned.paint_only)
    }
}

/// The reach held as `rect` of a child painted at `origin`.
fn reach_at(rect: [f32; 4], origin: Offset) -> Reach {
    let [min_x, min_y, max_x, max_y] = rect.map(f64::from);
    if min_x > max_x {
        Reach::Nothing
    } else {
        Reach::Within(
            Rect::from_min_max(Point::new(min_x, min_y), Point::new(max_x, max_y))
                .translate_offset(origin),
        )
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::generation::Generation;

    use super::*;

    /// The edge at one device pixel to a logical pixel.
    const EDGE: Edge = Edge(1.0);

    /// The effects of a node that draws under a transform of its own.
    fn turned_by_itself() -> OwnEffects {
        let turn = flui_layer::TransformLayer::at_rest(Matrix4::rotation_z(0.5));
        OwnEffects::of(&[flui_layer::Effect::from(turn)])
    }

    /// The clip `rect` where an edge is `edge` wide, with no other clip around it.
    fn clip_at(rect: Rect<f64>, edge: Edge) -> Cull {
        ScopeReach::bounded(rect, edge).cull(Cull::Open)
    }

    /// The clip `rect` where an edge is [`EDGE`] wide.
    fn clip(rect: Rect<f64>) -> Cull {
        clip_at(rect, EDGE)
    }

    impl ReachCache {
        /// Keeps the reach a walk that no clip hides learned, and answers it as kept.
        fn keep_reach(&mut self, child: RenderId, origin: Offset, reach: Reach) -> Reach {
            self.keep(child, origin, EDGE, Walked::of(reach, Cull::Open))
                .reach
        }

        /// The reach kept of `child` at `origin`, where `cull` hides all of it.
        fn hidden(&self, child: RenderId, origin: Offset, cull: Cull) -> Option<Reach> {
            self.kept(child, false, origin, cull, EDGE)
                .map(|kept| kept.reach)
                .filter(|reach| reach.hidden_by(cull))
        }
    }

    #[test]
    fn the_edge_is_a_device_pixel_and_at_least_a_logical_one() {
        let ratio =
            |ratio: f64| Edge::at(DevicePixelRatio::try_new(ratio).expect("the ratio is in range"));
        assert_eq!(ratio(1.0), EDGE);
        assert_eq!(ratio(3.0), EDGE);
        assert_eq!(ratio(0.5), Edge(2.0));
        // Ink 1.4 logical pixels past a clip's edge shares a device pixel with it at half a
        // device pixel to a logical one, and none at one to one.
        let ink = Reach::Within(rect(0.0, 101.5, 10.0, 120.0));
        let bounds = rect(0.0, 0.0, 10.0, 100.1);
        assert!(ink.hidden_by(clip_at(bounds, ratio(1.0))));
        assert!(!ink.hidden_by(clip_at(bounds, ratio(0.5))));
    }

    fn rect(left: f64, top: f64, right: f64, bottom: f64) -> Rect<f64> {
        Rect::from_min_max(Point::new(left, top), Point::new(right, bottom))
    }

    #[test]
    fn the_edge_reads_how_far_a_turned_or_sheared_pixel_reaches() {
        // (turn in radians, x scale, y scale, how wide a pixel is across the lesser scale): the
        // turned pixel reaches `|sin| + |cos|` times that along the axis of it.
        for (turn, x, y, pixel) in [
            (0.7_f64, 0.5, 0.5, 2.0),
            (0.1, 0.5, 0.5, 2.0),
            (1.0, 0.25, 0.25, 4.0),
            (2.5, 0.8, 0.8, 1.25),
            (-0.3, 0.1, 0.1, 10.0),
            (0.7, 1.0, 1.0, 1.0),
            (0.7, 0.5, 0.25, 4.0),
            (0.7, 0.5, 4.0, 2.0),
            (0.7, 1.25, 4.0, 0.8),
            (0.0, 0.5, 0.500_000_000_1, 2.0),
            (0.7, -0.5, 0.5, 2.0),
            (0.0, 0.5, -0.25, 4.0),
        ] {
            let edge = pixel * (turn.sin().abs() + turn.cos().abs());
            let turned = EDGE.under(&(Matrix4::rotation_z(turn) * Matrix4::scaling(x, y, 1.0)));
            assert!(
                ((turned.0 - edge) / edge).abs() < 1e-13,
                "a turn of {turn} of ({x}, {y}): {turned:?}, not {edge}"
            );
        }
        // A shear, whose columns (1, 0) and (1, 1) are not at right angles, sets a pixel's two
        // sides end to end along x.
        let mut shear = Matrix4::scaling(1.0, 1.0, 1.0);
        shear.m[4] = 1.0;
        assert_eq!(EDGE.under(&shear), Edge(2.0));
        // A card turned edge-on: an f64 quarter turn's cosine is 6e-17, not 0, so a sliver of
        // the plane is left, and the edge is wider than any coordinate a kept reach holds.
        let edge_on = EDGE.under(&Matrix4::rotation_y(std::f64::consts::FRAC_PI_2));
        assert!(
            edge_on.0 > KEPT_LIMIT,
            "a quarter turn out of the plane: {edge_on:?}"
        );
    }

    #[test]
    fn the_edge_under_a_transform_is_as_much_wider_as_the_transform_shrinks() {
        assert_eq!(EDGE.under(&Matrix4::translation(30.0, -4.0, 0.0)), EDGE);
        assert_eq!(EDGE.under(&Matrix4::scaling(0.25, 0.25, 1.0)), Edge(4.0));
        assert_eq!(
            EDGE.under(&Matrix4::scaling(1.0, 0.5, 1.0)),
            Edge(2.0),
            "the axis that shrinks most decides",
        );
        assert_eq!(EDGE.under(&Matrix4::scaling(3.0, 2.0, 1.0)), EDGE);
        assert_eq!(Edge(2.0).under(&Matrix4::scaling(0.5, 0.5, 1.0)), Edge(4.0));
        assert_eq!(
            EDGE.under(&Matrix4::scaling(0.0, 1.0, 1.0)),
            Edge::UNMEASURED,
            "a transform that flattens the plane",
        );
        let rx = EDGE.under(&Matrix4::rotation_x(0.5));
        let sy = EDGE.under(&Matrix4::scaling(1.0, 0.5_f64.cos(), 1.0));
        assert!(
            (rx.0 - sy.0).abs() < 1e-12,
            "a turn out of the plane without perspective shrinks one axis: {rx:?} vs {sy:?}",
        );
        for (cell, value) in [(3, 0.001), (7, 0.001), (15, 2.0)] {
            let mut perspective = Matrix4::scaling(1.0, 1.0, 1.0);
            perspective.m[cell] = value;
            assert_eq!(
                EDGE.under(&perspective),
                Edge::UNMEASURED,
                "cell {cell} is not an affine map's"
            );
        }
        for scale in [f64::NAN, f64::INFINITY] {
            assert_eq!(
                EDGE.under(&Matrix4::scaling(scale, scale, 1.0)),
                Edge::UNMEASURED,
                "a scale of {scale}"
            );
        }
        // Nothing is hidden where no measure holds: the clip does not bound what shows.
        let far = Reach::Within(rect(0.0, 1e6, 10.0, 1e6 + 10.0));
        let bounds = rect(0.0, 0.0, 10.0, 10.0);
        assert!(far.hidden_by(clip(bounds)));
        assert_eq!(clip_at(bounds, Edge::UNMEASURED), Cull::Open);
    }

    #[test]
    fn a_child_that_drew_nothing_is_kept_as_nothing() {
        let child = RenderId::new_gen(2, Generation::FIRST);
        let mut cache = ReachCache::default();
        let origin = Offset::new(5.0, 7.0);
        assert_eq!(
            cache.keep_reach(child, origin, Reach::Nothing),
            Reach::Nothing
        );
        assert_eq!(
            cache.hidden(child, origin, clip(rect(0.0, 0.0, 10.0, 10.0))),
            Some(Reach::Nothing),
            "nothing is hidden by any clip, wherever the child is painted",
        );
    }

    #[test]
    fn what_was_learned_holds_while_nothing_is_owed_and_through_the_pass_that_learned_it() {
        let child = RenderId::new_gen(2, Generation::FIRST);
        let mut cache = ReachCache::default();
        cache.begin_pass();
        cache.keep_reach(child, Offset::ZERO, Reach::Nothing);
        let kept = |cache: &ReachCache, owes| {
            cache
                .kept(child, owes, Offset::ZERO, Cull::Open, EDGE)
                .is_some()
        };
        assert!(kept(&cache, true), "walked in this pass");
        cache.begin_pass();
        assert!(!kept(&cache, true), "changed since the pass that walked it");
        assert!(kept(&cache, false));
        cache.pass = u32::MAX;
        cache.begin_pass();
        assert!(!kept(&cache, false), "a number is not used for two passes");
    }

    #[test]
    fn a_kept_reach_answers_as_the_walk_that_learned_it() {
        let child = RenderId::new_gen(2, Generation::FIRST);
        let mut cache = ReachCache::default();
        let near = clip(rect(0.0, 0.0, 10.0, 10.0));
        let far = clip(rect(50.0, 50.0, 60.0, 60.0));
        let ink = Reach::Within(rect(0.0, 0.0, 10.0, 10.0));
        for (cull, shows) in [(near, true), (far, false)] {
            for measurable in [true, false] {
                let walked = Walked {
                    measurable,
                    ..Walked::of(ink, cull)
                };
                assert_eq!(walked.shown, shows.then_some(ink));
                let answered = cache.keep(child, Offset::ZERO, EDGE, walked);
                assert_eq!(cache.is_paint_only(child), !measurable);
                let kept = cache.kept(child, false, Offset::ZERO, cull, EDGE);
                assert_eq!(
                    kept.map(|kept| (kept.reach, kept.shown.is_some(), kept.measurable)),
                    Some((answered.reach, shows, measurable)),
                );
            }
        }
    }

    #[test]
    fn a_kept_reach_holds_where_an_edge_is_no_wider_than_where_it_was_learned() {
        let child = RenderId::new_gen(2, Generation::FIRST);
        let mut cache = ReachCache::default();
        let ink = Walked::of(Reach::Within(rect(0.0, 0.0, 10.0, 10.0)), Cull::Open);
        // An edge that no `f32` holds is kept, and found again, all the same.
        let third = EDGE.under(&Matrix4::scaling(0.3, 0.3, 1.0));
        for (learned, asked, holds) in [
            (EDGE, EDGE, true),
            (EDGE, third, false),
            (third, third, true),
            (third, EDGE, true),
            (third, Edge::UNMEASURED, false),
            (Edge::UNMEASURED, Edge::UNMEASURED, true),
        ] {
            cache.keep(child, Offset::ZERO, learned, ink);
            assert_eq!(
                cache
                    .kept(child, false, Offset::ZERO, Cull::Open, asked)
                    .is_some(),
                holds,
                "learned at {learned:?}, asked at {asked:?}"
            );
        }
    }

    #[test]
    fn a_reach_joins_and_clips_by_its_kind() {
        let a = Reach::Within(rect(0.0, 0.0, 10.0, 10.0));
        let b = Reach::Within(rect(20.0, 0.0, 30.0, 10.0));
        let joined = {
            let mut reach = a;
            reach.add(b);
            reach
        };
        assert_eq!(joined, Reach::Within(rect(0.0, 0.0, 30.0, 10.0)));
        for (mut reach, other, expected) in [
            (Reach::Nothing, a, a),
            (a, Reach::Nothing, a),
            (a, Reach::Unbounded, Reach::Unbounded),
            (Reach::Unbounded, Reach::Pinned, Reach::Pinned),
            (Reach::Pinned, a, Reach::Pinned),
        ] {
            reach.add(other);
            assert_eq!(reach, expected);
        }
        let clip = rect(5.0, 5.0, 25.0, 25.0);
        assert_eq!(
            joined.clipped_to(clip),
            Reach::Within(rect(5.0, 5.0, 25.0, 10.0))
        );
        assert_eq!(Reach::Unbounded.clipped_to(clip), Reach::Within(clip));
        assert_eq!(Reach::Pinned.clipped_to(clip), Reach::Pinned);
        assert_eq!(
            Reach::Within(rect(40.0, 40.0, 50.0, 50.0)).clipped_to(clip),
            Reach::Nothing
        );
        assert_eq!(a.transformed(), Reach::Unbounded);
        assert_eq!(Reach::Nothing.transformed(), Reach::Nothing);
        assert_eq!(Reach::Pinned.transformed(), Reach::Pinned);
    }

    #[test]
    fn a_kept_reach_is_hidden_only_by_a_clip_farther_than_the_edge() {
        let child = RenderId::new_gen(3, Generation::FIRST);
        let mut cache = ReachCache::default();
        let origin = Offset::new(0.0, 100.0);
        cache.keep_reach(child, origin, Reach::Within(rect(0.0, 100.0, 50.0, 120.0)));
        let above = clip(rect(0.0, 0.0, 50.0, 90.0));
        let near = clip(rect(0.0, 0.0, 50.0, 99.5));
        assert!(cache.hidden(child, origin, above).is_some());
        assert!(cache.hidden(child, origin, near).is_none());
        assert!(cache.hidden(child, origin, Cull::Open).is_none());
        // Painted elsewhere, the kept reach moves with the child.
        let moved = Offset::new(0.0, 0.0);
        assert!(cache.hidden(child, moved, above).is_none());
        // The node that took the slot of a removed one has no reach yet.
        let successor = RenderId::new_gen(3, Generation::LAST);
        assert!(cache.hidden(successor, origin, above).is_none());
        cache.forget(child);
        assert!(cache.hidden(child, origin, above).is_none());
    }

    #[test]
    fn a_reach_the_cache_cannot_hold_is_not_kept() {
        let child = RenderId::new_gen(0, Generation::FIRST);
        let far = clip(rect(-10.0, -10.0, -5.0, -5.0));
        for reach in [
            Reach::Unbounded,
            Reach::Pinned,
            Reach::Within(rect(0.0, 0.0, 10.0, 5_000_000.0)),
        ] {
            let mut cache = ReachCache::default();
            assert_eq!(
                cache.keep_reach(child, Offset::ZERO, reach),
                reach,
                "answered as it is"
            );
            assert!(cache.hidden(child, Offset::ZERO, far).is_none());
            assert!(cache.is_paint_only(child), "{reach:?}");
        }
        let mut cache = ReachCache::default();
        cache.keep_reach(child, Offset::ZERO, Reach::Nothing);
        assert_eq!(cache.hidden(child, Offset::ZERO, far), Some(Reach::Nothing));
    }

    #[test]
    fn clips_whose_edges_share_no_point_hide_everything() {
        // The clip `first` with the clip `second` inside it.
        let both = |first: Rect<f64>, second: Rect<f64>| {
            ScopeReach::bounded(second, EDGE).cull(clip(first))
        };
        let left = rect(0.0, 0.0, 10.0, 10.0);
        let cull = both(left, rect(50.0, 50.0, 60.0, 60.0));
        assert_eq!(cull, Cull::Shut);
        for reach in [Reach::Nothing, Reach::Within(left), Reach::Unbounded] {
            assert!(reach.hidden_by(cull), "{reach:?}");
        }
        assert!(!Reach::Pinned.hidden_by(cull));
        // The edges of two clips less than two of them apart meet between them.
        assert_eq!(
            both(left, rect(0.0, 11.5, 10.0, 20.0)),
            Cull::To(rect(-1.0, 10.5, 11.0, 11.0))
        );
        // Along either axis, whichever of the two is nearer the origin; and two that touch
        // share no pixel.
        for other in [
            rect(13.0, 0.0, 20.0, 10.0),
            rect(0.0, 14.0, 10.0, 20.0),
            rect(12.0, 0.0, 20.0, 10.0),
        ] {
            for (first, second) in [(left, other), (other, left)] {
                assert_eq!(both(first, second), Cull::Shut, "{first:?} then {second:?}");
            }
        }
        assert_eq!(cull.clipped_to(left), Cull::Shut, "a third clip opens none");
    }

    #[test]
    fn a_reach_is_hidden_by_a_clip_only_when_it_is_bounded_and_clear_of_it() {
        let ink = Reach::Within(rect(0.0, 0.0, 10.0, 10.0));
        let far = clip(rect(0.0, 11.5, 10.0, 20.0));
        let within_the_edge = clip(rect(0.0, 10.5, 10.0, 20.0));
        for (reach, cull, hidden) in [
            (ink, Cull::Open, false),
            (ink, far, true),
            (ink, clip(rect(0.0, 11.0, 10.0, 20.0)), true),
            (ink, within_the_edge, false),
            (ink, Cull::Shut, true),
            (Reach::Nothing, Cull::Open, false),
            (Reach::Nothing, far, true),
            (Reach::Unbounded, far, false),
            (Reach::Pinned, far, false),
        ] {
            assert_eq!(reach.hidden_by(cull), hidden, "{reach:?} under {cull:?}");
            let shows = !hidden && reach != Reach::Nothing;
            assert_eq!(
                reach.shows_through(cull),
                shows,
                "{reach:?} through {cull:?}"
            );
        }
    }

    /// What a walk of a fragment that draws `parts` learns under `cull`.
    fn walk_of(cull: Cull, parts: &[Reach]) -> Walked {
        let mut fragment = FragmentReach::new(cull, EDGE, OwnEffects::NONE);
        for &part in parts {
            fragment.add(part);
        }
        fragment.finish(false)
    }

    #[test]
    fn a_fragment_shows_when_one_of_its_parts_does() {
        let above = Reach::Within(rect(0.0, 0.0, 10.0, 10.0));
        let below = Reach::Within(rect(0.0, 90.0, 10.0, 100.0));
        let between = clip(rect(0.0, 40.0, 10.0, 60.0));
        let walked = walk_of(between, &[above, below]);
        assert!(!walked.reach.hidden_by(between));
        assert_eq!(
            walked.shown, None,
            "the box around the two lies in the clip, and neither part does"
        );
        let inside = Reach::Within(rect(0.0, 50.0, 10.0, 51.0));
        let walked = walk_of(between, &[above, inside]);
        assert_eq!(walked.shown, Some(inside), "the part above is not counted");
        assert_eq!(walk_of(Cull::Open, &[above]).shown, Some(above));
        assert_eq!(walk_of(Cull::Open, &[Reach::Nothing]).shown, None);
        assert_eq!(
            walk_of(Cull::Shut, &[Reach::Pinned]).shown,
            Some(Reach::Pinned)
        );
        // A child answers for itself: a boundary it slotted shows wherever its ink is.
        let mut fragment = FragmentReach::new(between, EDGE, OwnEffects::NONE);
        let slotted = Walked {
            reach: above,
            shown: Some(above),
            measurable: false,
        };
        fragment.add_child(slotted);
        assert_eq!(fragment.finish(false), slotted);
    }

    #[test]
    fn what_shows_leaves_a_scope_as_all_that_is_drawn_does() {
        let window = clip(rect(0.0, 0.0, 100.0, 50.0));
        let ink = Reach::Within(rect(0.0, 0.0, 200.0, 40.0));
        let hidden = Reach::Within(rect(0.0, 60.0, 10.0, 70.0));
        let scope = FragmentScope::Clip(PaintClip::Rect {
            rect: rect(0.0, 0.0, 20.0, 80.0),
            behavior: Clip::HardEdge,
        });
        let mut fragment = FragmentReach::new(window, EDGE, OwnEffects::NONE);
        fragment.open_scope(&scope, Offset::ZERO);
        fragment.add(ink);
        fragment.add(hidden);
        fragment.close();
        let walked = fragment.finish(false);
        assert_eq!(walked.reach, Reach::Within(rect(0.0, 0.0, 21.0, 70.0)));
        assert_eq!(
            walked.shown,
            Some(Reach::Within(rect(0.0, 0.0, 21.0, 40.0))),
            "clipped as the whole is, and without the part the window hides"
        );
        // A node that draws under a transform of its own shows somewhere there.
        let mut turned = FragmentReach::new(Cull::Open, EDGE, turned_by_itself());
        turned.add(ink);
        assert_eq!(turned.finish(false).shown, Some(Reach::Unbounded));
        // What draws nothing and stays, as a slotted boundary does, shows outside its scope too.
        let mut fragment = FragmentReach::new(Cull::Open, EDGE, OwnEffects::NONE);
        fragment.open_scope(&scope, Offset::ZERO);
        fragment.add_child(Walked {
            reach: Reach::Nothing,
            shown: Some(Reach::Nothing),
            measurable: false,
        });
        fragment.close();
        assert_eq!(fragment.finish(false).shown, Some(Reach::Nothing));
    }

    #[test]
    fn a_group_that_erases_around_itself_keeps_what_the_scene_reads_in_it() {
        use crate::traits::PaintOpacity;
        use flui_painting::paint::BlendMode;

        let group = FragmentScope::Opacity(PaintOpacity::new(1.0).with_blend(BlendMode::DstIn));
        assert_eq!(
            ScopeReach::of(&group, Offset::ZERO, EDGE),
            ScopeReach::Everywhere
        );
        let clips = FragmentScope::Clip(PaintClip::Rect {
            rect: rect(0.0, 0.0, 20.0, 20.0),
            behavior: Clip::HardEdge,
        });
        // A mask: the group in the clip that bounds it, with `part` in the group.
        let masked = |cull: Cull, part: Reach| {
            let mut fragment = FragmentReach::new(cull, EDGE, OwnEffects::NONE);
            fragment.open_scope(&clips, Offset::ZERO);
            fragment.open_scope(&group, Offset::ZERO);
            fragment.add(part);
            fragment.close();
            fragment.close();
            fragment.finish(false)
        };
        let ink = Reach::Within(rect(0.0, 0.0, 5.0, 5.0));
        let whole = Some(Reach::Within(rect(-1.0, -1.0, 21.0, 21.0)));
        let far = clip(rect(100.0, 100.0, 200.0, 200.0));
        for (cull, part, shown, why) in [
            (Cull::Open, ink, whole, "it erases around its ink"),
            (Cull::Open, Reach::Pinned, Some(Reach::Pinned), "in view"),
            (far, Reach::Pinned, Some(Reach::Pinned), "out of view"),
            (far, ink, None, "ink out of view"),
        ] {
            assert_eq!(masked(cull, part).shown, shown, "{why}");
        }
    }

    #[test]
    fn a_part_is_judged_by_the_clips_open_where_it_was_drawn() {
        let window = clip(rect(0.0, 0.0, 100.0, 50.0));
        let scope = |rect: Rect<f64>| {
            FragmentScope::Clip(PaintClip::Rect {
                rect,
                behavior: Clip::HardEdge,
            })
        };
        // Ink of the window's height under a clip that shows the space below the window.
        let ink = Reach::Within(rect(0.0, 0.0, 100.0, 100.0));
        for (origin, shows) in [(Offset::new(0.0, 60.0), false), (Offset::ZERO, true)] {
            let mut fragment = FragmentReach::new(window, EDGE, OwnEffects::NONE);
            let does = fragment.open_scope(&scope(rect(0.0, 0.0, 100.0, 40.0)), origin);
            let seen = rect(0.0, 0.0, 100.0, 40.0)
                .translate_offset(origin)
                .expand(1.0);
            assert_eq!(does, ScopeReach::Clipped(seen), "grown by the edge once");
            fragment.add(ink);
            fragment.close();
            let walked = fragment.finish(false);
            assert_eq!(walked.shown.is_some(), shows, "a clip at {origin:?}");
            assert_eq!(walked.reach.hidden_by(window), !shows);
        }
        // A scope the scene reads shows though nothing is drawn in it.
        let mut fragment = FragmentReach::new(Cull::Shut, EDGE, OwnEffects::NONE);
        let annotated = FragmentScope::AnnotatedRegion {
            value: flui_layer::AnnotationValue::new(std::sync::Arc::new(1_u8)),
            bounds: rect(0.0, 0.0, 1.0, 1.0),
        };
        assert_eq!(
            fragment.open_scope(&annotated, Offset::ZERO),
            ScopeReach::Pinned
        );
        fragment.close();
        assert_eq!(
            fragment.finish(false),
            Walked::of(Reach::Pinned, Cull::Shut)
        );
    }

    #[test]
    fn a_fragment_reaches_as_far_as_the_class_of_its_own_effects_says() {
        use flui_layer::{ColorFilterLayer, Effect, ImageFilterLayer};
        use flui_painting::paint::{BlendMode, ColorFilter, FilterLength, ImageFilter, TileMode};
        use flui_painting::styling::Color;

        const SIGMA: FilterLength = FilterLength::new(4.0);
        // Lengths of 20 and 20 are on the step of 64, and the kernel's pixel is two edges.
        const MARGIN: f64 = 66.0;
        let own = |effect: Effect| OwnEffects::of(&[effect]);
        let blur = |filter| own(ImageFilterLayer::new(filter).into());
        let near = blur(ImageFilter::blur(SIGMA));
        let tiled = blur(ImageFilter::blur_with_tile_mode(
            SIGMA,
            SIGMA,
            TileMode::Clamp,
        ));
        let tint = |mode| own(ColorFilterLayer::new(ColorFilter::mode(Color::RED, mode)).into());
        let kept = tint(BlendMode::SrcAtop);
        let filled = tint(BlendMode::SrcOver);

        let window = clip(rect(0.0, 0.0, 100.0, 50.0));
        // Ink below the window: one row the halo of its blur brings back in, one it does not.
        let at = |y: f64| Reach::Within(rect(0.0, y, 10.0, y + 10.0));
        let halo = |y: f64| {
            let grown = rect(0.0, y, 10.0, y + 10.0).expand(MARGIN);
            Reach::Within(grown)
        };
        let anywhere = Reach::Unbounded;
        for (name, own, inked, reach, shown) in [
            ("a tint of its ink", kept, at(60.0), at(60.0), None),
            (
                "a near halo",
                near,
                at(110.0),
                halo(110.0),
                Some(halo(110.0)),
            ),
            ("a far halo", near, at(120.0), halo(120.0), None),
            (
                "a blur of nothing",
                near,
                Reach::Nothing,
                Reach::Nothing,
                None,
            ),
            ("a smear", tiled, at(500.0), anywhere, Some(anywhere)),
            (
                "a smear of nothing",
                tiled,
                Reach::Nothing,
                Reach::Nothing,
                None,
            ),
            ("a fill", filled, at(500.0), anywhere, Some(anywhere)),
            (
                "a fill over nothing",
                filled,
                Reach::Nothing,
                anywhere,
                Some(anywhere),
            ),
        ] {
            let mut fragment = FragmentReach::new(window, EDGE, own);
            let open = if own.reach == OwnReach::Ink {
                window
            } else {
                Cull::Open
            };
            assert_eq!(
                fragment.clips(),
                (open, EDGE),
                "{name}: the clips inside it"
            );
            fragment.add(inked);
            let walked = fragment.finish(false);
            assert_eq!((walked.reach, walked.shown), (reach, shown), "{name}");
            assert_eq!(
                walked.reach.hidden_by(window),
                shown.is_none(),
                "{name}, measured"
            );

            // Where no clip leaves room for anything, no effect shows anything.
            let mut fragment = FragmentReach::new(Cull::Shut, EDGE, own);
            assert_eq!(fragment.clips().0, Cull::Shut, "{name}");
            fragment.add(inked);
            assert_eq!(fragment.finish(false).shown, None, "{name}, shut");
        }

        // Two runs on either side of the window are one picture under the blur, whose box it shows.
        let mut fragment = FragmentReach::new(window, EDGE, near);
        fragment.add(at(-200.0));
        fragment.add(at(200.0));
        let both = Reach::Within(rect(0.0, -200.0, 10.0, 210.0).expand(MARGIN));
        assert_eq!(fragment.finish(false).shown, Some(both));

        // What only a paint answers for is in the content, and stays there.
        let mut fragment = FragmentReach::new(window, EDGE, near);
        fragment.add_child(Walked::of(at(500.0), Cull::Open).painted_only());
        let walked = fragment.finish(false);
        assert_eq!((walked.reach, walked.shown), (anywhere, Some(anywhere)));

        // Where a device pixel has no measure, neither has the halo.
        let mut fragment = FragmentReach::new(window, Edge::UNMEASURED, near);
        fragment.add(at(500.0));
        assert_eq!(fragment.finish(false).reach, anywhere);
    }

    #[test]
    fn under_a_transform_ink_may_show_wherever_some_clip_shows_something() {
        let window = clip(rect(0.0, 0.0, 100.0, 50.0));
        let far = Reach::Within(rect(0.0, 500.0, 10.0, 510.0));
        for (outside, shown) in [
            (Cull::Open, Some(Reach::Unbounded)),
            (window, Some(Reach::Unbounded)),
            // Nothing shows there, so what is drawn under a transform there does not.
            (Cull::Shut, None),
        ] {
            let mut recorded = FragmentReach::new(outside, EDGE, OwnEffects::NONE);
            recorded.open_transform(&Matrix4::translation(5.0, 0.0, 0.0));
            recorded.add(far);
            recorded.close();
            let mut own = FragmentReach::new(outside, EDGE, turned_by_itself());
            own.add(far);
            for fragment in [recorded, own] {
                let walked = fragment.finish(false);
                assert_eq!((walked.reach, walked.shown), (Reach::Unbounded, shown));
                assert_eq!(
                    walked.reach.hidden_by(outside),
                    shown.is_none(),
                    "the reach a measure answers says the same"
                );
            }
        }
    }

    #[test]
    fn ink_or_a_clip_that_is_not_finite_bounds_nothing() {
        let endless = Rect::from_min_max(Point::new(0.0, 0.0), Point::new(f64::INFINITY, 10.0));
        assert_eq!(
            Reach::of_run(Some(DamageExtent::Bounded {
                rect: endless,
                spread: 0.0,
            })),
            Reach::Unbounded,
        );
        assert_eq!(
            Reach::of_run(Some(DamageExtent::Bounded {
                rect: rect(0.0, 0.0, 10.0, 10.0),
                spread: 2.0,
            })),
            Reach::Within(rect(-2.0, -2.0, 12.0, 12.0)),
        );
        assert_eq!(Reach::of_run(None), Reach::Nothing);
        let scope = |rect: Rect<f64>, edge: Edge| {
            ScopeReach::of(
                &FragmentScope::Clip(PaintClip::Rect {
                    rect,
                    behavior: Clip::HardEdge,
                }),
                Offset::new(0.0, 5.0),
                edge,
            )
        };
        assert_eq!(scope(endless, EDGE), ScopeReach::Through);
        let bounded = rect(0.0, 0.0, 10.0, 10.0);
        assert_eq!(scope(bounded, Edge::UNMEASURED), ScopeReach::Through);
        assert_eq!(
            scope(bounded, EDGE),
            ScopeReach::Clipped(rect(-1.0, 4.0, 11.0, 16.0)),
        );
    }

    #[test]
    fn a_reach_is_kept_up_to_the_limit_and_nothing_is_kept_as_nothing() {
        let child = RenderId::new_gen(1, Generation::FIRST);
        let far = clip(rect(-10.0, -10.0, -5.0, -5.0));
        let mut cache = ReachCache::default();
        let at_limit = Reach::Within(rect(0.0, 0.0, 10.0, KEPT_LIMIT));
        cache.keep_reach(child, Offset::ZERO, at_limit);
        assert!(cache.hidden(child, Offset::ZERO, far).is_some());
        assert!(!cache.is_paint_only(child));
        assert_eq!(
            cache.keep_reach(child, Offset::new(3.0, 4.0), Reach::Nothing),
            Reach::Nothing
        );
    }
}
