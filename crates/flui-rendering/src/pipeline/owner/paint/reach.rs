//! How far a painted subtree's ink reaches, and the subtrees the walk leaves out because a
//! clip hides all of it.
//!
//! A parent with several children paints a child only when the child may show inside the clips
//! the content has open around it. What the child's subtree draws is known from its last paint:
//! the walk returns the [`Reach`] of every subtree it paints, and [`ReachCache`] keeps it by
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

    /// The edge below `matrix`, a transform the paint records around what follows: where
    /// the transform shrinks by a factor, a device pixel is that much wider. A transform
    /// that enlarges leaves the edge as it is, and one that is not affine in the plane, or
    /// that flattens it, leaves no measure.
    pub(super) fn under(self, matrix: &Matrix4) -> Self {
        let cells = &matrix.m;
        let affine = cells[3] == 0.0 && cells[7] == 0.0 && cells[15] == 1.0;
        if !affine {
            return Self::UNMEASURED;
        }
        // The smaller singular value of the plane's 2 x 2 part, the least factor any
        // direction is scaled by: half the difference of two hypotenuses, as the layer
        // tree's own least scale takes it. Neither squares a cell, so no cell overflows
        // short of the hypotenuse itself, and under a turn of an even scale the second
        // hypotenuse is exactly 0.
        let [a, b, c, d] = [cells[0], cells[1], cells[4], cells[5]];
        let least = ((a + d).hypot(b - c) - (a - d).hypot(b + c)).abs() / 2.0;
        if least.is_finite() && least > 0.0 {
            Self(self.0 / least.min(1.0))
        } else {
            Self::UNMEASURED
        }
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
            Some(DamageExtent::Bounded { rect, spread }) => {
                let grown = rect.expand(spread);
                if grown.is_finite() {
                    Self::Within(grown)
                } else {
                    Self::Unbounded
                }
            }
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

    /// The reach under a clip to `clip`: no ink leaves it.
    pub(super) fn clipped_to(self, clip: Rect<f64>) -> Self {
        match self {
            Self::Nothing | Self::Pinned => self,
            Self::Unbounded => Self::Within(clip),
            Self::Within(rect) => rect.intersect(&clip).map_or(Self::Nothing, Self::Within),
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

    /// The reach grown by `margin` on every side: where something that has to be in the
    /// scene before it shows, as a repaint boundary's layer does, counts as reaching.
    pub(super) fn grown(self, margin: f64) -> Self {
        match self {
            Self::Within(rect) => Self::Within(rect.expand(margin)),
            Self::Nothing | Self::Unbounded | Self::Pinned => self,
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

    /// Whether none of the reach can show through `cull`.
    pub(super) fn hidden_by(self, cull: Cull, edge: Edge) -> bool {
        match self {
            Self::Nothing => cull != Cull::Open,
            Self::Within(rect) => match cull {
                Cull::Open => false,
                Cull::To(open) => !rect.expand(edge.0).overlaps(&open),
                // A pixel shows only within an edge of each clip, so not at all
                // between clips more than two edges apart; an edge with no
                // measure reaches any distance.
                Cull::Shut(apart) => apart > 2.0 * edge.0,
            },
            Self::Unbounded | Self::Pinned => false,
        }
    }
}

/// The part of the content's space the clips open around the node being painted leave
/// visible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Cull {
    /// No clip: everything painted may show.
    Open,
    /// Only what reaches into the rect shows.
    To(Rect<f64>),
    /// The clips share no point, and lie this far apart along the axis they
    /// are farthest apart on: nothing bounded shows once that is more than
    /// the antialiased edges of two clips reach.
    Shut(f64),
}

impl Cull {
    /// The cull inside a clip to `clip`.
    pub(super) fn clipped_to(self, clip: Rect<f64>) -> Self {
        match self {
            Self::Open => Self::To(clip),
            Self::To(open) => open.intersect(&clip).map_or_else(
                || {
                    let across = (clip.min.x - open.max.x).max(open.min.x - clip.max.x);
                    let along = (clip.min.y - open.max.y).max(open.min.y - clip.max.y);
                    Self::Shut(across.max(along))
                },
                Self::To,
            ),
            Self::Shut(apart) => Self::Shut(apart),
        }
    }
}

/// What a scope a fragment opens does to the reach of the ink inside it and to what stays
/// visible there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ScopeReach {
    /// The ink passes through as it is: an opacity, a clip this module does not bound.
    Through,
    /// No ink leaves the rect, and nothing outside it shows.
    Clipped(Rect<f64>),
    /// The ink lands where a transform puts it.
    Transformed,
    /// The scope is read by the scene besides its pixels, or its ink is not drawn in the
    /// content's space at all (a mesh surface).
    Pinned,
}

impl ScopeReach {
    /// What the scope `scope`, opened by a node painted at `origin`, does.
    pub(super) fn of(scope: &FragmentScope, origin: Offset) -> Self {
        match scope {
            FragmentScope::Opacity(_) => Self::Through,
            FragmentScope::Clip(clip) => match clip {
                PaintClip::Rect { rect, behavior } if *behavior != Clip::None => {
                    Self::bounded(rect.translate_offset(origin))
                }
                PaintClip::RRect { rrect, behavior } if *behavior != Clip::None => {
                    Self::bounded(rrect.rect.translate_offset(origin))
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

    /// A clip to `rect`, which bounds only when it is finite.
    fn bounded(rect: Rect<f64>) -> Self {
        if rect.is_finite() {
            Self::Clipped(rect)
        } else {
            Self::Through
        }
    }

    /// What stays visible inside the scope, of what `outside` left.
    pub(super) fn cull(self, outside: Cull) -> Cull {
        match self {
            Self::Through => outside,
            Self::Clipped(rect) => outside.clipped_to(rect),
            // Inside, the content's space is not the one the clips were given in.
            Self::Transformed | Self::Pinned => Cull::Open,
        }
    }

    /// The reach, outside the scope, of ink that reached `inside` it.
    pub(super) fn close(self, inside: Reach) -> Reach {
        match self {
            Self::Through => inside,
            Self::Clipped(rect) => inside.clipped_to(rect),
            Self::Transformed => inside.transformed(),
            Self::Pinned => Reach::Pinned,
        }
    }
}

/// One child's kept reach, relative to where the child was painted.
#[derive(Clone, Copy, Debug)]
struct Kept {
    child: RenderId,
    /// `min.x`, `min.y`, `max.x`, `max.y`, rounded outward; `min > max` for a child that
    /// drew nothing.
    rect: [f32; 4],
}

/// The reach of each child a parent with several children painted, as its last paint that
/// finished left it.
///
/// Indexed by the child's slot in the render tree, and checked against its id, so the reach a
/// removed node left is not read for the node that took its slot.
#[derive(Debug, Default)]
pub(super) struct ReachCache {
    kept: Vec<Option<Kept>>,
}

impl ReachCache {
    /// Forgets every reach: the recordings they were read from are no longer the scene's.
    pub(in crate::pipeline::owner) fn clear(&mut self) {
        self.kept.clear();
    }

    /// Forgets `child`'s reach: it is about to be painted, and a paint that panics or unwinds
    /// leaves none.
    pub(super) fn forget(&mut self, child: RenderId) {
        if let Some(slot) = self.kept.get_mut(child.index() as usize) {
            *slot = None;
        }
    }

    /// Keeps `reach`, what `child` drew painted at `origin`, and answers it as kept: widened
    /// to the `f32`s that hold it, so the paint that learned it and a later pass that reads
    /// it back decide by one value. A reach the cache does not hold is answered as it is.
    pub(super) fn keep(&mut self, child: RenderId, origin: Offset, reach: Reach) -> Reach {
        let rect = match reach {
            Reach::Nothing => [1.0, 1.0, 0.0, 0.0],
            Reach::Within(rect) => {
                let local = rect.translate_offset(-origin);
                let bounded = [local.min.x, local.min.y, local.max.x, local.max.y]
                    .iter()
                    .all(|edge| edge.abs() <= KEPT_LIMIT);
                if !bounded {
                    return reach;
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "within KEPT_LIMIT, and stepped to the next `f32` toward the outside"
                )]
                [
                    (local.min.x as f32).next_down(),
                    (local.min.y as f32).next_down(),
                    (local.max.x as f32).next_up(),
                    (local.max.y as f32).next_up(),
                ]
            }
            Reach::Unbounded | Reach::Pinned => return reach,
        };
        let index = child.index() as usize;
        if self.kept.len() <= index {
            self.kept.resize(index + 1, None);
        }
        let kept = Kept { child, rect };
        self.kept[index] = Some(kept);
        kept.at(origin)
    }

    /// The reach `child` would have painted at `origin`, when it is kept and `cull` hides all
    /// of it.
    pub(super) fn hidden(
        &self,
        child: RenderId,
        origin: Offset,
        cull: Cull,
        edge: Edge,
    ) -> Option<Reach> {
        if cull == Cull::Open {
            return None;
        }
        let kept = self.kept.get(child.index() as usize)?.as_ref()?;
        if kept.child != child {
            return None;
        }
        let reach = kept.at(origin);
        reach.hidden_by(cull, edge).then_some(reach)
    }
}

impl Kept {
    /// The kept reach of the child painted at `origin`.
    fn at(self, origin: Offset) -> Reach {
        let [min_x, min_y, max_x, max_y] = self.rect.map(f64::from);
        if min_x > max_x {
            Reach::Nothing
        } else {
            Reach::Within(
                Rect::from_min_max(Point::new(min_x, min_y), Point::new(max_x, max_y))
                    .translate_offset(origin),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::generation::Generation;

    use super::*;

    /// The edge at one device pixel to a logical pixel.
    const EDGE: Edge = Edge(1.0);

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
        let clip = Cull::Open.clipped_to(rect(0.0, 0.0, 10.0, 100.1));
        assert!(ink.hidden_by(clip, ratio(1.0)));
        assert!(!ink.hidden_by(clip, ratio(0.5)));
    }

    fn rect(left: f64, top: f64, right: f64, bottom: f64) -> Rect<f64> {
        Rect::from_min_max(Point::new(left, top), Point::new(right, bottom))
    }

    #[test]
    fn the_edge_reads_the_least_scale_of_a_turned_or_sheared_plane() {
        // (turn in radians, x scale, y scale, edge): a turn of a scale that is the same on
        // both axes, or nearly, is where the plane's two scales meet, and the edge still
        // reads the smaller one to within a few hundred units in the last place.
        for (turn, x, y, edge) in [
            (0.7, 0.5, 0.5, 2.0),
            (0.1, 0.5, 0.5, 2.0),
            (1.0, 0.25, 0.25, 4.0),
            (2.5, 0.8, 0.8, 1.25),
            (-0.3, 0.1, 0.1, 10.0),
            (0.7, 1.0, 1.0, 1.0),
            (0.7, 0.5, 0.25, 4.0),
            (0.7, 0.5, 4.0, 2.0),
            (0.7, 0.5, 0.500_000_000_1, 2.0),
            (1.3, 0.3, 0.300_000_000_001, 1.0 / 0.3),
            (0.0, 0.5, 0.500_000_000_1, 2.0),
            (0.7, -0.5, 0.5, 2.0),
            (0.0, 0.5, -0.25, 4.0),
        ] {
            let turned = EDGE.under(&(Matrix4::rotation_z(turn) * Matrix4::scaling(x, y, 1.0)));
            assert!(
                ((turned.0 - edge) / edge).abs() < 1e-13,
                "a turn of {turn} of ({x}, {y}): {turned:?}, not {edge}"
            );
        }
        // A shear, whose columns (1, 0) and (1, 1) are not at right angles: it stretches the
        // plane by the golden ratio one way and shrinks it by as much the other.
        let mut shear = Matrix4::scaling(1.0, 1.0, 1.0);
        shear.m[4] = 1.0;
        let golden = f64::midpoint(1.0, 5.0_f64.sqrt());
        let sheared = EDGE.under(&shear);
        assert!(
            ((sheared.0 - golden) / golden).abs() < 1e-13,
            "a shear: {sheared:?}, not {golden}"
        );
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
        // Nothing with ink is hidden where no measure holds.
        let far = Reach::Within(rect(0.0, 1e6, 10.0, 1e6 + 10.0));
        let clip = Cull::Open.clipped_to(rect(0.0, 0.0, 10.0, 10.0));
        assert!(far.hidden_by(clip, EDGE));
        assert!(!far.hidden_by(clip, Edge::UNMEASURED));
        assert!(Reach::Nothing.hidden_by(clip, Edge::UNMEASURED));
    }

    #[test]
    fn a_child_that_drew_nothing_is_kept_as_nothing() {
        let child = RenderId::new_gen(2, Generation::FIRST);
        let mut cache = ReachCache::default();
        let origin = Offset::new(5.0, 7.0);
        assert_eq!(cache.keep(child, origin, Reach::Nothing), Reach::Nothing);
        let clip = Cull::Open.clipped_to(rect(0.0, 0.0, 10.0, 10.0));
        assert_eq!(
            cache.hidden(child, origin, clip, EDGE),
            Some(Reach::Nothing),
            "nothing is hidden by any clip, wherever the child is painted",
        );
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
        cache.keep(child, origin, Reach::Within(rect(0.0, 100.0, 50.0, 120.0)));
        let above = Cull::Open.clipped_to(rect(0.0, 0.0, 50.0, 90.0));
        let near = Cull::Open.clipped_to(rect(0.0, 0.0, 50.0, 99.5));
        assert!(cache.hidden(child, origin, above, EDGE).is_some());
        assert!(cache.hidden(child, origin, near, EDGE).is_none());
        assert!(cache.hidden(child, origin, Cull::Open, EDGE).is_none());
        // Painted elsewhere, the kept reach moves with the child.
        let moved = Offset::new(0.0, 0.0);
        assert!(cache.hidden(child, moved, above, EDGE).is_none());
        // The node that took the slot of a removed one has no reach yet.
        let successor = RenderId::new_gen(3, Generation::LAST);
        assert!(cache.hidden(successor, origin, above, EDGE).is_none());
        cache.forget(child);
        assert!(cache.hidden(child, origin, above, EDGE).is_none());
    }

    #[test]
    fn a_reach_the_cache_cannot_hold_is_not_kept() {
        let child = RenderId::new_gen(0, Generation::FIRST);
        let far = Cull::Open.clipped_to(rect(-10.0, -10.0, -5.0, -5.0));
        for reach in [
            Reach::Unbounded,
            Reach::Pinned,
            Reach::Within(rect(0.0, 0.0, 10.0, 5_000_000.0)),
        ] {
            let mut cache = ReachCache::default();
            cache.keep(child, Offset::ZERO, reach);
            assert!(cache.hidden(child, Offset::ZERO, far, EDGE).is_none());
        }
        let mut cache = ReachCache::default();
        cache.keep(child, Offset::ZERO, Reach::Nothing);
        assert_eq!(
            cache.hidden(child, Offset::ZERO, far, EDGE),
            Some(Reach::Nothing)
        );
    }

    #[test]
    fn clips_that_share_no_point_hide_everything_bounded() {
        let cull = Cull::Open
            .clipped_to(rect(0.0, 0.0, 10.0, 10.0))
            .clipped_to(rect(50.0, 50.0, 60.0, 60.0));
        let child = RenderId::new_gen(1, Generation::FIRST);
        let mut cache = ReachCache::default();
        cache.keep(
            child,
            Offset::ZERO,
            Reach::Within(rect(0.0, 0.0, 10.0, 10.0)),
        );
        assert!(cache.hidden(child, Offset::ZERO, cull, EDGE).is_some());
        assert_eq!(cull, Cull::Shut(40.0));
        // An edge with no measure reaches from one clip into the other.
        assert!(
            cache
                .hidden(child, Offset::ZERO, cull, Edge::UNMEASURED)
                .is_none()
        );
        // So do the edges of two clips less than two of them apart.
        let near = Cull::Open
            .clipped_to(rect(0.0, 0.0, 10.0, 10.0))
            .clipped_to(rect(0.0, 11.5, 10.0, 20.0));
        assert_eq!(near, Cull::Shut(1.5));
        assert!(cache.hidden(child, Offset::ZERO, near, EDGE).is_none());
        // The distance is the one along the axis the clips are farthest apart on,
        // whichever of the two is nearer the origin.
        let left = rect(0.0, 0.0, 10.0, 10.0);
        for (other, apart) in [
            (rect(13.0, 0.0, 20.0, 10.0), 3.0),
            (rect(0.0, 14.0, 10.0, 20.0), 4.0),
            (rect(13.0, 15.0, 20.0, 20.0), 5.0),
        ] {
            for (first, second) in [(left, other), (other, left)] {
                assert_eq!(
                    Cull::Open.clipped_to(first).clipped_to(second),
                    Cull::Shut(apart),
                    "{first:?} then {second:?}"
                );
            }
        }
        // A third clip leaves clips that are apart as far apart.
        assert_eq!(cull.clipped_to(left), cull);
    }

    #[test]
    fn a_reach_is_hidden_by_a_clip_only_when_it_is_bounded_and_clear_of_it() {
        let ink = Reach::Within(rect(0.0, 0.0, 10.0, 10.0));
        let far = Cull::Open.clipped_to(rect(0.0, 11.5, 10.0, 20.0));
        let touching = Cull::Open.clipped_to(rect(0.0, 10.5, 10.0, 20.0));
        for (reach, cull, hidden) in [
            (ink, Cull::Open, false),
            (ink, far, true),
            (ink, touching, false),
            (ink, Cull::Shut(2.5), true),
            (ink, Cull::Shut(2.0), false),
            (Reach::Nothing, Cull::Open, false),
            (Reach::Nothing, far, true),
            (Reach::Unbounded, far, false),
            (Reach::Unbounded, Cull::Shut(2.5), false),
            (Reach::Pinned, far, false),
            (Reach::Pinned, Cull::Shut(2.5), false),
        ] {
            assert_eq!(
                reach.hidden_by(cull, EDGE),
                hidden,
                "{reach:?} under {cull:?}"
            );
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
        let clip = |rect: Rect<f64>| {
            ScopeReach::of(
                &FragmentScope::Clip(PaintClip::Rect {
                    rect,
                    behavior: Clip::HardEdge,
                }),
                Offset::new(0.0, 5.0),
            )
        };
        assert_eq!(clip(endless), ScopeReach::Through);
        assert_eq!(
            clip(rect(0.0, 0.0, 10.0, 10.0)),
            ScopeReach::Clipped(rect(0.0, 5.0, 10.0, 15.0)),
        );
    }

    #[test]
    fn a_reach_is_kept_up_to_the_limit_and_nothing_is_kept_as_nothing() {
        let child = RenderId::new_gen(1, Generation::FIRST);
        let far = Cull::Open.clipped_to(rect(-10.0, -10.0, -5.0, -5.0));
        let mut cache = ReachCache::default();
        let at_limit = Reach::Within(rect(0.0, 0.0, 10.0, KEPT_LIMIT));
        cache.keep(child, Offset::ZERO, at_limit);
        assert!(cache.hidden(child, Offset::ZERO, far, EDGE).is_some());
        assert_eq!(
            cache.keep(child, Offset::new(3.0, 4.0), Reach::Nothing),
            Reach::Nothing
        );
    }
}
