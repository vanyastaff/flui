//! Where the tiles of a map come from, and whom the map names for them.

use std::fmt::Write as _;
use std::ops::RangeInclusive;
use std::sync::Arc;

use flui_sdk::images::{HttpError, HttpUrl};

use crate::camera::{WORLD_SIDE, Zoom, ZoomRange};
use crate::grid::{DEEPEST, Tile};
use crate::style::MapStyle;

/// The words a source asks to be shown on its map, and where they lead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribution {
    words: Arc<str>,
    link: Option<HttpUrl>,
}

impl Attribution {
    /// Shows `words`, as "© OpenStreetMap contributors".
    #[must_use]
    pub fn new(words: impl Into<Arc<str>>) -> Self {
        Self {
            words: words.into(),
            link: None,
        }
    }

    /// Opens `address` when the words are pressed.
    #[must_use]
    pub fn link(mut self, address: HttpUrl) -> Self {
        self.link = Some(address);
        self
    }

    /// The words.
    #[must_use]
    pub fn words(&self) -> &str {
        &self.words
    }

    /// Where they lead.
    #[must_use]
    pub const fn address(&self) -> Option<&HttpUrl> {
        self.link.as_ref()
    }
}

/// Why an address is not one of tiles.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum TileSourceError {
    /// The address lacks a part without which all tiles would be one.
    #[error("the address of the tiles has no {{{0}}}")]
    Lacks(char),
    /// The address asks for something a map does not know.
    #[error("the address of the tiles has {{{0}}}, and a map fills in z, x, y and r alone")]
    Unknown(Box<str>),
    /// A brace is opened and not closed, or the other way round.
    #[error("the address of the tiles has a brace without its pair")]
    LoneBrace,
    /// What the address makes is none.
    #[error("the address of the tiles makes no address of a tile")]
    NoAddress(#[source] HttpError),
    /// The attribution has no words. An application that shows them itself says so to the view.
    #[error("the source of the tiles is not named")]
    NoWords,
    /// The levels are none, or deeper than a map goes.
    #[error("the source has levels {first} to {last}, and a map goes from 0 to {DEEPEST}")]
    Levels {
        /// The first level given.
        first: u8,
        /// The last level given.
        last: u8,
    },
    /// The side of a tile is no power of two from 64 to 1024.
    #[error("a tile of the source is {0} points wide, and a map knows 64, 128, 256, 512 and 1024")]
    Side(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(Box<str>),
    Level,
    Column,
    Row,
    /// "@2x" on a display of more than one pixel a point.
    Density,
}

/// A server of square pictures of the map, one level twice as large as the one above it.
///
/// Every source asks for its words on the map, so there is no source without an [`Attribution`].
///
/// ```
/// use flui_map::{Attribution, TileSource};
///
/// # fn main() -> Result<(), flui_map::TileSourceError> {
/// let source = TileSource::try_new(
///     "https://tiles.example.org/{z}/{x}/{y}{r}.png",
///     Attribution::new("© Example"),
/// )?
/// .try_levels(0..=19)?;
/// # let _ = source;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileSource {
    address: Arc<[Piece]>,
    attribution: Attribution,
    first: u8,
    last: u8,
    side: u16,
    see_through: bool,
    visible_levels: VisibleLevels,
}

/// Which tiles are shown at a zoom between two levels, and how near the last level is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisibleLevels {
    /// Pictures: those nearest to their own size, and the last ones up to four times as large.
    Pictures,
    /// Shapes, which are as sharp at any size: those of the level above, which are the fewest, and
    /// the last ones up to where the grid of their points begins to show.
    Shapes,
}

impl TileSource {
    /// Tiles at `address`, in which `{z}` is the level, `{x}` the column and `{y}` the row, from
    /// the north down. Where it has `{r}`, that is `@2x` on a display with more than one pixel a
    /// point, and nothing on another.
    ///
    /// Until told otherwise a source has the levels 0 to 19, and its tiles are 256 points wide.
    ///
    /// # Errors
    ///
    /// [`TileSourceError`], each kind for its reason.
    pub fn try_new(address: &str, attribution: Attribution) -> Result<Self, TileSourceError> {
        if attribution.words.trim().is_empty() {
            return Err(TileSourceError::NoWords);
        }
        let source = Self {
            address: pieces(address)?.into(),
            attribution,
            first: 0,
            last: 19,
            side: 256,
            see_through: false,
            visible_levels: VisibleLevels::Pictures,
        };
        for (piece, name) in [(Piece::Level, 'z'), (Piece::Column, 'x'), (Piece::Row, 'y')] {
            if !source.address.contains(&piece) {
                return Err(TileSourceError::Lacks(name));
            }
        }
        let world = Tile {
            level: 0,
            x: 0,
            y: 0,
        };
        HttpUrl::try_new(&source.address_of(world, true)).map_err(TileSourceError::NoAddress)?;
        Ok(source)
    }

    /// The levels the server has. The map goes no further out than the first, and nearer than the
    /// last by two levels, with its tiles drawn larger.
    ///
    /// # Errors
    ///
    /// [`TileSourceError::Levels`] for none, and for one past 30.
    pub fn try_levels(mut self, levels: RangeInclusive<u8>) -> Result<Self, TileSourceError> {
        let (first, last) = levels.into_inner();
        if first > last || last > DEEPEST {
            return Err(TileSourceError::Levels { first, last });
        }
        (self.first, self.last) = (first, last);
        Ok(self)
    }

    /// How many points a tile is wide: 512 for a source whose level 0 is a world of that size.
    ///
    /// # Errors
    ///
    /// [`TileSourceError::Side`] unless it is a power of two from 64 to 1024.
    pub fn try_side(mut self, points: u16) -> Result<Self, TileSourceError> {
        if !points.is_power_of_two() || !(64..=1024).contains(&points) {
            return Err(TileSourceError::Side(points));
        }
        self.side = points;
        Ok(self)
    }

    /// The tiles have places one can see through, as a layer of roads over a picture has. No
    /// coarser tile stands in for one that is on its way, since it would show twice.
    #[must_use]
    pub const fn see_through(mut self) -> Self {
        self.see_through = true;
        self
    }

    /// The words the source asks to be shown.
    #[must_use]
    pub const fn attribution(&self) -> &Attribution {
        &self.attribution
    }

    /// Whether coarser tiles may lie under those of the level.
    pub(crate) const fn is_see_through(&self) -> bool {
        self.see_through
    }

    /// Whether a tile has up to two pixels a point on a display of `ratio`. Only an address with
    /// `{r}` says which it gives; any other gives every display the same.
    pub(crate) fn is_dense_at(&self, ratio: f64) -> bool {
        ratio > 1.0 || !(self.address.iter()).any(|piece| matches!(piece, Piece::Density))
    }

    /// The address of `tile`, for a display that is `dense`.
    pub(crate) fn address_of(&self, tile: Tile, dense: bool) -> String {
        let mut address = String::new();
        for piece in &*self.address {
            // Writing to a string does not fail.
            let _ = match piece {
                Piece::Text(text) => address.write_str(text),
                Piece::Level => write!(address, "{}", tile.level),
                Piece::Column => write!(address, "{}", tile.x),
                Piece::Row => write!(address, "{}", tile.y),
                Piece::Density if dense => address.write_str("@2x"),
                Piece::Density => Ok(()),
            };
        }
        address
    }

    /// Whether the tiles are those of `other`, whatever words either asks for.
    pub(crate) fn has_the_tiles_of(&self, other: &Self) -> bool {
        let tiles = |of: &Self| {
            (
                of.first,
                of.last,
                of.side,
                of.see_through,
                of.visible_levels,
            )
        };
        self.address == other.address && tiles(self) == tiles(other)
    }

    /// How much further out the levels of the source are counted than zooms are.
    pub(crate) fn ahead(&self) -> f64 {
        (f64::from(self.side) / WORLD_SIDE).log2()
    }

    /// The level whose tiles are shown at `zoom`.
    pub(crate) fn level_at(&self, zoom: Zoom) -> u8 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "held to the levels of the source"
        )]
        let level = match self.visible_levels {
            VisibleLevels::Pictures => (zoom.get() - self.ahead()).round(),
            // A zoom that a rounding left under its level is that level's.
            VisibleLevels::Shapes => (zoom.get() - self.ahead() + 1e-6).floor(),
        }
        .clamp(f64::from(self.first), f64::from(self.last)) as u8;
        level
    }

    /// The levels whose tiles are held to stand in for those of `level`, the nearest first: every other one
    /// from the first of the source to two above it, or the first alone where it is the next. They are the same
    /// for a view further in or out, so a move finds them here.
    pub(crate) fn levels_above(&self, level: u8) -> impl Iterator<Item = u8> + use<> {
        // One level above the first there is only that one.
        let last = (level > self.first).then(|| level.saturating_sub(2).max(self.first));
        let first = self.first;
        (last.into_iter())
            .flat_map(move |last| (first..=last).step_by(2))
            .rev()
    }

    /// How many pixels of a tile are kept a side.
    pub(crate) const fn pixels(&self, dense: bool) -> u16 {
        if dense { self.side * 2 } else { self.side }
    }

    /// How many points a tile is wide at its own level.
    pub(crate) fn side(&self) -> f64 {
        f64::from(self.side)
    }

    /// The zooms a map of this source goes between.
    pub(crate) fn zooms(&self) -> ZoomRange {
        ZoomRange {
            least: Zoom::new(f64::from(self.first) + self.ahead()),
            greatest: Zoom::new(
                f64::from(self.last) + self.ahead() + self.visible_levels.past_the_last(),
            ),
        }
    }
}

impl VisibleLevels {
    /// How far a map goes nearer than the last level its source has.
    const fn past_the_last(self) -> f64 {
        match self {
            Self::Pictures => 2.0,
            Self::Shapes => 5.0,
        }
    }
}

/// A server of square tiles of shapes, in the format of Mapbox Vector Tiles, which the map draws
/// itself by a [`MapStyle`]: sharp at every zoom, and in the colours of the application.
///
/// ```
/// use flui_map::{Attribution, MapPalette, MapStyle, VectorSource};
/// use flui_sdk::painting::styling::Color;
///
/// # fn main() -> Result<(), flui_map::TileSourceError> {
/// let palette = MapPalette::of(Color::WHITE, Color::BLACK);
/// let source = VectorSource::try_new(
///     "https://tiles.example.org/{z}/{x}/{y}.mvt",
///     Attribution::new("© Example"),
///     MapStyle::streets(&palette),
/// )?;
/// # let _ = source;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct VectorSource {
    tiles: TileSource,
    style: MapStyle,
}

impl VectorSource {
    /// Tiles at `address`, in which `{z}` is the level, `{x}` the column and `{y}` the row, from
    /// the north down, drawn as `style` says.
    ///
    /// Until told otherwise a source has the levels 0 to 14, as those of OpenStreetMap do. A tile is
    /// 512 points wide at its own level.
    ///
    /// # Errors
    ///
    /// [`TileSourceError`], each kind for its reason.
    pub fn try_new(
        address: &str,
        attribution: Attribution,
        style: MapStyle,
    ) -> Result<Self, TileSourceError> {
        let mut tiles = TileSource::try_new(address, attribution)?.try_side(512)?;
        tiles.visible_levels = VisibleLevels::Shapes;
        Ok(Self {
            tiles: tiles.try_levels(0..=14)?,
            style,
        })
    }

    /// The levels the server has. The map goes no further out than the first, and nearer than the
    /// last by five.
    ///
    /// # Errors
    ///
    /// [`TileSourceError::Levels`] for none, and for one past 30.
    pub fn try_levels(mut self, levels: RangeInclusive<u8>) -> Result<Self, TileSourceError> {
        self.tiles = self.tiles.try_levels(levels)?;
        Ok(self)
    }

    /// The words the source asks to be shown.
    #[must_use]
    pub const fn attribution(&self) -> &Attribution {
        self.tiles.attribution()
    }
}

/// What a [`MapView`](crate::MapView) shows: pictures or shapes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MapSource {
    /// Pictures as a server drew them.
    Pictures(TileSource),
    /// Shapes, drawn by the map.
    Shapes(VectorSource),
}

impl From<TileSource> for MapSource {
    fn from(source: TileSource) -> Self {
        Self::Pictures(source)
    }
}

impl From<VectorSource> for MapSource {
    fn from(source: VectorSource) -> Self {
        Self::Shapes(source)
    }
}

impl MapSource {
    /// Where the tiles are.
    pub(crate) const fn tiles(&self) -> &TileSource {
        match self {
            Self::Pictures(tiles) => tiles,
            Self::Shapes(source) => &source.tiles,
        }
    }

    /// How they are drawn, where the map draws them.
    pub(crate) const fn style(&self) -> Option<&MapStyle> {
        match self {
            Self::Pictures(_) => None,
            Self::Shapes(source) => Some(&source.style),
        }
    }
}

fn pieces(address: &str) -> Result<Vec<Piece>, TileSourceError> {
    let mut pieces = Vec::new();
    let mut rest = address;
    loop {
        let (text, after) = match rest.split_once('{') {
            Some((text, after)) => (text, Some(after)),
            None => (rest, None),
        };
        if text.contains('}') {
            return Err(TileSourceError::LoneBrace);
        }
        if !text.is_empty() {
            pieces.push(Piece::Text(text.into()));
        }
        let Some(after) = after else {
            return Ok(pieces);
        };
        let (name, after) = after.split_once('}').ok_or(TileSourceError::LoneBrace)?;
        pieces.push(match name {
            "z" => Piece::Level,
            "x" => Piece::Column,
            "y" => Piece::Row,
            "r" => Piece::Density,
            other => return Err(TileSourceError::Unknown(other.into())),
        });
        rest = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(address: &str) -> Result<TileSource, TileSourceError> {
        TileSource::try_new(address, Attribution::new("© Example"))
    }

    const TILE: Tile = Tile {
        level: 12,
        x: 2475,
        y: 1280,
    };

    #[test]
    fn the_address_of_a_tile_is_filled_in() {
        let dense = source("https://a.example/{z}/{x}/{y}{r}.png?key=1").expect("a source");
        assert_eq!(
            dense.address_of(TILE, true),
            "https://a.example/12/2475/1280@2x.png?key=1"
        );
        assert_eq!(
            dense.address_of(TILE, false),
            "https://a.example/12/2475/1280.png?key=1"
        );
        let plain = source("https://a.example/{z}/{x}/{y}.png").expect("a source");

        assert_eq!(plain.address_of(TILE, true), plain.address_of(TILE, false));
    }

    #[test]
    fn an_address_that_can_not_be_one_of_tiles_is_refused() {
        for (address, name) in [
            ("https://a.example/{x}/{y}", 'z'),
            ("https://a.example/{z}/{y}", 'x'),
            ("https://a.example/{z}/{x}", 'y'),
        ] {
            assert_eq!(source(address), Err(TileSourceError::Lacks(name)));
        }
        assert_eq!(
            source("https://{s}.a.example/{z}/{x}/{y}"),
            Err(TileSourceError::Unknown("s".into()))
        );
        for address in [
            "https://a.example/{z}/{x}/{y",
            "https://a.example/z}/{x}/{y}",
        ] {
            assert_eq!(source(address), Err(TileSourceError::LoneBrace));
        }
        assert!(matches!(
            source("a.example/{z}/{x}/{y}"),
            Err(TileSourceError::NoAddress(_))
        ));
        assert_eq!(
            TileSource::try_new("https://a.example/{z}/{x}/{y}", Attribution::new(" ")),
            Err(TileSourceError::NoWords)
        );
    }

    #[test]
    fn a_level_has_every_other_one_above_it() {
        let whole = source("https://a.example/{z}/{x}/{y}").expect("a source");
        let part = whole.clone().try_levels(5..=14).expect("levels");
        let above = |of: &TileSource, level| of.levels_above(level).collect::<Vec<_>>();
        assert_eq!(above(&whole, 0), [0_u8; 0]);
        assert_eq!(above(&whole, 1), [0]);
        assert_eq!(above(&whole, 2), [0]);
        assert_eq!(above(&whole, 7), [4, 2, 0]);
        assert_eq!(above(&part, 5), [0_u8; 0]);
        assert_eq!(above(&part, 6), [5]);
        assert_eq!(above(&part, 10), [7, 5]);
    }

    #[test]
    fn the_level_is_the_nearest_to_the_size_of_its_tiles() {
        let small = source("https://a.example/{z}/{x}/{y}").expect("a source");
        let large = small.clone().try_side(512).expect("a side");
        for (zoom, of_small, of_large) in [
            (0.0, 0, 0),
            (3.4, 3, 2),
            (3.5, 4, 3),
            (19.2, 19, 18),
            (21.0, 19, 19),
        ] {
            let zoom = Zoom::new(zoom);
            assert_eq!(small.level_at(zoom), of_small);
            assert_eq!(large.level_at(zoom), of_large);
        }
        assert_eq!(large.zooms().least, Zoom::new(1.0));
        assert_eq!(large.zooms().greatest, Zoom::new(22.0));
        let shapes = VectorSource::try_new(
            "https://a.example/{z}/{x}/{y}",
            Attribution::new("© Example"),
            MapStyle::new(flui_sdk::painting::styling::Color::WHITE),
        )
        .expect("a source of shapes");
        for (zoom, level) in [(0.0, 0), (3.99, 2), (4.0 - 1e-9, 3), (4.0, 3), (19.0, 14)] {
            let of_shapes = shapes.tiles.level_at(Zoom::new(zoom));
            assert_eq!(of_shapes, level, "at {zoom}");
        }
        assert_eq!(shapes.tiles.zooms().greatest, Zoom::new(20.0));
        assert!(small.clone().try_side(300).is_err());
        assert!(small.clone().try_levels(3..=31).is_err());
        #[expect(clippy::reversed_empty_ranges, reason = "the range that is refused")]
        let none = small.try_levels(4..=3);
        assert_eq!(none, Err(TileSourceError::Levels { first: 4, last: 3 }));
    }
}
