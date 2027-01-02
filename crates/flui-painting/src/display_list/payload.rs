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

use super::recorded::MarkedKind;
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
pub trait Payload: private::Sealed {
    /// Asks that this program records payloads of the kind, before code that
    /// serves only what a list's reader made of one (ADR-0594).
    ///
    /// # Panics
    ///
    /// Panics when it never recorded one.
    #[inline]
    fn expect_recorded() {
        <Self as MarkedKind>::mark().expect_marked();
    }
}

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

pub(crate) use private::{SpareColdPayloads, StoredPayload, recycle_cold};

mod private {
    use flui_foundation::reached::ReachedFlag;
    use smallvec::SmallVec;

    use super::super::recorded::{MarkedKind, RecordedPayload};

    use super::{
        AreaMesh, BorderBand, ColorFilter, DrawnLines, ImageNineSlicePlacement,
        ImageRegionPlacement, MeshGradient, NestedRRects, Path, RRect, RSuperellipse,
        SpatialPlacement, SpriteAtlas, TexturePlacement, VertexMesh,
    };

    /// Recycled heap boxes for the three cold `>= 192 B` payload variants so
    /// re-recording into a cleared or refilled [`DisplayList`](super::super::DisplayList)
    /// allocates zero blocks on warm frames while keeping [`StoredPayload`] `<= 152 B`.
    #[derive(Debug, Default)]
    pub struct SpareColdPayloads {
        nested_rrects: SmallVec<[Box<RecordedPayload<NestedRRects>>; 2]>,
        border_bands: SmallVec<[Box<RecordedPayload<BorderBand>>; 2]>,
        image_regions: SmallVec<[Box<RecordedPayload<ImageRegionPlacement>>; 2]>,
    }

    impl Clone for SpareColdPayloads {
        fn clone(&self) -> Self {
            Self::default()
        }
    }

    impl SpareColdPayloads {
        pub fn is_empty(&self) -> bool {
            self.nested_rrects.is_empty()
                && self.border_bands.is_empty()
                && self.image_regions.is_empty()
        }

        pub fn shrink_to(&mut self, room: usize) {
            self.nested_rrects.truncate(room);
            if self.nested_rrects.capacity() > room {
                self.nested_rrects.shrink_to_fit();
            }
            self.border_bands.truncate(room);
            if self.border_bands.capacity() > room {
                self.border_bands.shrink_to_fit();
            }
            self.image_regions.truncate(room);
            if self.image_regions.capacity() > room {
                self.image_regions.shrink_to_fit();
            }
        }

        pub fn take_room(&mut self, emptied: &mut Self) {
            if self.nested_rrects.len() < emptied.nested_rrects.len() {
                std::mem::swap(&mut self.nested_rrects, &mut emptied.nested_rrects);
            }
            if self.border_bands.len() < emptied.border_bands.len() {
                std::mem::swap(&mut self.border_bands, &mut emptied.border_bands);
            }
            if self.image_regions.len() < emptied.image_regions.len() {
                std::mem::swap(&mut self.image_regions, &mut emptied.image_regions);
            }
        }

        pub fn absorb(&mut self, mut other: Self) {
            self.nested_rrects.append(&mut other.nested_rrects);
            self.border_bands.append(&mut other.border_bands);
            self.image_regions.append(&mut other.image_regions);
        }
    }

    /// Returns any boxed cold payload allocation to `spare` instead of freeing it;
    /// drops all other payload kinds in place.
    #[inline]
    pub fn recycle_cold(spare: &mut Option<Box<SpareColdPayloads>>, entry: StoredPayload) {
        match entry {
            StoredPayload::NestedRRects(boxed) => {
                spare.get_or_insert_default().nested_rrects.push(boxed);
            }
            StoredPayload::BorderBand(boxed) => {
                spare.get_or_insert_default().border_bands.push(boxed);
            }
            StoredPayload::ImageRegion(boxed) => {
                spare.get_or_insert_default().image_regions.push(boxed);
            }
            _ => drop(entry),
        }
    }

    /// One entry of a list's payload buffer.
    ///
    /// Payloads larger than [`Path`] (`144 B`) and cold in typical UI scenes
    /// (`NestedRRects` `192 B`, `BorderBand` `200 B`, `ImageRegionPlacement` `216 B`)
    /// sit behind `Box` so every inline `RRect`, `RSuperellipse`, `Path`,
    /// `ColorFilter` and `TexturePlacement` avoids `72 B` of dead tail padding.
    #[derive(Debug, Clone)]
    pub enum StoredPayload {
        Path(RecordedPayload<Path>),
        RRect(RecordedPayload<RRect>),
        RSuperellipse(RecordedPayload<RSuperellipse>),
        NestedRRects(Box<RecordedPayload<NestedRRects>>),
        BorderBand(Box<RecordedPayload<BorderBand>>),
        ImageRegion(Box<RecordedPayload<ImageRegionPlacement>>),
        ImageNineSlice(RecordedPayload<ImageNineSlicePlacement>),
        Texture(RecordedPayload<TexturePlacement>),
        Vertices(RecordedPayload<VertexMesh>),
        MeshGradient(RecordedPayload<MeshGradient>),
        Lines(RecordedPayload<DrawnLines>),
        Areas(RecordedPayload<AreaMesh>),
        Atlas(RecordedPayload<SpriteAtlas>),
        ColorFilter(RecordedPayload<ColorFilter>),
        Spatial(RecordedPayload<SpatialPlacement>),
    }

    /// Moves a payload into and reads it out of a buffer entry.
    pub trait Sealed: MarkedKind + Sized {
        fn known_equal_stored(&self, stored: &StoredPayload) -> bool;
        fn into_stored(self, spare: &mut Option<Box<SpareColdPayloads>>) -> StoredPayload;
        fn from_stored(stored: &StoredPayload) -> Option<&Self>;
    }

    impl Sealed for Path {
        fn known_equal_stored(&self, stored: &StoredPayload) -> bool {
            matches!(stored, StoredPayload::Path(other) if self.known_equal(other.read()))
        }

        fn into_stored(self, _spare: &mut Option<Box<SpareColdPayloads>>) -> StoredPayload {
            StoredPayload::Path(RecordedPayload::new(self))
        }

        #[inline]
        fn from_stored(stored: &StoredPayload) -> Option<&Self> {
            match stored {
                StoredPayload::Path(payload) => Some(payload.read()),
                _ => None,
            }
        }
    }

    impl MarkedKind for Path {
        #[inline]
        fn mark() -> &'static ReachedFlag {
            static RECORDED: ReachedFlag = ReachedFlag::new();
            &RECORDED
        }
    }

    macro_rules! payload_kinds {
        (
            eq_inline: { $($kind:ident => $entry:ident),* $(,)? },
            neq_inline: { $($nkind:ident => $nentry:ident),* $(,)? },
            boxed: { $($bkind:ident => ($bentry:ident, $field:ident)),* $(,)? } $(,)?
        ) => {
            $(impl MarkedKind for $kind {
                #[inline]
                fn mark() -> &'static ReachedFlag {
                    static RECORDED: ReachedFlag = ReachedFlag::new();
                    &RECORDED
                }
            }

            impl Sealed for $kind {
                fn known_equal_stored(&self, stored: &StoredPayload) -> bool {
                    matches!(stored, StoredPayload::$entry(other) if self == other.read())
                }

                fn into_stored(self, _spare: &mut Option<Box<SpareColdPayloads>>) -> StoredPayload {
                    StoredPayload::$entry(RecordedPayload::new(self))
                }

                #[inline]
                fn from_stored(stored: &StoredPayload) -> Option<&Self> {
                    match stored {
                        StoredPayload::$entry(payload) => Some(payload.read()),
                        _ => None,
                    }
                }
            })*

            $(impl MarkedKind for $nkind {
                #[inline]
                fn mark() -> &'static ReachedFlag {
                    static RECORDED: ReachedFlag = ReachedFlag::new();
                    &RECORDED
                }
            }

            impl Sealed for $nkind {
                fn known_equal_stored(&self, _stored: &StoredPayload) -> bool {
                    false
                }

                fn into_stored(self, _spare: &mut Option<Box<SpareColdPayloads>>) -> StoredPayload {
                    StoredPayload::$nentry(RecordedPayload::new(self))
                }

                #[inline]
                fn from_stored(stored: &StoredPayload) -> Option<&Self> {
                    match stored {
                        StoredPayload::$nentry(payload) => Some(payload.read()),
                        _ => None,
                    }
                }
            })*

            $(impl MarkedKind for $bkind {
                #[inline]
                fn mark() -> &'static ReachedFlag {
                    static RECORDED: ReachedFlag = ReachedFlag::new();
                    &RECORDED
                }
            }

            impl Sealed for $bkind {
                fn known_equal_stored(&self, stored: &StoredPayload) -> bool {
                    matches!(stored, StoredPayload::$bentry(other) if self == other.read())
                }

                fn into_stored(self, spare: &mut Option<Box<SpareColdPayloads>>) -> StoredPayload {
                    let wrapped = RecordedPayload::new(self);
                    let boxed = if let Some(mut recycled) =
                        spare.as_mut().and_then(|pool| pool.$field.pop())
                    {
                        *recycled = wrapped;
                        recycled
                    } else {
                        Box::new(wrapped)
                    };
                    StoredPayload::$bentry(boxed)
                }

                #[inline]
                fn from_stored(stored: &StoredPayload) -> Option<&Self> {
                    match stored {
                        StoredPayload::$bentry(payload) => Some(payload.read()),
                        _ => None,
                    }
                }
            })*

            impl StoredPayload {
                /// Marks every kind as recorded.
                pub fn mark_every_kind() {
                    <Path as MarkedKind>::mark().mark();
                    $(<$kind as MarkedKind>::mark().mark();)*
                    $(<$nkind as MarkedKind>::mark().mark();)*
                    $(<$bkind as MarkedKind>::mark().mark();)*
                }
            }
        };
    }

    payload_kinds! {
        eq_inline: {
            RRect => RRect,
            RSuperellipse => RSuperellipse,
            ImageNineSlicePlacement => ImageNineSlice,
            TexturePlacement => Texture,
            MeshGradient => MeshGradient,
            DrawnLines => Lines,
            AreaMesh => Areas,
            ColorFilter => ColorFilter,
            SpatialPlacement => Spatial,
        },
        neq_inline: {
            VertexMesh => Vertices,
            SpriteAtlas => Atlas,
        },
        boxed: {
            NestedRRects => (NestedRRects, nested_rrects),
            BorderBand => (BorderBand, border_bands),
            ImageRegionPlacement => (ImageRegion, image_regions),
        },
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
