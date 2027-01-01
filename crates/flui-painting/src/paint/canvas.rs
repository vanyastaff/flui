//! Canvas painting primitives.

/// How a shader (gradient or image) samples beyond its defined bounds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "every backend encodes each tile mode in its shader"
)]
pub enum TileMode {
    /// Edge colors are extended (clamped) beyond the bounds.
    ///
    /// Samples outside the gradient or image use the nearest edge color.
    #[default]
    Clamp,

    /// Edge colors repeat from the first color again.
    ///
    /// This is the most common tiling mode for patterns.
    Repeat,

    /// Edge colors repeat, but mirrored.
    ///
    /// On each repetition, the pattern is mirrored.
    Mirror,

    /// Edge colors are rendered as transparent.
    ///
    /// Outside the bounds of the gradient or shader, transparent pixels are
    /// rendered.
    Decal,
}

/// Quality levels for sampling images and scaled textures (ADR-0457 §1).
///
/// An image larger than the device's texture side is read from the levels of its mip chain that
/// fit it. An image draw of a decoded SDR image that shows it closer than they hold reads tiles of
/// one level where there is memory for them: at [`Medium`](Self::Medium) and [`High`](Self::High)
/// it is sampled as at [`Low`](Self::Low), with the bicubic magnification of `High`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum FilterQuality {
    /// Nearest neighbor sampling.
    ///
    /// Fastest, but lowest quality. Good for pixel art.
    None,

    /// Bilinear interpolation of the image's one level.
    ///
    /// A reasonable quality/performance trade-off; the default. An image drawn
    /// at less than half its pixels aliases.
    #[default]
    Low,

    /// Trilinear interpolation through a mip chain, averaging up to four points along the
    /// longer axis of a pixel's footprint.
    ///
    /// A decoded image is sampled through a mip chain the engine builds on its
    /// first draw at this quality, which adds about a third to its texture memory (a
    /// small one shares a texture with others, in cells of 16 texels). A
    /// draw that shows a texel over at least one pixel reads level zero
    /// bilinearly.
    Medium,

    /// [`Medium`](Self::Medium) where the draw minifies the image, and
    /// Mitchell-Netravali bicubic interpolation (`B = C = 1/3`) of level zero
    /// where it magnifies it along both axes.
    ///
    /// The cubic reads 16 texels per pixel and draws in the same pass as the
    /// other qualities. Its negative lobes are clamped, so a magnified edge
    /// never rings past the colours on either side of it.
    High,
}

/// Fill rules that determine which regions of a path are inside it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a path fills by the non-zero or the even-odd rule"
)]
pub enum PathFillType {
    /// The non-zero winding rule.
    ///
    /// A point is inside the path if the signed sum of edge crossings
    /// (winding number) is non-zero.
    #[default]
    NonZero,

    /// The even-odd fill rule.
    ///
    /// A point is inside the path if the number of edge crossings is odd.
    EvenOdd,
}

/// Styles for the endings of unclosed stroked contours.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a stroke ends butt, round or square"
)]
pub enum StrokeCap {
    /// Begin and end contours with a flat edge and no extension.
    #[default]
    Butt,

    /// Begin and end contours with a semi-circle extension.
    Round,

    /// Begin and end contours with a half-square extension.
    Square,
}

/// Styles for the joints between stroked line segments.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a stroke joins mitred, round or bevelled"
)]
pub enum StrokeJoin {
    /// Join line segments with a sharp corner, extended to the miter limit.
    #[default]
    Miter,

    /// Join line segments with a rounded corner.
    Round,

    /// Join line segments with a beveled corner.
    Bevel,
}

/// An opaque identifier for a texture registered with the rendering engine.
///
/// A texture registry issues it: flui-layer's `TextureRegistry`, from 1 up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TextureId(u64);

impl TextureId {
    /// Creates a texture identifier wrapping the given raw id.
    #[must_use]
    #[inline]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The texture as an object nodes share by identity ([`ToValue`](flui_foundation::inspect::ToValue)
    /// describes it so): a description names it by the order it was met in among the textures
    /// it holds, not by the id the registry minted, so two registries that minted other ids
    /// describe one frame alike.
    #[must_use]
    pub const fn shared(self) -> flui_foundation::inspect::SharedObject<'static> {
        flui_foundation::inspect::SharedObject::minted("Texture", self.0)
    }

    /// Returns the raw `u64` value of this identifier.
    #[must_use]
    #[inline]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A texture describes itself as the shared object [`TextureId::shared`] names.
impl flui_foundation::inspect::ToValue for TextureId {
    fn to_value(&self) -> flui_foundation::inspect::Value<'_> {
        flui_foundation::inspect::Value::Shared(self.shared())
    }
}

/// How a list of points is interpreted when drawn to a canvas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "points draw as points, lines or a polygon"
)]
pub enum PointMode {
    /// Draw each point as a separate dot, filled whatever the paint's style:
    /// a disc `stroke_width` across for `StrokeCap::Round`, else a square
    /// `stroke_width` on a side; a width of 0 is one device pixel.
    #[default]
    Points,

    /// Draw lines between consecutive points
    ///
    /// Points are connected pairwise: [p0, p1], [p2, p3], etc.
    /// If there's an odd number of points, the last point is ignored.
    Lines,

    /// Draw one open polyline through every point in order, stroked as one
    /// path whatever the paint's style: each corner takes the paint's join,
    /// and nothing returns from the last point to the first. A closed
    /// polygon is [`Path::polygon`](crate::paint::Path::polygon), stroked.
    Polygon,
}

/// How the indices of a [`VertexMesh`](crate::display_list::VertexMesh) form
/// triangles.
///
/// The engine expands a strip or a fan to a triangle list when it records the
/// draw, so every mode draws through one pipeline and batches with its
/// neighbours (ADR-0457 §2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mesh is a triangle list, strip or fan, as Skia's SkVertices::VertexMode"
)]
pub enum VertexMode {
    /// Each three indices are one triangle.
    #[default]
    Triangles,

    /// Each index after the second closes a triangle with the two before it:
    /// `n` indices give `n - 2` triangles, every second one wound back.
    TriangleStrip,

    /// Each index after the second closes a triangle with the one before it
    /// and the first index: `n` indices give `n - 2` triangles.
    TriangleFan,
}

/// How a mesh combines each vertex's colour, the destination, with the
/// paint's shader sampled at the vertex's texture coordinate, the source
/// (Flutter's `Canvas.drawVertices` blend mode, ADR-0457 §2).
///
/// It lists the Porter-Duff and arithmetic modes, which the engine
/// evaluates per fragment; an advanced mode is not one. The paint's own
/// [`BlendMode`](crate::paint::BlendMode) composites the result over the
/// canvas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "the Porter-Duff and arithmetic modes of BlendMode, which is closed by W3C \
              Compositing Level 1"
)]
pub enum VertexBlendMode {
    /// Neither colour.
    Clear,
    /// The shader alone.
    Src,
    /// The vertex colour alone.
    Dst,
    /// The shader over the vertex colour.
    SrcOver,
    /// The vertex colour over the shader.
    DstOver,
    /// The shader where the vertex colour is.
    SrcIn,
    /// The vertex colour where the shader is.
    DstIn,
    /// The shader where the vertex colour is not.
    SrcOut,
    /// The vertex colour where the shader is not.
    DstOut,
    /// The shader over the vertex colour, inside the vertex colour.
    SrcAtop,
    /// The vertex colour over the shader, inside the shader.
    DstAtop,
    /// Each colour where the other is not.
    Xor,
    /// The sum of both colours.
    Plus,
    /// The product of both colours: the shader tinted by the vertex colour.
    #[default]
    Modulate,
}

impl VertexBlendMode {
    /// The [`BlendMode`](crate::paint::BlendMode) of the same formula.
    #[must_use]
    pub const fn blend_mode(self) -> crate::paint::BlendMode {
        use crate::paint::BlendMode;
        match self {
            Self::Clear => BlendMode::Clear,
            Self::Src => BlendMode::Src,
            Self::Dst => BlendMode::Dst,
            Self::SrcOver => BlendMode::SrcOver,
            Self::DstOver => BlendMode::DstOver,
            Self::SrcIn => BlendMode::SrcIn,
            Self::DstIn => BlendMode::DstIn,
            Self::SrcOut => BlendMode::SrcOut,
            Self::DstOut => BlendMode::DstOut,
            Self::SrcAtop => BlendMode::SrcAtop,
            Self::DstAtop => BlendMode::DstAtop,
            Self::Xor => BlendMode::Xor,
            Self::Plus => BlendMode::Plus,
            Self::Modulate => BlendMode::Modulate,
        }
    }
}
