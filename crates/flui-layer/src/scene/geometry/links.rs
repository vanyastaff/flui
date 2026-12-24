//! The steps between two spaces, as a footprint crosses them outward: a chain of them and the
//! map each one applies.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_painting::paint::ImageFilter;
use smallvec::SmallVec;

use super::followers::Unresolved;
use super::reach::{Reach, mapped, translated};
use crate::damage::sweep::Sweep;
use crate::layer::{Layer, Motion, TransformLayer};
use crate::scene::version::Address;
use crate::track::TrackTime;

/// One step from a space into the one it holds, as a footprint crosses it
/// outward.
///
/// A step names its map rather than holding one: a placement or a layer's
/// offset is a translation, a transform layer is borrowed by reference, and a
/// follower's resolved map is held once by its chain ([`Links`]), so a step
/// stays the size of a rect and a chain copies no matrices.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Link<'v> {
    /// The inner space is the outer one moved by this offset.
    Translate(Offset),
    /// The inner space's map into the outer one, a transform layer's own,
    /// with the motion its driver states: the engine carries a moving
    /// translation in whole device pixels, which can land what it holds up
    /// to half a pixel from its true place (ADR-0425 §3).
    Matrix(&'v crate::TransformLayer),
    /// The inner space's map into the outer one, a follower's: the resolved
    /// map at this index of its chain.
    Resolved(usize),
    /// Nothing inside lands outside this rect of the inner space.
    Clip(Rect<f64>),
    /// What is inside lands moved by any offset of this rect in the outer space: what a track
    /// above it can still do to the place it rests at (ADR-0530 §2).
    Swept(Sweep),
    /// What is inside spreads or moves as the filter sends it. The filter's
    /// entry in its version, `None` for one read from its layer alone.
    Filter(&'v ImageFilter, Option<Address>),
    /// The effect itself changes this rect of the inner space.
    Extent(Rect<f64>),
    /// The effect itself changes every pixel the clips outside it allow.
    Everywhere,
    /// Nothing inside is drawn: a follower that resolves to nothing.
    Hidden,
}

impl Link<'_> {
    /// The device pixels this step's map can land what it holds from its true
    /// place, rounded up: one for a moving translation, which the engine
    /// carries in whole device pixels (ADR-0425 §3), and none for any other
    /// step. A moving matrix that is not a translation is drawn at its true
    /// matrix and adds nothing.
    pub(super) fn carried(&self) -> f64 {
        match self {
            Self::Matrix(layer)
                if layer.motion() == Motion::Moving
                    && layer.transform().flattened().as_translation().is_some() =>
            {
                1.0
            }
            _ => 0.0,
        }
    }
}

/// A chain of steps, outermost first, and the follower maps its
/// [`Link::Resolved`] steps name.
#[derive(Debug, Clone, Default)]
pub(crate) struct Links<'v> {
    steps: SmallVec<[Link<'v>; 16]>,
    resolved: SmallVec<[Matrix4; 1]>,
}

/// The map one step applies.
#[derive(Clone, Copy)]
pub(super) enum Map {
    Translate(Offset),
    Matrix(Matrix4),
}

impl<'v> Links<'v> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Forgets every step, keeping the room they took.
    pub(crate) fn clear(&mut self) {
        self.steps.clear();
        self.resolved.clear();
    }

    /// The steps, outermost first.
    pub(super) fn steps(&self) -> &[Link<'v>] {
        &self.steps
    }

    pub(crate) fn push(&mut self, link: Link<'v>) {
        self.steps.push(link);
    }

    /// Appends a follower's resolved map.
    pub(super) fn push_resolved(&mut self, map: Matrix4) {
        self.steps.push(Link::Resolved(self.resolved.len()));
        self.resolved.push(map);
    }

    /// The map `link`, a step of this chain, applies; `None` for a step that
    /// maps nothing.
    pub(super) fn map(&self, link: &Link<'v>) -> Option<Map> {
        match *link {
            Link::Translate(offset) => Some(Map::Translate(offset)),
            Link::Matrix(layer) => Some(Map::of(layer)),
            Link::Resolved(index) => Some(Map::Matrix(self.resolved[index])),
            Link::Clip(_)
            | Link::Swept(_)
            | Link::Filter(..)
            | Link::Extent(_)
            | Link::Everywhere
            | Link::Hidden => None,
        }
    }
}

impl Map {
    /// What `layer` makes of the plane it holds: the renderer keeps no depth between
    /// layers (ADR-0437).
    pub(super) fn of(layer: &TransformLayer) -> Self {
        Self::Matrix(layer.transform().flattened())
    }

    /// `rect` mapped by this map, covered by a rect.
    pub(super) fn rect(self, rect: Rect<f64>) -> Reach {
        match self {
            Self::Translate(offset) => translated(rect, offset),
            Self::Matrix(matrix) => mapped(&matrix, rect),
        }
    }

    /// `ctm` followed, inward, by this map: `ctm · map`.
    pub(super) fn after(self, ctm: &mut Matrix4) {
        match self {
            Self::Translate(offset) => {
                // `ctm · translation(dx, dy)` changes only the translation
                // column: it becomes `ctm` applied to `(dx, dy, 0, 1)`.
                for row in 0..4 {
                    ctm.m[12 + row] += ctm.m[row] * offset.dx + ctm.m[4 + row] * offset.dy;
                }
            }
            Self::Matrix(matrix) => *ctm *= matrix,
        }
    }
}

/// When a chain of links is read, for the tracks on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moment {
    /// At every time: what is inside a tracked transform lands anywhere its track takes it.
    /// What a version stores, and what a patch damages, holds whatever tick shows it.
    Any,
    /// At this one: each track is where [`TransformLayer::sample`] has it.
    At(TrackTime),
}

/// The links `layer` puts between its parent's space and its children's at `moment`: its
/// map first, then what it does inside it. `follows` is the map a follower
/// resolved to, `None` for any other layer, and `at` the layer's entry, which
/// a filter's step names.
pub(super) fn layer_links<'v>(
    layer: &'v Layer,
    at: Option<Address>,
    follows: Option<Result<Matrix4, Unresolved>>,
    moment: Moment,
    out: &mut Links<'v>,
) {
    match (layer, follows) {
        (Layer::Transform(transform), _) => {
            // The matrix is the one the track rests at, and the track moves it in the space
            // outside: by the way left at a moment, or by any offset of its whole motion.
            if let Some(track) = transform.track() {
                match moment {
                    Moment::Any => out.push(Link::Swept(Sweep::of(track))),
                    Moment::At(at) if track.is_settled(at) => {}
                    Moment::At(at) => {
                        out.push(Link::Translate(track.offset_at(at) - track.rest()));
                    }
                }
            }
            out.push(Link::Matrix(transform));
        }
        (Layer::Follower(_), Some(Ok(transform))) => out.push_resolved(transform),
        (Layer::Follower(_), _) => out.push(Link::Hidden),
        _ => {
            let offset = layer.local_translation();
            if offset != Offset::ZERO {
                out.push(Link::Translate(offset));
            }
        }
    }
    match layer {
        Layer::ClipRect(clip) if clip.is_clipping() => out.push(Link::Clip(clip.bounds())),
        Layer::ClipRRect(clip) if clip.is_clipping() => out.push(Link::Clip(clip.bounds())),
        Layer::ClipPath(clip) if clip.is_clipping() => out.push(Link::Clip(clip.bounds())),
        Layer::ClipSuperellipse(clip) if clip.is_clipping() => {
            out.push(Link::Clip(clip.bounds()));
        }
        Layer::ImageFilter(filter) => {
            out.push(Link::Filter(filter.filter(), at));
            if filter.filter().modifies_transparent_black() {
                out.push(Link::Everywhere);
            }
        }
        Layer::ColorFilter(filter) if filter.color_filter().modifies_transparent_black() => {
            out.push(Link::Everywhere);
        }
        // Its composite changes pixels its children never inked.
        Layer::Opacity(opacity)
            if !opacity.blend().keeps_destination_under_transparent_source() =>
        {
            out.push(Link::Everywhere);
        }
        Layer::ShaderMask(_) | Layer::BackdropFilter(_) => match layer.bounds() {
            Some(bounds) => out.push(Link::Extent(bounds)),
            None => out.push(Link::Everywhere),
        },
        // Whatever the subtree draws, and wherever, can show anywhere on the mesh the scene
        // draws over its viewport and nowhere else: the extent makes every change reach the
        // whole viewport, and the clip, outside it, keeps it there (ADR-0438).
        Layer::MeshSurface(surface) => {
            out.push(Link::Clip(surface.viewport()));
            out.push(Link::Extent(surface.viewport()));
        }
        _ => {}
    }
}
