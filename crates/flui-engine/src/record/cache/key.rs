//! Keys and chunk slot origins for the recording cache (ADR-0304 §9).

use std::num::NonZeroU64;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::canonical_bits_f64;
use flui_layer::{BoundaryContent, ContentVersion, SceneNodeId};

use crate::record::ctm::{Ctm, GridKind};
use crate::record::pixel_shift::{PixelOrigin, split_translation};

/// Whether a frame may replay recordings from the cache. A publication whose
/// damage is `Full(DamageOff)` (`FLUI_DAMAGE=off`) records every chunk: the
/// switch is the fallback for stale pixels, the cache's among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachePolicy {
    Enabled,
    Bypass,
}

impl CachePolicy {
    /// The cache policy a frame of `damage` is drawn with: bypassed for
    /// `Full(DamageOff)`.
    pub(crate) fn for_damage(damage: &flui_layer::DamageRegion) -> Self {
        match damage {
            flui_layer::DamageRegion::Full(reason)
                if *reason == flui_layer::FullReason::DamageOff =>
            {
                Self::Bypass
            }
            _ => Self::Enabled,
        }
    }
}

/// The painter's resources as a whole, for the scenes of one font source: it
/// advances when the source's fonts are reset, after which a key may name
/// another face, and when a raster panic drops every recording, and a
/// recording keyed by an older one never replays. An evicted glyph or image
/// does not advance it: the generation of its tile or its own tells the
/// splice (ADR-0461 §3). The target format is not among them: a kept
/// recording names no pipeline. Minted from an [`IdMint`], so it never
/// repeats.
///
/// [`IdMint`]: flui_foundation::IdMint
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ResourceEpoch(pub(super) NonZeroU64);

/// The device transform a chunk is recorded under, as far as its IR depends
/// on it, in canonical bits (ADR-0098 §4), with the grid it fits edges to
/// (ADR-0425 §3). Under a `Direct` grid the bits are the rest frame's: its
/// scale and the fraction of its offset, so a carried translation, whole
/// pixels by construction, changes no bit of the key. Under `Off` they are
/// the linear part and the fraction of the drawing translation. The whole
/// pixels are the chunk's [`PixelOrigin`], which a replay shifts its IR by.
/// The transform is read settled ([`Ctm::settled`]), so a move by whole pixels
/// keeps every bit whatever its scale, and one by a fraction of a pixel
/// records again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct RasterKey {
    pub(super) grid: GridKind,
    pub(super) linear: [u64; 4],
    pub(super) fraction: [u64; 2],
}

/// A translation at or past this many device pixels is not cached: below
/// it, a coordinate's fractional part is exact in `f32`.
const TRANSLATION_LIMIT: f64 = 8_388_608.0;

impl RasterKey {
    /// The key of a chunk entered under `ctm` and the origin it is drawn at;
    /// `None` for a transform that is not a finite 2D affine one, or
    /// translates past the f32 lattice.
    pub(crate) fn from_ctm(ctm: &Ctm) -> Option<(Self, PixelOrigin)> {
        let ctm = ctm.settled();
        let m = ctm.draw().to_cols_array();
        let planar = [m[2], m[3], m[6], m[7], m[8], m[9], m[11], m[14]]
            .iter()
            .all(|&value| value == 0.0)
            && m[10] == 1.0
            && m[15] == 1.0;
        let finite = [m[0], m[1], m[4], m[5], m[12], m[13]]
            .iter()
            .all(|value| value.is_finite());
        if !planar
            || !finite
            || m[12].abs() >= TRANSLATION_LIMIT
            || m[13].abs() >= TRANSLATION_LIMIT
        {
            return None;
        }
        if let Some(frame) = ctm.pixel_frame() {
            let [x, y] = frame.whole();
            if x.abs() >= TRANSLATION_LIMIT || y.abs() >= TRANSLATION_LIMIT {
                return None;
            }
            let ([sx, sy], [fx, fy]) = (frame.scale(), frame.fraction());
            let key = Self {
                grid: GridKind::Direct,
                linear: [canonical_bits_f64(sx), 0, 0, canonical_bits_f64(sy)],
                fraction: [canonical_bits_f64(fx), canonical_bits_f64(fy)],
            };
            return Some((key, PixelOrigin::from_bounded(x, y)));
        }
        let key = Self {
            grid: GridKind::Off,
            linear: [m[0], m[1], m[4], m[5]].map(canonical_bits_f64),
            fraction: [m[12], m[13]].map(|t| canonical_bits_f64(split_translation(t).1)),
        };
        Some((key, PixelOrigin::from_bounded(m[12], m[13])))
    }
}

/// What a chunk's IR bakes from outside it, beyond its transform: the size
/// of the target, which a fill of the whole target (`DrawOp::Color`,
/// `DrawOp::Paint`) records, and whether its glyphs hold a coverage for each
/// stripe of a pixel (ADR-0528 §2). The scissor, the SDF clip and the clip chain it is
/// entered under are not in it: a chunk is recorded in its own pixel frame, and
/// the splice applies the entry's (ADR-0306 §2). What a recording left out for its
/// window it knows itself ([`ChunkRecording::shows`](super::ChunkRecording::shows)).
/// Nor is an opacity: a translucent layer is a group of its own, and the
/// group's composite applies it. Flutter's raster cache likewise keys an entry
/// on its matrix and picture and the parent clip layer applies when the entry
/// is drawn.
///
/// What a stroke took from the clip the recording itself knows, and a clip under which it would
/// differ asks for a new one ([`ChunkRecording::stands_under`](super::ChunkRecording::stands_under)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct AmbientKey {
    viewport: (u32, u32),
    stripes: bool,
}

impl AmbientKey {
    /// The ambient of a chunk entered on a target of `viewport` pixels, its text with `stripes`
    /// or without (ADR-0528 §2).
    pub(crate) const fn new(viewport: (u32, u32), stripes: bool) -> Self {
        Self { viewport, stripes }
    }
}

/// Which recording of which chunk under which state (ADR-0304 §9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct RecordingKey {
    pub(crate) content: ContentVersion,
    pub(crate) raster: RasterKey,
    pub(crate) ambient: AmbientKey,
    pub(crate) epoch: ResourceEpoch,
}

/// Stable logical slot of one painted chunk within a scene node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ChunkSlot {
    pub(crate) node: SceneNodeId,
    pub(crate) owner: RenderId,
    pub(crate) ordinal: u32,
}

/// Where a recorded chunk was drawn: its logical slot and the content of the
/// slot's node, which holds it. Built only for a recording the cache keeps.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChunkOrigin<'a> {
    pub(crate) slot: ChunkSlot,
    pub(crate) content: &'a Arc<BoundaryContent>,
}
