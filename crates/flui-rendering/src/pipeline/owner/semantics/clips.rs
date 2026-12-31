//! The clips a render node imposes on the semantics of its children, which children it presents to
//! the semantics tree, and whether the clips above a subtree still leave the same of it.

use flui_foundation::geometry::{Axis, Matrix4, Offset, Point, Rect, Size};
use smallvec::SmallVec;

use crate::storage::RenderNode;
use crate::traits::SemanticsClip;

use super::transformed_rect;

/// The distance, in logical pixels, below which two edges meet, a clip leaves nothing of a rect
/// and a node has not moved. The walk and the records of the last one compare with the same
/// one, so what rounding adds to a coordinate computed another way decides nothing.
pub(super) const NEGLIGIBLE: f64 = 1.0 / 1_048_576.0;

/// Whether nothing of `rect` can be seen: a side of it is negligible or not a number.
pub(super) fn is_nothing(rect: &Rect<f64>) -> bool {
    !(rect.width() > NEGLIGIBLE && rect.height() > NEGLIGIBLE)
}

/// Whether `outer` holds all of `inner`.
pub(super) fn is_inside(inner: &Rect<f64>, outer: &Rect<f64>) -> bool {
    outer.left() <= inner.left() + NEGLIGIBLE
        && outer.top() <= inner.top() + NEGLIGIBLE
        && outer.right() >= inner.right() - NEGLIGIBLE
        && outer.bottom() >= inner.bottom() - NEGLIGIBLE
}

/// Whether the edges of two rects meet, each with its own.
pub(super) fn edges_meet(a: &Rect<f64>, b: &Rect<f64>) -> bool {
    is_inside(a, b) && is_inside(b, a)
}

/// The clips an ancestor chain imposes on a node, in ROOT coordinates.
///
/// Publication stays clipped to paint bounds where there is an intersection.
/// Scroll caches limit ordinary publication but cannot erase a materialized
/// descendant with a reveal ancestor. Authored bounds and occlusion retain
/// their exclusion and hidden behavior independently of viewport clipping.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct SemanticsClips {
    /// Outside this, a child is painted nowhere the user can see.
    pub(super) paint: Option<Rect<f64>>,
    /// Outside this, a child has no accessibility presence at all.
    semantics: Option<Rect<f64>>,
    cache: Option<Rect<f64>>,
    occlusion: Option<Rect<f64>>,
}

/// What [`SemanticsClips::apply`] decided about one node's rect.
pub(super) struct ClippedRect {
    /// The rect to publish, already narrowed to the surviving part.
    pub(super) rect: Rect<f64>,
    /// The paint clip leaves something of the node: whatever is painted below it and inside it
    /// lies in `rect`, which is then the part left. An empty rect, of which a clip takes nothing,
    /// counts as shown: its content may be painted past it.
    pub(super) is_shown: bool,
    /// Authored occlusion or ordinary off-screen content makes the node hidden.
    pub(super) hidden: bool,
    /// Nothing of the node survives the semantics clip: publish no node for
    /// it. Its children are still walked — an overflowing child can extend
    /// back into the clip its parent fell outside of.
    pub(super) dropped: bool,
}

impl SemanticsClips {
    /// Narrows `rect` to what these clips leave of it.
    pub(super) fn apply(self, rect: Rect<f64>, revealable: bool) -> ClippedRect {
        let was_empty = is_nothing(&rect);

        // `Rect::intersect` reports a zero-area overlap as `Some(empty)`;
        // for a clip that is the same answer as no overlap at all.
        let intersect = |clip: &Rect<f64>, rect: &Rect<f64>| {
            clip.intersect(rect).filter(|kept| !is_nothing(kept))
        };

        let semantics = if revealable {
            self.semantics
        } else {
            intersect_clips(self.semantics, self.cache)
        };
        let rect = match semantics {
            Some(clip) => match intersect(&clip, &rect) {
                Some(kept) => kept,
                // Nothing survives. An already-empty rect is not "clipped
                // away" — a zero-size annotated node is the caller's own
                // shape and keeps whatever treatment it had.
                None if !was_empty => {
                    return ClippedRect {
                        rect,
                        is_shown: false,
                        hidden: false,
                        dropped: true,
                    };
                }
                None => rect,
            },
            None => rect,
        };

        let Some(paint) = self.paint else {
            return ClippedRect {
                rect,
                is_shown: true,
                hidden: false,
                dropped: false,
            };
        };

        match intersect(&paint, &rect) {
            Some(visible) => ClippedRect {
                rect: visible,
                is_shown: true,
                hidden: false,
                dropped: false,
            },
            // Entirely outside what is painted: keep the semantics rect so a
            // "scroll to" action has somewhere to aim, and flag it hidden.
            None => ClippedRect {
                rect,
                is_shown: was_empty,
                hidden: !was_empty
                    && (!revealable
                        || self
                            .occlusion
                            .is_some_and(|clip| intersect(&clip, &rect).is_none())),
                dropped: false,
            },
        }
    }

    /// The clips a child of this node inherits.
    ///
    /// Paint clips intersect. A scroll cache replaces only the cache; authored
    /// bounds replace the hard clip. Other paint clips narrow inherited bounds
    /// and remain authored occlusion even inside a revealable scroll subtree.
    pub(super) fn descend(
        self,
        local_paint: Option<Rect<f64>>,
        local_semantics: Option<SemanticsClip>,
    ) -> Self {
        let paint = intersect_clips(self.paint, local_paint);
        let semantics = match local_semantics {
            Some(SemanticsClip::Bounds(replacement)) => Some(replacement),
            Some(SemanticsClip::ScrollCache { .. }) => self.semantics,
            // Without an inherited bound the local paint clip makes none.
            None => self
                .semantics
                .and_then(|inherited| intersect_clips(Some(inherited), local_paint)),
        };
        let cache = match local_semantics {
            Some(SemanticsClip::ScrollCache { bounds, .. }) => Some(bounds),
            Some(SemanticsClip::Bounds(_)) => None,
            None => intersect_clips(self.cache, local_paint),
        };
        let occlusion = if matches!(local_semantics, Some(SemanticsClip::ScrollCache { .. })) {
            self.occlusion
        } else {
            intersect_clips(self.occlusion, local_paint)
        };
        Self {
            paint,
            semantics,
            cache,
            occlusion,
        }
    }

    /// Whether a subtree under these clips reaches the same of what they ask about in `a` and `b`.
    ///
    /// Clips only gather on the way down, so what these do not ask about nothing above does; nor
    /// does the cache above a `revealable` subtree, which [`Self::apply`] passes over.
    pub(super) fn ask_the_same_of(&self, a: &Reach, b: &Reach, revealable: bool) -> bool {
        let asked = |clips: [Option<Rect<f64>>; 2]| clips.iter().any(Option::is_some);
        (!asked([self.paint, self.cache.filter(|_| !revealable)]) || a.held.meets(&b.held))
            && (!asked([self.semantics, self.occlusion])
                || a.through_caches.meets(&b.through_caches))
    }

    /// What these clips take from a subtree by where it lies; `revealable` says whether the subtree is
    /// under a node that can scroll to what is in it.
    pub(super) fn clearance(&self, revealable: bool) -> Clearance {
        let held = [self.paint, self.cache.filter(|_| !revealable)].map(|clip| (clip, false));
        let through_caches = [self.semantics, self.occlusion].map(|clip| (clip, true));
        Clearance {
            clips: held
                .into_iter()
                .chain(through_caches)
                // One that leaves nothing leaves nothing wherever the subtree lies.
                .filter_map(|(clip, through_caches)| {
                    Some((clip.filter(|clip| !is_nothing(clip))?, through_caches))
                })
                .collect(),
        }
    }

    /// Whether these clips but the paint clip leave of a subtree what `then` left of it, when the
    /// subtree reached `reach` under those and has moved by `moved` since.
    ///
    /// The scroll cache takes nothing from a `revealable` one, under a node that can scroll to what is
    /// in it ([`Self::apply`]), so a row at the edge of the cache is not looked into for that.
    pub(super) fn leave_the_same_but_for_paint(
        &self,
        then: &Self,
        reach: &Reach,
        moved: Offset,
        revealable: bool,
    ) -> bool {
        (revealable || clip_stands(self.cache, then.cache, &reach.held, moved))
            && clip_stands(self.semantics, then.semantics, &reach.through_caches, moved)
            && clip_stands(self.occlusion, then.occlusion, &reach.through_caches, moved)
    }

    /// Whether the paint clip leaves of that subtree what the one of `then` left of it.
    pub(super) fn paint_the_same_as(&self, then: &Self, reach: &Reach, moved: Offset) -> bool {
        clip_stands(self.paint, then.paint, &reach.held, moved)
    }
}

/// Intersection where `None` means "no clip", not "empty". Two clips that share nothing leave an
/// EMPTY one: `None` would read as "no clip at all" and publish the whole subtree unclipped.
fn intersect_clips(a: Option<Rect<f64>>, b: Option<Rect<f64>>) -> Option<Rect<f64>> {
    match (a, b) {
        (Some(a), Some(b)) => a
            .intersect(&b)
            .filter(|both| !is_nothing(both))
            .or(Some(Rect::ZERO)),
        (Some(only), None) | (None, Some(only)) => Some(only),
        (None, None) => None,
    }
}

/// The smallest rect around a set of rects; holds nothing until one is added.
#[derive(Debug, Clone, Copy)]
struct Extent(Rect<f64>);

impl Extent {
    const NOTHING: Self = Self(Rect {
        min: Point::new(f64::INFINITY, f64::INFINITY),
        max: Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
    });

    /// Widens to hold `rect`, unless a clip leaves the same of it wherever it lies.
    fn add(&mut self, rect: &Rect<f64>) {
        if !is_nothing(rect) {
            self.0 = self.0.union(rect);
        }
    }

    fn is_nothing(&self) -> bool {
        self.0.min.x > self.0.max.x
    }

    fn meets(&self, other: &Self) -> bool {
        self.is_nothing() && other.is_nothing() || edges_meet(&self.0, &other.0)
    }

    fn moved(self, by: Offset) -> Self {
        Self(self.0.translate_offset(by))
    }
}

/// What of a subtree meets the clips above it, in ROOT coordinates: the rects below, down to the
/// next clip that narrows these, and that clip's own rect in place of what lies under it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reach {
    /// What meets the paint clip and the scroll cache.
    held: Extent,
    /// What meets the authored bounds and the occlusion, which the edge of a scrollable does not
    /// narrow: the content past it as well.
    through_caches: Extent,
}

impl Reach {
    /// A subtree no clip can take anything from.
    pub(super) const NOTHING: Self = Self {
        held: Extent::NOTHING,
        through_caches: Extent::NOTHING,
    };

    /// Adds a rect the clips are applied to.
    pub(super) fn add_rect(&mut self, rect: &Rect<f64>) {
        self.held.add(rect);
        self.through_caches.add(rect);
    }

    /// Adds what a child reaches, whose slot imposes the clips given.
    pub(super) fn add_child(
        &mut self,
        child: &Self,
        slot_paint: Option<&Rect<f64>>,
        slot_semantics: Option<&SemanticsClip>,
    ) {
        let under_cache = matches!(slot_semantics, Some(SemanticsClip::ScrollCache { .. }));
        match slot_paint {
            Some(clip) => {
                self.held.add(clip);
                if under_cache {
                    self.through_caches.0 = self.through_caches.0.union(&child.through_caches.0);
                } else {
                    self.through_caches.add(clip);
                }
            }
            None => self.add(child),
        }
    }

    /// Adds all of what `other` reaches.
    fn add(&mut self, other: &Self) {
        self.held.0 = self.held.0.union(&other.held.0);
        self.through_caches.0 = self.through_caches.0.union(&other.through_caches.0);
    }

    /// The reach of the same subtree `by` further on.
    pub(super) fn moved(&self, by: Offset) -> Self {
        Self {
            held: self.held.moved(by),
            through_caches: self.through_caches.moved(by),
        }
    }
}

/// The clips that a subtree under them can move against: [`SemanticsClips::clearance`].
#[derive(Debug)]
pub(super) struct Clearance {
    /// Each clip, and whether it meets what lies past the edge of a scrollable too.
    clips: SmallVec<[(Rect<f64>, bool); 2]>,
}

impl Clearance {
    /// Whether each clip takes nothing from a subtree that reached `reach`, or leaves nothing of it,
    /// both where it was and `moved` from there. An axis it did not move along says nothing: a list's
    /// rows are as wide as its clip.
    ///
    /// It asks no less of clips that did not change than [`clip_stands`] does, so that yes here is yes
    /// there.
    pub(super) fn holds_before_and_after(&self, reach: &Reach, moved: Offset) -> bool {
        const CLEAR: f64 = 2.0 * NEGLIGIBLE;
        let along = |clip: Span, reach: Span, moved: f64| {
            moved == 0.0
                || (clip.start + CLEAR <= reach.start + moved.min(0.0)
                    && reach.end + moved.max(0.0) <= clip.end - CLEAR)
        };
        self.clips.iter().all(|(clip, through_caches)| {
            let reach = if *through_caches {
                &reach.through_caches.0
            } else {
                &reach.held.0
            };
            along(Span::across(clip), Span::across(reach), moved.dx)
                && along(Span::down(clip), Span::down(reach), moved.dy)
                || misses(clip, reach) && misses(clip, &reach.translate_offset(moved))
        })
    }
}

/// Whether the clip `now` leaves of `reach`, moved by `moved`, what `then` left of `reach`.
///
/// Both leave nothing of it; or on each axis the clip moved along with the subtree, or covered
/// it and still does.
fn clip_stands(
    now: Option<Rect<f64>>,
    then: Option<Rect<f64>>,
    reach: &Extent,
    moved: Offset,
) -> bool {
    let (now, then) = match (now, then) {
        (None, None) => return true,
        (Some(now), Some(then)) => (now, then),
        _ => return false,
    };
    match (is_nothing(&now), is_nothing(&then)) {
        (true, true) => return true,
        (false, false) => {}
        _ => return false,
    }
    if reach.is_nothing() {
        return true;
    }
    let (reach_then, reach_now) = (reach.0, reach.moved(moved).0);
    if misses(&then, &reach_then) && misses(&now, &reach_now) {
        return true;
    }
    // Rounding tells apart edges that moved together. Where nothing moved a clip that differs
    // at all is another one: it may begin to show what it hid.
    let kept_up = |now: f64, then: f64, moved: f64| {
        let apart = (now - then - moved).abs();
        apart == 0.0 || moved != 0.0 && apart <= NEGLIGIBLE
    };
    let axis = |span: fn(&Rect<f64>) -> Span, moved: f64| {
        let (now, then) = (span(&now), span(&then));
        kept_up(now.start, then.start, moved) && kept_up(now.end, then.end, moved)
            || now.covers(span(&reach_now)) && then.covers(span(&reach_then))
    };
    axis(Span::across, moved.dx) && axis(Span::down, moved.dy)
}

/// Whether `clip` leaves nothing of `reach`, and so nothing of any rect in it.
fn misses(clip: &Rect<f64>, reach: &Rect<f64>) -> bool {
    let shared = |clip: Span, reach: Span| clip.end.min(reach.end) - clip.start.max(reach.start);
    shared(Span::across(clip), Span::across(reach)) <= NEGLIGIBLE
        || shared(Span::down(clip), Span::down(reach)) <= NEGLIGIBLE
}

/// One axis of a rect.
#[derive(Clone, Copy)]
struct Span {
    start: f64,
    end: f64,
}

impl Span {
    fn across(rect: &Rect<f64>) -> Self {
        Self {
            start: rect.left(),
            end: rect.right(),
        }
    }

    fn down(rect: &Rect<f64>) -> Self {
        Self {
            start: rect.top(),
            end: rect.bottom(),
        }
    }

    /// Whether this span takes nothing from `reach` and ends past it on one side at least. A clip
    /// as long as its node's rect lies inside the rect, which
    /// [`PendingSemanticsNode::clip_inside`](super::PendingSemanticsNode::clip_inside) reads.
    fn covers(self, reach: Self) -> bool {
        let (before, after) = (reach.start - self.start, self.end - reach.end);
        before >= -NEGLIGIBLE && after >= -NEGLIGIBLE && (before > NEGLIGIBLE || after > NEGLIGIBLE)
    }
}

/// Whether `node` presents the child in `child_slot` to the semantics tree.
///
/// Dispatched the same way `child_clips_of` is, because it answers the same
/// kind of question — one the parent knows about a particular child and the
/// walk cannot infer.
pub(super) fn visits_child_for_semantics(node: &RenderNode, child_slot: usize) -> bool {
    match node {
        RenderNode::Box(entry) => entry
            .render_object()
            .visits_child_for_semantics(child_slot, entry.state().geometry().unwrap_or(Size::ZERO)),
        RenderNode::Sliver(entry) => entry
            .render_object()
            .visits_child_for_semantics(child_slot, entry.state().absolute_paint_size()),
    }
}

/// The clips `node` imposes on the child in `child_slot`, moved from the
/// node's own coordinates into the walk's root coordinates.
pub(super) fn child_clips_of(
    node: &RenderNode,
    transform: Matrix4,
    child_slot: usize,
) -> (Option<Rect<f64>>, Option<SemanticsClip>) {
    // The node's own size is passed in rather than cached by each implementor.
    // A clip is always a function of the box it clips, so every implementor
    // would otherwise have to commit its own copy of a value the walk already
    // has — and keep that copy honest across every layout path.
    let (paint, semantics) = match node {
        RenderNode::Box(entry) => {
            let size = entry.state().geometry().unwrap_or(Size::ZERO);
            (
                entry
                    .render_object()
                    .describe_approximate_paint_clip(child_slot, size),
                entry
                    .render_object()
                    .describe_semantics_clip(child_slot, size),
            )
        }
        RenderNode::Sliver(entry) => {
            let size = entry.state().absolute_paint_size();
            (
                entry
                    .render_object()
                    .describe_approximate_paint_clip(child_slot, size),
                entry
                    .render_object()
                    .describe_semantics_clip(child_slot, size),
            )
        }
    };
    (
        paint.map(|rect| transformed_rect(transform, rect).unwrap_or(Rect::ZERO)),
        semantics.map(|clip| match clip {
            SemanticsClip::Bounds(rect) => {
                SemanticsClip::Bounds(transformed_rect(transform, rect).unwrap_or(Rect::ZERO))
            }
            SemanticsClip::ScrollCache { bounds, along } => SemanticsClip::ScrollCache {
                bounds: transformed_rect(transform, bounds).unwrap_or(Rect::ZERO),
                along: axis_through(transform, along),
            },
        }),
    )
}

/// The axis of the root a line along `axis` runs closer to once `transform` has turned it.
fn axis_through(transform: Matrix4, axis: Axis) -> Axis {
    let (x0, y0) = transform.transform_point(0.0, 0.0);
    let (x1, y1) = match axis {
        Axis::Horizontal => transform.transform_point(1.0, 0.0),
        Axis::Vertical => transform.transform_point(0.0, 1.0),
    };
    let (across, down) = ((x1 - x0).abs(), (y1 - y0).abs());
    if across > down {
        Axis::Horizontal
    } else if down > across {
        Axis::Vertical
    } else {
        axis
    }
}
