//! The payloads a display list keeps beside its commands (ADR-0333).
//!
//! A path, a pair of rounded rectangles, an image region's placement and a
//! colour filter are each larger than every other operation, so an op that
//! carries one holds a [`PayloadId`] into its list's payload buffer instead.
//! The buffer is the list's own and is cleared with it, keeping its room, so
//! a list recorded again into the same space allocates nothing for its
//! payloads; [`DrawCommand::payload`](super::DrawCommand::payload) reads one.

use std::fmt;
use std::marker::PhantomData;

use flui_foundation::geometry::{Matrix4, Point, RRect, RSuperellipse, Rect};

use super::{AreaMesh, BlendMode, BorderBand, ColorFilter, DrawnLines, FilterQuality, ImageRepeat};
use crate::paint::{Path, VertexMode};
use crate::scene3d::{CardScene3d, Scene3d};
use crate::styling::{Color, MeshGradient};

/// Names a payload of kind `T` in the display list that recorded it.
///
/// An id is a position in its list's buffer, so it means something only next
/// to the commands it was read with, and ids of two lists compare equal when
/// their positions do: a
/// [`DrawCommand`](super::DrawCommand) or a
/// [`DrawCommandBuf`](super::DrawCommandBuf) resolves it.
pub struct PayloadId<T> {
    index: u32,
    kind: PhantomData<fn() -> T>,
}

impl<T> PayloadId<T> {
    /// The id of the entry at `index` of a list's payload buffer.
    #[expect(
        clippy::expect_used,
        reason = "2^32 payloads of at least 84 bytes each are past any heap a display list records into"
    )]
    pub(crate) fn at(index: usize) -> Self {
        Self {
            index: u32::try_from(index)
                .expect("BUG: a display list holds fewer than 2^32 payloads"),
            kind: PhantomData,
        }
    }

    /// The entry's position in its list's payload buffer.
    pub(crate) fn index(self) -> usize {
        // A `u32` fits in `usize` on every target FLUI builds for.
        self.index as usize
    }
}

impl<T> Clone for PayloadId<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for PayloadId<T> {}

impl<T> PartialEq for PayloadId<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<T> Eq for PayloadId<T> {}

impl<T> fmt::Debug for PayloadId<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PayloadId").field(&self.index).finish()
    }
}

/// The area inside `outer` and outside `inner`, which
/// [`DrawOp::DRRect`](super::DrawOp::DRRect) fills.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct NestedRRects {
    /// Outer rounded rectangle.
    pub outer: RRect,
    /// Inner rounded rectangle.
    pub inner: RRect,
}

impl NestedRRects {
    /// The area inside `outer` and outside `inner`.
    #[must_use]
    pub const fn new(outer: RRect, inner: RRect) -> Self {
        Self { outer, inner }
    }
}

/// Where [`DrawOp::ImageRegion`](super::DrawOp::ImageRegion) places its
/// source texels (ADR-0115).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ImageRegionPlacement {
    /// Positive in-bounds source rectangle in image texels.
    pub src: Rect<f64>,
    /// Logical destination; repeated draws cover this rectangle.
    pub dst: Rect<f64>,
    /// Fitted logical tile rectangle, including aligned phase.
    /// `None` keeps the natural source size and destination-origin phase.
    pub tile: Option<Rect<f64>>,
    /// Repeated axes, or a single destination quad.
    pub repeat: ImageRepeat,
    /// Filters the image's interpolated colour, before the paint's colour and opacity.
    pub filter: Option<ColorFilter>,
}

/// Where [`DrawOp::ImageNineSlice`](super::DrawOp::ImageNineSlice) places its
/// center slice and destination rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ImageNineSlicePlacement {
    /// Center slice rectangle within the image (in image coords).
    pub center_slice: Rect<f64>,
    /// Destination rectangle.
    pub dst: Rect<f64>,
}

impl ImageNineSlicePlacement {
    /// Creates a nine-slice placement from its center slice and destination rect.
    #[must_use]
    pub const fn new(center_slice: Rect<f64>, dst: Rect<f64>) -> Self {
        Self { center_slice, dst }
    }
}

/// Where [`DrawOp::Texture`](super::DrawOp::Texture) places its sampled
/// texture.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct TexturePlacement {
    /// Destination rectangle.
    pub dst: Rect<f64>,
    /// Source rectangle within the texture (None = entire texture).
    pub src: Option<Rect<f64>>,
    /// Filter quality for texture sampling.
    pub filter_quality: FilterQuality,
    /// Opacity (0.0 = transparent, 1.0 = opaque).
    pub opacity: f64,
}

impl TexturePlacement {
    /// Creates a texture placement.
    #[must_use]
    pub const fn new(
        dst: Rect<f64>,
        src: Option<Rect<f64>>,
        filter_quality: FilterQuality,
        opacity: f64,
    ) -> Self {
        Self {
            dst,
            src,
            filter_quality,
            opacity,
        }
    }
}

/// Custom triangle mesh drawn by [`DrawOp::Vertices`](super::DrawOp::Vertices),
/// as Flutter's `Vertices` (ADR-0457 §2).
///
/// The list keeps `mode` as recorded, so equality and the fingerprint tell a
/// strip from the triangle list it expands to; the engine expands it when it
/// records the draw.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct VertexMesh {
    /// How [`Self::indices`] form triangles.
    pub mode: VertexMode,
    /// Vertex positions.
    pub vertices: Vec<Point<f64>>,
    /// Optional vertex colors (must match vertices length).
    pub colors: Option<Vec<Color>>,
    /// Optional points at which the paint's shader is sampled, one per vertex,
    /// in the canvas's local coordinates (must match vertices length).
    pub tex_coords: Option<Vec<Point<f64>>>,
    /// Indices into [`Self::vertices`], read as `mode` says. Each is below the
    /// vertex count, or the engine leaves the list out of the frame with a
    /// typed error.
    pub indices: Vec<u32>,
}

impl VertexMesh {
    /// Creates a vertex mesh payload.
    #[must_use]
    pub const fn new(
        mode: VertexMode,
        vertices: Vec<Point<f64>>,
        colors: Option<Vec<Color>>,
        tex_coords: Option<Vec<Point<f64>>>,
        indices: Vec<u32>,
    ) -> Self {
        Self {
            mode,
            vertices,
            colors,
            tex_coords,
            indices,
        }
    }
}

/// Sprite instances drawn by [`DrawOp::Atlas`](super::DrawOp::Atlas).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpriteAtlas {
    /// Source rectangles in atlas (sprite locations).
    pub sprites: Vec<Rect<f64>>,
    /// Destination transforms for each sprite.
    pub transforms: Vec<Matrix4>,
    /// Optional colors to blend with each sprite.
    pub colors: Option<Vec<Color>>,
    /// Blend mode.
    pub blend_mode: BlendMode,
}

impl SpriteAtlas {
    /// Creates a sprite atlas payload.
    #[must_use]
    pub const fn new(
        sprites: Vec<Rect<f64>>,
        transforms: Vec<Matrix4>,
        colors: Option<Vec<Color>>,
        blend_mode: BlendMode,
    ) -> Self {
        Self {
            sprites,
            transforms,
            colors,
            blend_mode,
        }
    }
}

/// 3D PBR scene or 3D-projected 2D card group carried by [`DrawOp::Spatial`](super::DrawOp::Spatial).
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "closed 3D-in-2D and 2D-in-3D payload matched exhaustively by flui-engine"
)]
pub enum SpatialPlacement {
    /// `3D-in-2D` PBR viewport (`Scene3d`).
    Scene3d(std::sync::Arc<Scene3d>),
    /// `2D-in-3D` perspective `Mat4` card group (`CardScene3d`).
    CardScene3d(std::sync::Arc<CardScene3d>),
}

/// A kind of payload a display list keeps beside its commands: [`Path`],
/// [`RRect`], [`RSuperellipse`], [`NestedRRects`], [`ImageRegionPlacement`],
/// [`ImageNineSlicePlacement`], [`TexturePlacement`], [`VertexMesh`],
/// [`MeshGradient`], [`DrawnLines`], [`AreaMesh`], [`SpriteAtlas`], [`ColorFilter`], [`BorderBand`] and
/// [`SpatialPlacement`].
pub trait Payload: private::Sealed {}

impl Payload for Path {}
impl Payload for RRect {}
impl Payload for RSuperellipse {}
impl Payload for NestedRRects {}
impl Payload for BorderBand {}
impl Payload for ImageRegionPlacement {}
impl Payload for ImageNineSlicePlacement {}
impl Payload for TexturePlacement {}
impl Payload for VertexMesh {}
impl Payload for MeshGradient {}
impl Payload for DrawnLines {}
impl Payload for AreaMesh {}
impl Payload for SpriteAtlas {}
impl Payload for ColorFilter {}
impl Payload for SpatialPlacement {}

pub(crate) use private::StoredPayload;

mod private {
    use super::{
        AreaMesh, BorderBand, ColorFilter, DrawnLines, ImageNineSlicePlacement,
        ImageRegionPlacement, MeshGradient, NestedRRects, Path, RRect, RSuperellipse,
        SpatialPlacement, SpriteAtlas, TexturePlacement, VertexMesh,
    };

    /// One entry of a list's payload buffer.
    #[derive(Debug, Clone)]
    pub enum StoredPayload {
        Path(Path),
        RRect(RRect),
        RSuperellipse(RSuperellipse),
        NestedRRects(NestedRRects),
        BorderBand(BorderBand),
        ImageRegion(ImageRegionPlacement),
        ImageNineSlice(ImageNineSlicePlacement),
        Texture(TexturePlacement),
        Vertices(VertexMesh),
        MeshGradient(MeshGradient),
        Lines(DrawnLines),
        Areas(AreaMesh),
        Atlas(SpriteAtlas),
        ColorFilter(ColorFilter),
        Spatial(SpatialPlacement),
    }

    impl StoredPayload {
        /// Whether `self` is known to hold the same payload as `other`
        /// without any work that allocates, so an op can name the entry
        /// already stored instead of storing a copy.
        pub fn known_equal(&self, other: &Self) -> bool {
            match (self, other) {
                (Self::Path(mine), Self::Path(theirs)) => mine.known_equal(theirs),
                (Self::RRect(mine), Self::RRect(theirs)) => mine == theirs,
                (Self::RSuperellipse(mine), Self::RSuperellipse(theirs)) => mine == theirs,
                (Self::NestedRRects(mine), Self::NestedRRects(theirs)) => mine == theirs,
                (Self::BorderBand(mine), Self::BorderBand(theirs)) => mine == theirs,
                (Self::ImageRegion(mine), Self::ImageRegion(theirs)) => mine == theirs,
                (Self::ImageNineSlice(mine), Self::ImageNineSlice(theirs)) => mine == theirs,
                (Self::Texture(mine), Self::Texture(theirs)) => mine == theirs,
                (Self::ColorFilter(mine), Self::ColorFilter(theirs)) => mine == theirs,
                (Self::MeshGradient(mine), Self::MeshGradient(theirs)) => mine == theirs,
                (Self::Lines(mine), Self::Lines(theirs)) => mine == theirs,
                (Self::Areas(mine), Self::Areas(theirs)) => mine == theirs,
                (Self::Spatial(mine), Self::Spatial(theirs)) => mine == theirs,
                _ => false,
            }
        }
    }

    /// Moves a payload into and reads it out of a buffer entry.
    pub trait Sealed: Sized {
        fn into_stored(self) -> StoredPayload;
        fn from_stored(stored: &StoredPayload) -> Option<&Self>;
    }

    impl Sealed for Path {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::Path(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Path(path) => Some(path),
                _ => None,
            }
        }
    }

    impl Sealed for NestedRRects {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::NestedRRects(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::NestedRRects(rrects) => Some(rrects),
                _ => None,
            }
        }
    }

    impl Sealed for BorderBand {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::BorderBand(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::BorderBand(band) => Some(band),
                _ => None,
            }
        }
    }

    impl Sealed for ImageRegionPlacement {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::ImageRegion(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::ImageRegion(region) => Some(region),
                _ => None,
            }
        }
    }

    impl Sealed for RRect {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::RRect(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::RRect(rrect) => Some(rrect),
                _ => None,
            }
        }
    }

    impl Sealed for RSuperellipse {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::RSuperellipse(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::RSuperellipse(rse) => Some(rse),
                _ => None,
            }
        }
    }

    impl Sealed for ImageNineSlicePlacement {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::ImageNineSlice(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::ImageNineSlice(slice) => Some(slice),
                _ => None,
            }
        }
    }

    impl Sealed for TexturePlacement {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::Texture(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Texture(placement) => Some(placement),
                _ => None,
            }
        }
    }

    impl Sealed for VertexMesh {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::Vertices(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Vertices(mesh) => Some(mesh),
                _ => None,
            }
        }
    }

    impl Sealed for MeshGradient {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::MeshGradient(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::MeshGradient(mesh) => Some(mesh),
                _ => None,
            }
        }
    }

    impl Sealed for DrawnLines {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::Lines(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Lines(lines) => Some(lines),
                _ => None,
            }
        }
    }

    impl Sealed for AreaMesh {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::Areas(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Areas(areas) => Some(areas),
                _ => None,
            }
        }
    }

    impl Sealed for SpriteAtlas {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::Atlas(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Atlas(atlas) => Some(atlas),
                _ => None,
            }
        }
    }

    impl Sealed for ColorFilter {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::ColorFilter(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::ColorFilter(filter) => Some(filter),
                _ => None,
            }
        }
    }

    impl Sealed for SpatialPlacement {
        fn into_stored(self) -> StoredPayload {
            StoredPayload::Spatial(self)
        }
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Spatial(spatial) => Some(spatial),
                _ => None,
            }
        }
    }
}

/// The payload `id` names in `payloads`.
#[expect(
    clippy::expect_used,
    reason = "an id is minted by its own list and rebased with its payloads, and the kind is sealed"
)]
pub(crate) fn resolve<T: Payload>(payloads: &[StoredPayload], id: PayloadId<T>) -> &T {
    lookup(payloads, id)
        .expect("BUG: a payload id names an entry of its own kind in the list it was read with")
}

/// The payload `id` names in `payloads`, or `None` when the entry is missing
/// or of another kind.
pub(crate) fn lookup<T: Payload>(payloads: &[StoredPayload], id: PayloadId<T>) -> Option<&T> {
    payloads.get(id.index()).and_then(T::from_stored)
}
