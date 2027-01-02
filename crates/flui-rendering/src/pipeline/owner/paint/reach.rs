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
use flui_foundation::generation::Count;
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_layer::TransformTrack;
use flui_painting::DamageExtent;
use flui_painting::paint::Clip;
use smallvec::SmallVec;

use super::child_blocks::BlockCache;
use super::node::Sight;
use super::own_reach::OwnReach;
use super::stretches::{Stretches, stands_at};
use crate::context::FragmentScope;
use crate::storage::{RenderNode, RenderTree};
use crate::traits::PaintClip;

/// How far past its own rect a clip still shows ink, in the units of the content: one, the device
/// pixel around ink that the renderer's antialiased edge covers where a unit is a pixel.
///
/// The same wherever the clip stands (ADR-0539). Under a map that shrinks, the content's own or one
/// above it, a device pixel is wider than this, and a clip's edge can share one with ink farther
/// out. That ink lies outside the clip as both were authored, so the pixel owes nothing to it.
/// Read from no map, the children a clip hides follow from the content alone: a repaint boundary
/// put between the map and the clip, or a map a composited-layer update replaces without a paint,
/// changes none of them.
const EDGE: f64 = 1.0;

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
            Some(extent) => extent.covering_rect().map_or(Self::Unbounded, Self::Within),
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
/// painted: what every one of them shows, its edge included ([`EDGE`]).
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

    /// Whether `there` shows what `self` does, within the rounding of a place in a moved space
    /// ([`stands_at`]).
    pub(super) fn stands_at(self, there: Self) -> bool {
        let corner = |point: Point<f64>| Offset::new(point.x, point.y);
        match (self, there) {
            (Self::To(here), Self::To(there)) => {
                stands_at(corner(here.min), corner(there.min))
                    && stands_at(corner(here.max), corner(there.max))
            }
            _ => self == there,
        }
    }

    /// Whether every clip shows all of what `reached` that far, with room to spare: none of its
    /// parts is hidden, whichever cull that shows all of it they are asked under.
    pub(super) fn shows_all(self, reached: Reach) -> bool {
        match (self, reached) {
            (Self::To(seen), Reach::Within(rect)) => {
                seen.min.x < rect.min.x
                    && seen.min.y < rect.min.y
                    && rect.max.x < seen.max.x
                    && rect.max.y < seen.max.y
            }
            _ => false,
        }
    }

    /// The cull inside a space whose origin sits at `offset` in this one.
    fn moved_by(self, offset: Offset) -> Self {
        match self {
            Self::To(seen) => Self::To(seen.translate_offset(offset)),
            Self::Open | Self::Shut => self,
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
    /// A clip that shows ink from this rect alone: its own, grown by [`EDGE`].
    Clipped(Rect<f64>),
    /// The ink lands where it was drawn, moved by the offset.
    Moved(Offset),
    /// The ink lands where a transform puts it.
    Transformed,
    /// The scope is read by the scene besides its pixels, or its ink is not drawn in the
    /// content's space alone (a mesh surface, a popup, what goes over the popups).
    Pinned,
}

impl ScopeReach {
    /// What the scope `scope`, opened by a node painted at `origin`, does.
    pub(super) fn of(scope: &FragmentScope, origin: Offset) -> Self {
        match scope {
            FragmentScope::Opacity(group) if group.composite().reaches_past_its_content() => {
                Self::Everywhere
            }
            FragmentScope::Opacity(_)
            | FragmentScope::Tint(_)
            | FragmentScope::Crossing(_)
            | FragmentScope::MoveMesh(_)
            | FragmentScope::MovePicture(_)
            | FragmentScope::Fade(_) => Self::Through,
            FragmentScope::Move(_) => Self::Transformed,
            FragmentScope::Clip(clip) => match clip {
                PaintClip::Rect { rect, behavior } if *behavior != Clip::None => {
                    Self::bounded(rect.translate_offset(origin))
                }
                PaintClip::RRect { rrect, behavior } if *behavior != Clip::None => {
                    Self::bounded(rrect.bounds().translate_offset(origin))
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
            | FragmentScope::Leader(_)
            | FragmentScope::Follower(_)
            | FragmentScope::MeshSurface { .. }
            | FragmentScope::Popup { .. }
            | FragmentScope::OverPopups => Self::Pinned,
        }
    }

    /// A clip to `rect`, which bounds only where it is finite.
    fn bounded(rect: Rect<f64>) -> Self {
        let seen = rect.expand(EDGE);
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
            Self::Moved(by) => outside.moved_by(-by),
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
            Self::Moved(by) => inside.moved_by(by),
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
    drawn_reach: DrawnReach,
    measurable: bool,
    /// See [`WalkReport::follows_scroll`].
    follows_scroll: bool,
    cull: Cull,
    /// What was outside each open scope: what was drawn so far and the clips around it.
    open: SmallVec<[(DrawnReach, Cull, ScopeReach); 4]>,
    own: OwnReach,
    /// The clips around the node, by which what its own effects show is judged.
    outside: Cull,
}

/// How far the parts of a fragment drawn so far reach, in the scope they were drawn in.
#[derive(Clone, Copy, Debug)]
struct DrawnReach {
    /// All of them.
    all: Reach,
    /// Those that show where they were drawn: `None` while no part does.
    shown: Option<Reach>,
}

impl DrawnReach {
    const NOTHING: Self = Self {
        all: Reach::Nothing,
        shown: None,
    };

    #[inline]
    fn add(&mut self, part: Self) {
        self.all.add(part.all);
        if let Some(shown) = part.shown {
            self.shown.get_or_insert(Reach::Nothing).add(shown);
        }
    }
}

impl FragmentReach {
    /// The state of a fragment replayed under the clips `outside` describes, of a node whose own
    /// effects are `own`.
    pub(super) fn new(outside: Cull, own: OwnReach) -> Self {
        Self {
            drawn_reach: DrawnReach::NOTHING,
            measurable: true,
            follows_scroll: false,
            cull: own.inside(outside),
            open: SmallVec::new(),
            own,
            outside,
        }
    }

    /// What stays visible at the operation being replayed.
    pub(super) fn cull(&self) -> Cull {
        self.cull
    }

    /// Adds ink that reaches `reach`, drawn where the replay stands.
    pub(super) fn add(&mut self, reach: Reach) {
        self.add_child(WalkReport::of(reach, self.cull));
    }

    /// Adds a child, of which a walk of it there learned `report`.
    pub(super) fn add_child(&mut self, report: WalkReport) {
        self.measurable &= report.measurable;
        if report.follows_scroll {
            self.depends_on_scroll();
        }
        self.drawn_reach.add(DrawnReach {
            all: report.reach,
            shown: report.shown,
        });
    }

    /// The child a walk comes to, where it is to be drawn in a space that a track moves or not
    /// (`is_scrolled`).
    pub(super) fn in_sight<'a>(
        &mut self,
        child: Sight<'a>,
        is_scrolled: bool,
    ) -> Option<(RenderId, &'a RenderNode)> {
        match child {
            Sight::InView(id, node) => Some((id, node)),
            Sight::PastTheEdge(id, node) => {
                self.depends_on_scroll();
                is_scrolled.then_some((id, node))
            }
            Sight::Nowhere => None,
        }
    }

    /// Notes that what is drawn where the replay stands is another where a track scrolls the space: a
    /// child keeps its place there, or comes in from past the edge. A space that the fragment itself
    /// moves has its own scroll, or none.
    pub(super) fn depends_on_scroll(&mut self) {
        let in_move =
            |(_, _, scope): &(DrawnReach, Cull, ScopeReach)| matches!(scope, ScopeReach::Moved(_));
        self.follows_scroll |= !self.open.iter().any(in_move);
    }

    /// Notes that what was drawn where the replay stands is not what a measure of it draws.
    pub(super) fn only_a_paint_answers(&mut self) {
        self.measurable = false;
    }

    /// Opens `scope`, recorded by a node painted at `origin`, and answers what it does.
    pub(super) fn open_scope(&mut self, scope: &FragmentScope, origin: Offset) -> ScopeReach {
        let scope = ScopeReach::of(scope, origin);
        self.open(scope);
        scope
    }

    /// Opens a scope that draws under a transform.
    pub(super) fn open_transform(&mut self) {
        self.open(ScopeReach::Transformed);
    }

    /// Opens a scope that moves what is drawn in it by `by`.
    pub(super) fn open_move(&mut self, by: Offset) {
        self.open(ScopeReach::Moved(by));
    }

    /// Opens a scope that moves what is drawn in it by `by`, and on along `track`: what that brings
    /// under the clips is shown.
    pub(super) fn open_scroll(&mut self, by: Offset, track: Option<&TransformTrack>) {
        self.open_move(by);
        if let Cull::To(seen) = &mut self.cull
            && let Some(offsets) = track.and_then(TransformTrack::scrolls_over)
        {
            *seen = Rect::from_ltrb(
                seen.left() - offsets.right(),
                seen.top() - offsets.bottom(),
                seen.right() - offsets.left(),
                seen.bottom() - offsets.top(),
            );
        }
    }

    /// Whether the scope opened last is one of [`Self::open_move`].
    pub(super) fn is_in_move(&self) -> bool {
        matches!(self.open.last(), Some((_, _, ScopeReach::Moved(_))))
    }

    fn open(&mut self, scope: ScopeReach) {
        let outside = std::mem::replace(&mut self.drawn_reach, DrawnReach::NOTHING);
        self.open.push((outside, self.cull, scope));
        self.cull = scope.cull(self.cull);
    }

    /// Closes the scope opened last.
    pub(super) fn close(&mut self) {
        if let Some((outside, cull, scope)) = self.open.pop() {
            let inside = std::mem::replace(&mut self.drawn_reach, outside);
            self.drawn_reach.add(DrawnReach {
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
        }
    }

    /// What the walk learned of the whole fragment. Where a paint that read its anchor draws
    /// follows the anchor and not the node.
    pub(super) fn finish(&self, read_anchor: bool) -> WalkReport {
        debug_assert!(
            self.open.is_empty(),
            "BUG: a fragment's scopes are balanced"
        );
        let cull = self.outside;
        let DrawnReach { all, shown } = self.drawn_reach;
        let (reach, shown) = match self.own {
            _ if read_anchor => (Reach::Pinned, Some(Reach::Pinned)),
            OwnReach::Ink => (all, shown),
            // The filter draws one group over one box, so what is inside it is one part. A
            // measure answers for no other box: what only a paint answers for, a boundary slotted
            // inside among it, is in the content already, and stays there.
            OwnReach::Near(step) if self.measurable => {
                let grown = all.grown(step.margin(EDGE));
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
        WalkReport {
            reach,
            shown,
            measurable: self.measurable,
            follows_scroll: self.follows_scroll,
        }
    }
}

/// What a walk of a subtree learned of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WalkReport {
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
    /// Whether it holds a child that keeps its place while a track scrolls the space around the subtree
    /// (ADR-0639 §4), whose layer follows that track, or a sliver past the edge that it may bring in:
    /// the stretch of the subtree is then bound to the track.
    pub(super) follows_scroll: bool,
}

impl WalkReport {
    /// What a walk of something that reaches `reach` as a whole learned under `cull`.
    pub(super) fn of(reach: Reach, cull: Cull) -> Self {
        Self {
            reach,
            shown: reach.shows_through(cull).then_some(reach),
            measurable: true,
            follows_scroll: false,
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
struct ChildReport {
    /// The child's count, whose slot is the place this stands at.
    count: Count,
    /// The pass that walked it.
    pass: u32,
    /// How far the child reaches, relative to where it was painted: `min.x`, `min.y`,
    /// `max.x`, `max.y`, rounded outward, with `min > max` for a child that drew nothing.
    /// Read through [`Self::rect`].
    edges: [f32; 4],
    /// Whether `edges` holds a bound: unset where none was learned or it was forgotten since. An
    /// `Option` around the edges would spend four bytes on this bit.
    bounded: bool,
    /// Whether only a paint tells how far the child reaches: a measure answered no reach this
    /// cache holds, or would not have.
    paint_only: bool,
}

impl ChildReport {
    fn rect(&self) -> Option<[f32; 4]> {
        self.bounded.then_some(self.edges)
    }
}

// One slot for each render object up to the last walked child.
const _: () = assert!(size_of::<Option<ChildReport>>() == 28);

/// What the last walk of each child learned, of the children of a parent with several.
///
/// Every walk of such a child, a measure or a paint, replaces what the one before it
/// learned ([`Self::keep`]), so nothing older than the last walk is read. Indexed by the
/// child's slot in the render tree, and checked against its count, so what was learned of a removed
/// node is not read for the node that took its slot. The count is enough without the seal: the cache
/// is its owner's, and every id it is asked of is one its own walk resolved (ADR-0565 §2).
#[derive(Debug, Default)]
pub(super) struct ReachCache {
    child_reports: Vec<Option<ChildReport>>,
    /// The pass being made: see [`Self::kept`].
    pass: u32,
    /// The unions of what is kept of neighbours, for the parents with many children.
    pub(super) blocks: BlockCache,
    /// What the last paint of each child left in the content.
    pub(super) stretches: Stretches,
}

impl ReachCache {
    /// Starts the next pass over what the last ones learned.
    pub(super) fn begin_pass(&mut self) {
        self.pass = self.pass.checked_add(1).unwrap_or_else(|| {
            // The numbers start over, so nothing keeps one from before.
            self.clear();
            0
        });
    }

    /// Forgets every reach: the recordings they were read from are no longer the scene's.
    pub(in crate::pipeline::owner) fn clear(&mut self) {
        self.child_reports.clear();
        self.blocks.clear();
        self.stretches.clear();
    }

    /// Forgets how far `child` reaches: something below it changed without a mark that
    /// reaches it, or it is painted where no reach of it is asked for.
    pub(super) fn forget(&mut self, child: RenderId) {
        if let Some(Some(child_report)) = self.child_reports.get_mut(child.index() as usize)
            && child_report.count == child.name().count()
        {
            child_report.bounded = false;
        }
    }

    /// Forgets how far `node` and everything above it reach: something of `node` changed, or may
    /// in this pass, without a mark for paint that reaches them.
    pub(super) fn forget_over(&mut self, tree: &RenderTree, node: RenderId) {
        self.forget(node);
        self.blocks.unsettle(node);
        self.stretches.unsettle(node);
        let mut child = node;
        while let Some(parent) = tree.parent(child) {
            self.forget(parent);
            if tree.children(parent).len() > super::child_blocks::BLOCK
                && let Some(slot) = tree.child_index(parent, child)
            {
                self.blocks.unsettle_slot(parent, slot);
            } else {
                self.blocks.unsettle(parent);
            }
            self.stretches.unsettle(parent);
            child = parent;
        }
    }

    /// Keeps what a walk of `child` at `origin` learned, in place of what the last one did, and
    /// answers it with its reach as kept: widened to the `f32`s that hold it. A reach the cache does
    /// not hold is answered as it is.
    pub(super) fn keep(
        &mut self,
        child: RenderId,
        origin: Offset,
        report: WalkReport,
    ) -> WalkReport {
        let rect = match report.reach {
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
        if self.child_reports.len() <= index {
            self.child_reports.resize(index + 1, None);
        }
        self.child_reports[index] = Some(ChildReport {
            count: child.name().count(),
            pass: self.pass,
            edges: rect.unwrap_or_default(),
            bounded: rect.is_some(),
            paint_only: !report.measurable || rect.is_none(),
        });
        WalkReport {
            reach: rect.map_or(report.reach, |rect| reach_at(rect, origin)),
            ..report
        }
    }

    fn child_report(&self, child: RenderId) -> Option<&ChildReport> {
        self.child_reports
            .get(child.index() as usize)?
            .as_ref()
            .filter(|child_report| child_report.count == child.name().count())
    }

    /// Whether what the last walk of `child` learned holds, as [`Self::kept`] reads it.
    pub(super) fn holds(&self, child: RenderId, owes: bool) -> bool {
        self.standing(child, owes)
            .is_some_and(|child_report| child_report.bounded)
    }

    /// What the last walk of `child` learned, while it holds.
    fn standing(&self, child: RenderId, owes: bool) -> Option<&ChildReport> {
        self.child_report(child)
            .filter(|child_report| !owes || child_report.pass == self.pass)
    }

    /// What a walk of `child` at `origin` under `cull` would learn, while what the last walk
    /// learned holds: `child` owes no paint work (`owes` is false), or this pass walked it already.
    /// The flag of a composited-layer update stays set until the pass commits, whatever walk served
    /// it.
    pub(super) fn kept(
        &self,
        child: RenderId,
        owes: bool,
        origin: Offset,
        cull: Cull,
    ) -> Option<WalkReport> {
        let child_report = self.standing(child, owes)?;
        Some(WalkReport {
            measurable: !child_report.paint_only,
            // It is asked of a child that is left out, which holds nothing.
            follows_scroll: false,
            ..WalkReport::of(reach_at(child_report.rect()?, origin), cull)
        })
    }

    /// Whether a measure of `child` is not worth its walk: the last walk found that only a
    /// paint tells how far it reaches.
    pub(super) fn is_paint_only(&self, child: RenderId) -> bool {
        self.child_report(child)
            .is_some_and(|child_report| child_report.paint_only)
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

    use super::*;

    /// The effects of a node that draws under a transform of its own.
    fn turned_by_itself() -> OwnReach {
        let turn = flui_layer::TransformLayer::at_rest(
            flui_foundation::geometry::Matrix4::rotation_z(0.5),
        );
        OwnReach::of(&[flui_layer::EffectLayer::from(turn)])
    }

    /// The clip `rect`, with no other clip around it.
    fn clip(rect: Rect<f64>) -> Cull {
        ScopeReach::bounded(rect).cull(Cull::Open)
    }

    impl ReachCache {
        /// Keeps the reach a walk that no clip hides learned, and answers it as kept.
        fn keep_reach(&mut self, child: RenderId, origin: Offset, reach: Reach) -> Reach {
            self.keep(child, origin, WalkReport::of(reach, Cull::Open))
                .reach
        }

        /// The reach kept of `child` at `origin`, where `cull` hides all of it.
        fn hidden(&self, child: RenderId, origin: Offset, cull: Cull) -> Option<Reach> {
            self.kept(child, false, origin, cull)
                .map(|kept| kept.reach)
                .filter(|reach| reach.hidden_by(cull))
        }
    }

    fn rect(left: f64, top: f64, right: f64, bottom: f64) -> Rect<f64> {
        Rect::from_min_max(Point::new(left, top), Point::new(right, bottom))
    }

    #[test]
    fn a_child_that_drew_nothing_is_kept_as_nothing() {
        let child = RenderId::fixture(2, Count::FIRST);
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
        let child = RenderId::fixture(2, Count::FIRST);
        let mut cache = ReachCache::default();
        cache.begin_pass();
        cache.keep_reach(child, Offset::ZERO, Reach::Nothing);
        let kept =
            |cache: &ReachCache, owes| cache.kept(child, owes, Offset::ZERO, Cull::Open).is_some();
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
        let child = RenderId::fixture(2, Count::FIRST);
        let mut cache = ReachCache::default();
        let near = clip(rect(0.0, 0.0, 10.0, 10.0));
        let far = clip(rect(50.0, 50.0, 60.0, 60.0));
        let ink = Reach::Within(rect(0.0, 0.0, 10.0, 10.0));
        for (cull, shows) in [(near, true), (far, false)] {
            for measurable in [true, false] {
                let report = WalkReport {
                    measurable,
                    ..WalkReport::of(ink, cull)
                };
                assert_eq!(report.shown, shows.then_some(ink));
                let answered = cache.keep(child, Offset::ZERO, report);
                assert_eq!(cache.is_paint_only(child), !measurable);
                let kept = cache.kept(child, false, Offset::ZERO, cull);
                assert_eq!(
                    kept.map(|kept| (kept.reach, kept.shown.is_some(), kept.measurable)),
                    Some((answered.reach, shows, measurable)),
                );
            }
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
        let child = RenderId::fixture(3, Count::FIRST);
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
        let successor = RenderId::fixture(3, Count::LAST);
        assert!(cache.hidden(successor, origin, above).is_none());
        cache.forget(child);
        assert!(cache.hidden(child, origin, above).is_none());
    }

    #[test]
    fn a_reach_the_cache_cannot_hold_is_not_kept() {
        let child = RenderId::fixture(0, Count::FIRST);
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
        let both =
            |first: Rect<f64>, second: Rect<f64>| ScopeReach::bounded(second).cull(clip(first));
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
    fn walk_of(cull: Cull, parts: &[Reach]) -> WalkReport {
        let mut fragment = FragmentReach::new(cull, OwnReach::Ink);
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
        let report = walk_of(between, &[above, below]);
        assert!(!report.reach.hidden_by(between));
        assert_eq!(
            report.shown, None,
            "the box around the two lies in the clip, and neither part does"
        );
        let inside = Reach::Within(rect(0.0, 50.0, 10.0, 51.0));
        let report = walk_of(between, &[above, inside]);
        assert_eq!(report.shown, Some(inside), "the part above is not counted");
        assert_eq!(walk_of(Cull::Open, &[above]).shown, Some(above));
        assert_eq!(walk_of(Cull::Open, &[Reach::Nothing]).shown, None);
        assert_eq!(
            walk_of(Cull::Shut, &[Reach::Pinned]).shown,
            Some(Reach::Pinned)
        );
        // A child answers for itself: a boundary it slotted shows wherever its ink is.
        let mut fragment = FragmentReach::new(between, OwnReach::Ink);
        let slotted = WalkReport {
            reach: above,
            shown: Some(above),
            measurable: false,
            follows_scroll: false,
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
        let mut fragment = FragmentReach::new(window, OwnReach::Ink);
        fragment.open_scope(&scope, Offset::ZERO);
        fragment.add(ink);
        fragment.add(hidden);
        fragment.close();
        let report = fragment.finish(false);
        assert_eq!(report.reach, Reach::Within(rect(0.0, 0.0, 21.0, 70.0)));
        assert_eq!(
            report.shown,
            Some(Reach::Within(rect(0.0, 0.0, 21.0, 40.0))),
            "clipped as the whole is, and without the part the window hides"
        );
        // A node that draws under a transform of its own shows somewhere there.
        let mut turned = FragmentReach::new(Cull::Open, turned_by_itself());
        turned.add(ink);
        assert_eq!(turned.finish(false).shown, Some(Reach::Unbounded));
        // What draws nothing and stays, as a slotted boundary does, shows outside its scope too.
        let mut fragment = FragmentReach::new(Cull::Open, OwnReach::Ink);
        fragment.open_scope(&scope, Offset::ZERO);
        fragment.add_child(WalkReport {
            reach: Reach::Nothing,
            shown: Some(Reach::Nothing),
            measurable: false,
            follows_scroll: false,
        });
        fragment.close();
        assert_eq!(fragment.finish(false).shown, Some(Reach::Nothing));
    }

    #[test]
    fn a_group_that_erases_around_itself_keeps_what_the_scene_reads_in_it() {
        use crate::traits::PaintOpacity;
        use flui_painting::paint::BlendMode;

        let group = FragmentScope::Opacity(PaintOpacity::new(1.0).with_blend(BlendMode::DstIn));
        assert_eq!(ScopeReach::of(&group, Offset::ZERO), ScopeReach::Everywhere);
        let clips = FragmentScope::Clip(PaintClip::Rect {
            rect: rect(0.0, 0.0, 20.0, 20.0),
            behavior: Clip::HardEdge,
        });
        // A mask: the group in the clip that bounds it, with `part` in the group.
        let masked = |cull: Cull, part: Reach| {
            let mut fragment = FragmentReach::new(cull, OwnReach::Ink);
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
            let mut fragment = FragmentReach::new(window, OwnReach::Ink);
            let does = fragment.open_scope(&scope(rect(0.0, 0.0, 100.0, 40.0)), origin);
            let seen = rect(0.0, 0.0, 100.0, 40.0)
                .translate_offset(origin)
                .expand(1.0);
            assert_eq!(does, ScopeReach::Clipped(seen), "grown by the edge once");
            fragment.add(ink);
            fragment.close();
            let report = fragment.finish(false);
            assert_eq!(report.shown.is_some(), shows, "a clip at {origin:?}");
            assert_eq!(report.reach.hidden_by(window), !shows);
        }
        // A scope the scene reads shows though nothing is drawn in it.
        let mut fragment = FragmentReach::new(Cull::Shut, OwnReach::Ink);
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
            WalkReport::of(Reach::Pinned, Cull::Shut)
        );
    }

    #[test]
    fn a_fragment_reaches_as_far_as_the_class_of_its_own_effects_says() {
        use flui_layer::{ColorFilterLayer, EffectLayer, ImageFilterLayer};
        use flui_painting::paint::{BlendMode, ColorFilter, FilterLength, ImageFilter, TileMode};
        use flui_painting::styling::Color;

        const SIGMA: FilterLength = FilterLength::new(4.0);
        // Lengths of 20 and 20 are on the step of 64, and the kernel's pixel is two edges.
        const MARGIN: f64 = 66.0;
        let own = |effect: EffectLayer| OwnReach::of(&[effect]);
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
            let mut fragment = FragmentReach::new(window, own);
            let open = if own == OwnReach::Ink {
                window
            } else {
                Cull::Open
            };
            assert_eq!(fragment.cull(), open, "{name}: the clips inside it");
            fragment.add(inked);
            let report = fragment.finish(false);
            assert_eq!((report.reach, report.shown), (reach, shown), "{name}");
            assert_eq!(
                report.reach.hidden_by(window),
                shown.is_none(),
                "{name}, measured"
            );

            // Where no clip leaves room for anything, no effect shows anything.
            let mut fragment = FragmentReach::new(Cull::Shut, own);
            assert_eq!(fragment.cull(), Cull::Shut, "{name}");
            fragment.add(inked);
            assert_eq!(fragment.finish(false).shown, None, "{name}, shut");
        }

        // Two runs on either side of the window are one picture under the blur, whose box it shows.
        let mut fragment = FragmentReach::new(window, near);
        fragment.add(at(-200.0));
        fragment.add(at(200.0));
        let both = Reach::Within(rect(0.0, -200.0, 10.0, 210.0).expand(MARGIN));
        assert_eq!(fragment.finish(false).shown, Some(both));

        // What only a paint answers for is in the content, and stays there.
        let mut fragment = FragmentReach::new(window, near);
        fragment.add_child(WalkReport::of(at(500.0), Cull::Open).painted_only());
        let report = fragment.finish(false);
        assert_eq!((report.reach, report.shown), (anywhere, Some(anywhere)));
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
            let mut recorded = FragmentReach::new(outside, OwnReach::Ink);
            recorded.open_transform();
            recorded.add(far);
            recorded.close();
            let mut own = FragmentReach::new(outside, turned_by_itself());
            own.add(far);
            for fragment in [recorded, own] {
                let report = fragment.finish(false);
                assert_eq!((report.reach, report.shown), (Reach::Unbounded, shown));
                assert_eq!(
                    report.reach.hidden_by(outside),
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
            Reach::of_run(Some(DamageExtent::Bounded(endless))),
            Reach::Unbounded,
        );
        assert_eq!(
            Reach::of_run(Some(DamageExtent::Bounded(
                rect(0.0, 0.0, 10.0, 10.0).expand(2.0)
            ))),
            Reach::Within(rect(-2.0, -2.0, 12.0, 12.0)),
        );
        assert_eq!(Reach::of_run(None), Reach::Nothing);
        let scope = |rect: Rect<f64>| {
            ScopeReach::of(
                &FragmentScope::Clip(PaintClip::Rect {
                    rect,
                    behavior: Clip::HardEdge,
                }),
                Offset::new(0.0, 5.0),
            )
        };
        assert_eq!(scope(endless), ScopeReach::Through);
        let bounded = rect(0.0, 0.0, 10.0, 10.0);
        assert_eq!(
            scope(bounded),
            ScopeReach::Clipped(rect(-1.0, 4.0, 11.0, 16.0)),
        );
    }

    #[test]
    fn a_reach_is_kept_up_to_the_limit_and_nothing_is_kept_as_nothing() {
        let child = RenderId::fixture(1, Count::FIRST);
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
