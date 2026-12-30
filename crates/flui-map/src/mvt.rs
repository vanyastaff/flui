//! Reads a tile of shapes: Mapbox Vector Tile 2.1, over its bytes in place.
//!
//! The bytes come from a server, so everything here is counted before it is kept. What breaks the
//! frame of a tile fails it whole ([`TileFault`]); a feature whose geometry makes no sense is left
//! out, and the rest of the tile is drawn.

/// The largest tile that is read. A server's own bar is 500 KB, and a capital's reaches 700.
pub(crate) const BYTES_AT_MOST: usize = 8 << 20;
/// The most layers of a tile, and the most features, keys and values of one layer.
const LAYERS: usize = 64;
const FEATURES: usize = 1 << 16;
const WORDS: usize = 1 << 16;
/// The finest grid of a tile. Its coordinates are whole in an `f32` with room to spare.
const EXTENT: u32 = 1 << 13;
/// How far past its tile a point may lie, in tiles.
const BESIDE: i32 = 2;
/// The most points of what one pick of a style takes out of a tile.
const POINTS: usize = 1 << 18;

/// What makes a tile unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum TileFault {
    #[error("the tile is longer than {BYTES_AT_MOST} bytes")]
    TooLong,
    #[error("the tile is compressed, and its server did not say so")]
    Compressed,
    #[error("the bytes are no vector tile")]
    Broken,
    #[error("the tile has more in it than one may")]
    TooMuch,
}

/// The layers of a tile.
#[derive(Debug)]
pub(crate) struct ShapeTile<'a> {
    layers: Vec<Layer<'a>>,
}

/// One layer: features of one kind of thing.
#[derive(Debug)]
pub(crate) struct Layer<'a> {
    pub(crate) name: &'a str,
    /// How many units a side of the tile has.
    pub(crate) extent: u32,
    keys: Vec<&'a str>,
    values: Vec<Value<'a>>,
    features: Vec<Feature<'a>>,
}

/// What a property of a feature says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Value<'a> {
    Text(&'a str),
    Number(f64),
    Flag(bool),
}

/// What the parts of a feature are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Points,
    Lines,
    Areas,
}

/// One feature, its geometry not read yet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Feature<'a> {
    pub(crate) kind: Kind,
    tags: &'a [u8],
    geometry: &'a [u8],
}

/// The parts of one feature: its lines, or its rings without their first point said again.
///
/// One is filled for feature after feature, so that a tile of thousands allocates a few times.
#[derive(Debug, Default)]
pub(crate) struct Parts {
    points: Vec<[i32; 2]>,
    /// Where each part ends.
    ends: Vec<usize>,
}

impl Parts {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &[[i32; 2]]> {
        let starts = std::iter::once(0).chain(self.ends.iter().copied());
        starts
            .zip(&self.ends)
            .map(|(start, &end)| &self.points[start..end])
    }

    fn clear(&mut self) {
        self.points.clear();
        self.ends.clear();
    }

    /// Ends a part, or takes it back where it is `shorter` than what it stands for.
    fn end(&mut self, at_least: usize) {
        let start = self.ends.last().copied().unwrap_or(0);
        if self.points.len() - start >= at_least {
            self.ends.push(self.points.len());
        } else {
            self.points.truncate(start);
        }
    }
}

/// The points one pick may still take out of a tile.
#[derive(Debug)]
pub(crate) struct PointsLeft(usize);

impl Default for PointsLeft {
    fn default() -> Self {
        Self(POINTS)
    }
}

impl<'a> ShapeTile<'a> {
    pub(crate) fn read(bytes: &'a [u8]) -> Result<Self, TileFault> {
        if bytes.len() > BYTES_AT_MOST {
            return Err(TileFault::TooLong);
        }
        if bytes.starts_with(&[0x1f, 0x8b]) {
            return Err(TileFault::Compressed);
        }
        let mut layers = Vec::new();
        let mut fields = Wire(bytes);
        while let Some((number, field)) = fields.field()? {
            if let (3, Field::Bytes(layer)) = (number, field) {
                if layers.len() == LAYERS {
                    return Err(TileFault::TooMuch);
                }
                layers.push(Layer::read(layer)?);
            }
        }
        Ok(Self { layers })
    }

    pub(crate) fn layer(&self, name: &str) -> Option<&Layer<'a>> {
        self.layers.iter().find(|layer| layer.name == name)
    }
}

fn pushed<T>(list: &mut Vec<T>, item: T, at_most: usize) -> Result<(), TileFault> {
    if list.len() == at_most {
        return Err(TileFault::TooMuch);
    }
    list.push(item);
    Ok(())
}

fn text(bytes: &[u8]) -> Result<&str, TileFault> {
    std::str::from_utf8(bytes).map_err(|_| TileFault::Broken)
}

impl<'a> Layer<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, TileFault> {
        let mut layer = Self {
            name: "",
            extent: 4096,
            keys: Vec::new(),
            values: Vec::new(),
            features: Vec::new(),
        };
        let mut fields = Wire(bytes);
        while let Some((number, field)) = fields.field()? {
            match (number, field) {
                (1, Field::Bytes(name)) => layer.name = text(name)?,
                (2, Field::Bytes(feature)) => {
                    if let Some(feature) = Feature::read(feature)? {
                        pushed(&mut layer.features, feature, FEATURES)?;
                    }
                }
                (3, Field::Bytes(key)) => pushed(&mut layer.keys, text(key)?, WORDS)?,
                (4, Field::Bytes(value)) => {
                    pushed(&mut layer.values, Value::read(value)?, WORDS)?;
                }
                (5, Field::Number(extent)) => {
                    layer.extent = u32::try_from(extent)
                        .ok()
                        .filter(|extent| (1..=EXTENT).contains(extent))
                        .ok_or(TileFault::Broken)?;
                }
                _ => {}
            }
        }
        Ok(layer)
    }

    pub(crate) fn features(&self) -> &[Feature<'a>] {
        &self.features
    }

    /// Where `key` stands among the keys, for [`Self::value`]: a filter looks it up once for all
    /// the features.
    pub(crate) fn key(&self, key: &str) -> Option<usize> {
        self.keys.iter().position(|own| *own == key)
    }

    /// What `feature` says under the key at `key`.
    pub(crate) fn value(&self, feature: &Feature<'a>, key: usize) -> Option<Value<'a>> {
        let mut tags = Wire(feature.tags);
        loop {
            let (own, value) = (tags.number().ok()?, tags.number().ok()?);
            if usize::try_from(own) == Ok(key) {
                return self.values.get(usize::try_from(value).ok()?).copied();
            }
        }
    }
}

impl<'a> Value<'a> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a property of a map is a rank, a level or a count, far below 2^53"
    )]
    fn read(bytes: &'a [u8]) -> Result<Self, TileFault> {
        let mut value = Self::Flag(false);
        let mut fields = Wire(bytes);
        while let Some((number, field)) = fields.field()? {
            value = match (number, field) {
                (1, Field::Bytes(bytes)) => Self::Text(text(bytes)?),
                (2, Field::Four(bits)) => Self::Number(f64::from(f32::from_bits(bits))),
                (3, Field::Eight(bits)) => Self::Number(f64::from_bits(bits)),
                (4, Field::Number(number)) => Self::Number(number.cast_signed() as f64),
                (5, Field::Number(number)) => Self::Number(number as f64),
                (6, Field::Number(number)) => Self::Number(unzigzag(number) as f64),
                (7, Field::Number(number)) => Self::Flag(number != 0),
                _ => value,
            }
        }
        Ok(value)
    }
}

impl<'a> Feature<'a> {
    /// The feature, or none where its kind is unknown.
    fn read(bytes: &'a [u8]) -> Result<Option<Self>, TileFault> {
        let (mut kind, mut tags, mut geometry) = (None, &[][..], &[][..]);
        let mut fields = Wire(bytes);
        while let Some((number, field)) = fields.field()? {
            match (number, field) {
                (2, Field::Bytes(bytes)) => tags = bytes,
                (3, Field::Number(number)) => {
                    kind = match number {
                        1 => Some(Kind::Points),
                        2 => Some(Kind::Lines),
                        3 => Some(Kind::Areas),
                        _ => None,
                    }
                }
                (4, Field::Bytes(bytes)) => geometry = bytes,
                _ => {}
            }
        }
        Ok(kind.map(|kind| Self {
            kind,
            tags,
            geometry,
        }))
    }

    /// Reads the geometry into `parts`, in units of the layer whose side is `extent`, and takes
    /// its points out of `left`. A geometry that makes no sense leaves `parts` empty.
    pub(crate) fn read_parts(
        &self,
        extent: u32,
        parts: &mut Parts,
        left: &mut PointsLeft,
    ) -> Result<(), TileFault> {
        parts.clear();
        let read = self.trace(extent, parts, left);
        if matches!(read, Err(TileFault::Broken)) {
            parts.clear();
            return Ok(());
        }
        read
    }

    fn trace(
        &self,
        extent: u32,
        parts: &mut Parts,
        left: &mut PointsLeft,
    ) -> Result<(), TileFault> {
        const MOVE_TO: u64 = 1;
        const LINE_TO: u64 = 2;
        const CLOSE: u64 = 7;
        let extent = i32::try_from(extent).map_err(|_| TileFault::Broken)?;
        let reach = -BESIDE * extent..=(1 + BESIDE) * extent;
        let at_least = match self.kind {
            Kind::Points => 1,
            Kind::Lines => 2,
            Kind::Areas => 3,
        };
        let mut wire = Wire(self.geometry);
        let mut at = [0_i32; 2];
        while !wire.0.is_empty() {
            let command = wire.number()?;
            let (id, count) = (command & 7, command >> 3);
            match id {
                MOVE_TO | LINE_TO => {}
                CLOSE => {
                    parts.end(at_least);
                    continue;
                }
                _ => return Err(TileFault::Broken),
            }
            // Two numbers a point take two bytes at least, so a count past the bytes that are left
            // is a lie, and no loop runs for it.
            let count = usize::try_from(count).map_err(|_| TileFault::Broken)?;
            if count > wire.0.len() / 2 {
                return Err(TileFault::Broken);
            }
            left.0 = left.0.checked_sub(count).ok_or(TileFault::TooMuch)?;
            for _ in 0..count {
                if id == MOVE_TO {
                    parts.end(at_least);
                }
                for axis in &mut at {
                    let step =
                        i32::try_from(unzigzag(wire.number()?)).map_err(|_| TileFault::Broken)?;
                    *axis = axis
                        .checked_add(step)
                        .filter(|at| reach.contains(at))
                        .ok_or(TileFault::Broken)?;
                }
                parts.points.push(at);
            }
        }
        parts.end(at_least);
        Ok(())
    }
}

const fn unzigzag(number: u64) -> i64 {
    (number >> 1).cast_signed() ^ -((number & 1).cast_signed())
}

/// Bytes of protocol buffers, read from the front.
struct Wire<'a>(&'a [u8]);

enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    Four(u32),
    Eight(u64),
}

impl<'a> Wire<'a> {
    fn number(&mut self) -> Result<u64, TileFault> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first().ok_or(TileFault::Broken)?;
            self.0 = rest;
            number |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(number);
            }
        }
        Err(TileFault::Broken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], TileFault> {
        let (array, rest) = self.0.split_first_chunk().ok_or(TileFault::Broken)?;
        self.0 = rest;
        Ok(*array)
    }

    /// The next field with its number, or none at the end.
    fn field(&mut self) -> Result<Option<(u64, Field<'a>)>, TileFault> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let key = self.number()?;
        let field = match key & 7 {
            0 => Field::Number(self.number()?),
            1 => Field::Eight(u64::from_le_bytes(self.array()?)),
            2 => {
                let length = usize::try_from(self.number()?).map_err(|_| TileFault::Broken)?;
                let (bytes, rest) = self.0.split_at_checked(length).ok_or(TileFault::Broken)?;
                self.0 = rest;
                Field::Bytes(bytes)
            }
            5 => Field::Four(u32::from_le_bytes(self.array()?)),
            _ => return Err(TileFault::Broken),
        };
        Ok(Some((key >> 3, field)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile_writer::{Is, Says, bytes, geometry, number, tile, varint};

    fn square(corner: i32, side: i32) -> Vec<[i32; 2]> {
        let end = corner + side;
        vec![[corner, corner], [end, corner], [end, end], [corner, end]]
    }

    /// A tile with one layer of `count` features, each with this kind and geometry.
    fn with_geometry(kind: u64, geometry: &[u8], count: usize) -> Vec<u8> {
        let mut feature = Vec::new();
        number(&mut feature, 3, kind);
        bytes(&mut feature, 4, geometry);
        let mut layer = Vec::new();
        bytes(&mut layer, 1, b"streets");
        for _ in 0..count {
            bytes(&mut layer, 2, &feature);
        }
        let mut tile = Vec::new();
        bytes(&mut tile, 3, &layer);
        tile
    }

    /// Reads all there is in a tile, and answers the points of its features.
    fn read(bytes: &[u8]) -> Result<Vec<Vec<Vec<[i32; 2]>>>, TileFault> {
        let tile = ShapeTile::read(bytes)?;
        let (mut parts, mut left) = (Parts::default(), PointsLeft::default());
        let mut all = Vec::new();
        for layer in &tile.layers {
            for feature in layer.features() {
                feature.read_parts(layer.extent, &mut parts, &mut left)?;
                all.push(parts.iter().map(<[_]>::to_vec).collect());
            }
        }
        Ok(all)
    }

    #[test]
    fn a_tile_is_read_as_it_was_written() {
        let lake = vec![square(-20, 700), square(100, 50)];
        let road = vec![vec![[4100, 7], [0, 9], [-3, 4]], vec![[1, 1], [2, 2]]];
        let written = tile(&[
            ("water", 4096, vec![(Is::Area, vec![], lake.clone())]),
            (
                "streets",
                4096,
                vec![
                    (
                        Is::Line,
                        vec![("kind", Says::Text("primary"))],
                        road.clone(),
                    ),
                    (
                        Is::Line,
                        vec![("tunnel", Says::Flag(true)), ("lanes", Says::Number(2.0))],
                        road.clone(),
                    ),
                ],
            ),
        ]);
        assert_eq!(read(&written), Ok(vec![lake, road.clone(), road]));
        let tile = ShapeTile::read(&written).expect("a tile");
        assert!(tile.layer("buildings").is_none());
        let streets = tile.layer("streets").expect("the streets");
        let says =
            |feature: usize, key| streets.value(&streets.features()[feature], streets.key(key)?);
        assert_eq!(says(0, "kind"), Some(Value::Text("primary")));
        assert_eq!(says(1, "kind"), None);
        assert_eq!(says(1, "tunnel"), Some(Value::Flag(true)));
        assert_eq!(says(1, "lanes"), Some(Value::Number(2.0)));
        assert_eq!(says(1, "name"), None);
    }

    /// A tile cut short at any byte, or with any byte another, is read or refused, and never more
    /// is made of it than its bytes could say.
    #[test]
    fn a_broken_tile_is_refused_or_read() {
        let written = tile(&[(
            "streets",
            512,
            vec![(
                Is::Area,
                vec![
                    ("kind", Says::Text("primary")),
                    ("lanes", Says::Number(2.0)),
                ],
                vec![square(0, 300), square(7, 9)],
            )],
        )]);
        let mut refused = 0;
        let mut check = |bytes: &[u8]| match read(bytes) {
            Ok(all) => assert!(all.into_iter().flatten().flatten().count() <= bytes.len()),
            Err(_) => refused += 1,
        };
        for end in 0..written.len() {
            check(&written[..end]);
            for other in 0..=u8::MAX {
                let mut bytes = written.clone();
                bytes[end] = other;
                check(&bytes);
            }
        }
        assert!(refused > 1000, "{refused} are refused");
    }

    /// A geometry that makes no sense is no shape, and what is beside it stays.
    #[test]
    fn a_geometry_that_lies_is_left_out() {
        let steps = |numbers: &[u64]| {
            let mut bytes = Vec::new();
            for &number in numbers {
                varint(&mut bytes, number);
            }
            bytes
        };
        for (what, lie) in [
            ("a count past the bytes", steps(&[(1 << 40) << 3 | 2, 2, 2])),
            ("an unknown command", steps(&[1 << 3 | 1, 2, 2, 1 << 3 | 4])),
            (
                "a point far past the tile",
                steps(&[1 << 3 | 1, 100_000, 2]),
            ),
            (
                "a step past any number",
                steps(&[1 << 3 | 1, u64::MAX, u64::MAX - 1]),
            ),
            ("half a point", steps(&[1 << 3 | 1, 2])),
            ("a number without an end", vec![0xFF; 12]),
        ] {
            assert_eq!(read(&with_geometry(2, &lie, 1)), Ok(vec![vec![]]), "{what}");
        }
        let dot = steps(&[1 << 3 | 1, 2, 2]);
        assert_eq!(
            read(&with_geometry(2, &dot, 1)),
            Ok(vec![vec![]]),
            "a line of one point"
        );
        assert_eq!(
            read(&with_geometry(9, &dot, 1)),
            Ok(vec![]),
            "an unknown kind"
        );
    }

    #[test]
    fn a_tile_with_too_much_in_it_is_refused() {
        let zigzag: Vec<_> = (0..1 << 15)
            .map(|at| [at % 4096, (at * 7) % 4096])
            .collect();
        let long = geometry(Is::Line, &[zigzag]);
        assert!(read(&with_geometry(2, &long, 8)).is_ok());
        assert_eq!(read(&with_geometry(2, &long, 9)), Err(TileFault::TooMuch));
        let features = with_geometry(2, &[], FEATURES + 1);
        assert_eq!(read(&features), Err(TileFault::TooMuch));
        let layers = vec![("a", 4096, vec![]); LAYERS + 1];
        assert_eq!(read(&tile(&layers)), Err(TileFault::TooMuch));
        assert_eq!(read(&vec![0; BYTES_AT_MOST + 1]), Err(TileFault::TooLong));
        assert_eq!(read(&[0x1f, 0x8b, 8, 0]), Err(TileFault::Compressed));
        for extent in [0, EXTENT + 1] {
            let tile = tile(&[("a", extent, vec![])]);
            assert_eq!(read(&tile), Err(TileFault::Broken));
        }
    }
}
