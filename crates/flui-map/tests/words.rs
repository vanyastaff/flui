//! The words of a map of shapes: where they stand, which have room, and what a map that moves does
//! with them.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_map::{
    Attribution, ByZoom, Map, MapCamera, MapGeometry, MapLayer, MapShape, MapStyle, MapView,
    TileSource, VectorSource,
};
use flui_painting::{DrawOp, GlyphFill, ShapedParagraph};
use flui_platform::SystemPreferences;
use flui_platform::testing::{ScriptedHttp, ScriptedResponse};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::animation::MotionOverride;
use flui_sdk::geometry::{Offset, Point, Rect};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::widgets::IconData;
use flui_testing::scenario::{HeldPointer, WindowSpec, find};

use crate::common::tile_writer::{Feature, Is, Says, tile};
use crate::common::{VIEW, World, camera, point};

const GROUND: Color = Color::rgb(0xF0, 0xF0, 0xF0);
const INK: Color = Color::rgb(0x20, 0x20, 0x20);
const HALO: Color = Color::rgb(0xFF, 0xFF, 0xF0);

/// A place in a tile of 4096 units a side, and how many live there.
fn place(name: &'static str, people: f64, at: [i32; 2]) -> Feature {
    let says = vec![("name", Says::Text(name)), ("people", Says::Number(people))];
    (Is::Point, says, vec![vec![at]])
}

fn street(name: &'static str, line: &[[i32; 2]]) -> Feature {
    let says = vec![("name", Says::Text(name))];
    (Is::Line, says, vec![line.to_vec()])
}

/// A world whose every tile of levels 0 to 2 but those of `only` is empty, and has `places` and `streets`
/// there.
fn server(only: &[(u8, u8, u8)], places: Vec<Feature>, streets: Vec<Feature>) -> ScriptedHttp {
    let server = ScriptedHttp::new();
    let full = tile(&[("places", 4096, places), ("streets", 4096, streets)]);
    let empty = tile(&[("nothing", 4096, vec![])]);
    for level in 0..3_u8 {
        for (x, y) in (0..1 << level).flat_map(|x| (0..1 << level).map(move |y| (x, y))) {
            let is_full = only.contains(&(level, x, y));
            let bytes = if is_full { full.clone() } else { empty.clone() };
            let address = format!("https://words.test/{level}/{x}/{y}.mvt");
            server.respond(address, ScriptedResponse::ok(bytes));
        }
    }
    server
}

fn world(
    only: &[(u8, u8, u8)],
    (places, streets): (Vec<Feature>, Vec<Feature>),
    camera: MapCamera,
    style: impl Fn() -> MapStyle + 'static,
) -> World {
    let server = server(only, places, streets);
    World::in_window(server, camera, WindowSpec::new(VIEW, VIEW), shows(style))
}

/// A map of the server's tiles in `style`.
fn shows(style: impl Fn() -> MapStyle + 'static) -> impl Fn(&Map, TileSource) -> MapView + 'static {
    move |map, _| {
        let words = Attribution::new("© nobody");
        let source = VectorSource::try_new("https://words.test/{z}/{x}/{y}.mvt", words, style())
            .and_then(|source| source.try_levels(0..=2));
        MapView::new(map, source.expect("a source"))
    }
}

/// Places over streets.
fn style() -> MapStyle {
    MapStyle::new(GROUND).layers([
        MapLayer::words("streets", 12.0, INK).halo(HALO, 1.5),
        MapLayer::words("places", 14.0, INK)
            .halo(HALO, 1.5)
            .greatest_first("people"),
    ])
}

/// One text of the map as it is seen.
#[derive(Debug, Clone)]
struct Word {
    says: String,
    text: Arc<ShapedParagraph>,
    /// The box of its letters in the view: from the capitals to the line they stand on, and for a street
    /// that of the pens they are drawn at.
    place: Rect,
    /// Which way its letters go, each a direction in the view.
    ways: Vec<Offset<f64>>,
    is_halo: bool,
    color: Color,
}

impl Word {
    fn middle(&self) -> Offset<f64> {
        self.place.center().into()
    }

    #[track_caller]
    fn stands_at(&self, x: f64, y: f64) {
        let away = (self.middle() - Offset::new(x, y)).distance();
        // A pen is at the first edge of its letter, and on its line.
        assert!(away < 8.0, "{} is at {:?}", self.says, self.middle());
    }
}

fn letters(word: &ShapedParagraph) -> Option<Rect> {
    if let Some(letters) = word.letters() {
        // An icon has no letters.
        return letters
            .rect()
            .or(Some(Rect::from_origin_size(Point::ZERO, word.size())));
    }
    let mut pens = word.runs().flat_map(|run| {
        let baseline = run.baseline();
        run.glyphs()
            .iter()
            .map(move |glyph| Offset::new(f64::from(glyph.x), f64::from(baseline + glyph.dy)))
    });
    let first = pens.next()?;
    let at = |pen: Offset<f64>| Rect::from_ltwh(pen.dx, pen.dy, 0.0, 0.0);
    Some(pens.fold(at(first), |all, pen| all.union(&at(pen))))
}

/// All of the map's texts, halos too, in the order they are painted.
fn painted(world: &mut World) -> Vec<Word> {
    let commands = world.t.frame().shown_commands();
    (commands.iter())
        .filter_map(|shown| {
            let DrawOp::Paragraph {
                paragraph,
                offset,
                fill,
            } = &shown.command.op
            else {
                return None;
            };
            if paragraph.text().starts_with('©') {
                return None;
            }
            let transform = &shown.command.transform;
            let GlyphFill::Color(color) = *fill else {
                panic!("one colour");
            };
            let place = letters(paragraph)?.translate_offset(*offset);
            let (ox, oy) = transform.transform_point(0.0, 0.0);
            let turns = paragraph.runs().flat_map(|run| {
                let turns = run.turns().unwrap_or_default().iter();
                turns.map(|turn| turn.cos_sin()).collect::<Vec<_>>()
            });
            let mut ways: Vec<_> = turns
                .map(|(cos, sin)| {
                    let (x, y) = transform.transform_point(f64::from(cos), f64::from(sin));
                    Offset::new(x - ox, y - oy)
                })
                .collect();
            if ways.is_empty() {
                let (x, y) = transform.transform_point(1.0, 0.0);
                ways.push(Offset::new(x - ox, y - oy));
            }
            Some(Word {
                says: paragraph.text().to_owned(),
                text: Arc::clone(paragraph),
                place: transform.transform_rect(&place),
                ways,
                is_halo: paragraph.is_halo(),
                color,
            })
        })
        .collect()
}

/// The words without their halos, by what they say.
fn words(world: &mut World) -> Vec<Word> {
    let mut words = painted(world);
    words.retain(|word| !word.is_halo);
    words.sort_by(|a, b| a.says.cmp(&b.says));
    words
}

fn said(world: &mut World) -> Vec<String> {
    words(world).into_iter().map(|word| word.says).collect()
}

/// Waits until the words are `says` and all have come in.
#[track_caller]
fn until(world: &mut World, says: &[&str]) {
    world.until("the words are here", |world| {
        let words = words(world);
        words.iter().all(|word| word.color == INK)
            && words
                .iter()
                .map(|word| &*word.says)
                .eq(says.iter().copied())
    });
}

/// A name of a place stands over it and one of a street along it, each upright and over its halo.
///
/// Red-check: an upright word is moved to its place twice.
/// ```diff
/// src/words.rs
/// -        let at = Offset::new(0.0, down) - Offset::from(self.letters.center());
/// +        let at = place - Offset::from(self.letters.center());
/// ```
#[test]
fn a_name_stands_over_its_place_and_along_its_street() {
    let places = vec![place("Sintra", 1.0, [1024, 1024])];
    // Down to the left, by 45 degrees: its name is read from below.
    let streets = vec![street("Rua Augusta", &[[3584, 512], [2560, 1536]])];
    let mut world = world(
        &[(0, 0, 0)],
        (places, streets),
        camera(0.0, 0.0, 1.0),
        style,
    );
    until(&mut world, &["Rua Augusta", "Sintra"]);
    let [street, place] = &words(&mut world)[..] else {
        panic!("two words");
    };
    place.stands_at(128.0, 128.0);
    assert!(!place.text.is_along());
    street.stands_at(384.0, 128.0);
    let up = Offset::new(0.5_f64.sqrt(), -(0.5_f64.sqrt()));
    for way in &street.ways {
        assert!((*way - up).distance() < 1e-3, "{way:?}");
    }
    let all = painted(&mut world);
    assert_eq!(all.len(), 4);
    for pair in all.chunks(2) {
        assert!(pair[0].is_halo && !pair[1].is_halo && pair[0].says == pair[1].says);
        assert_eq!(pair[0].color, HALO);
        assert!((pair[0].middle() - pair[1].middle()).distance() < 0.5);
    }
}

/// A cup in the font of icons.
const CUP: &str = "\u{E541}";

/// The places of a tile under an icon each.
fn cafes() -> MapStyle {
    let cup = IconData::new(0xE541).with_font_family("Material Icons");
    MapStyle::new(GROUND).layer(
        MapLayer::words("places", 12.0, INK)
            .icon(cup, 24.0)
            .halo(HALO, 1.5)
            .greatest_first("people"),
    )
}

/// An icon stands over its place and the name under the icon; what has no name has its icon alone, and so
/// has a place whose name has no room.
///
/// Red-check: a name that has no room takes its icon along.
/// ```diff
/// src/words.rs
/// -            stand.extend(name.and_then(|(takes, stands)| room.take(&[takes]).then_some(stands)));
/// +            stand.extend(name.and_then(|(takes, stands)| room.take(&[takes]).then_some(stands)));
/// +            if stand.len() < 2 {
/// +                return SmallVec::new();
/// +            }
/// ```
#[test]
fn an_icon_stands_over_its_place_and_its_name_under_it() {
    let nameless: Feature = (Is::Point, vec![], vec![vec![[3072, 1024]]]);
    let places = vec![
        place("Tasca", 9.0, [1024, 1024]),
        nameless,
        // Right under the first: its icon has room, and its name lies over the next icon.
        place("Adega", 8.0, [1024, 3072]),
        place("Bica", 9.0, [1024, 3372]),
    ];
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.0), cafes);
    until(&mut world, &["Bica", "Tasca", CUP, CUP, CUP, CUP]);
    let shown = words(&mut world);
    let (names, cups) = shown.split_at(2);
    for at in [
        [128.0, 128.0],
        [384.0, 128.0],
        [128.0, 384.0],
        [128.0, 421.5],
    ] {
        let is_there = |cup: &Word| (cup.middle() - Offset::new(at[0], at[1])).distance() < 14.0;
        assert!(cups.iter().any(is_there), "{at:?}");
    }
    let tasca = &names[1];
    assert!((tasca.middle().dx - 128.0).abs() < 2.0, "{tasca:?}");
    // The icon ends 12 under its place.
    assert!((140.0..150.0).contains(&tasca.place.top()), "{tasca:?}");
    let halos = painted(&mut world).iter().filter(|it| it.is_halo).count();
    assert_eq!(halos, 6);
}

/// Where there is no room for all, the greatest are there, and no word lies over another.
///
/// Red-check: the least go first.
/// ```diff
/// src/words.rs
/// -                .then_with(|| b.name.rank.total_cmp(&a.name.rank))
/// +                .then_with(|| a.name.rank.total_cmp(&b.name.rank))
/// ```
#[test]
fn the_greatest_places_have_room_first() {
    let names = [
        "Almada", "Barreiro", "Cascais", "Damaia", "Estoril", "Foros",
    ];
    let mut places = Vec::new();
    for (at, name) in names.into_iter().enumerate() {
        let across = 1024 + 150 * at as i32;
        places.push(place(name, at as f64, [across, 2048]));
    }
    places.push(place("Lisboa", 500.0, [1150, 2060]));
    // It goes under the row of places, and has to stand beside them.
    let streets = vec![street("Avenida da Ponte", &[[0, 2048], [4096, 2048]])];
    let mut world = world(
        &[(0, 0, 0)],
        (places, streets),
        camera(0.0, 0.0, 1.0),
        style,
    );
    world.until("Lisboa is here", |world| {
        said(world).contains(&"Lisboa".into())
    });
    world.until_quiet();
    let shown = words(&mut world);
    let says: Vec<_> = shown.iter().map(|word| &*word.says).collect();
    assert!(
        says.contains(&"Lisboa") && says.contains(&"Foros"),
        "{says:?}"
    );
    assert!(says.contains(&"Avenida da Ponte"), "{says:?}");
    assert!(!says.contains(&"Almada"), "{says:?}");
    for (at, one) in shown.iter().enumerate() {
        for other in &shown[at + 1..] {
            assert!(
                !one.place.overlaps(&other.place),
                "{} and {}: {:?} {:?}",
                one.says,
                other.says,
                one.place,
                other.place
            );
        }
    }
}

/// Where two streets cross in the middle of both, one has its name there and the other beside it.
///
/// Red-check: the name of a street takes no room.
/// ```diff
/// src/words.rs
/// -        room.fill(&takes);
/// ```
#[test]
fn the_names_of_streets_that_cross_do_not() {
    let streets = vec![
        street("Rua da Prata", &[[0, 2048], [4096, 2048]]),
        street("Rua do Ouro", &[[2048, 0], [2048, 4096]]),
        street("Rua Augusta", &[[0, 0], [4096, 4096]]),
    ];
    let mut world = world(
        &[(0, 0, 0)],
        (vec![], streets),
        camera(0.0, 0.0, 1.0),
        style,
    );
    until(&mut world, &["Rua Augusta", "Rua da Prata", "Rua do Ouro"]);
    world.until_quiet();
    let pens = |word: &Word| -> Vec<Offset<f64>> {
        // Between its two ends, the way it is written.
        let way = word.ways[0];
        let half = word.place.width().hypot(word.place.height()) / 2.0;
        (-8..=8)
            .map(|step| word.middle() + way * (half * f64::from(step) / 8.0))
            .collect()
    };
    let shown = words(&mut world);
    for (at, one) in shown.iter().enumerate() {
        for other in &shown[at + 1..] {
            let (ones, others) = (pens(one), pens(other));
            let pairs = ones
                .iter()
                .flat_map(|a| others.iter().map(move |b| (*a - *b).distance()));
            let nearest = pairs.fold(f64::MAX, f64::min);
            // Letters are 12 high.
            assert!(nearest > 10.0, "{} and {}: {nearest}", one.says, other.says);
        }
    }
}

/// A map that is turned over keeps its places upright, and its streets are read from the other end.
///
/// Red-check: a street is read the way it was drawn.
/// ```diff
/// src/words.rs
/// -        if under[under.len() - 1].x < under[0].x {
/// +        if false {
/// ```
#[test]
fn a_turned_map_is_read_from_left_to_right() {
    let places = vec![place("Sintra", 1.0, [1024, 1024])];
    let streets = vec![street("Rua Augusta", &[[512, 3072], [3584, 3072]])];
    let from = camera(0.0, 0.0, 1.0);
    let mut world = world(&[(0, 0, 0)], (places, streets), from, style);
    until(&mut world, &["Rua Augusta", "Sintra"]);
    world.until_quiet();

    // At once, before they are placed anew, the street's name goes with its street.
    world.map().jump_to(from.facing(30.0));
    world.t.pump();
    let turned = words(&mut world);
    let tilt = 30.0_f64.to_radians();
    let along = Offset::new(tilt.cos(), -tilt.sin());
    assert!((turned[0].ways[0] - along).distance() < 1e-3, "{turned:?}");
    // The map is nearer, or the corners of the view would show past the edge of the world.
    let away = 128.0 * (tilt.sin() + tilt.cos());
    turned[0].stands_at(256.0 + away * tilt.sin(), 256.0 + away * tilt.cos());
    assert_eq!(turned[1].ways, [Offset::new(1.0, 0.0)]);

    world.map().jump_to(from.facing(180.0));
    until(&mut world, &["Rua Augusta", "Sintra"]);
    world.until_quiet();
    let over = words(&mut world);
    for way in over.iter().flat_map(|word| &word.ways) {
        assert!((*way - Offset::new(1.0, 0.0)).distance() < 1e-3, "{way:?}");
    }
    over[0].stands_at(256.0, 128.0);
    over[1].stands_at(384.0, 384.0);
}

/// Names the next level has too stay where they are and as they are, and a pan moves them by as much
/// as the map.
///
/// Red-check: a word that was there is not known again.
/// ```diff
/// src/words.rs
/// -            let (id, comes) = was.map_or_else(|| (next_id(), begins), |was| (was.id, was.comes));
/// +            let (id, comes) = was.map_or_else(|| (next_id(), begins), |was| (was.id, begins));
/// ```
#[test]
fn a_name_stays_over_the_levels_and_goes_with_a_pan() {
    const NEXT: &str = "https://words.test/1/1/1.mvt";
    let places = vec![place("Sintra", 1.0, [2048, 2048])];
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.9), style);
    until(&mut world, &["Sintra"]);
    world.until_quiet();
    let before = words(&mut world);
    before[0].stands_at(256.0, 256.0);

    // The same place in the next level: the first corner of its last tile.
    let corner = tile(&[("places", 4096, vec![place("Sintra", 1.0, [0, 0])])]);
    (world.server).respond(NEXT, ScriptedResponse::ok(corner));
    // Its tiles are asked for from here on.
    world.map().jump_to(camera(0.0, 0.0, 2.05));
    // In every frame until the next level is here and has come in.
    world.until("the next level is here", |world| {
        let shown = words(world);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].color, INK);
        shown[0].stands_at(256.0, 256.0);
        world.is_quiet()
    });
    assert_eq!(world.server.requests_to(NEXT), 1);
    world.map().jump_to(camera(0.0, 0.0, 1.9));
    world.until_quiet();
    let before = words(&mut world);

    // A quarter of a view to the east.
    world.map().jump_to(camera(0.0, 40.0, 1.9));
    world.t.pump();
    let after = words(&mut world);
    let moved = after[0].middle() - before[0].middle();
    let wide = 256.0 * 1.9_f64.exp2();
    let by = Offset::new(-wide * 40.0 / 360.0, 0.0);
    assert!((moved - by).distance() < 1.0, "{moved:?} for {by:?}");
    assert!(Arc::ptr_eq(&before[0].text, &after[0].text));
    assert_eq!(after[0].color, INK);
}

/// What comes in does so slowly, and what goes too.
#[test]
fn a_word_comes_in_and_goes() {
    let places = vec![place("Sintra", 1.0, [1024, 1024])];
    let mut world = world(
        &[(0, 0, 0)],
        (places, vec![]),
        camera(0.0, 0.0, 1.6),
        || MapStyle::new(GROUND).layer(MapLayer::words("places", 14.0, INK).from_zoom(1.5)),
    );
    let mut faint = 0;
    world.until("the word has come in", |world| {
        let shown = words(world);
        faint += usize::from(shown.iter().any(|word| word.color != INK));
        shown.iter().any(|word| word.color == INK)
    });
    assert!(faint > 3, "{faint}");
    world.until_quiet();
    // Below its zoom.
    world.map().jump_to(camera(0.0, 0.0, 1.4));
    let mut faint = 0;
    world.until("the word is gone", |world| {
        let shown = words(world);
        faint += usize::from(shown.iter().any(|word| word.color != INK));
        shown.is_empty()
    });
    assert!(faint > 3, "{faint}");
}

/// Names are in the language asked for where a tile has them, and small waters have none.
#[test]
fn names_are_in_a_language_and_for_what_is_large_enough() {
    let named = |own: &'static str, german: Option<&'static str>, area: f64, at| {
        let mut says = vec![("name", Says::Text(own)), ("way_area", Says::Number(area))];
        says.extend(german.map(|german| ("name_de", Says::Text(german))));
        (Is::Point, says, vec![vec![at]])
    };
    // At zoom 1 the world is 512 points: a point is 78 km.
    let square = |points: f64| (points * 40_075_016.7 / 512.0).powi(2);
    let places = vec![
        named("Lisboa", Some("Lissabon"), square(41.0), [1024, 1024]),
        named("Porto", None, square(41.0), [3072, 1024]),
        named("Poço", None, square(39.0), [2048, 3072]),
    ];
    let style = || {
        MapStyle::new(GROUND)
            .layer(MapLayer::words("places", 14.0, INK).as_large_as(40.0, "way_area"))
            .language("de")
    };
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.0), style);
    until(&mut world, &["Lissabon", "Porto"]);
}

/// A size by the zoom sets the words, and none are left below the least that can be read.
#[test]
fn words_grow_with_the_zoom_and_end() {
    let style = || {
        let size = ByZoom::new([(1.0, 10.0), (1.5, 20.0), (1.6, 0.0)]);
        MapStyle::new(GROUND).layer(MapLayer::words("places", size, INK))
    };
    let places = vec![place("Sintra", 1.0, [2048, 2048])];
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.0), style);
    until(&mut world, &["Sintra"]);
    let small = words(&mut world)[0].place.width();
    world.map().jump_to(camera(0.0, 0.0, 1.5));
    world.until("it is as large", |world| {
        let shown = words(world);
        shown.len() == 1 && (shown[0].text.largest_font_size() - 20.0).abs() < 0.01
    });
    assert!(words(&mut world)[0].place.width() > small * 1.7);
    world.map().jump_to(camera(0.0, 0.0, 1.6));
    until(&mut world, &[]);
}

/// Whoever asked for less motion sees a word at once, and a change of its colour paints it anew at once.
///
/// Red-check: words fade whatever was asked for.
/// ```diff
/// src/words.rs
/// -        let begins = (!moment.is_still).then_some(moment.now);
/// +        let begins = Some(moment.now);
/// ```
#[test]
fn a_word_is_there_at_once_for_who_asked_for_less_motion() {
    let ink = Rc::new(Cell::new(INK));
    let of_words = Rc::clone(&ink);
    let places = vec![place("Sintra", 1.0, [2048, 2048])];
    let style = move || {
        MapStyle::new(GROUND).layer(MapLayer::words("places", 14.0, of_words.get()).from_zoom(1.5))
    };
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.4), style);
    world.t.platform().set_motion(MotionOverride::Reduce);
    world.until_quiet();
    assert!(words(&mut world).is_empty());
    world.map().jump_to(camera(0.0, 0.0, 1.6));
    world.until("the word is there", |world| !words(world).is_empty());
    assert_eq!(words(&mut world)[0].color, INK);
    ink.set(Color::RED);
    // The page reads where the map is, and is built again.
    world.map().jump_to(camera(0.0, 0.001, 1.6));
    world.until("the word is red", |world| {
        let shown = words(world);
        assert!(
            shown
                .iter()
                .all(|word| [INK, Color::RED].contains(&word.color))
        );
        shown.iter().any(|word| word.color == Color::RED)
    });
}

/// More names than are shaped in a frame: those there are stay as they are while a finger moves them,
/// and none is shaped or painted again.
///
/// Red-check: the words are painted with what moves them.
/// ```diff
/// src/view.rs
/// -                        RepaintBoundary::new()
/// +                        flui_sdk::widgets::SizedBox::expand()
/// ```
#[test]
fn a_pan_shapes_none_of_many_words_again() {
    let mut names = Vec::new();
    for row in 0..6_i32 {
        for column in 0..6_i32 {
            let name = format!("P{row}{column}").leak();
            names.push(place(name, 1.0, [400 + 660 * column, 400 + 660 * row]));
        }
    }
    let server = server(&[(0, 0, 0)], names, vec![]);
    let from = camera(0.0, 0.0, 1.3);
    let window = WindowSpec::new(VIEW, VIEW);
    let mut world = World::in_a_page_that_does_not_look(server, from, window, shows(style));
    world.until("all are here", |world| {
        let shown = words(world);
        shown.len() > 24 && shown.iter().all(|word| word.color == INK)
    });
    world.until_quiet();
    let before = words(&mut world);
    // Under a finger the map is a layer of its own, and at rest it is none.
    for east in [2.0, 4.0, 6.0] {
        world.map().jump_to(camera(0.0, east, 1.3));
        for _ in 0..3 {
            world.t.pump();
            let after = words(&mut world);
            assert_eq!(after.len(), before.len());
            let by = 256.0 * 1.3_f64.exp2() * east / 360.0;
            for (before, after) in before.iter().zip(&after) {
                assert!(Arc::ptr_eq(&before.text, &after.text), "{}", after.says);
                let moved = before.middle() - after.middle();
                assert!((moved - Offset::new(by, 0.0)).distance() < 1.0, "{moved:?}");
            }
        }
    }
}

/// A tile that comes after a pan has the words painted where the map is by then.
///
/// Red-check: the matrix of the words hears of the camera alone.
/// ```diff
/// src/sheet.rs
/// -        let painted = self.0.words.changed.listen(Rc::clone(&listener));
/// +        let painted = Subscription::inert();
/// ```
#[test]
fn a_late_tile_leaves_the_words_on_their_places() {
    let server = server(
        &[(1, 0, 0), (1, 1, 1)],
        vec![place("Sintra", 1.0, [3072, 3072])],
        vec![],
    );
    let late = "https://words.test/1/1/1.mvt";
    server.hold(late);
    let window = WindowSpec::new(VIEW, VIEW);
    let from = camera(0.0, 0.0, 2.0);
    let mut world = World::in_a_page_that_does_not_look(server, from, window, shows(style));
    until(&mut world, &["Sintra"]);
    for _ in 0..40 {
        world.t.pump();
    }
    let east = 36.0 * 360.0 / 1024.0;
    world.map().jump_to(camera(0.0, east, 2.0));
    for _ in 0..40 {
        world.t.pump();
    }
    words(&mut world)[0].stands_at(128.0 - 36.0, 128.0);
    world.server.release(late);
    until(&mut world, &["Sintra", "Sintra"]);
    let shown = words(&mut world);
    shown[0].stands_at(128.0 - 36.0, 128.0);
    shown[1].stands_at(640.0 - 36.0, 640.0);
}

/// Another colour is the next frame's: no word goes and comes in again.
///
/// Red-check: any other style writes other words.
/// ```diff
/// src/sheet.rs
/// -            self.words.restyle(is_as_before);
/// +            self.words.restyle(false);
/// ```
#[test]
fn another_colour_leaves_the_words_there() {
    let ink = Rc::new(Cell::new(INK));
    let of_words = Rc::clone(&ink);
    let style = move || {
        let ink = of_words.get();
        MapStyle::new(GROUND).layer(MapLayer::words("places", 14.0, ink).halo(HALO, 1.5))
    };
    let places = vec![place("Sintra", 1.0, [2048, 2048])];
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.0), style);
    until(&mut world, &["Sintra"]);
    world.until_quiet();
    let before = words(&mut world);
    for red in [0x40, 0x80, 0xC0] {
        ink.set(Color::rgb(red, 0, 0));
        // The page reads where the map is, and is built again.
        world.map().jump_to(camera(0.0, f64::from(red) * 1e-5, 1.0));
        world.t.pump();
        world.t.pump();
        let after = words(&mut world);
        assert_eq!(after[0].color, ink.get());
        assert!(Arc::ptr_eq(&before[0].text, &after[0].text));
    }
}

/// The first shape of the application comes under the words, and leaves them there.
#[test]
fn the_first_shape_leaves_the_words_there() {
    let has_route = Rc::new(Cell::new(false));
    let of_page = Rc::clone(&has_route);
    let places = vec![place("Sintra", 1.0, [2048, 2048])];
    let route = MapGeometry::line([point(0.0, 0.0), point(0.0, 9.0)]).expect("a route");
    let dress = move |map: &Map, source: TileSource| {
        let style = MapStyle::new(GROUND).layer(MapLayer::words("places", 14.0, INK));
        let route = (of_page.get()).then(|| MapShape::stroke(&route, 4.0, INK));
        shows(move || style.clone())(map, source).shapes(route)
    };
    let window = WindowSpec::new(VIEW, VIEW);
    let server = server(&[(0, 0, 0)], places, vec![]);
    let mut world = World::in_window(server, camera(0.0, 0.0, 1.0), window, dress);
    until(&mut world, &["Sintra"]);
    world.until_quiet();
    let before = words(&mut world);
    has_route.set(true);
    world.map().jump_to(camera(0.0, 0.001, 1.0));
    // Words that were let go of are shaped again some frames on.
    world.until_quiet();
    let after = words(&mut world);
    assert!(Arc::ptr_eq(&before[0].text, &after[0].text));
    let commands = world.t.frame().shown_commands();
    let is_line = |command: &DrawOp| matches!(command, DrawOp::LineMesh { .. });
    assert!(commands.iter().any(|shown| is_line(&shown.command.op)));
}

/// Two of one name are two, and a square has its name beside a street that is named for it.
#[test]
fn things_of_one_name_are_each_named() {
    let places = vec![
        place("12", 1.0, [2048, 1024]),
        place("12", 1.0, [2368, 1024]),
        place("Rossio", 1.0, [2048, 2048]),
    ];
    let streets = vec![street("Rossio", &[[1024, 2400], [3072, 2400]])];
    let mut world = world(
        &[(0, 0, 0)],
        (places, streets),
        camera(0.0, 0.0, 1.0),
        style,
    );
    until(&mut world, &["12", "12", "Rossio", "Rossio"]);
}

/// Round the world the words go along, from one copy of it into the next.
#[test]
fn words_go_round_the_world() {
    let places = vec![place("Taveuni", 1.0, [4000, 2048])];
    let mut world = world(
        &[(1, 1, 0)],
        (places, vec![]),
        camera(40.0, 178.0, 2.0),
        style,
    );
    until(&mut world, &["Taveuni"]);
    world.until_quiet();
    let before = words(&mut world)[0].middle();
    for step in 1..=40 {
        let east = 178.0 + f64::from(step) * 0.2;
        let east = if east > 180.0 { east - 360.0 } else { east };
        world.map().jump_to(camera(40.0, east, 2.0));
        world.t.pump();
        let shown = words(&mut world);
        assert_eq!(shown.len(), 1, "{step}");
        let by = f64::from(step) * 0.2 * 1024.0 / 360.0;
        let moved = before - shown[0].middle();
        assert!(
            (moved - Offset::new(by, 0.0)).distance() < 1.0,
            "{step}: {moved:?}"
        );
        assert_eq!(shown[0].color, INK);
    }
}

/// A face that comes while the map is at rest has the words shaped in it.
///
/// Red-check: nobody is asked to look again.
/// ```diff
/// src/words.rs
/// -        state.placed.is_none()
/// +        false
/// ```
#[test]
fn a_font_that_comes_late_is_the_font_of_the_words() {
    let style = || {
        let probe = TextStyle::new().with_font_family("FLUI Probe Sans");
        MapStyle::new(GROUND).layer(MapLayer::words("places", 14.0, INK).set_in(probe))
    };
    let places = vec![place("Almada", 1.0, [2048, 2048])];
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.0), style);
    until(&mut world, &["Almada"]);
    world.until_quiet();
    let before = words(&mut world)[0].place.width();
    world.t.platform().register_font(include_bytes!(
        "../../flui-painting/assets/fonts/probe-sans-400.ttf"
    ));
    world.until("the word is in the other face", |world| {
        let shown = words(world);
        assert_eq!(shown.len(), 1);
        (shown[0].place.width() - before).abs() > 1.0
    });
}

/// Who has the map read hears each name once, over its place, and a pan moves them along.
///
/// Red-check: a picture that says nothing.
/// ```diff
/// src/sheet.rs
/// -        self.sheet.words.regions()
/// +        Vec::new()
/// ```
#[test]
fn the_names_are_said_where_they_stand() {
    let places = vec![place("Sintra", 1.0, [1024, 1024])];
    let streets = vec![street("Down the hill", &[[3000, 200], [3000, 3800]])];
    let mut world = world(
        &[(0, 0, 0)],
        (places, streets),
        camera(0.0, 0.0, 1.0),
        style,
    );
    until(&mut world, &["Down the hill", "Sintra"]);
    world.until_quiet();
    let is_over = |world: &mut World, name: &str| {
        let drawn = words(world).into_iter().find(|word| word.says == name);
        let place = drawn.expect("a word").place;
        let said = world.t.rect(&find::text(name));
        let said = Rect::from_ltwh(said.x, said.y, said.width, said.height);
        let away = Offset::from(said.center()) - Offset::from(place.center());
        assert!(away.distance() < 8.0, "{name}: {said:?} {place:?}");
        said
    };
    let sintra = is_over(&mut world, "Sintra");
    assert!(sintra.width() > sintra.height());
    let hill = is_over(&mut world, "Down the hill");
    assert!(hill.height() > hill.width() * 3.0, "{hill:?}");

    let finger = HeldPointer::touch();
    let at = |x: f64| LogicalPoint::new(x, 300.0);
    finger.press(&mut world.t, at(300.0));
    finger.sweep(&mut world.t, &[at(290.0), at(270.0)]);
    let moved = is_over(&mut world, "Sintra");
    assert!(moved.left() < sintra.left() - 5.0, "{moved:?} {sintra:?}");
    finger.release(&mut world.t);
}

/// A place with an icon is one thing to hear, also where its name has no room.
///
/// Red-check: the icon and the name each for itself.
/// ```diff
/// src/words.rs
/// -                && let Some(name) = placed_words.next_if(|next| next.is_name_of(first))
/// +                && let Some(name) = placed_words.next_if(|_| false)
/// ```
#[test]
fn a_place_with_an_icon_is_said_once() {
    let places = vec![place("Café Central", 1.0, [2048, 2048])];
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.0), cafes);
    world.until("the café is here", |world| words(world).len() == 2);
    world.until_quiet();
    // `rect` refuses two of one name.
    let said = world.t.rect(&find::text("Café Central"));
    let both = words(&mut world);
    let both = both[0].place.union(&both[1].place);
    assert!(said.height > 24.0, "{said:?} for {both:?}");
}

/// The words grow with the text of the person, up to twice, and no more of them come.
///
/// Red-check: a limit that is none.
/// ```diff
/// src/words.rs
/// -    grown.min(GROWS)
/// +    grown
/// ```
#[test]
fn the_words_are_as_large_as_the_text_of_the_person() {
    let places = vec![
        place("Sintra", 2.0, [1024, 2048]),
        place("Tiny", 1.0, [3072, 2048]),
    ];
    let style = || {
        let tiny = MapLayer::words("places", 5.0, INK).only("name", ["Tiny"]);
        let large = MapLayer::words("places", 14.0, INK).only("name", ["Sintra"]);
        MapStyle::new(GROUND).layer(large).layer(tiny)
    };
    let mut world = world(&[(0, 0, 0)], (places, vec![]), camera(0.0, 0.0, 1.0), style);
    until(&mut world, &["Sintra"]);
    let before = words(&mut world)[0].text.size().height;
    for (scale, times) in [(1.5, 1.5), (3.0, 2.0), (0.8, 0.8), (1.0, 1.0)] {
        let preferences = SystemPreferences::default().with_text_scale(scale);
        let preferences = preferences.expect("a scale a system offers");
        world.t.platform().set_system_preferences(preferences);
        world.until("the word is as large", |world| {
            let words = words(world);
            words.len() == 1 && (words[0].text.size().height / before - times).abs() < 0.05
        });
    }
}

/// On a system that answers each size of text by itself the words are there, though nobody asked it for theirs.
///
/// Red-check: the size as any other text has it.
/// ```diff
/// src/words.rs
/// -            .with_text_sizing(Some(TextSizing::fixed()));
/// +            .with_text_sizing(None);
/// ```
#[test]
fn the_words_are_there_where_the_system_answers_for_each_size() {
    let places = vec![place("Sintra", 1.0, [1024, 1024])];
    let streets = vec![street("Down the hill", &[[3000, 200], [3000, 3800]])];
    let mut world = world(
        &[(0, 0, 0)],
        (places, streets),
        camera(0.0, 0.0, 1.0),
        style,
    );
    world.t.platform().answer_each_text_size();
    // Sizes between those a page writes in.
    for zoom in [1.0, 1.3, 1.7] {
        world.map().jump_to(camera(0.0, 0.0, zoom));
        until(&mut world, &["Down the hill", "Sintra"]);
    }
}

/// What is in the view is said before what a pan would show, and a street once however often it is written.
///
/// Red-check: said as they were placed.
/// ```diff
/// src/words.rs
/// -        things.sort_by_key(|(is_out, ..)| *is_out);
/// ```
#[test]
fn what_is_seen_is_said_first() {
    let mut places = vec![place("Here", 1.0, [2048, 2048])];
    let names: Vec<&'static str> = (0..80).map(|at| &*format!("Far {at}").leak()).collect();
    // To the left of the view, by a hundred points at most.
    for (at, name) in names.iter().enumerate() {
        let at = i32::try_from(at).expect("a few");
        places.push(place(name, 2.0, [890 - at % 4 * 110, 1100 + at / 4 * 90]));
    }
    let small = || MapStyle::new(GROUND).layer(MapLayer::words("places", 6.0, INK));
    let window = WindowSpec::new(VIEW, VIEW);
    let server = server(&[(0, 0, 0)], places, vec![]);
    let mut world = World::in_window(server, camera(0.0, 0.0, 1.9), window, shows(small));
    world.until("all are there", |world| words(world).len() > 70);
    world.until_quiet();
    let _ = world.t.rect(&find::text("Here"));
}
