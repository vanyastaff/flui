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
    /// The part of a texture, from its first side at `0.0` to its last at `1.0`, that shows at the coordinate `at`.
    pub(super) fn part_at(self, at: f64) -> f64 {
        let Tile { is_turned, start } = self.tile_at(at);
        let part = if is_turned { start - at } else { at - start };
        part.clamp(0.0, 1.0)
    }

    /// The copy of the texture that shows at `at`. The place between two of them is the last of the one nearer to
    /// `0.0`, so that a mesh ends at the side of a whole copy.
    pub(super) fn tile_at(self, at: f64) -> Tile {
        let number = if at > 0.0 {
            at.ceil() - 1.0
        } else {
            at.floor()
        };
        match self {
            Self::Repeat => Tile {
                is_turned: false,
                start: number,
            },
            Self::Mirror => {
                let is_turned = number.rem_euclid(2.0) == 1.0;
                let start = if is_turned { number + 1.0 } else { number };
                Tile { is_turned, start }
            }
            Self::Clamp => Tile {
                is_turned: false,
                start: 0.0,
            },
        }
    }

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

/// One of the copies of a texture along an axis.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tile {
    /// Whether it goes the other way, from its last side to its first.
    pub(super) is_turned: bool,
    /// The coordinate its first side is at.
    pub(super) start: f64,
}
