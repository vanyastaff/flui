//! Cuts a tile of shapes into what is drawn of it: a mesh or a list of words for each pick of a style.

use flui_sdk::geometry::Rect;
use flui_sdk::painting::{AreaMesh, LineMesh};

use crate::mvt::{Kind, Layer, Parts, PointsLeft, ShapeTile, TileFault, Value};
use crate::names::{Name, Names};
use crate::style::{Naming, Pick, What};

/// How many points a tile of shapes is wide at its own level, which its meshes are in.
pub(crate) const SIDE: f32 = 512.0;

/// How far the areas of a tile reach past it, so that no pixel between two is in neither: what the
/// two make of one edge differs by a rounding.
const REACH: f64 = 1.0 / 64.0;

/// The most holes of one area. Of more the largest stay: a sea with ten thousand rocks takes as long
/// to cut as a hundred tiles.
const HOLES: usize = 500;

/// How many points are cut between two pauses. They are counted and not the features: one feature may
/// hold all houses of a tile.
const BETWEEN_PAUSES: usize = 512;

/// The most bytes a tile takes as it is drawn, four times what the fullest known does: a server may not
/// fill the memory with one.
const HELD_AT_MOST: usize = 16 << 20;

/// What one pick made of a tile.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shape {
    Nothing,
    Areas(AreaMesh),
    Lines(LineMesh),
    Words(Box<[Name]>),
}

impl Shape {
    /// What it takes in memory, here and on the GPU.
    fn held_bytes(&self) -> usize {
        match self {
            Self::Nothing => 0,
            Self::Areas(mesh) => 2 * mesh.size_bytes(),
            Self::Lines(mesh) => 2 * mesh.size_bytes(),
            Self::Words(names) => names.iter().map(Name::held_bytes).sum(),
        }
    }
}

/// A tile as it is drawn.
#[derive(Debug, Clone)]
pub(crate) struct CutTile {
    /// One for each pick, in their order.
    shapes: Box<[Shape]>,
}

impl CutTile {
    pub(crate) fn shape(&self, pick: usize) -> &Shape {
        self.shapes.get(pick).unwrap_or(&Shape::Nothing)
    }

    /// What it takes in memory, here and on the GPU.
    pub(crate) fn held_bytes(&self) -> usize {
        size_of_val(&*self.shapes) + self.shapes.iter().map(Shape::held_bytes).sum::<usize>()
    }
}

/// Cuts `picks` out of the tile in `bytes`. It waits for `pause` every few shapes, so a thread that
/// has other things to do can do them between; one that has not gives a `pause` that is over at once.
pub(crate) async fn cut(
    bytes: &[u8],
    picks: &[Pick],
    pause: impl AsyncFn(),
) -> Result<CutTile, TileFault> {
    let tile = ShapeTile::read(bytes)?;
    let mut room = Room::default();
    let mut rests = Rests { pause, points: 0 };
    let mut shapes = Vec::with_capacity(picks.len());
    let mut held = 0;
    for pick in picks {
        // Two picks may take the same points.
        room.left = PointsLeft::default();
        let shape = match (tile.layer(&pick.source), &pick.what) {
            (None, _) => Shape::Nothing,
            (Some(layer), What::Areas) => areas(layer, pick, &mut room, &mut rests).await?,
            (Some(layer), What::Lines) => lines(layer, pick, &mut room, &mut rests).await?,
            (Some(layer), What::Words(naming)) => {
                words(layer, pick, naming, &mut room, &mut rests).await?
            }
        };
        held += shape.held_bytes();
        if held > HELD_AT_MOST {
            return Err(TileFault::TooMuch);
        }
        shapes.push(shape);
    }
    Ok(CutTile {
        shapes: shapes.into(),
    })
}

/// Waits for `pause` each time enough was cut since the last.
struct Rests<P> {
    pause: P,
    points: usize,
}

impl<P: AsyncFn()> Rests<P> {
    async fn after(&mut self, points: usize) {
        // One more for what a shape costs with no points of its own.
        self.points += points + 1;
        if self.points >= BETWEEN_PAUSES {
            self.points = 0;
            (self.pause)().await;
        }
    }
}

/// What a tile is read through, shape after shape.
#[derive(Default)]
struct Room {
    parts: Parts,
    left: PointsLeft,
    ring: Vec<[f32; 2]>,
}

/// The features of `layer`, with `None` for each that `pick` does not want.
fn picked<'l, 'a>(
    layer: &'l Layer<'a>,
    pick: &'l Pick,
) -> impl Iterator<Item = Option<&'l crate::mvt::Feature<'a>>> {
    let rules: Vec<_> = (pick.rules.iter())
        .map(|rule| (rule, layer.key(&rule.key)))
        .collect();
    layer.features().iter().map(move |feature| {
        (rules.iter())
            .all(|(rule, key)| rule.allows(key.and_then(|key| layer.value(feature, key))))
            .then_some(feature)
    })
}

async fn areas(
    layer: &Layer<'_>,
    pick: &Pick,
    room: &mut Room,
    rests: &mut Rests<impl AsyncFn()>,
) -> Result<Shape, TileFault> {
    let side = f64::from(SIDE) + REACH;
    let mut mesh = AreaMesh::builder().within(Rect::from_ltrb(0.0, 0.0, side, side));
    let mut rings = Vec::new();
    let mut add = |rings: &mut Vec<Ring>| {
        if rings.len() > HOLES + 1 {
            rings[1..].sort_by(|a, b| b.area.abs().total_cmp(&a.area.abs()));
            rings.truncate(HOLES + 1);
        }
        if let Err(why) = mesh.area(rings) {
            // A sea without its rocks is nearer to the truth than none.
            let without = if rings.len() > 1 {
                mesh.area(&rings[..1])
            } else {
                Err(why)
            };
            let is_there = without.is_ok();
            tracing::debug!(%why, is_there, layer = layer.name, "an area of a map lost its holes");
        }
        rings.clear();
    };
    for feature in picked(layer, pick) {
        rests.after(0).await;
        let Some(feature) = feature else { continue };
        if feature.kind != Kind::Areas {
            continue;
        }
        feature.read_parts(layer.extent, &mut room.parts, &mut room.left)?;
        // Outer rings go one way round and holes the other, and which way is which is told by the
        // first: tiles of the first version of the format have either.
        let mut outer = None;
        for part in room.parts.iter() {
            rests.after(part.len()).await;
            let ring = Ring::new(part, layer.extent);
            if ring.area == 0.0 {
                continue;
            }
            let is_outer = *outer.get_or_insert(ring.area > 0.0) == (ring.area > 0.0);
            if is_outer {
                add(&mut rings);
            }
            rings.push(ring);
        }
        add(&mut rings);
    }
    let mesh = mesh.finish();
    Ok(if mesh.is_empty() {
        Shape::Nothing
    } else {
        Shape::Areas(mesh)
    })
}

/// One ring of an area.
struct Ring {
    points: Vec<[f32; 2]>,
    /// Twice what is in it, above zero one way round and below it the other.
    area: f64,
}

impl Ring {
    fn new(part: &[[i32; 2]], extent: u32) -> Self {
        let ends = part.iter().zip(part.iter().cycle().skip(1));
        let area = ends
            .map(|(&[ax, ay], &[bx, by])| {
                i64::from(ax) * i64::from(by) - i64::from(bx) * i64::from(ay)
            })
            .sum::<i64>();
        #[expect(
            clippy::cast_precision_loss,
            reason = "under 2^18 points of 2^15 units a side are far below 2^53"
        )]
        let area = area as f64;
        Self {
            points: part.iter().map(|&point| placed(point, extent)).collect(),
            area,
        }
    }
}

impl AsRef<[[f32; 2]]> for Ring {
    fn as_ref(&self) -> &[[f32; 2]] {
        &self.points
    }
}

/// A point of a tile whose side is `extent` units in points of the screen.
#[expect(
    clippy::cast_precision_loss,
    reason = "both are below 2^15, held as the tile was read"
)]
fn placed(point: [i32; 2], extent: u32) -> [f32; 2] {
    point.map(|at| at as f32 * (SIDE / extent as f32))
}

async fn lines(
    layer: &Layer<'_>,
    pick: &Pick,
    room: &mut Room,
    rests: &mut Rests<impl AsyncFn()>,
) -> Result<Shape, TileFault> {
    let mut mesh = LineMesh::builder();
    for feature in picked(layer, pick) {
        rests.after(0).await;
        let Some(feature) = feature else { continue };
        if feature.kind == Kind::Points {
            continue;
        }
        feature.read_parts(layer.extent, &mut room.parts, &mut room.left)?;
        for part in room.parts.iter() {
            rests.after(part.len()).await;
            room.ring.clear();
            (room.ring).extend(part.iter().map(|&point| placed(point, layer.extent)));
            if feature.kind == Kind::Areas {
                room.ring.push(room.ring[0]);
            }
            pieces_within(&room.ring, |piece| {
                mesh.line(piece.iter().copied());
            });
        }
    }
    let mesh = mesh.finish().map_err(|_| TileFault::TooMuch)?;
    Ok(if mesh.is_empty() {
        Shape::Nothing
    } else {
        Shape::Lines(mesh)
    })
}

async fn words(
    layer: &Layer<'_>,
    pick: &Pick,
    naming: &Naming,
    room: &mut Room,
    rests: &mut Rests<impl AsyncFn()>,
) -> Result<Shape, TileFault> {
    let keys: Vec<_> = naming.keys().filter_map(|key| layer.key(&key)).collect();
    let greatest = (naming.greatest.as_ref()).and_then(|key| layer.key(key));
    let mut names = Names::default();
    for feature in picked(layer, pick) {
        rests.after(0).await;
        let Some(feature) = feature else { continue };
        let says = keys
            .iter()
            .find_map(|&key| match layer.value(feature, key) {
                Some(Value::Text(text)) if !text.trim().is_empty() => Some(text.trim()),
                _ => None,
            });
        let is_named = says.is_some();
        let Some(says) = says.or(naming.nameless.then_some("")) else {
            continue;
        };
        let rank = match greatest.and_then(|key| layer.value(feature, key)) {
            Some(Value::Number(number)) if number.is_finite() => number,
            _ => 0.0,
        };
        // Where the name of an area lies is for who makes the tiles to say.
        if feature.kind == Kind::Areas {
            continue;
        }
        feature.read_parts(layer.extent, &mut room.parts, &mut room.left)?;
        for part in room.parts.iter() {
            rests.after(part.len()).await;
            let points = part.iter().map(|&point| placed(point, layer.extent));
            if feature.kind == Kind::Points {
                points.for_each(|point| names.at(says, rank, point));
            } else if is_named {
                room.ring.clear();
                room.ring.extend(points);
                pieces_within(&room.ring, |piece| names.along(says, rank, piece));
            }
        }
    }
    let names = names.finish(async |points| rests.after(points).await).await;
    Ok(if names.is_empty() {
        Shape::Nothing
    } else {
        Shape::Words(names)
    })
}

/// Tells `each` the pieces of `line` that lie in the tile. The next tile has the others from the same
/// places on, and round ends make one line of both.
fn pieces_within(line: &[[f32; 2]], mut each: impl FnMut(&[[f32; 2]])) {
    let is_in = |point: &[f32; 2]| point.iter().all(|at| (0.0..=SIDE).contains(at));
    if line.iter().all(is_in) {
        each(line);
        return;
    }
    let mut piece: Vec<[f32; 2]> = Vec::new();
    for (&a, &b) in line.iter().zip(&line[1..]) {
        let Some([from, to]) = within(a, b) else {
            continue;
        };
        if piece.last() != Some(&from) {
            each(&piece);
            piece.clear();
            piece.push(from);
        }
        piece.push(to);
    }
    each(&piece);
}

/// The part of the segment from `a` to `b` that lies in the tile, by the way of Liang and Barsky.
fn within(a: [f32; 2], b: [f32; 2]) -> Option<[[f32; 2]; 2]> {
    let (mut from, mut to) = (0.0_f32, 1.0_f32);
    for axis in 0..2 {
        let way = b[axis] - a[axis];
        if way == 0.0 {
            if !(0.0..=SIDE).contains(&a[axis]) {
                return None;
            }
            continue;
        }
        let (first, last) = (-a[axis] / way, (SIDE - a[axis]) / way);
        from = from.max(first.min(last));
        to = to.min(first.max(last));
    }
    if from > to {
        return None;
    }
    let at = |share: f32| {
        if share == 0.0 {
            a
        } else if share == 1.0 {
            b
        } else {
            [0, 1].map(|axis| (a[axis] + (b[axis] - a[axis]) * share).clamp(0.0, SIDE))
        }
    };
    Some([at(from), at(to)])
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use flui_sdk::painting::styling::Color;

    use super::*;
    use crate::loader::at_once;
    use crate::style::{MapLayer, MapStyle};
    use crate::tile_writer::{Feature, Is, Says, tile};

    fn cut_at_once(bytes: &[u8], layers: Vec<MapLayer>) -> CutTile {
        let style = MapStyle::new(Color::WHITE).layers(layers);
        at_once(cut(bytes, style.picks(), async || {})).expect("a tile")
    }

    /// The name in the language that is asked for, or the own one; a place of the next tile is the next
    /// tile's, and so is what a street has there.
    #[test]
    fn names_are_cut_at_the_edge_and_in_a_language() {
        let named = |is, says: &[(&'static str, &'static str)], line: Vec<[i32; 2]>| -> Feature {
            let says = says.iter().map(|&(key, says)| (key, Says::Text(says)));
            (is, says.collect(), vec![line])
        };
        let both = [("name", "Lisboa"), ("name_de", "Lissabon")];
        let bytes = tile(&[(
            "names",
            4096,
            vec![
                named(Is::Point, &both, vec![[2048, 1024]]),
                named(Is::Point, &[("name", " ")], vec![[2048, 1024]]),
                named(Is::Point, &[("name", "Porto")], vec![[4096, 1024]]),
                named(Is::Line, &[("name", "Rua")], vec![[2048, 0], [6144, 0]]),
            ],
        )]);
        let style = MapStyle::new(Color::WHITE)
            .layer(MapLayer::words("names", 12.0, Color::BLACK))
            .language("de");
        let tile = at_once(cut(&bytes, style.picks(), async || {})).expect("a tile");
        let Shape::Words(names) = tile.shape(0) else {
            panic!("no names");
        };
        let names: Vec<_> = (names.iter())
            .map(|name| (&*name.says, &*name.points))
            .collect();
        let half = SIDE / 2.0;
        let street: &[_] = &[[half, 0.0], [SIDE, 0.0]];
        assert_eq!(
            names,
            [("Lissabon", &[[half, SIDE / 4.0]][..]), ("Rua", street)]
        );
    }

    fn square(corner: i32, side: i32) -> Vec<[i32; 2]> {
        let end = corner + side;
        vec![[corner, corner], [end, corner], [end, end], [corner, end]]
    }

    fn turned(mut ring: Vec<[i32; 2]>) -> Vec<[i32; 2]> {
        ring.reverse();
        ring
    }

    /// The segments a mesh of lines draws.
    fn segments(shape: &Shape) -> Vec<[[f32; 2]; 2]> {
        let mesh = match shape {
            Shape::Nothing | Shape::Words(_) => return Vec::new(),
            Shape::Lines(mesh) => mesh,
            Shape::Areas(mesh) => mesh.outline(),
        };
        (mesh.points().windows(4))
            .filter(|four| {
                let is_mark = |point: [f32; 2]| point[0] == f32::MAX;
                !is_mark(four[1])
                    && !is_mark(four[2])
                    && four[0] != LineMesh::RING_BREAK
                    && four[3] != LineMesh::RING_BREAK
            })
            .map(|four| [four[1], four[2]])
            .collect()
    }

    fn covered(shape: &Shape) -> f64 {
        let Shape::Areas(mesh) = shape else {
            return 0.0;
        };
        let points = mesh.outline().points();
        let (corners, _) = mesh.outline().triangles().as_chunks::<3>();
        let twice = corners.iter().map(|corners| {
            let [a, b, c] = corners.map(|at| points[at as usize].map(f64::from));
            ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
        });
        twice.sum::<f64>() / 2.0
    }

    /// Layers of one source with the same rules draw one mesh, and each has what its rules say.
    #[test]
    fn a_layer_draws_what_its_rules_say() {
        let road = |kind, tunnel, y| -> Feature {
            let says = vec![("kind", Says::Text(kind)), ("tunnel", Says::Flag(tunnel))];
            (Is::Line, says, vec![vec![[0, y], [4096, y]]])
        };
        let nameless = (Is::Line, vec![], vec![vec![[0, 400], [4096, 400]]]);
        let written = tile(&[(
            "streets",
            4096,
            vec![
                road("primary", false, 100),
                road("primary", true, 200),
                road("path", false, 300),
                nameless,
            ],
        )]);
        let primary =
            |width| MapLayer::lines("streets", width, Color::RED).only("kind", ["primary"]);
        let layers = vec![
            primary(6.0),
            primary(4.0),
            primary(4.0).but_not("tunnel", [true]),
            MapLayer::lines("streets", 1.0, Color::RED).but_not("kind", ["path", "primary"]),
            MapLayer::areas("buildings", Color::RED),
            MapLayer::areas("streets", Color::RED),
        ];
        let style = MapStyle::new(Color::WHITE).layers(layers.clone());
        let picks: Vec<_> = style.drawn().map(|(_, pick)| pick).collect();
        assert_eq!(picks, [0, 0, 1, 2, 3, 4]);
        let cut = cut_at_once(&written, layers);
        let rows = |pick| {
            let rows = segments(cut.shape(pick)).into_iter().map(|[a, _]| a[1]);
            rows.collect::<Vec<_>>()
        };
        assert_eq!(rows(0), [12.5, 25.0]);
        assert_eq!(rows(1), [12.5]);
        assert_eq!(rows(2), [50.0]);
        assert_eq!(
            (cut.shape(3), cut.shape(4)),
            (&Shape::Nothing, &Shape::Nothing)
        );
    }

    /// Whichever way round the first ring goes, those that go the other are holes in the one before.
    #[test]
    fn holes_are_told_from_areas_by_the_way_they_go_round() {
        let parts = vec![square(0, 800), turned(square(80, 160)), square(1600, 800)];
        let mirrored = parts.iter().cloned().map(turned).collect();
        for parts in [parts, mirrored] {
            let written = tile(&[("land", 4096, vec![(Is::Area, vec![], parts)])]);
            let cut = cut_at_once(&written, vec![MapLayer::areas("land", Color::RED)]);
            assert_eq!(covered(cut.shape(0)), 100.0 * 100.0 * 2.0 - 20.0 * 20.0);
        }
    }

    /// Of a sea of rocks the largest stay.
    ///
    /// Red-check: the first ones stay.
    /// ```diff
    /// src/cut.rs
    /// -            rings[1..].sort_by(|a, b| b.area.abs().total_cmp(&a.area.abs()));
    /// ```
    #[test]
    fn the_largest_of_too_many_holes_stay() {
        let mut parts = vec![square(0, 4096)];
        for at in 0..40 * 40 {
            let side = if at >= 1500 { 64 } else { 8 };
            let (x, y) = (at % 40 * 100 + 10, at / 40 * 100 + 10);
            parts.push(vec![
                [x, y],
                [x, y + side],
                [x + side, y + side],
                [x + side, y],
            ]);
        }
        let written = tile(&[("ocean", 4096, vec![(Is::Area, vec![], parts)])]);
        let cut = cut_at_once(&written, vec![MapLayer::areas("ocean", Color::RED)]);
        assert_eq!(covered(cut.shape(0)), 512.0 * 512.0 - 100.0 * 64.0 - 400.0);
    }

    /// What a server sends past the edge of a tile is the next one's to draw.
    ///
    /// Red-check: a line goes on past its tile.
    /// ```diff
    /// src/cut.rs
    /// -    if line.iter().all(is_in) {
    /// +    if line.iter().any(is_in) {
    /// ```
    #[test]
    fn a_tile_ends_at_its_edge() {
        let line = vec![
            [-800, 1600],
            [800, 1600],
            [800, 4800],
            [1600, 4800],
            [1600, 800],
        ];
        let written = tile(&[
            ("streets", 4096, vec![(Is::Line, vec![], vec![line])]),
            (
                "land",
                4096,
                vec![(Is::Area, vec![], vec![square(-400, 5000)])],
            ),
        ]);
        let layers = vec![
            MapLayer::lines("streets", 1.0, Color::RED),
            MapLayer::areas("land", Color::RED),
            MapLayer::lines("land", 1.0, Color::RED),
        ];
        let cut = cut_at_once(&written, layers);
        assert_eq!(
            segments(cut.shape(0)),
            [
                [[0.0, 200.0], [100.0, 200.0]],
                [[100.0, 200.0], [100.0, 512.0]],
                [[200.0, 512.0], [200.0, 100.0]],
            ]
        );
        let side = 512.0 + REACH;
        assert_eq!(covered(cut.shape(1)), side * side);
        assert!(segments(cut.shape(1)).is_empty(), "no edge where it is cut");
        assert_eq!(
            *cut.shape(2),
            Shape::Nothing,
            "its borders are in other tiles"
        );
    }

    /// Each layer of a style may read the points of a full tile, and what they make is bounded.
    ///
    /// Red-check: all picks share the points of one.
    /// ```diff
    /// src/cut.rs
    /// -        room.left = PointsLeft::default();
    /// ```
    /// Red-check: a tile takes what it likes.
    /// ```diff
    /// src/cut.rs
    /// -        if held > HELD_AT_MOST {
    /// +        if false {
    /// ```
    #[test]
    fn many_layers_read_the_same_points() {
        let coast = (0..150_000).map(|at| [at % 4096, at % 2]).collect();
        let written = tile(&[("land", 4096, vec![(Is::Line, vec![], vec![coast])])]);
        let read = |layers: usize| {
            let layers = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"][..layers].iter();
            let layers = layers
                .map(|kind| MapLayer::lines("land", 1.0, Color::RED).but_not("kind", [*kind]));
            let style = MapStyle::new(Color::WHITE).layers(layers);
            at_once(cut(&written, style.picks(), async || {}))
        };
        let three = read(3).expect("a tile");
        for pick in 0..3 {
            assert_eq!(segments(three.shape(pick)).len(), 149_999);
        }
        assert!(matches!(read(10), Err(TileFault::TooMuch)));
    }

    /// A thread that draws as well is given its turns, by how much is cut: all lines of a tile may be
    /// one feature.
    ///
    /// Red-check: count the features alone.
    /// ```diff
    /// src/cut.rs
    /// -            rests.after(part.len()).await;
    ///              room.ring.clear();
    /// ```
    #[test]
    fn a_large_tile_is_cut_in_pieces() {
        let layers = [MapLayer::lines("streets", 1.0, Color::RED)];
        let style = MapStyle::new(Color::WHITE).layers(layers);
        let line = vec![[0, 0], [9, 9]];
        let apart: Vec<Feature> = vec![(Is::Line, vec![], vec![line.clone()]); 1000];
        let in_one: Vec<Feature> = vec![(Is::Line, vec![], vec![line; 1000])];
        for roads in [apart, in_one] {
            let written = tile(&[("streets", 4096, roads)]);
            let pauses = Cell::new(0);
            let pause = async || pauses.set(pauses.get() + 1);
            let cut = at_once(cut(&written, style.picks(), pause)).expect("a tile");
            assert_eq!(segments(cut.shape(0)).len(), 1000);
            assert!(pauses.get() >= 2000 / BETWEEN_PAUSES, "{}", pauses.get());
        }
    }
}
