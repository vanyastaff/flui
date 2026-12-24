//! The header of a gradient that fills glyphs or a path, held among the gradient stops
//! (ADR-0509 §5).

use bytemuck::{Pod, Zeroable};

use super::GradientStop;

/// The bit a gradient's kind starts at in [`GradientHeader::flags`], above what
/// [`pack_gradient_flags`](super::gradient::pack_gradient_flags) packs.
pub(crate) const GRADIENT_KIND_SHIFT: u32 = 5;

/// What `gradients/header.wgsl` reads of a gradient beside its stops, once per vertex: as
/// long as two stops, it stands in their table, after the stops it names.
///
/// Its numbers are whole where they count or flag, and small enough for `f32` to hold each
/// exactly.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct GradientHeader {
    /// How far one unit of the space the vertices are placed in goes in the gradient's box.
    pub scale: f32,
    /// The size of the box the gradient is laid over.
    pub box_size: [f32; 2],
    /// `tile_mode | (encoding << 2) | (kind << 5)`: a linear gradient is `0`, a radial `1`
    /// and a sweep `2`.
    pub flags: f32,
    /// How many stops it has, or points where its flags say so ([`EVEN`](crate::record::ramps::StopEncoding::EVEN)).
    pub stop_count: f32,
    /// How far before the header the first of them stands, in stops: the table may move under both.
    pub stops_back: f32,
    /// Always zero.
    pub padding: [f32; 2],
    /// The geometry of its kind: a linear gradient's coefficients, a radial's second circle, a
    /// sweep's centre and angles.
    pub geometry: [f32; 4],
    /// A radial gradient's first circle and inverse coordinate scale.
    pub focal: [f32; 4],
}

static_assertions::const_assert_eq!(
    std::mem::size_of::<GradientHeader>(),
    GradientHeader::STOPS * std::mem::size_of::<GradientStop>()
);

impl GradientHeader {
    /// How many stops long a header is.
    pub(crate) const STOPS: usize = 2;

    /// The header as the stops it stands among.
    pub(crate) fn into_stops(self) -> [GradientStop; Self::STOPS] {
        bytemuck::cast(self)
    }
}
