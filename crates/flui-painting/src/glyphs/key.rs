//! The glyph key: a face named by its font blob, not by a process-global
//! database id (ADR-0416 §5).

use std::num::NonZeroU32;

/// One face: a font blob's id and the face index inside it (a TTC holds
/// several).
///
/// `blob_id` must name the same bytes for as long as a registry holds the
/// face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a font collection is addressed by its data and an index in it"
)]
pub struct FaceKey {
    /// The blob's id.
    pub blob_id: u64,
    /// The face index inside the blob.
    pub index: u32,
}

/// An interned set of normalized variation coordinates; minted by, and
/// meaningful only to, the [`FontRegistry`](super::FontRegistry) that
/// interned it. `None` in a key is the default instance.
///
/// The id carries its registry's identity, so another registry does not
/// resolve it to whichever instance it interned at the same index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VariationId {
    registry: u64,
    index: NonZeroU32,
}

impl VariationId {
    /// The id for the `index`-th instance (0-based) interned by `registry`.
    pub(super) fn from_index(registry: u64, index: usize) -> Option<Self> {
        u32::try_from(index)
            .ok()
            .and_then(|i| i.checked_add(1))
            .and_then(NonZeroU32::new)
            .map(|index| Self { registry, index })
    }

    /// The identity of the registry that minted this id.
    pub(super) const fn registry(self) -> u64 {
        self.registry
    }

    /// The 0-based index this id was minted from.
    pub(super) fn index(self) -> usize {
        // A `u32` always fits `usize` on the targets this crate builds for.
        self.index.get() as usize - 1
    }
}

/// Horizontal quarter-pixel bin: the rule cosmic-text drew with, kept so a
/// glyph draws the bitmap it drew there (`parley_oracle`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a glyph sits in one of four quarter-pixel bins"
)]
pub enum SubpixelBin {
    /// Offset 0.0.
    #[default]
    Zero,
    /// Offset 0.25.
    One,
    /// Offset 0.5.
    Two,
    /// Offset 0.75.
    Three,
}

impl SubpixelBin {
    /// Whole device pixel and bin; NaN maps to `(0, Zero)`.
    ///
    /// Positions beyond the integer range, including infinities, saturate to
    /// the corresponding `i32` endpoint with a zero bin. Glyph placement checks
    /// representability separately and omits those positions rather than drawing
    /// at a saturated coordinate.
    ///
    /// Floors and then bins the fraction, with `cosmic_text::SubpixelBin::new`'s
    /// edges for a non-negative position: `[0, 0.125)` is the pixel's own
    /// zero bin, a quarter's bin is centred on its quarter, and `[0.875, 1)`
    /// is the next pixel's zero bin. One rule holds for every sign, so a
    /// position moved by whole pixels keeps its bin and moves its pixel by
    /// as many; cosmic-text truncates instead and mirrors the edges below 0,
    /// which places a glyph differently on each side of 0.
    #[must_use]
    pub fn split(position: f32) -> (i32, Self) {
        if position.is_nan() {
            return (0, Self::Zero);
        }
        let floor = position.floor();
        // 2^31 and -2^31 are exact in f32; a floor outside them saturates.
        if floor >= 2_147_483_648.0 {
            return (i32::MAX, Self::Zero);
        }
        if floor < -2_147_483_648.0 {
            return (i32::MIN, Self::Zero);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the floor is a whole number inside the i32 range, checked above"
        )]
        let whole = floor as i32;
        // Exact: a float less its floor is representable.
        let fract = position - floor;
        if fract < 0.125 {
            (whole, Self::Zero)
        } else if fract < 0.375 {
            (whole, Self::One)
        } else if fract < 0.625 {
            (whole, Self::Two)
        } else if fract < 0.875 {
            (whole, Self::Three)
        } else {
            (whole.saturating_add(1), Self::Zero)
        }
    }

    /// 0.0, 0.25, 0.5 or 0.75.
    #[must_use]
    pub const fn offset(self) -> f32 {
        match self {
            Self::Zero => 0.0,
            Self::One => 0.25,
            Self::Two => 0.5,
            Self::Three => 0.75,
        }
    }
}

/// Synthetic styling applied at raster time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Synthesis {
    /// The weight synthetic bold adds to the face's own, in OpenType weight
    /// units (`usWeightClass`); `0` draws the outline as the face has it.
    /// The outline grows by the fake-bold width scaled by this over
    /// [`Self::FULL_EMBOLDEN_WEIGHT`] (painting ARCHITECTURE, mapping
    /// decision 10). Past [`Self::MAX_EMBOLDEN_WEIGHT`] a key is not
    /// rasterized.
    pub embolden_weight: u16,
    /// Synthetic oblique angle in whole degrees; `0` for none. A key skewed
    /// past [`Self::MAX_SKEW_DEGREES`] either way is not rasterized.
    pub skew_degrees: i8,
    /// How far the shape reaches past the outline on every side, corners round, in parts of
    /// [`Self::HALO_PARTS`] an em; `0` draws the glyph itself. It is what lies under a word on a
    /// map (ADR-0626). A colour glyph has none.
    pub halo: u8,
}

impl Synthesis {
    /// Bold by `embolden_weight` and oblique by `skew_degrees`, as the fields say them.
    #[must_use]
    pub const fn new(embolden_weight: u16, skew_degrees: i8) -> Self {
        Self {
            embolden_weight,
            skew_degrees,
            halo: 0,
        }
    }

    /// How many parts of an em [`Self::halo`] is counted in: the widest halo is a third of an em.
    pub const HALO_PARTS: f32 = 768.0;

    /// How far the shape reaches past its outline at `size`, in the unit of `size`.
    #[must_use]
    pub fn halo_width(self, size: f32) -> f32 {
        size * f32::from(self.halo) / Self::HALO_PARTS
    }

    /// The steepest skew a rasterizer draws. Near 90° the shear's tangent
    /// grows without bound, and so would the bitmap; cosmic-text's fake
    /// italic is 14°.
    pub const MAX_SKEW_DEGREES: u8 = 45;

    /// The lightest weight a face is emboldened to: OpenType's SemiBold, the
    /// CSS bold threshold (`font-weight` 600).
    pub const BOLD_THRESHOLD: f32 = 600.0;

    /// The added weight that grows an outline by the whole fake-bold width:
    /// Regular (400) drawn as Bold (700).
    pub const FULL_EMBOLDEN_WEIGHT: u16 = 300;

    /// The most weight synthesis adds: a Thin (100) face drawn as Black
    /// (900) stops at twice the Bold growth, past which counters fill in.
    pub const MAX_EMBOLDEN_WEIGHT: u16 = 2 * Self::FULL_EMBOLDEN_WEIGHT;

    /// The weight to add to a face of weight `face` that has no `wght` axis
    /// when the style asks for `requested`: the difference, rounded and
    /// capped at [`Self::MAX_EMBOLDEN_WEIGHT`], when `requested` is at least
    /// [`Self::BOLD_THRESHOLD`] and at least 100 above the face; `0`
    /// otherwise, and for a weight that is not finite.
    #[must_use]
    pub fn embolden_weight_for(requested: f32, face: f32) -> u16 {
        let added = requested - face;
        if !(requested >= Self::BOLD_THRESHOLD && added >= 100.0) {
            return 0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 100..=MAX_EMBOLDEN_WEIGHT, which u16 holds"
        )]
        let added = added.round().min(f32::from(Self::MAX_EMBOLDEN_WEIGHT)) as u16;
        added
    }

    /// The share of the fake-bold width this synthesis grows an outline by:
    /// `embolden_weight / FULL_EMBOLDEN_WEIGHT`, `0.0` for none.
    #[must_use]
    pub fn embolden_scale(self) -> f32 {
        f32::from(self.embolden_weight) / f32::from(Self::FULL_EMBOLDEN_WEIGHT)
    }

    /// The total outline growth this synthesis draws at `size` px: the
    /// fake-bold width times [`Self::embolden_scale`]. The width is
    /// `size * ratio`, the ratio interpolated linearly from 1/24 at 9 px to
    /// 1/32 at 36 px and clamped outside (painting ARCHITECTURE, mapping
    /// decision 10), so it is at most `size / 24` at any size.
    #[must_use]
    pub fn embolden_width(self, size: f32) -> f32 {
        const KEYS: [f32; 2] = [9.0, 36.0];
        const RATIOS: [f32; 2] = [1.0 / 24.0, 1.0 / 32.0];
        let t = ((size - KEYS[0]) / (KEYS[1] - KEYS[0])).clamp(0.0, 1.0);
        size * (t * (RATIOS[1] - RATIOS[0]) + RATIOS[0]) * self.embolden_scale()
    }
}

const FLAG_MSDF: u8 = 1 << 0;
const FLAG_SUBPIXELS: u8 = 1 << 1;
const FLAG_FOREGROUND: u8 = 1 << 2;

/// Identifies one rasterized bitmap (ADR-0416 §5). Names no shaper and no
/// process table.
///
/// Two equal keys rasterize to equal bitmaps. There is no vertical bin: a
/// glyph's row is truncated before binning, as cosmic-text truncated it, so
/// the vertical bin would always be zero.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    face_blob_id: u64,
    /// `0` whenever `variation_index == 0`, so canonical `None` keys hash and
    /// compare identically.
    variation_registry: u64,
    face_index: u32,
    /// `0` for `None`; `NonZeroU32::get()` for `Some(VariationId)`.
    variation_index: u32,
    size_bits: u32,
    synthesis: Synthesis,
    glyph_id: u16,
    /// `[0; 4]` whenever `FLAG_FOREGROUND` is unset.
    foreground_rgba: [u8; 4],
    /// Kept as a typed enum byte to preserve 252 niches for `Option<GlyphKey>`
    /// with zero padding bytes.
    x_bin: SubpixelBin,
    flags: u8,
}

const _: () = assert!(std::mem::size_of::<GlyphKey>() == 40);
const _: () = assert!(std::mem::size_of::<Option<GlyphKey>>() == 40);

#[expect(
    clippy::missing_fields_in_debug,
    reason = "formats reconstructed logical fields (face, variation, flags, foreground) rather than raw bitpacked storage"
)]
impl std::fmt::Debug for GlyphKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphKey")
            .field("face", &self.face())
            .field("glyph_id", &self.glyph_id)
            .field("size_bits", &self.size_bits)
            .field("variation", &self.variation())
            .field("x_bin", &self.x_bin)
            .field("hinted", &self.hinted())
            .field("msdf", &self.msdf())
            .field("subpixels", &self.subpixels())
            .field("synthesis", &self.synthesis)
            .field("foreground", &self.foreground())
            .finish()
    }
}

impl GlyphKey {
    /// The step a key's size is rounded to, in device pixels.
    ///
    /// A size animated through layout (a font size that grows each frame)
    /// asks for a new size every frame; rounded to this step, it asks for
    /// one bitmap per step it passes instead. A grid glyph is a hinted mask
    /// drawn at whole texels, so the bitmap is not scaled to the exact size
    /// (that would resample the hinting away): the step is fine enough that
    /// the rounded size is within an eighth of a pixel of the exact one, so
    /// a glyph an em wide draws at most an eighth of a pixel larger or
    /// smaller, half the quarter-pixel [`SubpixelBin`] placement already
    /// rounds to. The pen positions come from the exact size. FreeType takes
    /// a character size in 26.6 fixed point, a 1/64 px step. The canonical
    /// distance field size (48) is a multiple of the step and keeps its
    /// value.
    pub const SIZE_STEP: f32 = 0.25;

    /// The size a key made with `size` holds: the nearest multiple of
    /// [`Self::SIZE_STEP`], a half step rounded away from zero.
    ///
    /// A size under half a step, of either sign, rounds to `0.0`, which the
    /// rasterizer refuses, so a glyph that small draws nothing, as one keyed
    /// at its exact size inked nothing visible. A negative size from half a
    /// step down stays negative and is refused too. `-0.0` is held as
    /// `0.0`, and a size that is not finite is kept as given.
    #[must_use]
    pub fn rounded_size(size: f32) -> f32 {
        if size.is_finite() {
            // `-0.0 + 0.0` is `+0.0`; every other value is unchanged.
            (size / Self::SIZE_STEP).round() * Self::SIZE_STEP + 0.0
        } else {
            size
        }
    }

    /// Hinted, default instance, no synthesis. `size` is in device pixels,
    /// held as [`Self::rounded_size`] gives it.
    #[must_use]
    pub fn new(face: FaceKey, glyph_id: u16, size: f32, x_bin: SubpixelBin) -> Self {
        let size = Self::rounded_size(size);
        Self {
            face_blob_id: face.blob_id,
            variation_registry: 0,
            face_index: face.index,
            variation_index: 0,
            size_bits: size.to_bits(),
            synthesis: Synthesis {
                embolden_weight: 0,
                skew_degrees: 0,
                halo: 0,
            },
            glyph_id,
            foreground_rgba: [0; 4],
            x_bin,
            flags: 0,
        }
    }

    /// This key at the variation instance `variation` (`None`: the default).
    #[must_use]
    pub const fn with_variation(mut self, variation: Option<VariationId>) -> Self {
        if let Some(id) = variation {
            self.variation_registry = id.registry;
            self.variation_index = id.index.get();
        } else {
            self.variation_registry = 0;
            self.variation_index = 0;
        }
        self
    }

    /// This key with `synthesis` applied.
    #[must_use]
    pub const fn with_synthesis(mut self, synthesis: Synthesis) -> Self {
        self.synthesis = synthesis;
        self
    }

    /// Requests a multi-channel signed distance field (`MSDF`) when `msdf` is
    /// `true`. MSDF glyphs are always unhinted and subpixel-origin invariant.
    #[must_use]
    pub const fn with_msdf(mut self, msdf: bool) -> Self {
        if msdf {
            self.flags = (self.flags | FLAG_MSDF) & !FLAG_SUBPIXELS;
            self.x_bin = SubpixelBin::Zero;
        } else {
            self.flags &= !FLAG_MSDF;
        }
        self
    }

    /// Requests a coverage mask of the three stripes of an LCD pixel
    /// ([`GlyphContent::Subpixel`]) in place of one of the whole pixel. A
    /// distance field has none, and a colour glyph draws as it would.
    ///
    /// [`GlyphContent::Subpixel`]: super::GlyphContent::Subpixel
    #[must_use]
    pub const fn with_subpixels(mut self, subpixels: bool) -> Self {
        if subpixels && !self.msdf() {
            self.flags |= FLAG_SUBPIXELS;
        } else {
            self.flags &= !FLAG_SUBPIXELS;
        }
        self
    }

    /// Sets the caller foreground RGBA colour of a colour glyph: what a
    /// `COLR` paint of `CPAL` index `0xFFFF` and an `SVG ` glyph's
    /// `currentColor` draw in.
    #[must_use]
    pub const fn with_foreground(mut self, rgba: [u8; 4]) -> Self {
        self.foreground_rgba = rgba;
        self.flags |= FLAG_FOREGROUND;
        self
    }

    /// The caller foreground RGBA colour a colour glyph's `COLR` `0xFFFF`
    /// and `SVG ` `currentColor` read, if set.
    #[must_use]
    pub const fn foreground(self) -> Option<[u8; 4]> {
        if self.flags & FLAG_FOREGROUND != 0 {
            Some(self.foreground_rgba)
        } else {
            None
        }
    }

    /// The face.
    #[must_use]
    pub const fn face(self) -> FaceKey {
        FaceKey {
            blob_id: self.face_blob_id,
            index: self.face_index,
        }
    }

    /// The glyph index inside the face.
    #[must_use]
    pub const fn glyph_id(self) -> u16 {
        self.glyph_id
    }

    /// The size in device pixels the bitmap is drawn at: the size the key was
    /// made with, rounded to [`Self::SIZE_STEP`].
    #[must_use]
    pub const fn size(self) -> f32 {
        f32::from_bits(self.size_bits)
    }

    /// The variation instance; `None` is the default.
    #[must_use]
    pub const fn variation(self) -> Option<VariationId> {
        if let Some(index) = NonZeroU32::new(self.variation_index) {
            Some(VariationId {
                registry: self.variation_registry,
                index,
            })
        } else {
            None
        }
    }

    /// The horizontal subpixel bin.
    #[must_use]
    pub const fn x_bin(self) -> SubpixelBin {
        self.x_bin
    }

    /// Whether the outline is hinted (`false` whenever [`Self::msdf`] is `true`).
    #[must_use]
    pub const fn hinted(self) -> bool {
        !self.msdf()
    }

    /// Whether the key requests a multi-channel signed distance field (`MSDF`).
    #[must_use]
    pub const fn msdf(self) -> bool {
        self.flags & FLAG_MSDF != 0
    }

    /// Whether the key requests the coverage of a pixel's three stripes.
    #[must_use]
    pub const fn subpixels(self) -> bool {
        self.flags & FLAG_SUBPIXELS != 0
    }

    /// The synthetic styling.
    #[must_use]
    pub const fn synthesis(self) -> Synthesis {
        self.synthesis
    }
}
