//! What a texture of a 3D material shows past its sides (ADR-0609).

/// What the maps of a [`PbrMaterial`](super::PbrMaterial) show where a mesh reads them past a side, at a coordinate
/// below `0.0` or above `1.0`. A pixel at the side is mixed with what is past it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextureWrap {
    /// The texture again: a floor of tiles.
    Repeat,
    /// The texture again, every second one the other way round, so that its sides meet.
    Mirror,
    /// The texels of its side: a label, a leaf, a sheet of several pictures.
    Clamp,
}

impl TextureWrap {
    /// The texel, of `count` in a row, that stands at `at`, which may be past either end.
    pub(super) fn texel(self, at: f64, count: u32) -> u32 {
        let count = f64::from(count);
        let within = match self {
            Self::Repeat => at.rem_euclid(count),
            Self::Mirror => {
                let there_and_back = at.rem_euclid(2.0 * count);
                there_and_back.min(2.0 * count - 1.0 - there_and_back)
            }
            Self::Clamp => at.clamp(0.0, count - 1.0),
        };
        within as u32
    }
}
