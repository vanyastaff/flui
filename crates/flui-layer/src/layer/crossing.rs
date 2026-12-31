//! `CrossingLayer`: planes that go through each other, each drawn in parts.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect};

use super::ClipPathLayer;

/// Planes of one 3D space that cross, or go round in a circle: no order of whole planes is right, so
/// each is drawn in parts, some before another plane and some after it (ADR-0591 §2).
///
/// A [`space`](Self::space) holds nothing but [`plane`](Self::plane)s, one for each child, and the
/// raster side draws the parts of all of them by their place. Everything else that reads a scene meets
/// each plane once and whole: what a plane may change is all of it, whichever parts it is drawn in. A
/// plane outside a space is drawn whole.
///
/// ```
/// use flui_layer::{ClipPathLayer, CrossingLayer, Layer, PlanePart};
/// use flui_foundation::geometry::Rect;
/// use flui_painting::paint::Path;
///
/// let left = Path::rectangle(Rect::from_xywh(0.0, 0.0, 50.0, 100.0));
/// let left = PlanePart::new(0, vec![ClipPathLayer::hard_edge(left)]);
/// let plane = CrossingLayer::plane(vec![left]);
/// assert_eq!(plane.parts()[0].place(), 0);
/// assert_eq!(Layer::from(plane).kind_name(), "Crossing");
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct CrossingLayer(Option<Arc<[PlanePart]>>);

/// A part of a plane in a [`CrossingLayer`].
#[derive(Debug, Clone, PartialEq)]
pub struct PlanePart {
    place: u32,
    clips: Vec<ClipPathLayer>,
}

impl PlanePart {
    /// What all of `clips` leave of a plane, in the space of the layer, drawn after the parts of the space
    /// with a lower `place`.
    #[must_use]
    pub const fn new(place: u32, clips: Vec<ClipPathLayer>) -> Self {
        Self { place, clips }
    }

    /// Its place among the parts of the space.
    #[must_use]
    pub const fn place(&self) -> u32 {
        self.place
    }

    /// The clips it is drawn under.
    #[must_use]
    pub fn clips(&self) -> &[ClipPathLayer] {
        &self.clips
    }
}

impl CrossingLayer {
    /// The space around the planes.
    #[must_use]
    pub const fn space() -> Self {
        Self(None)
    }

    /// One plane, drawn in `parts`; in none, it does not show.
    #[must_use]
    pub fn plane(parts: Vec<PlanePart>) -> Self {
        Self(Some(parts.into()))
    }

    /// Whether it is the space, not one of its planes.
    #[must_use]
    pub const fn is_space(&self) -> bool {
        self.0.is_none()
    }

    /// The parts of a plane; none for a space.
    #[must_use]
    pub fn parts(&self) -> &[PlanePart] {
        self.0.as_deref().unwrap_or_default()
    }

    /// The box over what the clips leave of a plane that is drawn in parts; `None` where one of them
    /// is not cut, or there is none.
    #[must_use]
    pub fn over_its_parts(&self) -> Option<Rect<f64>> {
        let left = |part: &PlanePart| {
            (part.clips.iter())
                .filter(|clip| clip.is_clipping())
                .map(ClipPathLayer::bounds)
                .reduce(|left, clip| left.intersect(&clip).unwrap_or(Rect::ZERO))
        };
        let mut boxes = self.parts().iter().map(left);
        let first = boxes.next()??;
        boxes.try_fold(first, |over, part| Some(over.union(&part?)))
    }

    /// The same, with every clip moved by `offset`.
    #[must_use]
    pub fn translated(self, offset: Offset) -> Self {
        if offset == Offset::ZERO {
            return self;
        }
        let moved = |clip: &ClipPathLayer| {
            ClipPathLayer::new(clip.clip_path().translate(offset), clip.clip_behavior())
        };
        let part = |part: &PlanePart| PlanePart {
            place: part.place,
            clips: part.clips.iter().map(moved).collect(),
        };
        Self(self.0.map(|parts| parts.iter().map(part).collect()))
    }
}
